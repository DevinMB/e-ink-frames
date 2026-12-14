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


def test_display_profiles_and_pwa_assets(client: TestClient):
    # PWA manifest & service worker + icons
    man = client.get("/manifest.webmanifest")
    assert man.status_code == 200
    man_json = man.json()
    assert man_json["name"] == "FrameHub — E-Ink Photo Studio"
    assert man_json["share_target"]["action"] == "/?shared=1"
    for icon in man_json["icons"]:
        assert client.get(icon["src"]).status_code == 200

    sw = client.get("/sw.js")
    assert sw.status_code == 200
    assert "framehub-shared-photo" in sw.text

    # Display profile registry
    disp = client.get("/api/displays")
    assert disp.status_code == 200
    ids = {d["id"] for d in disp.json()["displays"]}
    assert {"spectra6_73", "spectra6_133", "spectra6_40", "acep_73", "mono_75", "tricolor_75"}.issubset(ids)

    # Create 1bpp Monochrome 7.5" frame & verify exact 48,000-byte binary output
    mono = client.post(
        "/api/frames",
        json={"name": "Mono Desk", "display_profile": "mono_75"},
    ).json()["frame"]
    assert mono["display_profile"] == "mono_75"
    up_mono = client.post(
        "/api/photos/upload",
        files={"file": ("mono.jpg", _make_sample_jpeg(), "image/jpeg")},
        data={"frame_ids": mono["id"], "caption": "Sketch"},
    )
    assert up_mono.status_code == 201
    p_mono = up_mono.json()["photos"][0]
    assert p_mono["width"] == 800
    assert p_mono["height"] == 480
    assert p_mono["bytes_raw"] == (800 * 480) // 8

    # Create 13.3" Spectra 6 frame & verify 1600x1200 4bpp binary output
    big = client.post(
        "/api/frames",
        json={"name": "Gallery Wall 13", "display_profile": "spectra6_133"},
    ).json()["frame"]
    up_big = client.post(
        "/api/photos/upload",
        files={"file": ("big.jpg", _make_sample_jpeg(), "image/jpeg")},
        data={"frame_ids": big["id"], "caption": "Panorama"},
    )
    assert up_big.status_code == 201
    p_big = up_big.json()["photos"][0]
    assert p_big["width"] == 1600
    assert p_big["height"] == 1200
    assert p_big["bytes_raw"] == (1600 * 1200) // 2


