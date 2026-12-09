# Spectra 6 E-Ink Photo Frames — Bill of Materials (3 Parent Frames)

**Current Direction:**
- **3 × 7.3" E Ink Spectra 6 battery-powered ESP32-S3 frames** (low power for months on a charge, ideal for older parents and van life).
- **Offline-first caching:** Store a batch of photos locally (microSD card or flash) so the van frame rotates fresh pictures offline for months, and syncs new photos whenever connected to a known Wi-Fi network (phone hotspot, family Wi-Fi, or optional USB-charge open Wi-Fi).

---

## Option 1 (Recommended for Parents): Turnkey Solid Wood Frame — ~$320–$365 total
Best gift presentation, zero soldering, built-in microSD slot, RTC, and battery management.

| Qty | Item | Est. Price (ea) | Subtotal | Notes / Link |
|---:|---|---:|---:|---|
| 3 | **Waveshare ESP32-S3-PhotoPainter 7.3" (With Battery)** | ~$100–$115 | ~$300–$345 | Solid wood frame, 7.3" Spectra 6 E6 screen, ESP32-S3, AXP2101 PMIC, PCF85063 RTC, onboard microSD slot. Make sure to pick the **"with Battery"** SKU (uses MX1.25 2-pin LiPo). [Waveshare](https://www.waveshare.com/esp32-s3-photopainter.htm) / Amazon ASINs: `B0FWRJD8HZ`, `B0G4RJSPJC` |
| 3 | **MicroSD Cards (16GB or 32GB, FAT32)** | ~$5–$6 | ~$15–$18 | Stores hundreds/thousands of cached photos for offline van-life rotation. |
| 3 | **USB-C Charging Cables** (optional if parents already have them) | ~$3–$5 | ~$0–$15 | Standard 5V USB-C for occasional recharges every few months. |

**Alternative Turnkey Enclosure:**
- **Seeed Studio reTerminal E1002** (~$109/ea, ~$327 for 3): Built-in 7.3" Spectra 6, ESP32-S3, 2000mAh battery, and microSD slot in a sleek modern plastic case ([Seeed](https://www.seeedstudio.com/reTerminal-E1002-p-6533.html)). Slightly less "traditional photo frame" look than the PhotoPainter's solid wood frame.

---

## Option 2 (Cheapest DIY): Raw Panel + XIAO EE04 + Shadow Box — ~$230–$275 total
Saves ~$90 across 3 frames, but requires assembling into shadow boxes (and adding a microSD module if you want more than ~20–40 cached photos in internal flash).

| Qty | Item | Est. Price (ea) | Subtotal | Notes / Link |
|---:|---|---:|---:|---|
| 3 | **Seeed 7.3" Spectra 6 Raw E-Paper Display (800×480)** | ~$45–$47 | ~$135–$141 | [Seeed Studio](https://www.seeedstudio.com/7-3-inch-spectra-6-e-paper-display-800x480-p-5942.html) |
| 3 | **Seeed XIAO ePaper Display Board EE04 (ESP32-S3 Plus)** | ~$10–$12 | ~$30–$36 | Includes JST-PH 2.0 battery port, USB-C charging, power switch, 3 buttons. *No onboard microSD slot.* [Seeed Studio](https://www.seeedstudio.com/XIAO-ePaper-Display-Board-EE04-p-6560.html) |
| 3 | **3.7V 2000–3000mAh LiPo Battery (JST-PH 2.0)** | ~$8–$10 | ~$24–$30 | Check polarity against EE04 JST-PH 2.0 header! |
| 3 | **5×7" Shadow Box Photo Frames** *(or 3D-printed custom enclosures)* | ~$10–$15 *(or ~$2 filament)* | ~$30–$45 *(or ~$6)* | Deep enough to hide EE04 + LiPo behind the display. 3D-printing drops the DIY total to **~$195–$215 for 3** (~$65–$70/ea) and allows custom magnetic/velcro van-mounting! |
| 3 | *(Optional)* **SPI MicroSD Breakout Module + 16–32GB microSD** | ~$7 | ~$21 | Only needed if internal flash (~20–40 photos) isn't enough offline storage for van life. |
| 1 pack | **12mm × 3mm N52 Neodymium Disc Magnets (20–30 pack)** + thin silicone grip dots | ~$10 | ~$10 | 4–6 magnets per frame recessed in the 3D-printed backplate + silicone dots to prevent vertical sliding on van walls/fridges. |

---

## Software / Hosting (Free / Self-Hosted)
- **Firmware:** `aitjcize/esp32-photoframe` (supports both Waveshare PhotoPainter and Seeed EE04 / reTerminal E1002) — or custom tweak for multi-SSID + USB-charge sync.
- **Photo Source:** Your Home Assistant / small self-hosted server (or Cloudflare R2 / Google Photos / Immich sync endpoint) that serves pre-dithered 800×480 images over HTTPS.
