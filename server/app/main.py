from __future__ import annotations

import base64
import datetime
import hashlib
import hmac
import json
import logging
import os
import pathlib
import secrets
import time
import urllib.request
import uuid
from contextlib import asynccontextmanager
from typing import Any

from fastapi import Depends, FastAPI, File, Form, Header, HTTPException, Query, Request, UploadFile
from fastapi.responses import FileResponse, HTMLResponse, JSONResponse, RedirectResponse, Response
from fastapi.staticfiles import StaticFiles
from pydantic import BaseModel, Field

from . import auth, db, spectra6

log = logging.getLogger("framehub")

STATIC_DIR = pathlib.Path(__file__).resolve().parent / "static"
FIRMWARE_DIR = pathlib.Path(__file__).resolve().parent / "firmware_dist"
MAX_UPLOAD_BYTES = 25 * 1024 * 1024  # 25 MB
FIRMWARE_VERSION = "2.3.0"
FIRMWARE_BOARD_ID = "waveshare-photopainter-73"
FIRMWARE_PARTS = [
    ("bootloader.bin", 0x0000),
    ("partitions.bin", 0x8000),
    ("boot_app0.bin", 0xE000),
    ("firmware.bin", 0x10000),
]


def _maybe_send_low_battery_alert(frame: dict[str, Any], battery_pct: int | None) -> None:
    if battery_pct is None:
        return
    threshold = int(os.environ.get("LOW_BATTERY_THRESHOLD", "20"))
    if battery_pct > threshold:
        # Reset alert latch once recharged above threshold + 10%
        if battery_pct >= threshold + 10 and frame.get("low_battery_alerted_at"):
            db.mark_low_battery_alerted(frame["id"], None)
        return

    # Suppress duplicate alerts within 72 hours
    last_alert = frame.get("low_battery_alerted_at")
    if last_alert:
        try:
            prev = datetime.datetime.fromisoformat(last_alert.replace("Z", "+00:00"))
            age_hours = (datetime.datetime.now(datetime.timezone.utc) - prev).total_seconds() / 3600
            if age_hours < 72:
                return
        except Exception:
            pass

    webhook_url = os.environ.get("HA_WEBHOOK_URL", "").strip()
    if not webhook_url:
        return

    payload = json.dumps(
        {
            "event": "frame_low_battery",
            "frame_name": frame["name"],
            "frame_slug": frame["slug"],
            "battery_pct": battery_pct,
            "threshold": threshold,
            "message": f"{frame['name']} e-ink frame battery is low ({battery_pct}%).",
        }
    ).encode("utf-8")
    try:
        req = urllib.request.Request(
            webhook_url,
            data=payload,
            headers={"Content-Type": "application/json"},
            method="POST",
        )
        with urllib.request.urlopen(req, timeout=5):
            pass
        db.mark_low_battery_alerted(frame["id"], db.utc_now_iso())
    except Exception as exc:
        log.warning("Low-battery webhook failed for %s: %s", frame["slug"], exc)


@asynccontextmanager
async def lifespan(_app: FastAPI):
    db.init_db()
    yield


app = FastAPI(title="Spectra 6 FrameHub", version=FIRMWARE_VERSION, lifespan=lifespan)
app.mount("/static", StaticFiles(directory=str(STATIC_DIR)), name="static")


# ---------- Pydantic Schemas ----------


class LoginIn(BaseModel):
    password: str


class FrameCreate(BaseModel):
    name: str = Field(..., min_length=1, max_length=60)
    subtitle: str = Field("", max_length=100)
    orientation: str = Field("landscape")
    refresh_hours: int = Field(24, ge=1, le=168)
    shuffle: bool = True
    adoptable: bool = False
    display_profile: str = Field("spectra6_73", max_length=40)


class AdoptFrameIn(BaseModel):
    code: str = Field(..., min_length=6, max_length=12)


class AdoptableToggleIn(BaseModel):
    adoptable: bool = True
    regenerate: bool = False


class AdminUserCreate(BaseModel):
    email: str = Field(..., min_length=3, max_length=120)
    name: str = Field("", max_length=80)
    role: str = Field("user")
    frame_ids: list[str] = Field(default_factory=list)


class AdminUserUpdate(BaseModel):
    role: str | None = None
    is_active: bool | None = None
    name: str | None = Field(None, max_length=80)


class FrameMembershipIn(BaseModel):
    frame_id: str
    role: str = Field("editor")


class AdminUserFramesUpdate(BaseModel):
    memberships: list[FrameMembershipIn] = Field(default_factory=list)


class FrameUpdate(BaseModel):
    name: str | None = Field(None, min_length=1, max_length=60)
    subtitle: str | None = Field(None, max_length=100)
    orientation: str | None = None
    refresh_hours: int | None = Field(None, ge=1, le=168)
    shuffle: bool | None = None
    allow_open_wifi: bool | None = None
    firmware_channel: str | None = None
    rotate_token: bool = False


