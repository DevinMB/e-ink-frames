from __future__ import annotations

import datetime
import os
import pathlib
import re
import secrets
import sqlite3
import uuid
from contextlib import contextmanager
from typing import Any, Iterator

from . import crypto

DATA_DIR = pathlib.Path(os.environ.get("DATA_DIR", "./data")).resolve()
MEDIA_DIR = DATA_DIR / "media"
DB_PATH = DATA_DIR / "framehub.db"
MAX_WIFI_NETWORKS = 5


def utc_now_iso() -> str:
    return datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def slugify(value: str) -> str:
    s = re.sub(r"[^a-z0-9]+", "-", value.lower()).strip("-")
    return s or f"frame-{secrets.token_hex(2)}"


def init_db() -> None:
    DATA_DIR.mkdir(parents=True, exist_ok=True)
    MEDIA_DIR.mkdir(parents=True, exist_ok=True)

    with get_conn() as conn:
        conn.executescript(
            """
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS frames (
                id TEXT PRIMARY KEY,
                slug TEXT UNIQUE NOT NULL,
                name TEXT NOT NULL,
                subtitle TEXT NOT NULL DEFAULT '',
                token TEXT NOT NULL,
                orientation TEXT NOT NULL DEFAULT 'landscape',
                refresh_hours INTEGER NOT NULL DEFAULT 24,
                shuffle INTEGER NOT NULL DEFAULT 1,
                pinned_photo_id TEXT,
                battery_pct INTEGER,
                battery_mv INTEGER,
                rssi INTEGER,
                cached_count INTEGER,
                current_photo_id TEXT,
                last_seen_at TEXT,
                low_battery_alerted_at TEXT,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS photos (
                id TEXT PRIMARY KEY,
                frame_id TEXT NOT NULL REFERENCES frames(id) ON DELETE CASCADE,
                caption TEXT NOT NULL DEFAULT '',
                sha256 TEXT NOT NULL,
                orientation TEXT NOT NULL DEFAULT 'landscape',
                width INTEGER NOT NULL,
                height INTEGER NOT NULL,
                original_rel TEXT NOT NULL,
                preview_rel TEXT NOT NULL,
                bin_rel TEXT NOT NULL,
                gz_rel TEXT NOT NULL,
                bytes_raw INTEGER NOT NULL,
                bytes_gz INTEGER NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_photos_frame_created
                ON photos(frame_id, created_at DESC);

            CREATE TABLE IF NOT EXISTS frame_wifi_networks (
                id TEXT PRIMARY KEY,
                frame_id TEXT NOT NULL REFERENCES frames(id) ON DELETE CASCADE,
                priority INTEGER NOT NULL DEFAULT 0,
                ssid TEXT NOT NULL,
                password_enc TEXT NOT NULL DEFAULT '',
                has_password INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_wifi_frame_priority
                ON frame_wifi_networks(frame_id, priority ASC);

            CREATE TABLE IF NOT EXISTS wifi_presets (
                id TEXT PRIMARY KEY,
                label TEXT NOT NULL,
                ssid TEXT NOT NULL,
                password_enc TEXT NOT NULL DEFAULT '',
                has_password INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );
            """
        )

        # Lightweight schema migrations for existing DBs
        cols = {row[1] for row in conn.execute("PRAGMA table_info(frames)").fetchall()}
        migrations = [
            ("low_battery_alerted_at", "ALTER TABLE frames ADD COLUMN low_battery_alerted_at TEXT"),
            ("allow_open_wifi", "ALTER TABLE frames ADD COLUMN allow_open_wifi INTEGER NOT NULL DEFAULT 0"),
            ("wifi_version", "ALTER TABLE frames ADD COLUMN wifi_version INTEGER NOT NULL DEFAULT 0"),
            ("firmware_channel", "ALTER TABLE frames ADD COLUMN firmware_channel TEXT NOT NULL DEFAULT 'stable'"),
            ("firmware_version", "ALTER TABLE frames ADD COLUMN firmware_version TEXT"),
            ("board_id", "ALTER TABLE frames ADD COLUMN board_id TEXT"),
        ]
        for col_name, ddl in migrations:
            if col_name not in cols:
                conn.execute(ddl)

        # Seed 3 starter frames on first boot
        count = conn.execute("SELECT COUNT(*) FROM frames").fetchone()[0]
        if count == 0:
            now = utc_now_iso()
            starters = [
                ("travel-frame", "Travel Frame", "On the road • offline-cached", "landscape", 24, 1),
                ("living-room", "Living Room", "Main gallery display", "landscape", 24, 1),
                ("kitchen", "Kitchen", "Family highlights", "landscape", 24, 1),
            ]
            for slug, name, subtitle, orientation, refresh_hours, shuffle in starters:
                conn.execute(
                    """
                    INSERT INTO frames (
                        id, slug, name, subtitle, token, orientation,
                        refresh_hours, shuffle, created_at
                    ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                    """,
                    (
                        str(uuid.uuid4()),
                        slug,
                        name,
                        subtitle,
                        secrets.token_urlsafe(24),
                        orientation,
                        refresh_hours,
                        shuffle,
                        now,
                    ),
                )


