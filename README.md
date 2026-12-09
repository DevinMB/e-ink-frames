# Spectra 6 E-Ink Photo Frames (FrameHub)

Three battery-powered **7.3" E Ink Spectra 6** full-color photo frames built for parents — including an offline-first van-life frame — with 3D-printed ornate filigree magnetic enclosures, custom ESP32-S3 firmware, and a self-hosted **FrameHub** photo server deployed via Argus on Proxmox.

- **Project Page:** https://devinmb.github.io/e-ink-frames/
- **Hardware:** Waveshare ESP32-S3-PhotoPainter 7.3" Spectra 6 (16 MB Flash, 8 MB PSRAM, AXP2101 PMIC, 4-bit SDIO microSD, 800×480 6-color E Ink)

## What's Inside
- **[`server/`](server/README.md)** — Self-hosted FastAPI + SQLite web app (**FrameHub**):
  - Separate albums & Bearer-token feeds per parent frame (`Dad's Van`, `Mom's Frame`, `In-Laws' Frame`)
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
- **CI/CD & Security:** Argus Pipeline 4 GitHub Actions (`.github/workflows/ci.yml`: build → `pytest` inside image → `HEALTHCHECK` smoke test → Trivy CVE scan → GHCR push) + Dependabot auto-merge for minor/patch updates.

## Quick Start (Local)
```bash
docker compose -f server/docker-compose.yml up -d --build
```
Open `http://localhost:8088` (use `localhost` or HTTPS in Chrome/Edge for browser USB flashing).