class WifiNetworkIn(BaseModel):
    id: str | None = None
    preset_id: str | None = None
    ssid: str = Field(..., min_length=1, max_length=64)
    password: str | None = Field(None, max_length=128)


class FrameWifiUpdate(BaseModel):
    networks: list[WifiNetworkIn] = Field(default_factory=list, max_length=5)
    allow_open_wifi: bool | None = None


class WifiPresetCreate(BaseModel):
    label: str = Field(..., min_length=1, max_length=60)
    ssid: str = Field(..., min_length=1, max_length=64)
    password: str = Field("", max_length=128)


class TelemetryIn(BaseModel):
    battery_pct: int | None = Field(None, ge=0, le=100)
    battery_mv: int | None = Field(None, ge=2500, le=5000)
    rssi: int | None = Field(None, ge=-120, le=0)
    cached_count: int | None = Field(None, ge=0, le=10000)
    current_photo_id: str | None = None
    firmware_version: str | None = Field(None, max_length=32)
    board_id: str | None = Field(None, max_length=64)


# ---------- Helpers ----------


def _media_url(rel_path: str | None) -> str | None:
    return f"/media/{rel_path}" if rel_path else None


def _ota_firmware_info(channel: str = "stable") -> dict[str, Any] | None:
    """Resolve the active OTA firmware binary + SHA-256 for a release channel."""
    chan = "canary" if channel == "canary" else "stable"
    ota_dir = db.DATA_DIR / "ota"
    staged_bin = ota_dir / f"{chan}.bin"
    staged_meta = ota_dir / f"{chan}.json"

    if staged_bin.is_file() and staged_meta.is_file():
        try:
            meta = json.loads(staged_meta.read_text(encoding="utf-8"))
            raw = staged_bin.read_bytes()
            return {
                "path": staged_bin,
                "version": str(meta.get("version") or FIRMWARE_VERSION),
                "board": str(meta.get("board") or FIRMWARE_BOARD_ID),
                "channel": chan,
                "size": len(raw),
                "sha256": hashlib.sha256(raw).hexdigest(),
            }
        except Exception:
            pass

    fw_path = FIRMWARE_DIR / "firmware.bin"
    if not fw_path.is_file():
        return None
    raw = fw_path.read_bytes()
    return {
        "path": fw_path,
        "version": FIRMWARE_VERSION,
        "board": FIRMWARE_BOARD_ID,
        "channel": chan,
        "size": len(raw),
        "sha256": hashlib.sha256(raw).hexdigest(),
    }


def _serialize_frame(frame: dict[str, Any], *, is_admin: bool = True, user_role: str | None = None) -> dict[str, Any]:
    out = dict(frame)
    out["shuffle"] = bool(out.get("shuffle", 1))
    out["allow_open_wifi"] = bool(out.get("allow_open_wifi", 0))
    out["adoptable"] = bool(out.get("adoptable", 0))
    out["wifi_version"] = int(out.get("wifi_version") or 0)
    out["firmware_channel"] = out.get("firmware_channel") or "stable"
    out["display_profile"] = out.get("display_profile") or "spectra6_73"
    out["latest_firmware_version"] = FIRMWARE_VERSION
    out["user_role"] = user_role or out.get("user_role") or ("admin" if is_admin else "editor")
    out["cover_preview_url"] = _media_url(out.pop("cover_preview_rel", None))
    out["flash_budget_bytes"] = 11_500_000
    if not is_admin:
        # Strict security isolation: never leak device Bearer tokens or adoption codes to non-admins
        out.pop("token", None)
        out.pop("adoption_code", None)
    return out


def _serialize_photo(photo: dict[str, Any]) -> dict[str, Any]:
    return {
        "id": photo["id"],
        "frame_id": photo["frame_id"],
        "caption": photo["caption"],
        "sha256": photo["sha256"],
        "orientation": photo["orientation"],
        "width": photo["width"],
        "height": photo["height"],
        "bytes_raw": photo["bytes_raw"],
        "bytes_gz": photo["bytes_gz"],
        "pinned": bool(photo.get("pinned", False)),
        "created_at": photo["created_at"],
        "original_url": _media_url(photo["original_rel"]),
        "preview_url": _media_url(photo["preview_rel"]),
    }


def _safe_unlink(rel_path: str) -> None:
    target = (db.MEDIA_DIR / rel_path).resolve()
    try:
        target.relative_to(db.MEDIA_DIR.resolve())
    except ValueError:
        return
    if target.exists():
        target.unlink(missing_ok=True)


def _auth_device(slug: str, authorization: str | None, query_token: str | None) -> dict[str, Any]:
    frame = db.get_frame_by_slug(slug)
    if not frame:
        raise HTTPException(status_code=404, detail="Frame not found")

    presented = ""
    if authorization and authorization.lower().startswith("bearer "):
        presented = authorization[7:].strip()
    elif query_token:
        presented = query_token.strip()

    if not presented or not secrets.compare_digest(presented, frame["token"]):
        raise HTTPException(status_code=401, detail="Invalid frame token")
    return frame


