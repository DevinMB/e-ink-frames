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

## Phase 2 — Multi-User Google SSO, RBAC & 20-Frame Fleet Admin *(Next)*
- [ ] **1. Google SSO & Per-Frame Access Control**
  - Google OAuth 2.0 / OIDC sign-in (`GOOGLE_CLIENT_ID`, `GOOGLE_CLIENT_SECRET`, `ADMIN_EMAILS`) with signed `HttpOnly` session cookies (optional `ADMIN_PASSWORD` fallback for local development).
  - Invite-only & pending-approval access control so only authorized family/contributors can access assigned frames.
  - Role-based permissions:
    - **Admin:** Full fleet access, user & frame-assignment console, shared Wi-Fi presets, device tokens, USB flasher, OTA channel management, create/delete frames.
    - **Editor:** Upload, crop, caption, pin, and delete photos plus update safe settings (name, subtitle, refresh schedule, shuffle) strictly on assigned frames.
    - **Viewer:** Read-only album browsing on assigned frames.
  - **Admin Console & 20-Frame Fleet Dashboard:** Searchable/filterable frame directory, live fleet health grid (battery %, last check-in, low-battery flags, firmware version, storage budget).

---

## Phase 3 — Display-Agnostic Engine, Flagship UI Polish & Mobile PWA
- [ ] **3. Multi-Display Engine & Fortune-100 UI Polish**
  - Hardware-agnostic display profile registry (4.0" / 7.3" / 13.3" Spectra 6, ACeP 7-color, monochrome, tri-color) automatically adapting crop aspect ratio, color palette, dithering, live preview, and binary format per frame.
  - Full visual & interaction redesign grounded in Mobbin flagship product patterns across Sign-In, Fleet Dashboard, Photo Studio, Settings/Wi-Fi, USB Flasher, and Admin Console.
- [ ] **5. Installable Mobile PWA**
  - Web App Manifest, custom app icons, and service worker for full-screen install on iOS and Android ("Add to Home Screen").
  - Web Share Target integration for 2-tap photo sharing straight from mobile photo libraries.
