# FrameHub Roadmap

Product roadmap for scaling FrameHub from a 3-frame family build into a polished, multi-user, display-agnostic e-ink photo frame platform supporting 20+ frames.

---

## Phase 1 — Pre-Gift Hardware-Critical Foundation *(In Progress)*
- [x] **4. Brick-Proof OTA Firmware Updates**
  - Dual A/B OTA partition layout (`ota_0` / `ota_1`, 2 MB each) with automatic bootloader rollback (`esp_ota_mark_app_valid_cancel_rollback()`).
  - Manifest-driven HTTPS OTA (`version`, `board`, `sha256`, `size`, `url`) with streaming SHA-256 verification before reboot.
  - Battery safety guard (flashes only on USB-C power or battery ≥ 40%).
  - Per-frame release channels (`stable` / `canary`) and live firmware version telemetry.
- [x] **2. Encrypted Multi-SSID Credentials & Open Wi-Fi (Van Mode)**
  - Up to **5 priority Wi-Fi networks per frame** plus reusable admin Wi-Fi presets, encrypted at rest in SQLite with **AES-256-GCM** (never returned in plaintext to browsers).
  - Per-frame **Allow Open/Free Wi-Fi (Van Mode)** toggle synced automatically to ESP32 NVS over HTTPS on check-in (no USB cable needed after initial setup).
  - Strict **HTTPS Root CA certificate verification** (`root_cas.h` + SNTP clock sync) and captive-portal probing so free/public Wi-Fi networks cannot MITM frame tokens, Wi-Fi credentials, or OTA binaries.

---

## Phase 2 — Multi-User Google SSO, Adoptable Frames, RBAC & 20-Frame Fleet Admin *(Completed)*
- [x] **1. Google SSO, Self-Service Adoption & Per-Frame Access Control**
  - Google OAuth 2.0 + PKCE (`S256`) sign-in (`GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET`, `ADMIN_EMAILS`) with signed `HttpOnly` session cookies (optional `ADMIN_PASSWORD` fallback).
  - **Adoptable Frame Flow:** Newly installed frames start in **Adoptable Mode** with a single-use 6-character claim code (`XXX-XXX`). Users sign in via Google SSO, adopt **only** their frame (burning the claim code), and get strict server-side isolation across every frame, photo, `/media/*`, and Wi-Fi endpoint.
  - Role-based permissions:
    - **Admin:** Full 20+ frame fleet access, Admin Console (Fleet Overview, Users & Frame Matrix, Adoptable Claim Codes, Shared Wi-Fi Presets), device tokens, USB flasher, OTA channels, create/delete frames.
    - **Editor:** Upload, crop, caption, pin, delete photos, and edit safe settings + encrypted Wi-Fi strictly on adopted/assigned frames (never seeing Bearer tokens or other users' frames).
    - **Viewer:** Read-only album browsing on assigned frames.

---

## Phase 3 — Display-Agnostic Engine, Flagship UI Polish & Mobile PWA
- [ ] **3. Multi-Display Engine & Fortune-100 UI Polish**
  - Hardware-agnostic display profile registry (4.0" / 7.3" / 13.3" Spectra 6, ACeP 7-color, monochrome, tri-color) automatically adapting crop aspect ratio, color palette, dithering, live preview, and binary format per frame.
  - Full visual & interaction redesign grounded in Mobbin flagship product patterns across Sign-In, Fleet Dashboard, Photo Studio, Settings/Wi-Fi, USB Flasher, and Admin Console.
- [ ] **5. Installable Mobile PWA**
  - Web App Manifest, custom app icons, and service worker for full-screen install on iOS and Android ("Add to Home Screen").
  - Web Share Target integration for 2-tap photo sharing straight from mobile photo libraries.