# ---------- Frontend, Health & Auth ----------


@app.get("/", response_class=HTMLResponse)
def index() -> HTMLResponse:
    return HTMLResponse((STATIC_DIR / "index.html").read_text(encoding="utf-8"))


@app.get("/health")
def health() -> dict[str, str]:
    return {"status": "ok"}


@app.get("/api/auth/status")
def auth_status(request: Request) -> dict[str, Any]:
    req = auth.auth_required()
    user = auth.resolve_user(request)
    return {
        "auth_required": req,
        "google_enabled": auth.google_enabled(),
        "password_enabled": bool(auth.admin_password()),
        "authenticated": user is not None,
        "user": user,
    }


@app.get("/api/auth/google/start")
def auth_google_start(request: Request) -> RedirectResponse:
    if not auth.google_enabled():
        raise HTTPException(status_code=503, detail="Google SSO is not configured")
    authorize_url, oauth_cookie = auth.build_google_authorize_request(request)
    resp = RedirectResponse(url=authorize_url, status_code=302)
    resp.set_cookie(
        key=auth.OAUTH_COOKIE,
        value=oauth_cookie,
        max_age=auth.OAUTH_TTL_SECONDS,
        httponly=True,
        samesite="lax",
        secure=auth.is_https_request(request),
    )
    return resp


@app.get("/api/auth/google/callback")
def auth_google_callback(
    request: Request,
    code: str | None = Query(default=None),
    state: str | None = Query(default=None),
    error: str | None = Query(default=None),
) -> RedirectResponse:
    if error:
        return RedirectResponse(url=f"/?auth_error={error}", status_code=302)
    if not auth.google_enabled():
        raise HTTPException(status_code=503, detail="Google SSO is not configured")

    oauth_data = auth.verify_payload(request.cookies.get(auth.OAUTH_COOKIE))
    if not oauth_data or not code or not state or not secrets.compare_digest(state, str(oauth_data.get("state", ""))):
        raise HTTPException(status_code=400, detail="Invalid or expired Google OAuth state")

    profile = auth.exchange_google_code(
        code=code,
        code_verifier=str(oauth_data["verifier"]),
        redirect_uri=str(oauth_data["redirect_uri"]),
    )
    email = str(profile["email"]).strip().lower()
    is_admin_email = email in auth.admin_emails()
    user = db.upsert_google_user(
        email=email,
        name=str(profile.get("name") or email.split("@")[0]),
        avatar_url=str(profile.get("picture") or ""),
        google_sub=str(profile.get("sub") or email),
        promote_admin=is_admin_email,
    )
    if not user.get("is_active", 1):
        raise HTTPException(status_code=403, detail="Account has been disabled by an administrator")

    session_val = auth.create_session_cookie(user["id"])
    resp = RedirectResponse(url="/", status_code=302)
    resp.delete_cookie(auth.OAUTH_COOKIE)
    resp.set_cookie(
        key=auth.SESSION_COOKIE,
        value=session_val,
        max_age=auth.SESSION_TTL_SECONDS,
        httponly=True,
        samesite="lax",
        secure=auth.is_https_request(request),
    )
    return resp


@app.post("/api/auth/login")
def auth_login(body: LoginIn, request: Request) -> JSONResponse:
    expected = auth.admin_password()
    if not expected:
        if auth.google_enabled():
            raise HTTPException(status_code=400, detail="Password sign-in is disabled; use Google SSO")
        return JSONResponse({"ok": True, "auth_required": False, "user": auth.LOCAL_ADMIN_USER})
    if not secrets.compare_digest(body.password, expected):
        raise HTTPException(status_code=401, detail="Incorrect password")

    token = auth.create_session_cookie("local-admin")
    resp = JSONResponse({"ok": True, "authenticated": True, "user": auth.LOCAL_ADMIN_USER})
    resp.set_cookie(
        key=auth.SESSION_COOKIE,
        value=token,
        max_age=auth.SESSION_TTL_SECONDS,
        httponly=True,
        samesite="lax",
        secure=auth.is_https_request(request),
    )
    return resp


@app.post("/api/auth/logout")
def auth_logout() -> JSONResponse:
    resp = JSONResponse({"ok": True})
    resp.delete_cookie(auth.SESSION_COOKIE)
    resp.delete_cookie(auth.OAUTH_COOKIE)
    return resp


@app.get("/media/{rel_path:path}")
def serve_media(rel_path: str, user: dict[str, Any] = Depends(auth.require_user)) -> FileResponse:
    slug = rel_path.split("/", 1)[0]
    frame = db.get_frame_by_slug(slug)
    if not frame:
        raise HTTPException(status_code=404, detail="Media not found")
    auth.require_frame_access(user, frame["id"], "viewer")

    target = (db.MEDIA_DIR / rel_path).resolve()
    try:
        target.relative_to(db.MEDIA_DIR.resolve())
    except ValueError as exc:
        raise HTTPException(status_code=403, detail="Forbidden") from exc
    if not target.is_file():
        raise HTTPException(status_code=404, detail="Media not found")
    return FileResponse(target, headers={"Cache-Control": "private, max-age=86400"})


