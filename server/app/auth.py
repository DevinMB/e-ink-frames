"""Session signing, Google OAuth 2.0 + PKCE SSO, and RBAC helpers for FrameHub."""

from __future__ import annotations

import base64
import hashlib
import hmac
import json
import os
import secrets
import time
import urllib.parse
from typing import Any

import httpx
from fastapi import HTTPException, Request

from . import db

SESSION_COOKIE = "framehub_session"
OAUTH_COOKIE = "framehub_oauth"
SESSION_TTL_SECONDS = 30 * 24 * 3600  # 30 days
OAUTH_TTL_SECONDS = 600  # 10 minutes
_FALLBACK_SECRET = secrets.token_hex(32)

GOOGLE_AUTH_URL = "https://accounts.google.com/o/oauth2/v2/auth"
GOOGLE_TOKEN_URL = "https://oauth2.googleapis.com/token"
GOOGLE_USERINFO_URL = "https://openidconnect.googleapis.com/v1/userinfo"

LOCAL_ADMIN_USER: dict[str, Any] = {
    "id": "local-admin",
    "email": "admin@local",
    "name": "Admin",
    "avatar_url": "",
    "role": "admin",
    "is_active": True,
    "social_enabled": True,
}


def admin_password() -> str:
    return os.environ.get("ADMIN_PASSWORD", "").strip()


def google_client_id() -> str:
    return os.environ.get("GOOGLE_CLIENT_ID", "").strip()


def google_client_secret() -> str:
    return os.environ.get("GOOGLE_CLIENT_SECRET", "").strip()


def google_enabled() -> bool:
    return bool(google_client_id() and google_client_secret())


def auth_required() -> bool:
    return bool(admin_password() or google_enabled())


def admin_emails() -> set[str]:
    raw = os.environ.get("ADMIN_EMAILS", "")
    return {e.strip().lower() for e in raw.split(",") if e.strip()}


def _auth_secret() -> bytes:
    return (os.environ.get("AUTH_SECRET", "").strip() or _FALLBACK_SECRET).encode("utf-8")


def sign_payload(data: dict[str, Any]) -> str:
    raw = json.dumps(data, separators=(",", ":"), sort_keys=True).encode("utf-8")
    payload = base64.urlsafe_b64encode(raw).decode("ascii")
    sig = hmac.new(_auth_secret(), payload.encode("ascii"), hashlib.sha256).hexdigest()
    return f"{payload}.{sig}"


def verify_payload(token: str | None) -> dict[str, Any] | None:
    if not token or "." not in token:
        return None
    payload, sig = token.rsplit(".", 1)
    expected = hmac.new(_auth_secret(), payload.encode("ascii"), hashlib.sha256).hexdigest()
    if not hmac.compare_digest(sig, expected):
        return None
    try:
        data = json.loads(base64.urlsafe_b64decode(payload.encode("ascii")).decode("utf-8"))
        if int(data.get("exp", 0)) <= int(time.time()):
            return None
        return data
    except Exception:
        return None


def create_session_cookie(uid: str) -> str:
    return sign_payload({"uid": uid, "exp": int(time.time()) + SESSION_TTL_SECONDS})


def is_https_request(request: Request) -> bool:
    public = os.environ.get("PUBLIC_BASE_URL", "").strip().lower()
    if public.startswith("https://"):
        return True
    return (
        request.url.scheme == "https"
        or request.headers.get("x-forwarded-proto", "").lower() == "https"
    )


def public_base_url(request: Request) -> str:
    return os.environ.get("PUBLIC_BASE_URL", "").strip().rstrip("/") or str(request.base_url).rstrip("/")