@contextmanager
def get_conn() -> Iterator[sqlite3.Connection]:
    conn = sqlite3.connect(str(DB_PATH))
    conn.row_factory = sqlite3.Row
    conn.execute("PRAGMA journal_mode = WAL")
    conn.execute("PRAGMA foreign_keys = ON")
    try:
        yield conn
        conn.commit()
    except Exception:
        conn.rollback()
        raise
    finally:
        conn.close()


def row_to_dict(row: sqlite3.Row | None) -> dict[str, Any] | None:
    return dict(row) if row is not None else None


def list_frames() -> list[dict[str, Any]]:
    with get_conn() as conn:
        rows = conn.execute(
            """
            SELECT f.*,
                   COUNT(p.id) AS photo_count,
                   COALESCE(SUM(p.bytes_gz), 0) AS total_gz_bytes,
                   COALESCE(
                       (SELECT p1.preview_rel FROM photos p1 WHERE p1.id = f.pinned_photo_id LIMIT 1),
                       (SELECT p2.preview_rel FROM photos p2 WHERE p2.frame_id = f.id ORDER BY p2.created_at DESC LIMIT 1)
                   ) AS cover_preview_rel
            FROM frames f
            LEFT JOIN photos p ON p.frame_id = f.id
            GROUP BY f.id
            ORDER BY f.created_at ASC, f.rowid ASC
            """
        ).fetchall()
        return [dict(r) for r in rows]


def get_frame(frame_id: str) -> dict[str, Any] | None:
    with get_conn() as conn:
        row = conn.execute(
            """
            SELECT f.*,
                   COUNT(p.id) AS photo_count,
                   COALESCE(SUM(p.bytes_gz), 0) AS total_gz_bytes
            FROM frames f
            LEFT JOIN photos p ON p.frame_id = f.id
            WHERE f.id = ?
            GROUP BY f.id
            """,
            (frame_id,),
        ).fetchone()
        return row_to_dict(row)


def get_frame_by_slug(slug: str) -> dict[str, Any] | None:
    with get_conn() as conn:
        row = conn.execute("SELECT * FROM frames WHERE slug = ?", (slug,)).fetchone()
        return row_to_dict(row)