# ---------- Web Management API (Multi-User RBAC + Adoptable Frames) ----------


@app.get("/api/frames")
def api_list_frames(user: dict[str, Any] = Depends(auth.require_user)) -> dict[str, Any]:
    is_admin = user["role"] == "admin"
    frames = db.list_frames(user_id=user["id"], is_admin=is_admin)
    return {"frames": [_serialize_frame(f, is_admin=is_admin) for f in frames]}


@app.post("/api/frames", status_code=201)
def api_create_frame(body: FrameCreate, user: dict[str, Any] = Depends(auth.require_admin)) -> dict[str, Any]:
    frame = db.create_frame(
        name=body.name,
        subtitle=body.subtitle,
        orientation=body.orientation,
        refresh_hours=body.refresh_hours,
        shuffle=body.shuffle,
        adoptable=body.adoptable,
        display_profile=body.display_profile,
    )
    return {"frame": _serialize_frame(frame, is_admin=True)}


@app.post("/api/frames/adopt")
def api_adopt_frame(body: AdoptFrameIn, user: dict[str, Any] = Depends(auth.require_user)) -> dict[str, Any]:
    adopted = db.adopt_frame_by_code(body.code, user["id"])
    if not adopted:
        raise HTTPException(status_code=404, detail="Invalid or already claimed adoption code")
    is_admin = user["role"] == "admin"
    return {"frame": _serialize_frame(adopted, is_admin=is_admin, user_role="admin" if is_admin else "editor")}


@app.patch("/api/frames/{frame_id}")
def api_update_frame(
    frame_id: str,
    body: FrameUpdate,
    user: dict[str, Any] = Depends(auth.require_user),
) -> dict[str, Any]:
    existing = db.get_frame(frame_id)
    if not existing:
        raise HTTPException(status_code=404, detail="Frame not found")
    eff_role = auth.require_frame_access(user, frame_id, "editor")
    is_admin = eff_role == "admin"

    updates = body.model_dump(exclude_none=True, exclude={"rotate_token"})
    if not is_admin:
        # Non-admin editors cannot rotate device tokens or switch OTA release channels
        if body.rotate_token or "firmware_channel" in updates:
            raise HTTPException(status_code=403, detail="Admin privileges required for token/firmware controls")
    elif body.rotate_token:
        updates["token"] = secrets.token_urlsafe(24)

    updated = db.update_frame(frame_id, updates)
    return {"frame": _serialize_frame(updated, is_admin=is_admin, user_role=eff_role)}  # type: ignore[arg-type]


@app.delete("/api/frames/{frame_id}")
def api_delete_frame(frame_id: str, _admin: dict[str, Any] = Depends(auth.require_admin)) -> dict[str, str]:
    existing = db.get_frame(frame_id)
    if not existing:
        raise HTTPException(status_code=404, detail="Frame not found")
    photos = db.delete_frame(frame_id)
    for p in photos:
        for key in ("original_rel", "preview_rel", "bin_rel", "gz_rel"):
            _safe_unlink(p[key])
    return {"status": "deleted"}


@app.get("/api/frames/{frame_id}/wifi")
def api_get_frame_wifi(frame_id: str, user: dict[str, Any] = Depends(auth.require_user)) -> dict[str, Any]:
    frame = db.get_frame(frame_id)
    if not frame:
        raise HTTPException(status_code=404, detail="Frame not found")
    auth.require_frame_access(user, frame_id, "viewer")
    return {
        "networks": db.list_frame_wifi(frame_id, include_secrets=False),
        "allow_open_wifi": bool(frame.get("allow_open_wifi", 0)),
        "wifi_version": int(frame.get("wifi_version") or 0),
        "max_networks": db.MAX_WIFI_NETWORKS,
    }


@app.put("/api/frames/{frame_id}/wifi")
def api_put_frame_wifi(
    frame_id: str,
    body: FrameWifiUpdate,
    user: dict[str, Any] = Depends(auth.require_user),
) -> dict[str, Any]:
    frame = db.get_frame(frame_id)
    if not frame:
        raise HTTPException(status_code=404, detail="Frame not found")
    eff_role = auth.require_frame_access(user, frame_id, "editor")
    res = db.set_frame_wifi(
        frame_id,
        [n.model_dump() for n in body.networks],
        allow_open_wifi=body.allow_open_wifi,
    )
    return {
        "frame": _serialize_frame(res["frame"], is_admin=(eff_role == "admin"), user_role=eff_role),
        "networks": res["networks"],
        "allow_open_wifi": res["allow_open_wifi"],
        "wifi_version": res["wifi_version"],
    }


