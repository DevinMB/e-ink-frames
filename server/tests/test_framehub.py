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
    status = client.get("/api/auth/status").json()
    assert status["auth_required"] is True
    assert status["authenticated"] is False
    assert status["password_enabled"] is True
    assert status["user"] is None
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


def test_google_sso_adoptable_frame_and_strict_rbac_isolation(
    client: TestClient, monkeypatch: pytest.MonkeyPatch
):
    import app.auth as frame_auth

    monkeypatch.setenv("GOOGLE_CLIENT_ID", "test-google-client-id")
    monkeypatch.setenv("GOOGLE_CLIENT_SECRET", "test-google-client-secret")
    monkeypatch.setenv("ADMIN_EMAILS", "boss@example.com")
    monkeypatch.setenv("AUTH_SECRET", "rbac-test-hmac-secret-key")
    monkeypatch.delenv("ADMIN_PASSWORD", raising=False)

    # Unauthenticated users see google_enabled=True and are rejected on /api/frames
    st = client.get("/api/auth/status").json()
    assert st["auth_required"] is True
    assert st["google_enabled"] is True
    assert st["authenticated"] is False
    assert client.get("/api/frames").status_code == 401

    # Helper to sign in a Google user through the real OAuth PKCE start + callback flow
    def sso_login(email: str, name: str, sub: str) -> TestClient:
        from app.main import app as fastapi_app

        c = TestClient(fastapi_app)
        start = c.get("/api/auth/google/start", follow_redirects=False)
        assert start.status_code == 302
        loc = start.headers["location"]
        assert "code_challenge_method=S256" in loc
        from urllib.parse import parse_qs, urlparse

        state_val = parse_qs(urlparse(loc).query)["state"][0]
        with mock.patch.object(
            frame_auth,
            "exchange_google_code",
            return_value={
                "email": email,
                "email_verified": True,
                "name": name,
                "sub": sub,
                "picture": "https://example.com/avatar.png",
            },
        ):
            cb = c.get(f"/api/auth/google/callback?code=fake&state={state_val}", follow_redirects=False)
            assert cb.status_code == 302
            assert cb.headers["location"] == "/"
        return c

    admin_c = sso_login("boss@example.com", "Admin User", "sub-admin")
    alice_c = sso_login("alice@example.com", "Alice", "sub-alice")
    bob_c = sso_login("bob@example.com", "Bob", "sub-bob")

    # Admin sees all seeded frames + can create an adoptable frame
    assert admin_c.get("/api/auth/status").json()["user"]["role"] == "admin"
    created = admin_c.post(
        "/api/frames",
        json={"name": "Alice's New Frame", "subtitle": "Desk", "adoptable": True},
    )
    assert created.status_code == 201
    new_frame = created.json()["frame"]
    claim_code = new_frame["adoption_code"]
    assert claim_code and len(claim_code) == 7  # XXX-XXX

    # Newly signed-in Alice & Bob see ZERO frames initially and cannot hit Admin endpoints
    assert alice_c.get("/api/frames").json()["frames"] == []
    assert bob_c.get("/api/frames").json()["frames"] == []
    assert alice_c.get("/api/admin/overview").status_code == 403
    assert alice_c.post("/api/frames", json={"name": "Rogue"}).status_code == 403

    # Alice adopts the frame using the single-use claim code
    adopted = alice_c.post("/api/frames/adopt", json={"code": claim_code.replace("-", "").lower()})
    assert adopted.status_code == 200
    adopted_frame = adopted.json()["frame"]
    assert adopted_frame["id"] == new_frame["id"]
    # Device Bearer token & adoption code are NEVER exposed to non-admins
    assert "token" not in adopted_frame
    assert "adoption_code" not in adopted_frame

    # Code is immediately burned: Bob cannot reuse it
    assert bob_c.post("/api/frames/adopt", json={"code": claim_code}).status_code == 404

    # Alice sees ONLY her 1 adopted frame and can upload a photo & edit safe settings
    alice_frames = alice_c.get("/api/frames").json()["frames"]
    assert [f["id"] for f in alice_frames] == [new_frame["id"]]
    assert alice_c.patch(f"/api/frames/{new_frame['id']}", json={"name": "Alice Desk"}).status_code == 200
    # Alice cannot rotate device token or change OTA channel
    assert alice_c.patch(f"/api/frames/{new_frame['id']}", json={"rotate_token": True}).status_code == 403
    assert alice_c.patch(f"/api/frames/{new_frame['id']}", json={"firmware_channel": "canary"}).status_code == 403

    up = alice_c.post(
        "/api/photos/upload",
        files={"file": ("cat.jpg", _make_sample_jpeg(), "image/jpeg")},
        data={"frame_ids": new_frame["id"], "caption": "My cat"},
    )
    assert up.status_code == 201
    preview_url = up.json()["photos"][0]["preview_url"]
    assert alice_c.get(preview_url).status_code == 200

    # Strict isolation: Bob gets 403 on Alice's frame, photos, media file, and Wi-Fi
    assert bob_c.get(f"/api/frames/{new_frame['id']}/photos").status_code == 403
    assert bob_c.get(preview_url).status_code == 403
    assert bob_c.get(f"/api/frames/{new_frame['id']}/wifi").status_code == 403
    assert (
        bob_c.post(
            "/api/photos/upload",
            files={"file": ("sneak.jpg", _make_sample_jpeg(), "image/jpeg")},
            data={"frame_ids": new_frame["id"]},
        ).status_code
        == 403
    )

    # Admin grants Bob viewer-only access: Bob can view photos & media, but cannot upload/edit
    users = admin_c.get("/api/admin/users").json()["users"]
    bob_id = [u["id"] for u in users if u["email"] == "bob@example.com"][0]
    grant = admin_c.put(
        f"/api/admin/users/{bob_id}/frames",
        json={"memberships": [{"frame_id": new_frame["id"], "role": "viewer"}]},
    )
    assert grant.status_code == 200
    assert bob_c.get(f"/api/frames/{new_frame['id']}/photos").status_code == 200
    assert bob_c.get(preview_url).status_code == 200
    assert bob_c.patch(f"/api/frames/{new_frame['id']}", json={"name": "Hacked"}).status_code == 403
    assert (
        bob_c.post(
            "/api/photos/upload",
            files={"file": ("nope.jpg", _make_sample_jpeg(), "image/jpeg")},
            data={"frame_ids": new_frame["id"]},
        ).status_code
        == 403
    )