def create_frame(
    name: str,
    subtitle: str = "",
    orientation: str = "landscape",
    refresh_hours: int = 24,
    shuffle: bool = True,
) -> dict[str, Any]:
    frame_id = str(uuid.uuid4())
    base_slug = slugify(name)
    slug = base_slug
    now = utc_now_iso()
    token = secrets.token_urlsafe(24)

    with get_conn() as conn:
        suffix = 2
        while conn.execute("SELECT 1 FROM frames WHERE slug = ?", (slug,)).fetchone():
            slug = f"{base_slug}-{suffix}"
            suffix += 1
        conn.execute(
            """
            INSERT INTO frames (
                id, slug, name, subtitle, token, orientation,
                refresh_hours, shuffle, created_at
            ) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
            """,
            (
                frame_id,
                slug,
                name.strip(),
                subtitle.strip(),
                token,
                "portrait" if orientation == "portrait" else "landscape",
                max(1, min(168, int(refresh_hours))),
                1 if shuffle else 0,
                now,
            ),
        )
    return get_frame(frame_id)  # type: ignore[return-value]


def update_frame(frame_id: str, updates: dict[str, Any]) -> dict[str, Any] | None:
    allowed = {
        "name",
        "subtitle",
        "orientation",
        "refresh_hours",
        "shuffle",
        "pinned_photo_id",
        "token",
        "allow_open_wifi",
        "firmware_channel",
    }
    fields: list[str] = []
    values: list[Any] = []
    bump_wifi = False
    for key, val in updates.items():
        if key not in allowed:
            continue
        if key in ("shuffle", "allow_open_wifi"):
            val = 1 if val else 0
            if key == "allow_open_wifi":
                bump_wifi = True
        elif key == "refresh_hours":
            val = max(1, min(168, int(val)))
        elif key == "orientation":
            val = "portrait" if val == "portrait" else "landscape"
        elif key == "firmware_channel":
            val = "canary" if val == "canary" else "stable"
        fields.append(f"{key} = ?")
        values.append(val)

    if not fields:
        return get_frame(frame_id)

    if bump_wifi:
        fields.append("wifi_version = COALESCE(wifi_version, 0) + 1")

    values.append(frame_id)
    with get_conn() as conn:
        conn.execute(f"UPDATE frames SET {', '.join(fields)} WHERE id = ?", values)
    return get_frame(frame_id)


def record_telemetry(
    frame_id: str,
    battery_pct: int | None = None,
    battery_mv: int | None = None,
    rssi: int | None = None,
    cached_count: int | None = None,
    current_photo_id: str | None = None,
    firmware_version: str | None = None,
    board_id: str | None = None,
) -> dict[str, Any] | None:
    now = utc_now_iso()
    with get_conn() as conn:
        conn.execute(
            """
            UPDATE frames
            SET battery_pct = COALESCE(?, battery_pct),
                battery_mv = COALESCE(?, battery_mv),
                rssi = COALESCE(?, rssi),
                cached_count = COALESCE(?, cached_count),
                current_photo_id = COALESCE(?, current_photo_id),
                firmware_version = COALESCE(?, firmware_version),
                board_id = COALESCE(?, board_id),
                last_seen_at = ?
            WHERE id = ?
            """,
            (
                battery_pct,
                battery_mv,
                rssi,
                cached_count,
                current_photo_id,
                firmware_version,
                board_id,
                now,
                frame_id,
            ),
        )
    return get_frame(frame_id)


# ---------- Encrypted Multi-SSID Wi-Fi Profiles & Shared Presets ----------


def list_frame_wifi(frame_id: str, *, include_secrets: bool = False) -> list[dict[str, Any]]:
    with get_conn() as conn:
        rows = conn.execute(
            """
            SELECT id, frame_id, priority, ssid, password_enc, has_password, created_at
            FROM frame_wifi_networks
            WHERE frame_id = ?
            ORDER BY priority ASC, created_at ASC
            """,
            (frame_id,),
        ).fetchall()

    out: list[dict[str, Any]] = []
    for r in rows:
        item: dict[str, Any] = {
            "id": r["id"],
            "ssid": r["ssid"],
            "priority": r["priority"],
            "has_password": bool(r["has_password"]),
        }
        if include_secrets:
            item["pass"] = crypto.decrypt_secret(r["password_enc"], DATA_DIR) if r["password_enc"] else ""
        out.append(item)
    return out