@app.get("/api/wifi/presets")
def api_list_wifi_presets(_admin: dict[str, Any] = Depends(auth.require_admin)) -> dict[str, Any]:
    return {"presets": db.list_wifi_presets()}


@app.post("/api/wifi/presets", status_code=201)
def api_create_wifi_preset(
    body: WifiPresetCreate,
    _admin: dict[str, Any] = Depends(auth.require_admin),
) -> dict[str, Any]:
    preset = db.create_wifi_preset(label=body.label, ssid=body.ssid, password=body.password)
    return {"preset": preset}


@app.delete("/api/wifi/presets/{preset_id}")
def api_delete_wifi_preset(
    preset_id: str,
    _admin: dict[str, Any] = Depends(auth.require_admin),
) -> dict[str, str]:
    if not db.delete_wifi_preset(preset_id):
        raise HTTPException(status_code=404, detail="Wi-Fi preset not found")
    return {"status": "deleted"}


# ---------- Admin Console APIs (20+ Frame Fleet & User RBAC) ----------


@app.get("/api/admin/overview")
def api_admin_overview(_admin: dict[str, Any] = Depends(auth.require_admin)) -> dict[str, Any]:
    frames = [_serialize_frame(f, is_admin=True) for f in db.list_frames(is_admin=True)]
    users = db.list_users_with_memberships()
    presets = db.list_wifi_presets()
    threshold = int(os.environ.get("LOW_BATTERY_THRESHOLD", "20"))
    now = datetime.datetime.now(datetime.timezone.utc)

    online_count = 0
    low_bat_count = 0
    adoptable_count = 0
    total_photos = 0
    for f in frames:
        total_photos += int(f.get("photo_count") or 0)
        if f.get("adoptable"):
            adoptable_count += 1
        bp = f.get("battery_pct")
        if bp is not None and bp <= threshold:
            low_bat_count += 1
        ls = f.get("last_seen_at")
        if ls:
            try:
                seen = datetime.datetime.fromisoformat(str(ls).replace("Z", "+00:00"))
                if (now - seen).total_seconds() <= max(48, int(f.get("refresh_hours") or 24) * 2) * 3600:
                    online_count += 1
            except Exception:
                pass

    return {
        "stats": {
            "total_frames": len(frames),
            "online_frames": online_count,
            "low_battery_frames": low_bat_count,
            "adoptable_frames": adoptable_count,
            "total_users": len(users),
            "total_photos": total_photos,
            "latest_firmware": FIRMWARE_VERSION,
        },
        "frames": frames,
        "users": users,
        "wifi_presets": presets,
    }


@app.get("/api/admin/users")
def api_admin_list_users(_admin: dict[str, Any] = Depends(auth.require_admin)) -> dict[str, Any]:
    return {"users": db.list_users_with_memberships()}


@app.post("/api/admin/users", status_code=201)
def api_admin_create_user(
    body: AdminUserCreate,
    admin: dict[str, Any] = Depends(auth.require_admin),
) -> dict[str, Any]:
    user = db.create_invited_user(email=body.email, name=body.name, role=body.role)
    if body.frame_ids:
        db.set_user_frame_memberships(
            user["id"],
            [{"frame_id": fid, "role": "editor"} for fid in body.frame_ids],
            granted_by=admin["email"],
        )
    full = [u for u in db.list_users_with_memberships() if u["id"] == user["id"]]
    return {"user": full[0] if full else user}


@app.patch("/api/admin/users/{user_id}")
def api_admin_update_user(
    user_id: str,
    body: AdminUserUpdate,
    admin: dict[str, Any] = Depends(auth.require_admin),
) -> dict[str, Any]:
    if user_id == admin["id"] and body.is_active is False:
        raise HTTPException(status_code=400, detail="Cannot disable your own admin account")
    updated = db.update_user(user_id, body.model_dump(exclude_none=True))
    if not updated:
        raise HTTPException(status_code=404, detail="User not found")
    full = [u for u in db.list_users_with_memberships() if u["id"] == user_id]
    return {"user": full[0] if full else updated}


@app.put("/api/admin/users/{user_id}/frames")
def api_admin_set_user_frames(
    user_id: str,
    body: AdminUserFramesUpdate,
    admin: dict[str, Any] = Depends(auth.require_admin),
) -> dict[str, Any]:
    if not db.get_user(user_id):
        raise HTTPException(status_code=404, detail="User not found")
    frames = db.set_user_frame_memberships(
        user_id,
        [m.model_dump() for m in body.memberships],
        granted_by=admin["email"],
    )
    return {"frames": frames}


@app.post("/api/admin/frames/{frame_id}/adoptable")
def api_admin_toggle_adoptable(
    frame_id: str,
    body: AdoptableToggleIn,
    _admin: dict[str, Any] = Depends(auth.require_admin),
) -> dict[str, Any]:
    updated = db.set_frame_adoptable(frame_id, adoptable=body.adoptable, regenerate=body.regenerate)
    if not updated:
        raise HTTPException(status_code=404, detail="Frame not found")
    return {"frame": _serialize_frame(updated, is_admin=True)}