def test_circle_segregated_friends_notes_and_comments(
    client: TestClient, monkeypatch: pytest.MonkeyPatch
):
    import app.auth as frame_auth
    from app.main import app as fastapi_app

    monkeypatch.setenv("GOOGLE_CLIENT_ID", "test-google-client-id")
    monkeypatch.setenv("GOOGLE_CLIENT_SECRET", "test-google-client-secret")
    monkeypatch.setenv("ADMIN_EMAILS", "boss@example.com")
    monkeypatch.setenv("AUTH_SECRET", "circle-social-test-secret")
    monkeypatch.delenv("ADMIN_PASSWORD", raising=False)

    def sso_login(email: str, name: str, sub: str) -> TestClient:
        from urllib.parse import parse_qs, urlparse

        c = TestClient(fastapi_app)
        loc = c.get("/api/auth/google/start", follow_redirects=False).headers["location"]
        st = parse_qs(urlparse(loc).query)["state"][0]
        with mock.patch.object(
            frame_auth,
            "exchange_google_code",
            return_value={"email": email, "email_verified": True, "name": name, "sub": sub},
        ):
            assert c.get(f"/api/auth/google/callback?code=ok&state={st}", follow_redirects=False).status_code == 302
        return c

    admin_c = sso_login("boss@example.com", "Admin", "sub-a")
    parent_c = sso_login("parent@example.com", "Parent", "sub-p")
    buddy1_c = sso_login("buddy1@example.com", "Buddy One", "sub-b1")
    buddy2_c = sso_login("buddy2@example.com", "Buddy Two", "sub-b2")

    # Fetch seeded Family & Friends circles and assign strictly separate memberships
    circles = {c["name"]: c["id"] for c in admin_c.get("/api/admin/circles").json()["circles"]}
    assert "Family" in circles and "Friends" in circles

    users = {u["email"]: u["id"] for u in admin_c.get("/api/admin/users").json()["users"]}
    assert admin_c.put(f"/api/admin/users/{users['parent@example.com']}/circles", json={"circle_ids": [circles["Family"]]}).status_code == 200
    assert admin_c.put(f"/api/admin/users/{users['buddy1@example.com']}/circles", json={"circle_ids": [circles["Friends"]]}).status_code == 200
    assert admin_c.put(f"/api/admin/users/{users['buddy2@example.com']}/circles", json={"circle_ids": [circles["Friends"]]}).status_code == 200

    # Buddy1 adopts a frame and uploads a photo
    f = admin_c.post("/api/frames", json={"name": "Buddy1 Desk", "adoptable": True}).json()["frame"]
    assert buddy1_c.post("/api/frames/adopt", json={"code": f["adoption_code"]}).status_code == 200
    photo = buddy1_c.post(
        "/api/photos/upload",
        files={"file": ("trip.jpg", _make_sample_jpeg(), "image/jpeg")},
        data={"frame_ids": f["id"], "caption": "Lake"},
    ).json()["photos"][0]
    orig_sha = photo["sha256"]

    # FAIL-CLOSED PRIVACY: Parent (Family) CANNOT friend Buddy1 (Friends) or probe existence
    cross = parent_c.post("/api/friends/request", json={"email": "buddy1@example.com"})
    assert cross.status_code == 200
    assert cross.json()["status"] == "ok"
    assert buddy1_c.get("/api/friends").json()["incoming"] == []
    assert parent_c.get("/api/friends").json()["outgoing"] == []
    assert parent_c.get(f"/api/frames/{f['id']}/notes").status_code == 403
    assert parent_c.post(f"/api/frames/{f['id']}/notes", json={"body": "Hi!"}).status_code == 403

    # SAME-CIRCLE MUTUAL FRIENDS: Buddy2 -> Buddy1 request + accept
    assert buddy2_c.post("/api/friends/request", json={"email": "buddy1@example.com"}).status_code == 200
    inc = buddy1_c.get("/api/friends").json()["incoming"]
    assert len(inc) == 1 and inc[0]["email"] == "buddy2@example.com"

    friendship_id = inc[0]["friendship_id"]
    assert buddy1_c.post(f"/api/friends/{friendship_id}/respond", json={"action": "accept"}).status_code == 200

    # Buddy2 sees Buddy1's frame and posts an on-screen e-ink placard note!
    b2_friends = buddy2_c.get("/api/friends").json()["accepted"]
    assert len(b2_friends) == 1
    assert [fr["id"] for fr in b2_friends[0]["frames"]] == [f["id"]]

    posted = buddy2_c.post(
        f"/api/frames/{f['id']}/notes",
        json={"body": "Wish you were at the concert!", "show_on_screen": True},
    )
    assert posted.status_code == 201
    note = posted.json()["note"]
    assert note["show_on_screen"] is True

    # Photo was re-rendered with caption placard (new SHA-256) and pinned for next wakeup!
    refreshed = buddy1_c.get(f"/api/frames/{f['id']}/photos").json()
    assert refreshed["frame"]["pinned_photo_id"] == photo["id"]
    note_sha = refreshed["photos"][0]["sha256"]
    assert note_sha != orig_sha

    # Verify the bottom placard bar is actually rendered onto the e-ink PNG
    with_note_img = Image.open(io.BytesIO(buddy1_c.get(refreshed["photos"][0]["preview_url"]).content))
    # Bottom-left pixel inside the museum placard is cream/white (R > 220)
    assert with_note_img.getpixel((4, with_note_img.height - 6))[0] > 220

    # Buddy1 comments on Buddy2's note; Parent is blocked from commenting!
    c1 = buddy1_c.post(f"/api/notes/{note['id']}/comments", json={"body": "Next time for sure!"})
    assert c1.status_code == 201
    assert parent_c.post(f"/api/notes/{note['id']}/comments", json={"body": "Who is this?"}).status_code == 403

    notes_list = buddy2_c.get(f"/api/frames/{f['id']}/notes").json()["notes"]
    assert len(notes_list) == 1
    assert len(notes_list[0]["comments"]) == 1
    assert notes_list[0]["comments"][0]["body"] == "Next time for sure!"

    # Deleting the on-screen note restores the clean full-bleed e-ink image (placard removed)
    assert buddy1_c.delete(f"/api/frames/{f['id']}/notes/{note['id']}").status_code == 200
    restored = buddy1_c.get(f"/api/frames/{f['id']}/photos").json()["photos"][0]
    assert restored["sha256"] != note_sha
    clean_img = Image.open(io.BytesIO(buddy1_c.get(restored["preview_url"]).content))
    assert clean_img.size == (800, 480)

    # Admin disables social features on Parent completely
    assert admin_c.patch(f"/api/admin/users/{users['parent@example.com']}", json={"social_enabled": False}).status_code == 200
    assert parent_c.get("/api/auth/status").json()["user"]["social_enabled"] is False
    assert parent_c.post("/api/friends/request", json={"email": "boss@example.com"}).status_code == 403

    # Admin-only NSFW tagging: non-admin rejected, admin tags frame NSFW -> hidden from friend note frame list
    assert buddy1_c.patch(f"/api/frames/{f['id']}", json={"is_nsfw": True}).status_code == 403
    nsfw_res = admin_c.patch(f"/api/frames/{f['id']}", json={"is_nsfw": True})
    assert nsfw_res.status_code == 200
    assert nsfw_res.json()["frame"]["is_nsfw"] is True
    b2_friends_after = buddy2_c.get("/api/friends").json()["accepted"]
    assert b2_friends_after[0]["frames"] == []
