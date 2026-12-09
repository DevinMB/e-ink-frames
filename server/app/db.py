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

DATA_DIR = pathlib.Path(os.environ.get("DATA_DIR", "./data")).resolve()
MEDIA_DIR = DATA_DIR / "media"
DB_PATH = DATA_DIR / "framehub.db"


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
            """
        )

        # Lightweight schema migration for existing DBs
        cols = {row[1] for row in conn.execute("PRAGMA table_info(frames)").fetchall()}
        if "low_battery_alerted_at" not in cols:
            conn.execute("ALTER TABLE frames ADD COLUMN low_battery_alerted_at TEXT")

        # Seed 3 starter parent frames on first boot
        count = conn.execute("SELECT COUNT(*) FROM frames").fetchone()[0]
        if count == 0:
            now = utc_now_iso()
            starters = [
                ("dad-van", "Dad's Van", "On the road • offline-cached", "landscape", 24, 1),
                ("moms-frame", "Mom's Frame", "Kitchen / Living room", "landscape", 24, 1),
                ("in-laws", "In-Laws' Frame", "Family highlights", "landscape", 24, 1),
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
    }
    fields: list[str] = []
    values: list[Any] = []
    for key, val in updates.items():
        if key not in allowed:
            continue
        if key == "shuffle":
            val = 1 if val else 0
        elif key == "refresh_hours":
            val = max(1, min(168, int(val)))
        elif key == "orientation":
            val = "portrait" if val == "portrait" else "landscape"
        fields.append(f"{key} = ?")
        values.append(val)

    if not fields:
        return get_frame(frame_id)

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
                last_seen_at = ?
            WHERE id = ?
            """,
            (battery_pct, battery_mv, rssi, cached_count, current_photo_id, now, frame_id),
        )
    return get_frame(frame_id)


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