@app.get("/api/frames/{frame_id}/photos")
def api_list_photos(frame_id: str, user: dict[str, Any] = Depends(auth.require_user)) -> dict[str, Any]:
    frame = db.get_frame(frame_id)
    if not frame:
        raise HTTPException(status_code=404, detail="Frame not found")
    eff_role = auth.require_frame_access(user, frame_id, "viewer")
    photos = db.list_photos(frame_id)
    return {
        "frame": _serialize_frame(frame, is_admin=(eff_role == "admin"), user_role=eff_role),
        "photos": [_serialize_photo(p) for p in photos],
    }


@app.post("/api/photos/preview")
async def api_preview_photo(
    file: UploadFile = File(...),
    orientation: str = Form("landscape"),
    crop_x: float = Form(0.0),
    crop_y: float = Form(0.0),
    crop_w: float = Form(1.0),
    crop_h: float = Form(1.0),
    brightness: float = Form(1.0),
    contrast: float = Form(1.08),
    saturation: float = Form(1.25),
    _user: dict[str, Any] = Depends(auth.require_user),
) -> Response:
    raw = await file.read()
    if not raw or len(raw) > MAX_UPLOAD_BYTES:
        raise HTTPException(status_code=400, detail="Invalid or oversized image")
    try:
        processed = spectra6.process_photo_bytes(
            raw,
            orientation=orientation,
            crop_x=crop_x,
            crop_y=crop_y,
            crop_w=crop_w,
            crop_h=crop_h,
            brightness=brightness,
            contrast=contrast,
            saturation=saturation,
        )
    except Exception as exc:
        raise HTTPException(status_code=400, detail=f"Could not process image: {exc}") from exc
    return Response(content=processed.preview_png, media_type="image/png")


@app.post("/api/photos/upload", status_code=201)
async def api_upload_photo(
    file: UploadFile = File(...),
    frame_ids: str = Form(...),
    caption: str = Form(""),
    orientation: str = Form("landscape"),
    crop_x: float = Form(0.0),
    crop_y: float = Form(0.0),
    crop_w: float = Form(1.0),
    crop_h: float = Form(1.0),
    brightness: float = Form(1.0),
    contrast: float = Form(1.08),
    saturation: float = Form(1.25),
    pin_immediately: bool = Form(False),
    user: dict[str, Any] = Depends(auth.require_user),
) -> dict[str, Any]:
    target_ids = [fid.strip() for fid in frame_ids.split(",") if fid.strip()]
    if not target_ids:
        raise HTTPException(status_code=400, detail="Select at least one frame album")

    frames = []
    for fid in target_ids:
        f = db.get_frame(fid)
        if not f:
            raise HTTPException(status_code=404, detail=f"Frame {fid} not found")
        auth.require_frame_access(user, fid, "editor")
        frames.append(f)

    raw = await file.read()
    if not raw or len(raw) > MAX_UPLOAD_BYTES:
        raise HTTPException(status_code=400, detail="Invalid or oversized image (max 25 MB)")

    try:
        processed = spectra6.process_photo_bytes(
            raw,
            orientation=orientation,
            crop_x=crop_x,
            crop_y=crop_y,
            crop_w=crop_w,
            crop_h=crop_h,
            brightness=brightness,
            contrast=contrast,
            saturation=saturation,
        )
    except Exception as exc:
        raise HTTPException(status_code=400, detail=f"Could not decode image: {exc}") from exc

    created: list[dict[str, Any]] = []
    now = db.utc_now_iso()

    for frame in frames:
        photo_id = str(uuid.uuid4())
        frame_dir = db.MEDIA_DIR / frame["slug"]
        frame_dir.mkdir(parents=True, exist_ok=True)

        orig_rel = f"{frame['slug']}/{photo_id}_orig.jpg"
        prev_rel = f"{frame['slug']}/{photo_id}_eink.png"
        bin_rel = f"{frame['slug']}/{photo_id}.bin"
        gz_rel = f"{frame['slug']}/{photo_id}.bin.gz"

        (db.MEDIA_DIR / orig_rel).write_bytes(processed.original_jpeg)
        (db.MEDIA_DIR / prev_rel).write_bytes(processed.preview_png)
        (db.MEDIA_DIR / bin_rel).write_bytes(processed.eink_bin)
        (db.MEDIA_DIR / gz_rel).write_bytes(processed.eink_gz)

        record = db.insert_photo(
            {
                "id": photo_id,
                "frame_id": frame["id"],
                "caption": caption.strip()[:140],
                "sha256": processed.sha256,
                "orientation": "portrait" if orientation == "portrait" else "landscape",
                "width": processed.width,
                "height": processed.height,
                "original_rel": orig_rel,
                "preview_rel": prev_rel,
                "bin_rel": bin_rel,
                "gz_rel": gz_rel,
                "bytes_raw": len(processed.eink_bin),
                "bytes_gz": len(processed.eink_gz),
                "created_at": now,
            }
        )
        if pin_immediately:
            db.update_frame(frame["id"], {"pinned_photo_id": photo_id})
            record["pinned"] = True
        created.append(_serialize_photo(record))

    return {"photos": created}


