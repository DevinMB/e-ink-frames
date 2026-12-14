from __future__ import annotations

import io
import json
import os
import pathlib
import sys
from unittest import mock

import pytest
from fastapi.testclient import TestClient
from PIL import Image, ImageDraw

SERVER_DIR = pathlib.Path(__file__).resolve().parent.parent
if str(SERVER_DIR) not in sys.path:
    sys.path.insert(0, str(SERVER_DIR))


def _make_sample_jpeg() -> bytes:
    img = Image.new("RGB", (1000, 750), (242, 238, 228))
    draw = ImageDraw.Draw(img)
    draw.rectangle([80, 80, 420, 680], fill=(188, 45, 38))
    draw.ellipse([480, 140, 900, 560], fill=(48, 128, 66))
    draw.rectangle([580, 460, 820, 700], fill=(235, 206, 48))
    buf = io.BytesIO()
    img.save(buf, format="JPEG", quality=92)
    return buf.getvalue()


@pytest.fixture()
def client(tmp_path: pathlib.Path, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("DATA_DIR", str(tmp_path))
    monkeypatch.delenv("ADMIN_PASSWORD", raising=False)
    monkeypatch.delenv("HA_WEBHOOK_URL", raising=False)

    # Rebind db paths for isolated test directory
    from app import db, main

    monkeypatch.setattr(db, "DATA_DIR", tmp_path)
    monkeypatch.setattr(db, "MEDIA_DIR", tmp_path / "media")
    monkeypatch.setattr(db, "DB_PATH", tmp_path / "framehub.db")

    with TestClient(main.app) as c:
        yield c


def test_health_and_seeded_frames(client: TestClient):
    assert client.get("/health").json() == {"status": "ok"}
    res = client.get("/")
    assert res.status_code == 200
    assert "FrameHub" in res.text

    frames = client.get("/api/frames").json()["frames"]
    assert len(frames) == 3
    assert [f["slug"] for f in frames] == ["travel-frame", "living-room", "kitchen"]

    # Rename frame inline via PATCH
    renamed = client.patch(
        f"/api/frames/{frames[0]['id']}",
        json={"name": "Road Trip Frame", "subtitle": "Camper van"},
    )
    assert renamed.status_code == 200
    assert renamed.json()["frame"]["name"] == "Road Trip Frame"
    assert renamed.json()["frame"]["subtitle"] == "Camper van"


def test_multi_frame_upload_and_device_sync(client: TestClient):
    frames = client.get("/api/frames").json()["frames"]
    jpeg = _make_sample_jpeg()

    up = client.post(
        "/api/photos/upload",
        files={"file": ("holiday.jpg", jpeg, "image/jpeg")},
        data={
            "frame_ids": f"{frames[0]['id']},{frames[1]['id']}",
            "caption": "Holiday tree",
            "orientation": "landscape",
            "pin_immediately": "true",
        },
    )
    assert up.status_code == 201
    created = up.json()["photos"]
    assert len(created) == 2
    assert created[0]["bytes_raw"] == 192000
    assert created[0]["bytes_gz"] < 192000

    # Independent feed check: third frame has 0 photos
    assert len(client.get(f"/api/frames/{frames[2]['id']}/photos").json()["photos"]) == 0

    # Device auth check
    f0 = frames[0]
    assert client.get(f"/api/device/{f0['slug']}/manifest").status_code == 401
    man = client.get(
        f"/api/device/{f0['slug']}/manifest",
        headers={"Authorization": f"Bearer {f0['token']}"},
    )
    assert man.status_code == 200
    body = man.json()
    assert len(body["photos"]) == 1
    assert body["frame"]["pinned_photo_id"] == created[0]["id"]

    # Raw 4-bit Spectra 6 binary download
    bin_resp = client.get(
        f"/api/device/{f0['slug']}/photos/{created[0]['id']}.bin",
        headers={"Authorization": f"Bearer {f0['token']}"},
    )
    assert bin_resp.status_code == 200
    assert len(bin_resp.content) == 192000


def test_admin_auth_gate_and_device_bypass(client: TestClient, monkeypatch: pytest.MonkeyPatch):
    frames = client.get("/api/frames").json()["frames"]
    f0 = frames[0]

    monkeypatch.setenv("ADMIN_PASSWORD", "super-secret-pass")
    monkeypatch.setenv("AUTH_SECRET", "test-hmac-secret")

    # Health & auth status stay public; management API requires login
    assert client.get("/health").status_code == 200
    assert client.get("/api/auth/status").json() == {"auth_required": True, "authenticated": False}
    assert client.get("/api/frames").status_code == 401

    # Device API still authenticates independently with per-frame Bearer token
    assert (
        client.get(
            f"/api/device/{f0['slug']}/manifest",
            headers={"Authorization": f"Bearer {f0['token']}"},
        ).status_code
        == 200
    )

    # Wrong password rejected; right password sets session cookie
    assert client.post("/api/auth/login", json={"password": "wrong"}).status_code == 401
    login = client.post("/api/auth/login", json={"password": "super-secret-pass"})
    assert login.status_code == 200
    assert client.get("/api/frames").status_code == 200

    # Logout revokes session
    assert client.post("/api/auth/logout").status_code == 200
    assert client.get("/api/frames").status_code == 401


def test_low_battery_webhook_triggers_once(client: TestClient, monkeypatch: pytest.MonkeyPatch):
    frames = client.get("/api/frames").json()["frames"]
    f0 = frames[0]
    monkeypatch.setenv("HA_WEBHOOK_URL", "http://127.0.0.1:9999/webhook")
    monkeypatch.setenv("LOW_BATTERY_THRESHOLD", "20")

    called = []

    class _DummyResp:
        def __enter__(self):
            return self
        def __exit__(self, *args):
            return False

    def fake_urlopen(req, timeout=5):
        called.append(json.loads(req.data.decode("utf-8")))
        return _DummyResp()

    with mock.patch("urllib.request.urlopen", side_effect=fake_urlopen):
        r1 = client.post(
            f"/api/device/{f0['slug']}/telemetry",
            headers={"Authorization": f"Bearer {f0['token']}"},
            json={"battery_pct": 15, "battery_mv": 3510, "rssi": -68, "cached_count": 12},
        )
        assert r1.status_code == 200
        assert len(called) == 1
        assert called[0]["frame_slug"] == "travel-frame"
        assert called[0]["battery_pct"] == 15

        # Second low reading within 72h is deduplicated
        r2 = client.post(
            f"/api/device/{f0['slug']}/telemetry",
            headers={"Authorization": f"Bearer {f0['token']}"},
            json={"battery_pct": 14, "battery_mv": 3500},
        )
        assert r2.status_code == 200
        assert len(called) == 1


def test_encrypted_multi_ssid_wifi_and_presets(client: TestClient, monkeypatch: pytest.MonkeyPatch):
    monkeypatch.setenv("WIFI_ENCRYPTION_KEY", "test-master-wifi-key-32-bytes!!")
    frames = client.get("/api/frames").json()["frames"]
    f0 = frames[0]

    # Create a reusable fleet Wi-Fi preset
    preset = client.post(
        "/api/wifi/presets",
        json={"label": "Home Wi-Fi", "ssid": "FamilyNet", "password": "SuperSecretWifiPassword!"},
    )
    assert preset.status_code == 201
    preset_id = preset.json()["preset"]["id"]
    assert "password" not in preset.json()["preset"]
    assert preset.json()["preset"]["has_password"] is True

    # Configure multiple SSIDs (1 from preset, 1 direct password, 1 open) + enable Van Mode
    put_res = client.put(
        f"/api/frames/{f0['id']}/wifi",
        json={
            "allow_open_wifi": True,
            "networks": [
                {"ssid": "FamilyNet", "preset_id": preset_id},
                {"ssid": "PhoneHotspot", "password": "RoadTripPass42"},
                {"ssid": "CampgroundFree", "password": ""},
            ],
        },
    )
    assert put_res.status_code == 200
    body = put_res.json()
    assert body["allow_open_wifi"] is True
    assert body["wifi_version"] >= 1
    assert len(body["networks"]) == 3
    # Browser management API MUST NEVER return plaintext passwords
    for n in body["networks"]:
        assert "password" not in n
        assert "pass" not in n

    # Verify SQLite stores AES-256-GCM ciphertext, NOT plaintext
    import app.db as frame_db

    with frame_db.get_conn() as conn:
        rows = conn.execute(
            "SELECT ssid, password_enc FROM frame_wifi_networks WHERE frame_id = ? ORDER BY priority ASC",
            (f0["id"],),
        ).fetchall()
    assert rows[0]["password_enc"].startswith("v1:")
    assert "SuperSecretWifiPassword!" not in rows[0]["password_enc"]
    assert rows[1]["password_enc"].startswith("v1:")
    assert "RoadTripPass42" not in rows[1]["password_enc"]
    assert rows[2]["password_enc"] == ""

    # Updating SSID list while omitting password preserves the existing encrypted password
    keep_id = body["networks"][1]["id"]
    put_res2 = client.put(
        f"/api/frames/{f0['id']}/wifi",
        json={
            "allow_open_wifi": True,
            "networks": [
                {"id": keep_id, "ssid": "PhoneHotspot"},
            ],
        },
    )
    assert put_res2.status_code == 200
    assert put_res2.json()["networks"][0]["has_password"] is True

    # Authenticated device manifest receives decrypted credentials over HTTPS
    man = client.get(
        f"/api/device/{f0['slug']}/manifest",
        headers={"Authorization": f"Bearer {f0['token']}"},
    )
    assert man.status_code == 200
    m = man.json()
    assert m["frame"]["allow_open_wifi"] is True
    assert m["frame"]["wifi_version"] >= 2
    assert m["wifi"] == [{"ssid": "PhoneHotspot", "pass": "RoadTripPass42"}]


def test_ota_manifest_download_and_firmware_telemetry(client: TestClient):
    import hashlib

    frames = client.get("/api/frames").json()["frames"]
    f0 = frames[0]

    # Switch frame to canary channel and verify manifest advertises OTA metadata
    patched = client.patch(f"/api/frames/{f0['id']}", json={"firmware_channel": "canary"})
    assert patched.status_code == 200
    assert patched.json()["frame"]["firmware_channel"] == "canary"

    man = client.get(
        f"/api/device/{f0['slug']}/manifest",
        headers={"Authorization": f"Bearer {f0['token']}"},
    )
    assert man.status_code == 200
    fw = man.json()["firmware"]
    assert fw is not None
    assert fw["version"] == "2.3.0"
    assert fw["channel"] == "canary"
    assert len(fw["sha256"]) == 64
    assert fw["size"] > 0

    # Unauthorized OTA download rejected; Bearer-authenticated download matches SHA-256
    assert client.get(f"/api/device/{f0['slug']}/firmware.bin").status_code == 401
    ota_resp = client.get(
        f"/api/device/{f0['slug']}/firmware.bin",
        headers={"Authorization": f"Bearer {f0['token']}"},
    )
    assert ota_resp.status_code == 200
    assert ota_resp.headers["x-firmware-version"] == "2.3.0"
    assert hashlib.sha256(ota_resp.content).hexdigest() == fw["sha256"]

    # Telemetry records installed firmware_version and board_id
    tel = client.post(
        f"/api/device/{f0['slug']}/telemetry",
        headers={"Authorization": f"Bearer {f0['token']}"},
        json={"battery_pct": 85, "firmware_version": "2.3.0", "board_id": "waveshare-photopainter-73"},
    )
    assert tel.status_code == 200
    refreshed = [f for f in client.get("/api/frames").json()["frames"] if f["id"] == f0["id"]][0]
    assert refreshed["firmware_version"] == "2.3.0"
    assert refreshed["board_id"] == "waveshare-photopainter-73"