def set_frame_wifi(
    frame_id: str,
    networks: list[dict[str, Any]],
    *,
    allow_open_wifi: bool | None = None,
) -> dict[str, Any]:
    """Replace a frame's ordered Wi-Fi list (up to MAX_WIFI_NETWORKS) with AES-256-GCM encryption.

    Each entry may specify:
      - ssid (required, non-empty)
      - password (str | None): None with existing id preserves the stored encrypted password;
        "" sets an open/passwordless network; non-empty string encrypts the new password.
      - id (optional): existing row id to preserve password when unchanged
      - preset_id (optional): copy encrypted password directly from a shared wifi_preset
    """
    now = utc_now_iso()
    with get_conn() as conn:
        existing_rows = {
            r["id"]: dict(r)
            for r in conn.execute(
                "SELECT id, ssid, password_enc, has_password FROM frame_wifi_networks WHERE frame_id = ?",
                (frame_id,),
            ).fetchall()
        }
        preset_rows = {
            r["id"]: dict(r)
            for r in conn.execute("SELECT id, ssid, password_enc, has_password FROM wifi_presets").fetchall()
        }

        cleaned: list[tuple[str, str, int, str, str, int, str]] = []
        seen_ssids: set[str] = set()
        for entry in networks[:MAX_WIFI_NETWORKS]:
            ssid = str(entry.get("ssid", "")).strip()
            if not ssid or ssid in seen_ssids:
                continue
            seen_ssids.add(ssid)

            entry_id = str(entry.get("id") or "").strip()
            preset_id = str(entry.get("preset_id") or "").strip()
            raw_pass = entry.get("password")

            if raw_pass is not None:
                pw = str(raw_pass)
                pw_enc = crypto.encrypt_secret(pw, DATA_DIR) if pw else ""
                has_pw = 1 if pw else 0
            elif preset_id and preset_id in preset_rows:
                pw_enc = preset_rows[preset_id]["password_enc"]
                has_pw = int(preset_rows[preset_id]["has_password"])
            elif entry_id and entry_id in existing_rows:
                pw_enc = existing_rows[entry_id]["password_enc"]
                has_pw = int(existing_rows[entry_id]["has_password"])
            else:
                pw_enc = ""
                has_pw = 0

            row_id = entry_id if (entry_id and entry_id in existing_rows) else str(uuid.uuid4())
            cleaned.append((row_id, frame_id, len(cleaned), ssid, pw_enc, has_pw, now))

        conn.execute("DELETE FROM frame_wifi_networks WHERE frame_id = ?", (frame_id,))
        for row in cleaned:
            conn.execute(
                """
                INSERT INTO frame_wifi_networks
                    (id, frame_id, priority, ssid, password_enc, has_password, created_at)
                VALUES (?, ?, ?, ?, ?, ?, ?)
                """,
                row,
            )

        if allow_open_wifi is not None:
            conn.execute(
                """
                UPDATE frames
                SET allow_open_wifi = ?, wifi_version = COALESCE(wifi_version, 0) + 1
                WHERE id = ?
                """,
                (1 if allow_open_wifi else 0, frame_id),
            )
        else:
            conn.execute(
                "UPDATE frames SET wifi_version = COALESCE(wifi_version, 0) + 1 WHERE id = ?",
                (frame_id,),
            )

    frame = get_frame(frame_id)
    return {
        "frame": frame,
        "networks": list_frame_wifi(frame_id, include_secrets=False),
        "allow_open_wifi": bool(frame["allow_open_wifi"]) if frame else False,
        "wifi_version": int(frame["wifi_version"]) if frame else 0,
    }