@app.post("/api/frames/{frame_id}/photos/{photo_id}/pin")
def api_pin_photo(
    frame_id: str,
    photo_id: str,
    user: dict[str, Any] = Depends(auth.require_user),
) -> dict[str, Any]:
    frame = db.get_frame(frame_id)
    if not frame:
        raise HTTPException(status_code=404, detail="Frame not found")
    eff_role = auth.require_frame_access(user, frame_id, "editor")
    photo = db.get_photo(frame_id, photo_id)
    if not photo:
        raise HTTPException(status_code=404, detail="Photo not found")

    new_pinned = None if frame.get("pinned_photo_id") == photo_id else photo_id
    updated = db.update_frame(frame_id, {"pinned_photo_id": new_pinned})
    return {
        "frame": _serialize_frame(updated, is_admin=(eff_role == "admin"), user_role=eff_role),  # type: ignore[arg-type]
        "pinned_photo_id": new_pinned,
    }


@app.delete("/api/frames/{frame_id}/photos/{photo_id}")
def api_delete_photo(
    frame_id: str,
    photo_id: str,
    user: dict[str, Any] = Depends(auth.require_user),
) -> dict[str, str]:
    frame = db.get_frame(frame_id)
    if not frame:
        raise HTTPException(status_code=404, detail="Frame not found")
    auth.require_frame_access(user, frame_id, "editor")
    removed = db.delete_photo(frame_id, photo_id)
    if not removed:
        raise HTTPException(status_code=404, detail="Photo not found")
    for key in ("original_rel", "preview_rel", "bin_rel", "gz_rel"):
        _safe_unlink(removed[key])
    return {"status": "deleted"}


# ---------- ESP32-S3 Device Sync API (Per-Frame Bearer Token Auth) ----------


@app.get("/api/device/{slug}/manifest")
def device_manifest(
    slug: str,
    request: Request,
    authorization: str | None = Header(default=None),
    token: str | None = Query(default=None),
) -> dict[str, Any]:
    frame = _auth_device(slug, authorization, token)
    db.record_telemetry(frame["id"])
    photos = db.list_photos(frame["id"])
    base = os.environ.get("PUBLIC_BASE_URL", "").strip().rstrip("/") or str(request.base_url).rstrip("/")
    wifi_list = db.list_frame_wifi(frame["id"], include_secrets=True)
    fw_channel = frame.get("firmware_channel") or "stable"
    fw_info = _ota_firmware_info(fw_channel)

    return {
        "frame": {
            "id": frame["id"],
            "slug": frame["slug"],
            "name": frame["name"],
            "orientation": frame["orientation"],
            "refresh_hours": frame["refresh_hours"],
            "shuffle": bool(frame["shuffle"]),
            "allow_open_wifi": bool(frame.get("allow_open_wifi", 0)),
            "wifi_version": int(frame.get("wifi_version") or 0),
            "firmware_channel": fw_channel,
            "adoptable": bool(frame.get("adoptable", 0)),
            "adoption_code": frame.get("adoption_code") if frame.get("adoptable") else None,
            "pinned_photo_id": frame.get("pinned_photo_id"),
        },
        "wifi": [{"ssid": w["ssid"], "pass": w["pass"]} for w in wifi_list],
        "firmware": (
            {
                "version": fw_info["version"],
                "board": fw_info["board"],
                "channel": fw_info["channel"],
                "sha256": fw_info["sha256"],
                "size": fw_info["size"],
                "url": f"{base}/api/device/{slug}/firmware.bin",
            }
            if fw_info
            else None
        ),
        "photos": [
            {
                "id": p["id"],
                "sha256": p["sha256"],
                "width": p["width"],
                "height": p["height"],
                "bytes_raw": p["bytes_raw"],
                "bytes_gz": p["bytes_gz"],
                "url_bin": f"{base}/api/device/{slug}/photos/{p['id']}.bin",
                "url_gz": f"{base}/api/device/{slug}/photos/{p['id']}.bin.gz",
            }
            for p in photos
        ],
    }


@app.get("/api/device/{slug}/photos/{photo_id}.bin")
def device_photo_bin(
    slug: str,
    photo_id: str,
    authorization: str | None = Header(default=None),
    token: str | None = Query(default=None),
) -> FileResponse:
    frame = _auth_device(slug, authorization, token)
    photo = db.get_photo(frame["id"], photo_id)
    if not photo:
        raise HTTPException(status_code=404, detail="Photo not found")
    path = (db.MEDIA_DIR / photo["bin_rel"]).resolve()
    if not path.is_file():
        raise HTTPException(status_code=404, detail="Binary payload missing")
    return FileResponse(path, media_type="application/octet-stream")


