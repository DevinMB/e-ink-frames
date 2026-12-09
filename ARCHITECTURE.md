# Spectra 6 E-Ink Photo Frames — System Architecture

## Overview
Three 7.3" E Ink Spectra 6 DIY battery-powered frames (Seeed 7.3" E6 + XIAO ePaper Display Board EE04 + 3.7V LiPo + 3D-printed filigree magnetic enclosure) backed by a lightweight self-hosted web app on Devin's server.

---

## 1. Self-Hosted Photo Hub (Docker / FastAPI + SQLite)
- **Web Upload UI (Mobile-friendly):**
  - Separate album/feed for each of the 3 frames (e.g., `dad-van`, `mom`, `in-laws`), plus multi-select checkboxes to push one photo to multiple frames at once.
  - Interactive **crop + Spectra 6 dithering preview** before saving, so faces/colors look great on the 6-color e-ink screen.
  - Per-frame status dashboard showing **last check-in time**, **battery voltage / percentage**, **cached photo count**, and **current photo displayed**.
- **Device Sync API (HTTPS + per-frame Bearer token):**
  - `GET /api/frames/{frame_id}/manifest` → returns list of image IDs + SHA256 hashes + rotation/sleep config (e.g. refresh once/day, shuffle vs sequential).
  - `GET /api/frames/{frame_id}/images/{image_id}.bin` → returns pre-dithered 800×480 4-bit-per-pixel Spectra 6 payload (~192 KB raw, or ~60–120 KB gzipped/RLE) so the ESP32 does zero heavy image processing.
  - `POST /api/frames/{frame_id}/telemetry` → logs battery %, RSSI, and currently displayed photo ID.

---

## 2. ESP32-S3 Firmware (XIAO EE04)
- **Deep-sleep lifecycle:**
  1. Wakes on RTC timer (e.g., once every 24h) OR physical button press (next photo / force sync) OR USB-C plug-in (charging sync).
  2. **Offline-first display:** Picks the next photo from local cache (internal flash or microSD) and refreshes the Spectra 6 display (~15–20s).
  3. **Smart Wi-Fi sync (on schedule or when plugged into USB):**
     - Tries a priority list of known Wi-Fi networks (home Wi-Fi, family Wi-Fi, dad's phone hotspot).
     - Optional van-life mode when on USB power: scans for open Wi-Fi, tests HTTPS connectivity to Devin's server (strict TLS verification, automatically skips captive portals).
     - Downloads only new/missing photos from its feed manifest, prunes deleted ones, reports battery telemetry, and immediately returns to deep sleep (~10–50 µA).

---

## 3. Local Storage on XIAO EE04 (No SD Card Needed!)
- **Confirmed:** The XIAO ePaper Display Board EE04 uses the **XIAO ESP32-S3 Plus** with **16 MB Flash** + 8 MB PSRAM.
- Leaving ~4 MB for firmware + OTA updates gives **~11–12 MB** of LittleFS photo cache:
  - **Uncompressed 4-bit Spectra 6 raw (`192 KB/photo`):** **~60 photos** (2 months of unique daily photos).
  - **Compressed (zlib/gzip or JPEG ~80–120 KB/photo):** **~95–140 photos** (3–4+ months of unique daily photos offline).
- **Decision:** Skip external SD card breakouts completely — zero extra parts, zero soldering, cleaner 3D-printed enclosure!