def list_wifi_presets() -> list[dict[str, Any]]:
    with get_conn() as conn:
        rows = conn.execute(
            "SELECT id, label, ssid, has_password, created_at FROM wifi_presets ORDER BY label ASC, created_at ASC"
        ).fetchall()
    return [
        {
            "id": r["id"],
            "label": r["label"],
            "ssid": r["ssid"],
            "has_password": bool(r["has_password"]),
            "created_at": r["created_at"],
        }
        for r in rows
    ]


def create_wifi_preset(label: str, ssid: str, password: str = "") -> dict[str, Any]:
    preset_id = str(uuid.uuid4())
    now = utc_now_iso()
    pw_enc = crypto.encrypt_secret(password, DATA_DIR) if password else ""
    has_pw = 1 if password else 0
    with get_conn() as conn:
        conn.execute(
            """
            INSERT INTO wifi_presets (id, label, ssid, password_enc, has_password, created_at)
            VALUES (?, ?, ?, ?, ?, ?)
            """,
            (preset_id, label.strip(), ssid.strip(), pw_enc, has_pw, now),
        )
    return {
        "id": preset_id,
        "label": label.strip(),
        "ssid": ssid.strip(),
        "has_password": bool(has_pw),
        "created_at": now,
    }


def delete_wifi_preset(preset_id: str) -> bool:
    with get_conn() as conn:
        cur = conn.execute("DELETE FROM wifi_presets WHERE id = ?", (preset_id,))
        return cur.rowcount > 0


def mark_low_battery_alerted(frame_id: str, ts: str | None) -> None:
    with get_conn() as conn:
        conn.execute(
            "UPDATE frames SET low_battery_alerted_at = ? WHERE id = ?",
            (ts, frame_id),
        )


def delete_frame(frame_id: str) -> list[dict[str, Any]]:
    photos = list_photos(frame_id)
    with get_conn() as conn:
        conn.execute("DELETE FROM frames WHERE id = ?", (frame_id,))
    return photos


def list_photos(frame_id: str) -> list[dict[str, Any]]:
    with get_conn() as conn:
        frame = conn.execute("SELECT pinned_photo_id FROM frames WHERE id = ?", (frame_id,)).fetchone()
        pinned_id = frame["pinned_photo_id"] if frame else None
        rows = conn.execute(
            "SELECT * FROM photos WHERE frame_id = ? ORDER BY created_at DESC",
            (frame_id,),
        ).fetchall()
        out = []
        for r in rows:
            d = dict(r)
            d["pinned"] = (d["id"] == pinned_id)
            out.append(d)
        return out


def get_photo(frame_id: str, photo_id: str) -> dict[str, Any] | None:
    with get_conn() as conn:
        row = conn.execute(
            "SELECT * FROM photos WHERE frame_id = ? AND id = ?",
            (frame_id, photo_id),
        ).fetchone()
        return row_to_dict(row)


def insert_photo(photo: dict[str, Any]) -> dict[str, Any]:
    with get_conn() as conn:
        conn.execute(
            """
            INSERT INTO photos (
                id, frame_id, caption, sha256, orientation, width, height,
                original_rel, preview_rel, bin_rel, gz_rel, bytes_raw, bytes_gz, created_at
            ) VALUES (
                :id, :frame_id, :caption, :sha256, :orientation, :width, :height,
                :original_rel, :preview_rel, :bin_rel, :gz_rel, :bytes_raw, :bytes_gz, :created_at
            )
            """,
            photo,
        )
    return photo


def delete_photo(frame_id: str, photo_id: str) -> dict[str, Any] | None:
    photo = get_photo(frame_id, photo_id)
    if not photo:
        return None
    with get_conn() as conn:
        conn.execute(
            "UPDATE frames SET pinned_photo_id = NULL WHERE id = ? AND pinned_photo_id = ?",
            (frame_id, photo_id),
        )
        conn.execute(
            "DELETE FROM photos WHERE frame_id = ? AND id = ?",
            (frame_id, photo_id),
        )
    return photo
