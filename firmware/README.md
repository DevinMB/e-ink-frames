# FrameHub ESP32-S3 Firmware — Waveshare ESP32-S3-PhotoPainter 7.3" (`B0FWRJD8HZ`)

Compiled, ready-to-flash ESP32-S3 firmware (`v2.0.0`) specifically built for the **Waveshare ESP32-S3-PhotoPainter 7.3" Spectra 6 (with Battery)** using its onboard **AXP2101 PMIC**, **16 MB Flash / 8 MB PSRAM**, and **7.3" GDEP073E01 Spectra 6 display**.

## How to Flash & Pair (No IDE Needed!)
1. Open FrameHub in **Chrome or Edge** at **`http://localhost:8088`** (or HTTPS).
2. Select a parent frame (`Dad's Van`, `Mom's Frame`, or `In-Laws' Frame`) and click **Flash via USB**.
3. Plug your Waveshare PhotoPainter into USB-C (hold **BOOT** if needed to enter bootloader) and click **1. Flash Firmware via USB**.
4. Enter your FrameHub URL and up to 3 Wi-Fi networks (Home Wi-Fi, Dad's Phone Hotspot, Family Wi-Fi), toggle **Van mode** (and **Flip 180°** if keeping the stock wood frame), and click **2. Connect & Save Config via USB**!

## Verified Hardware Map (`Waveshare ESP32-S3-PhotoPainter 7.3"`)
- **Spectra 6 SPI:** `SCK=10`, `MOSI=11`, `CS=9`, `DC=8`, `RST=12`, `BUSY=13`
- **AXP2101 PMIC (`0x34`):** `SDA=47`, `SCL=48`, `IRQ=21`; powers display via **ALDO3 (3.3V)**, reports real battery `%` + `mV` + USB VBUS charging detection, and shuts down all unused rails in deep sleep!
- **Buttons:** `KEY` (`GPIO 4`) wakes & advances photo; `BOOT` (`GPIO 0`) held on boot enters 3-minute USB provisioning mode.
- **LEDs (active-low):** Green (`GPIO 42`), Red (`GPIO 45`).

## Rebuilding Firmware (Optional)
```bash
cd /home/devin/Projects/e-ink-frames/firmware
uv run --with platformio pio run -e photopainter_73
cp .pio/build/photopainter_73/{bootloader,partitions,firmware}.bin ../server/app/firmware_dist/
cp ~/.platformio/packages/framework-arduinoespressif32/tools/partitions/boot_app0.bin ../server/app/firmware_dist/
```
