# FrameHub — Self-Hosted Spectra 6 E-Ink Photo Server

A lightweight, self-hosted Docker web app for curating separate photo albums for multiple 7.3" E Ink Spectra 6 frames (`Living Room`, `Travel Frame`, `Kitchen`, or any custom frames).

## Highlights
- **Per-frame albums & multi-frame upload:** Separate feed and Bearer token per frame, with checkboxes to push a family photo to 1, 2, or all 3 frames at once.
- **Interactive crop + live Spectra 6 preview:** Drag-to-pan, zoom slider, landscape (`800×480`) / portrait (`480×800`) toggle, brightness/contrast/color-pop controls, and real-time Floyd-Steinberg 6-color pigment preview framed inside a subtle brass bezel.
- **Server-side Spectra 6 binary encoding:** Outputs exact 4-bit packed Spectra 6 E6 payloads (`192,000` bytes raw + `gzip`-compressed `~70–120 KB`) so the XIAO ESP32-S3 Plus stores ~60–140 photos right in its 16 MB internal flash with zero SD card.
- **Offline-first ESP32 sync API & telemetry:** Tracks battery %, last check-in time, flash storage budget, and "pin next" priority photo.

## What's in this folder
The server itself is written in Rust and lives in [`server-rs/`](../server-rs). This folder holds what it serves:

- `app/static/` — the web app
- `app/firmware_dist/` — the built firmware that frames download

To run it, see [Quick Start](../README.md#quick-start-local).

## ESP32-S3 Device Sync Endpoints

Each frame has a unique slug and Bearer token visible in the **Frame setup** drawer:

- `GET /api/device/{slug}/manifest` (`Authorization: Bearer <token>`)
  - Returns frame schedule (`refresh_hours`, `shuffle`, `orientation`, `pinned_photo_id`) and the list of photos with SHA-256 hashes + `.bin` / `.bin.gz` download URLs.
- `GET /api/device/{slug}/photos/{photo_id}.bin` — Raw 192,000-byte 4-bit Spectra 6 payload (`0x0=Black, 0x1=White, 0x2=Yellow, 0x3=Red, 0x5=Blue, 0x6=Green`).
- `GET /api/device/{slug}/photos/{photo_id}.bin.gz` — Gzip-compressed E6 payload (~70–120 KB).
- `POST /api/device/{slug}/telemetry` — JSON `{ "battery_pct": 88, "battery_mv": 4050, "rssi": -64, "cached_count": 24, "current_photo_id": "..." }`.

## UI Design References (via Mobbin)
Layout and interaction patterns were informed by real web apps inspected on Mobbin:
- Left navigation rail + dark pill primary CTA: [Contra](https://mobbin.com/screens/6706fa98-108b-4103-b7ac-f156a50e7371?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
- Fanned photo-print empty album state: [WeTransfer](https://mobbin.com/screens/6042fc57-2a25-47e1-ae43-5508ee701cb2?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
- Rule-of-thirds crop frame + side-by-side live preview modal: [Workable](https://mobbin.com/screens/a6e50869-ca25-4cbb-85ee-e70426285776?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
- Zoom slider crop modal controls: [Contra Crop Modal](https://mobbin.com/screens/cf782b01-b259-4e68-8c6f-2f4ed29ac2d8?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
- Orientation preset switcher in image editor: [Later](https://mobbin.com/screens/9af19631-f96d-418f-ae93-9d6d82bc5f39?utm_source=antigravity&utm_medium=ai-assistant&utm_source_platform=mcp)
