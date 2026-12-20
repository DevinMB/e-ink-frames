# FrameHub Roadmap

Product roadmap for scaling FrameHub from a 3-frame family build into a polished, multi-user, display-agnostic e-ink photo frame platform supporting 20+ frames.

---

## Phase 1 — Pre-Gift Hardware-Critical Foundation *(Completed)*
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

## Phase 3 — Display-Agnostic Engine, Flagship UI Polish, Mobile PWA & Circle-Segregated Social *(Completed)*
- [x] **3. Multi-Display Engine & Fortune-100 UI Polish**
  - Hardware-agnostic display profile registry (`spectra6_73`, `spectra6_133`, `spectra6_40`, `acep_73`, `mono_75`, `tricolor_75`) automatically adapting crop aspect ratio, color palette, dithering, live preview, and 4bpp/1bpp binary output per frame.
  - Visual & interaction redesign grounded in flagship product patterns across Sign-In, Left Rail & Gallery Canvas, Photo Studio, Board Notes Drawer, and 4-tab Admin Console.
- [x] **5. Installable Mobile PWA**
  - Web App Manifest (`/manifest.webmanifest`), custom app icons, and service worker (`/sw.js`) for full-screen install on iOS and Android ("Add to Home Screen").
  - Web Share Target integration (`/?shared_ready=1`) for 2-tap photo sharing straight from mobile photo libraries into the Crop Studio.
- [x] **6. Circle-Segregated Mutual Friends, On-Screen E-Ink Notes, Comment Threads & NSFW Tagging**
  - Fail-closed **Privacy Circles** (`Family`, `Friends`, custom admin-managed circles) + zero global user directory + non-enumerating friend requests + per-user **Social** off-switch so family and friends stay completely isolated.
  - Accepted friends within a shared Circle can post notes directly onto each other's frames (rendered as a bottom museum-placard caption bar on the e-ink display) and reply in threaded in-app comments.
  - Admin-only **NSFW (18+)** frame tagging with default blur-until-reveal shield in the gallery/sidebar and automatic exclusion from friend note frame lists.

---

## Phase 4 — Hardened Rust Backend & Security Architecture *(Completed)*
- [x] **Memory-Safe Rust Server (`server-rs/` — Axum + Tokio + Bundled SQLite WAL)**
  - Drop-in compatible with existing `/data/framehub.db`, AES-256-GCM Wi-Fi ciphertexts (`v1:` HKDF-SHA256), session cookies, and ESP32 firmware sync APIs.
  - Defense-in-depth hardening: strict CSP / HSTS / `X-Frame-Options: DENY` / `nosniff` / `Permissions-Policy` / COOP headers, CSRF `Origin` + `Sec-Fetch-Site` validation, per-IP sliding-window rate limiting & adoption-code/login brute-force lockout, image magic-byte validation, 40 MP decompression-bomb guard, full EXIF stripping, canonical path-traversal blocking, constant-time secret comparison, and minimal non-root Debian slim container with zero Python/OpenSSL runtime bloat.

---

## Phase 5 — Battery Intelligence & Power Modes *(In progress)*
- [ ] **1. Fleet battery health & alerts** (server only)
  - Per-frame drain rate while on battery (%/day), estimated days until empty, last charge, wake-ups per day.
  - "Acting unusual" flags: draining much faster than the fleet, sudden drops while asleep, low battery.
  - Phone notifications: low battery to the frame's owners; unusual-drain alerts to admins. One alert per issue, not a stream.
- [ ] **2. Power baseline telemetry** (firmware)
  - Each wake reports whether it's on USB power, why it woke (timer / KEY / plugged in), and how long it spent awake, on Wi-Fi, and redrawing the screen.
  - Lets us split the cost of a wake between Wi-Fi and the e-ink refresh from real use, not guesses.
- [ ] **3. Power modes without the jargon**
  - Plugged in: automatically "live" — checks in every few minutes so notes, "show next" and friend photos land almost immediately.
  - On battery: one slider, *Longest battery ↔ Most responsive*, that shows the consequence in plain words ("about 4 months per charge", "new photos within an hour"), estimated from real fleet data.
  - Depends on 2 for honest estimates.
