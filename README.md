# Spectra 6 E-Ink Photo Frames (FrameHub)

Three battery-powered **7.3" E Ink Spectra 6** full-color photo frames — including an offline-first travel/van-life frame — with 3D-printed ornate filigree magnetic enclosures, custom ESP32-S3 firmware, and a self-hosted **FrameHub** photo server.

- **Project Page:** https://devinmb.github.io/e-ink-frames/
- **Hardware:** Waveshare ESP32-S3-PhotoPainter 7.3" Spectra 6 (16 MB Flash, 8 MB PSRAM, AXP2101 PMIC, 4-bit SDIO microSD, 800×480 6-color E Ink)

## What's Inside
- **[`server-rs/`](server/README.md)** — Self-hosted Rust (Axum) + SQLite web app (**FrameHub**), with the web pages in `server/app/static/`:
  - Separate albums & Bearer-token feeds per frame (`Living Room`, `Travel Frame`, `Kitchen`, or any custom frames you add)
  - Single-photo interactive pan/zoom crop studio with live 6-color Floyd-Steinberg Spectra 6 preview + multi-photo batch uploader
  - Optional `ADMIN_PASSWORD` session login for public HTTPS deployment + Home Assistant low-battery webhook alerts
  - Built-in **Browser USB Flasher** (`esp-web-tools` + Web Serial JSON provisioning)
- **[`firmware/`](firmware/README.md)** — PlatformIO ESP32-S3 firmware (`v2.1.0`):
  - Full AXP2101 PMIC management (ALDO3 display rail, hardware fuel gauge, USB VBUS charging detection, ultra-low-power deep sleep)
  - Automatic 4-bit SDIO microSD cache (500+ photos) with seamless fallback to 16 MB internal LittleFS (~56 photos)
  - Multi-SSID Wi-Fi priority connect + Van-Life open-Wi-Fi opportunism (skips captive portals)
- **[`cad/`](cad/README.md)** — Parametric `manifold3d` + `shapely` Python CAD generator & watertight zero-support STLs:
  - Ornate baroque filigree front bezel (`filigree_front_bezel.stl`)
  - Magnetic core backplate with 6× 12×3 mm N52 magnet pockets & 6× silicone anti-slip recesses (`photopainter_magnetic_backplate.stl`)
  - Snap-in desk kickstand, optional stock wood-frame magnet adapter plate, and 15-minute tolerance test coupon
- **CI/CD & Security:** Automated GitHub Actions (`.github/workflows/ci.yml`: build and `cargo test` → self-test inside the image → `HEALTHCHECK` smoke test → Trivy CVE scan → GHCR push) + Dependabot updates.

## Privacy & Security
- **Private by default:** only people you give access to a frame can see its photos. Friends can send a photo but never see your album, and their photos wait for your OK.
- **Delete means delete:** deleting a photo removes its files from the server, not just from view.
- **No passwords stored:** sign-in is Google (OpenID Connect with PKCE). FrameHub never sees your password and receives only name, email, and profile picture.
- **Encrypted connections:** all traffic, from phones and from the frames, uses HTTPS (TLS).
- **Encrypted secrets:** saved Wi-Fi passwords are stored with AES-256-GCM.
- **Encrypted notifications:** phone alerts are end-to-end encrypted with the Web Push standard (aes128gcm).
- **Tamper-proof sign-ins:** sessions are signed with HMAC-SHA256 and expire after 30 days.

The same list is in the app at `/privacy`.

## Quick Start (Local)
```bash
docker build -t framehub .
docker run -d --name framehub -p 127.0.0.1:8088:8088 \
  -e ADMIN_PASSWORD='choose-a-long-password' \
  -v framehub-data:/data framehub
```
Open `http://localhost:8088` (use `localhost` or HTTPS in Chrome/Edge for browser USB flashing).

- **Always set `ADMIN_PASSWORD` or Google sign-in.** With neither, anyone who can reach the server is an admin.
- Restarting signs you out. To stay signed in, set `AUTH_SECRET` to a long random value from the start and keep it: it also protects saved Wi-Fi passwords.
- The password only works from the home network. For access from anywhere, set up Google sign-in and HTTPS.