def build_google_authorize_request(request: Request) -> tuple[str, str]:
    """Build Google OAuth2 authorization URL with PKCE S256 and signed CSRF cookie."""
    state = secrets.token_urlsafe(24)
    code_verifier = secrets.token_urlsafe(48)
    challenge_bytes = hashlib.sha256(code_verifier.encode("ascii")).digest()
    code_challenge = base64.urlsafe_b64encode(challenge_bytes).decode("ascii").rstrip("=")
    redirect_uri = f"{public_base_url(request)}/api/auth/google/callback"

    params = {
        "client_id": google_client_id(),
        "redirect_uri": redirect_uri,
        "response_type": "code",
        "scope": "openid email profile",
        "state": state,
        "code_challenge": code_challenge,
        "code_challenge_method": "S256",
        "prompt": "select_account",
    }
    url = f"{GOOGLE_AUTH_URL}?{urllib.parse.urlencode(params)}"
    oauth_cookie = sign_payload(
        {
            "state": state,
            "verifier": code_verifier,
            "redirect_uri": redirect_uri,
            "exp": int(time.time()) + OAUTH_TTL_SECONDS,
        }
    )
    return url, oauth_cookie


def exchange_google_code(code: str, code_verifier: str, redirect_uri: str) -> dict[str, Any]:
    """Exchange Google OAuth authorization code for verified user profile."""
    with httpx.Client(timeout=12.0) as client:
        tok_resp = client.post(
            GOOGLE_TOKEN_URL,
            data={
                "code": code,
                "client_id": google_client_id(),
                "client_secret": google_client_secret(),
                "redirect_uri": redirect_uri,
                "grant_type": "authorization_code",
                "code_verifier": code_verifier,
            },
        )
        if tok_resp.status_code != 200:
            raise HTTPException(status_code=401, detail="Google token exchange failed")
        access_token = tok_resp.json().get("access_token", "")
        if not access_token:
            raise HTTPException(status_code=401, detail="Google access token missing")

        info_resp = client.get(
            GOOGLE_USERINFO_URL,
            headers={"Authorization": f"Bearer {access_token}"},
        )
        if info_resp.status_code != 200:
            raise HTTPException(status_code=401, detail="Failed to fetch Google user profile")
        profile = info_resp.json()

    if not profile.get("email") or not profile.get("email_verified", False):
        raise HTTPException(status_code=403, detail="Verified Google email required")
    return profile


def resolve_user(request: Request) -> dict[str, Any] | None:
    if not auth_required():
        return dict(LOCAL_ADMIN_USER)

    data = verify_payload(request.cookies.get(SESSION_COOKIE))
    if not data:
        return None

    uid = data.get("uid")
    # Backward compatibility with legacy sessions that only stored {"exp": ...}
    if not uid or uid == "local-admin":
        if admin_password():
            return dict(LOCAL_ADMIN_USER)
        return None

    user = db.get_user(str(uid))
    if not user or not user.get("is_active", 1):
        return None

    # Honor ADMIN_EMAILS dynamically in case env var was updated
    if user["email"].lower() in admin_emails() and user["role"] != "admin":
        user = db.update_user(user["id"], {"role": "admin"}) or user

    return {
        "id": user["id"],
        "email": user["email"],
        "name": user["name"],
        "avatar_url": user.get("avatar_url") or "",
        "role": user["role"],
        "is_active": bool(user.get("is_active", 1)),
        "social_enabled": bool(user.get("social_enabled", 1)),
    }


def require_user(request: Request) -> dict[str, Any]:
    user = resolve_user(request)
    if not user:
        raise HTTPException(status_code=401, detail="Authentication required")
    return user


def require_admin(request: Request) -> dict[str, Any]:
    user = require_user(request)
    if user["role"] != "admin":
        raise HTTPException(status_code=403, detail="Admin privileges required")
    return user


def require_frame_access(user: dict[str, Any], frame_id: str, min_role: str = "viewer") -> str:
    """Enforce strict per-frame RBAC isolation. Returns effective role ('admin'|'editor'|'viewer')."""
    if user["role"] == "admin":
        return "admin"
    role = db.get_membership_role(frame_id, user["id"])
    if not role:
        raise HTTPException(status_code=403, detail="Access denied for this frame")
    if min_role == "editor" and role != "editor":
        raise HTTPException(status_code=403, detail="Editor permission required for this frame")
    return role
