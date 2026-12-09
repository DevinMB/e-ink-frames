# Spectra 6 E-Ink Photo Frame Project

**Goal:** Build ~3 low-power, affordable E Ink Spectra 6 full-color photo frames that you can easily upload pictures to.

## Use Case & Requirements (Updated Dec 6, 2026)
- **Recipients:** Older parents (non-technical, needs to be zero-maintenance / dead simple for them).
- **Van-life parent:** One parent lives in a van and drives all over the country → **low-power battery operation is essential** (strongly favors ESP32-S3 deep sleep over Raspberry Pi).
- **Van internet:** Only has his phone for internet (no Starlink/router in the van).

### Connectivity & Sync Architecture Ideas (Especially for Van Life)
1. **Local MicroSD Offline Cache (Key Enabler):**
   - Store dozens/hundreds of pre-processed photos locally on a microSD card (supported natively on Waveshare PhotoPainter & reTerminal E1002, or via microSD module on XIAO EE04).
   - Even if offline for weeks/months, the frame wakes once a day (or on a schedule), rotates to the next photo from the SD card, and goes right back to deep sleep.
2. **USB-Charge Triggered Sync + Open Wi-Fi Opportunism:**
   - ESP32-S3 can detect USB charging (VBUS) and scan for `WIFI_AUTH_OPEN` networks, connect, verify real internet via HTTPS (TLS ensures safety on untrusted Wi-Fi), and pull a batch of new photos from a cloud/home endpoint.
   - **Caveat:** Most public open Wi-Fi (coffee shops, campgrounds, hotels) uses **captive portals** ("click to accept"), which blocks automated ESP32 connections. Great as a *bonus* opportunism feature, unreliable as the sole sync method.
3. **Multi-SSID Known List (Recommended Primary Sync):**
   - Pre-program multiple Wi-Fi credentials on the frame: his **phone hotspot**, **Devin's home Wi-Fi**, and any family/friends' Wi-Fi he visits.
   - Whenever he turns on his phone hotspot (or visits family) and taps a button—or plugs it in to charge—it auto-connects and batch-downloads all new photos to the SD card in ~10–20 seconds.
4. **Optional Cellular Fallback (LTE-M / NB-IoT):**
   - A compressed 800×480 6-color image is tiny (~50–150 KB). An IoT SIM + LTE-M module (e.g., SIM7080G or Blues Notecard) could pull new photos anywhere in the country with zero user effort, though it adds ~$25–$45 hardware + minimal data cost and complexity.

## Initial Research Summary (Dec 6, 2026)

### Display Technology: E Ink Spectra 6 (E6)
- 6 native pigment colors (black, white, red, yellow, blue, green) + dithering for print-like color saturation.
- Zero power to hold a static image; power only drawn during ~15–20s full refresh.
- Common sizes:
  - **4.0" (600×400):** ~$38 raw / ~$47 HAT+
  - **7.3" (800×480):** ~$45–$65 raw / ~$73–$88 HAT / ~$95–$115 complete framed ESP32-S3 kit (sweet spot for 5×7" print feel)
  - **13.3" (1600×1200):** ~$255/each (~$765 for 3, large wall poster size)

### Controller Trade-offs & Power Budget
- **ESP32-S3 (Winner):** Deep sleep draws ~10–50 µA (far lower than LiPo self-discharge), while giving built-in Wi-Fi, TLS/HTTPS, and 8MB PSRAM to buffer 800×480 color images. The real power draw is the 15–20s Spectra 6 refresh and brief Wi-Fi bursts — not MCU sleep. Expect **6–12+ months** per charge on a 2000–3000mAh LiPo (with daily refreshes).
  - *Why not lower-power MCUs (nRF52 / STM32)?* Saving a few microamps in sleep doesn't meaningfully extend battery life past LiPo self-discharge + display refresh cost, and they lack built-in Wi-Fi and enough RAM to decode/buffer color images without extra chips.
- **Raspberry Pi Zero 2 W:** Full Linux (~100–150 mA idle) → best only if wall-powered via USB for instant, always-on browser uploads via **InkyPi**.

### 4 Options Drafted (for 3 Frames)
1. **Cheapest DIY Battery (7.3") — ~$75/ea (~$225 for 3):**
   - Seeed 7.3" Spectra 6 raw display (~$45–$47): https://www.seeedstudio.com/7-3-inch-spectra-6-e-paper-display-800x480-p-5942.html
   - Seeed XIAO ePaper Display Board EE04 ESP32-S3 (~$10–$12): https://www.seeedstudio.com/XIAO-ePaper-Display-Board-EE04-p-6560.html
   - 3.7V LiPo (JST-PH 2.0) + 5×7" shadow box frame.
2. **Turnkey Framed Battery (7.3") — ~$100–$115/ea (~$300–$345 for 3):**
   - Waveshare ESP32-S3-PhotoPainter 7.3" solid wood frame: https://www.waveshare.com/esp32-s3-photopainter.htm (Amazon ASINs: B0FWRJD8HZ, B0G4RJSPJC)
   - OR Seeed Studio reTerminal E1002 ($109, built-in 2000mAh battery + enclosure): https://www.seeedstudio.com/reTerminal-E1002-p-6533.html
3. **Always-On Wall-Powered Instant Upload (7.3") — ~$115–$135/ea (~$345–$405 for 3):**
   - Waveshare 7.3" E6 HAT (~$73–$80) or Pimoroni Inky Impression 7.3" (~$88): https://shop.pimoroni.com/products/inky-impression
   - Raspberry Pi Zero 2 W ($15 MSRP; Amazon ASIN B09LH5SBPS) + microSD + USB power + **InkyPi** (https://github.com/fatihak/InkyPi).
4. **Compact Desk Trio (4.0") — ~$60–$70/ea (~$180–$210 for 3):**
   - Waveshare 4" Spectra 6 (https://www.waveshare.com/4inch-e-paper-hat-plus-e.html) + ESP32-S3 + LiPo.

### Key Open-Source Software
- **ESP32-S3:** `aitjcize/esp32-photoframe` (https://github.com/aitjcize/esp32-photoframe) — supports PhotoPainter, reTerminal E1002, and XIAO EE04 + companion web upload server + Immich/Google Photos/HA integration.
- **ESP32-S3 Standalone Portal:** `dandwhelan/esp32-spectra-e6-13inch` (https://github.com/dandwhelan/esp32-spectra-e6-13inch).
- **Raspberry Pi:** `fatihak/InkyPi` (https://github.com/fatihak/InkyPi).

## Open Decisions to Iterate On
- **Decided:** Battery-powered ESP32-S3, 7.3" Spectra 6, 3D-printed ornate filigree frame with recessed 12×3mm N52 magnets + silicone grip pads.
- **Decided:** Self-hosted photo server on Devin's server — handles web/phone upload, per-frame albums, and server-side 800×480 Spectra 6 cropping/dithering so the ESP32 just pulls ready-to-display images over HTTPS.
- **Next to decide:**
  - Upload UX on the server: standalone web upload page, Immich album sync, or both?
  - Exact storage on the DIY XIAO EE04 build: internal flash (~20–40 photos) vs. adding a tiny SPI microSD breakout (hundreds of photos for van life)?
