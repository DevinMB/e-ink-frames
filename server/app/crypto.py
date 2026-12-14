"""AES-256-GCM encryption for stored Wi-Fi credentials at rest.

Key priority:
  1. WIFI_ENCRYPTION_KEY environment variable (HKDF-SHA256 derived to 32 bytes)
  2. AUTH_SECRET environment variable (HKDF-SHA256 derived with distinct info tag)
  3. Auto-generated 32-byte key persisted with 0600 permissions at DATA_DIR/.wifi_key
"""

from __future__ import annotations

import base64
import os
import pathlib
import secrets

from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.ciphers.aead import AESGCM
from cryptography.hazmat.primitives.kdf.hkdf import HKDF

_PREFIX = "v1:"
_HKDF_SALT = b"framehub-wifi-salt-v1"
_HKDF_INFO = b"framehub-wifi-aes256gcm-v1"


def _derive_key(raw_material: bytes) -> bytes:
    return HKDF(
        algorithm=hashes.SHA256(),
        length=32,
        salt=_HKDF_SALT,
        info=_HKDF_INFO,
    ).derive(raw_material)


def _get_key(data_dir: pathlib.Path) -> bytes:
    explicit = os.environ.get("WIFI_ENCRYPTION_KEY", "").strip()
    if explicit:
        return _derive_key(explicit.encode("utf-8"))

    auth_secret = os.environ.get("AUTH_SECRET", "").strip()
    if auth_secret:
        return _derive_key(auth_secret.encode("utf-8"))

    key_file = data_dir / ".wifi_key"
    data_dir.mkdir(parents=True, exist_ok=True)
    if key_file.is_file():
        raw = key_file.read_bytes().strip()
        if len(raw) >= 32:
            return _derive_key(raw)

    fresh = secrets.token_bytes(32)
    fd = os.open(str(key_file), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
    try:
        os.write(fd, fresh)
    finally:
        os.close(fd)
    return _derive_key(fresh)


def encrypt_secret(plaintext: str, data_dir: pathlib.Path) -> str:
    if not plaintext:
        return ""
    aes = AESGCM(_get_key(data_dir))
    nonce = os.urandom(12)
    ct = aes.encrypt(nonce, plaintext.encode("utf-8"), None)
    return _PREFIX + base64.urlsafe_b64encode(nonce + ct).decode("ascii")


def decrypt_secret(ciphertext: str, data_dir: pathlib.Path) -> str:
    if not ciphertext:
        return ""
    if not ciphertext.startswith(_PREFIX):
        raise ValueError("Unsupported encrypted secret format")
    raw = base64.urlsafe_b64decode(ciphertext[len(_PREFIX):].encode("ascii"))
    if len(raw) < 28:
        raise ValueError("Truncated encrypted secret")
    nonce, ct = raw[:12], raw[12:]
    aes = AESGCM(_get_key(data_dir))
    return aes.decrypt(nonce, ct, None).decode("utf-8")