@app.get("/api/device/{slug}/photos/{photo_id}.bin.gz")
def device_photo_gz(
    slug: str,
    photo_id: str,
    authorization: str | None = Header(default=None),
    token: str | None = Query(default=None),
) -> FileResponse:
    frame = _auth_device(slug, authorization, token)
    photo = db.get_photo(frame["id"], photo_id)
    if not photo:
        raise HTTPException(status_code=404, detail="Photo not found")
    path = (db.MEDIA_DIR / photo["gz_rel"]).resolve()
    if not path.is_file():
        raise HTTPException(status_code=404, detail="Compressed payload missing")
    return FileResponse(
        path,
        media_type="application/gzip",
        headers={"X-Uncompressed-Size": str(photo["bytes_raw"])},
    )


@app.get("/api/device/{slug}/firmware.bin")
def device_firmware_ota(
    slug: str,
    authorization: str | None = Header(default=None),
    token: str | None = Query(default=None),
) -> FileResponse:
    frame = _auth_device(slug, authorization, token)
    fw_info = _ota_firmware_info(frame.get("firmware_channel") or "stable")
    if not fw_info:
        raise HTTPException(status_code=404, detail="OTA firmware binary unavailable")
    return FileResponse(
        fw_info["path"],
        media_type="application/octet-stream",
        headers={
            "X-Firmware-Version": fw_info["version"],
            "X-Firmware-Sha256": fw_info["sha256"],
            "Cache-Control": "no-store",
        },
    )


@app.post("/api/device/{slug}/telemetry")
def device_telemetry(
    slug: str,
    body: TelemetryIn,
    authorization: str | None = Header(default=None),
    token: str | None = Query(default=None),
) -> dict[str, Any]:
    frame = _auth_device(slug, authorization, token)
    updated = db.record_telemetry(
        frame["id"],
        battery_pct=body.battery_pct,
        battery_mv=body.battery_mv,
        rssi=body.rssi,
        cached_count=body.cached_count,
        current_photo_id=body.current_photo_id,
        firmware_version=body.firmware_version,
        board_id=body.board_id,
    )
    if updated:
        _maybe_send_low_battery_alert(updated, body.battery_pct)
    return {"status": "ok", "last_seen_at": updated["last_seen_at"] if updated else None}


# ---------- Browser USB Flasher (ESP Web Tools) ----------


@app.get("/api/firmware/status", dependencies=[Depends(auth.require_admin)])
def firmware_status() -> dict[str, Any]:
    FIRMWARE_DIR.mkdir(parents=True, exist_ok=True)
    present = [name for name, _ in FIRMWARE_PARTS if (FIRMWARE_DIR / name).is_file()]
    missing = [name for name, _ in FIRMWARE_PARTS if name not in present]
    fw_path = FIRMWARE_DIR / "firmware.bin"
    return {
        "available": len(missing) == 0,
        "version": FIRMWARE_VERSION,
        "board": "Waveshare ESP32-S3-PhotoPainter 7.3\" (16MB Flash + MicroSD + AXP2101)",
        "present": present,
        "missing": missing,
        "firmware_bytes": fw_path.stat().st_size if fw_path.is_file() else 0,
    }


@app.get("/api/firmware/manifest.json", dependencies=[Depends(auth.require_admin)])
def firmware_manifest() -> dict[str, Any]:
    missing = [name for name, _ in FIRMWARE_PARTS if not (FIRMWARE_DIR / name).is_file()]
    if missing:
        raise HTTPException(
            status_code=503,
            detail=f"Compiled firmware binaries missing: {', '.join(missing)}",
        )
    return {
        "name": "FrameHub Spectra 6 (Waveshare PhotoPainter 7.3\")",
        "version": FIRMWARE_VERSION,
        "new_install_prompt_erase": False,
        "builds": [
            {
                "chipFamily": "ESP32-S3",
                "parts": [
                    {"path": f"/api/firmware/files/{name}", "offset": offset}
                    for name, offset in FIRMWARE_PARTS
                ],
            }
        ],
    }


@app.api_route("/api/firmware/files/{filename}", methods=["GET", "HEAD"], dependencies=[Depends(auth.require_admin)])
def firmware_file(filename: str) -> FileResponse:
    allowed = {name for name, _ in FIRMWARE_PARTS}
    if filename not in allowed:
        raise HTTPException(status_code=404, detail="Firmware file not found")
    path = (FIRMWARE_DIR / filename).resolve()
    if not path.is_file():
        raise HTTPException(status_code=404, detail="Firmware binary not built yet")
    return FileResponse(
        path,
        media_type="application/octet-stream",
        headers={"Cache-Control": "no-store"},
    )
