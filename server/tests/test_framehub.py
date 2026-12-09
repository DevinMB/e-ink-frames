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
