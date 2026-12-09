# Final Shopping List — 3 × DIY 7.3" Spectra 6 E-Ink Photo Frames

> [!WARNING]
> **Important before ordering the raw Seeed display:** The raw $45 Seeed 7.3" Spectra 6 panel has a bare **50-pin ribbon** that requires a 50-pin driver board (like the Seeed EE04). Since EE04 is backordered at Seeed and out of stock at DigiKey, **don't buy the raw display alone** unless you have a 50-pin driver board — use one of the two fast-shipping US alternatives below instead!

---

## Ready-to-Buy Amazon Cart (Verified In Stock, Dec 6, 2026)

> **1-Click Add Everything to Your Signed-In Amazon Cart:**  
> [Add All 5 Items (7 units) to Amazon Cart](https://www.amazon.com/gp/aws/cart/add.html?ASIN.1=B0FWRJD8HZ&Quantity.1=3&ASIN.2=B0F4KQZ164&Quantity.2=1&ASIN.3=B073W1B3G1&Quantity.3=1&ASIN.4=B0D3VHXQH5&Quantity.4=1&ASIN.5=B0B88RFGY9&Quantity.5=1)

| Qty | Item | Live Amazon Price | Subtotal | Direct Link |
|---:|---|---:|---:|---|
| **3** | **Waveshare ESP32-S3-PhotoPainter 7.3" Spectra 6 (with Battery)** — All-in-one 7.3" Spectra 6 + ESP32-S3 + LiPo battery + PMIC + RTC + microSD + solid wood frame *(arrives before Christmas)* | $108.99 | $326.97 | [Amazon (`B0FWRJD8HZ`)](https://www.amazon.com/dp/B0FWRJD8HZ) |
| **1** | **30pcs 12mm × 3mm N52 Neodymium Disc Magnets** | $16.99 | $16.99 | [Amazon (`B0F4KQZ164`)](https://www.amazon.com/dp/B0F4KQZ164) |
| **1** | **300pcs Clear Silicone Adhesive Bumper Pads** (anti-slip for vertical van walls/fridges) | $8.99 | $8.99 | [Amazon (`B073W1B3G1`)](https://www.amazon.com/dp/B073W1B3G1) |
| **1** | **150pcs M2.5 Brass Heat-Set Inserts** *(for 3D-printed filigree frames)* | $8.98 | $8.98 | [Amazon (`B0D3VHXQH5`)](https://www.amazon.com/dp/B0D3VHXQH5) |
| **1** | **562pcs M2.5 Socket Head Cap Screws Assortment Kit** *(for 3D-printed filigree frames)* | $9.98 | $9.98 | [Amazon (`B0B88RFGY9`)](https://www.amazon.com/dp/B0B88RFGY9) |
| | **Estimated Amazon Subtotal** | | **~$371.91** | *(Drop M2.5 inserts + screws if keeping the wood frames to save ~$19)* |

> [!NOTE]
> **Firmware note for PhotoPainter (`B0FWRJD8HZ`):** Since PhotoPainter uses different SPI pins than the Seeed EE04 (and also has a built-in AXP2101 PMIC + RTC + microSD slot), just say the word after ordering and I'll add a `Waveshare PhotoPainter` build target right into our FrameHub USB Flasher!

---

## Fast-Shipping US Alternatives (Recommended While EE04 Is Backordered)

### Alternative A (Fast DIY + 3D-Printed Filigree Frame) — ~$90–$98/ea (~$270–$295 for 3)
Ships fast from **Amazon** + **Adafruit** (zero 50-pin ribbon headaches; 8-pin SPI cable plugs straight into the ESP32-S3!).
- **3 × Waveshare 7.3" e-Paper HAT (E) (Spectra 6, 800×480)** (~$73–$80/ea) — Includes BOTH the 7.3" Spectra 6 display AND the 50-pin driver HAT + 8-pin SPI cable:
  - [Amazon Search: Waveshare 7.3inch e-Paper HAT (E) Spectra 6](https://www.amazon.com/s?k=Waveshare+7.3inch+e-Paper+HAT+E+Spectra+6)
  - [Waveshare Official Product Page](https://www.waveshare.com/7.3inch-e-paper-hat-e.htm)
  - *(Adafruit screen alternative:)* [Pimoroni Inky Impression 7.3" Spectra 6 on Adafruit](https://www.adafruit.com/search?q=Inky+Impression+7.3+Spectra+6)
- **3 × ESP32-S3 Controller w/ Built-In LiPo Charger** (pick one):
  - **Best plug-and-play:** [Adafruit ESP32-S3 Feather 8MB Flash (PID 5323, $17.50)](https://www.adafruit.com/product/5323) — built-in USB-C LiPo charger, fuel gauge, standard JST-PH 2.0 polarity, fast NYC shipping!
  - **Budget option:** [Seeed XIAO ESP32S3 on Amazon](https://www.amazon.com/s?k=Seeed+Studio+XIAO+ESP32S3) (~$7–$10/ea)
- **Note:** Once you pick this board, I'll update the 6 GPIO pin numbers in our ESP32 firmware and recompile the browser USB flasher in ~10 seconds!

### Alternative B (All-in-One Amazon Board + Display) — ~$95–$115/ea (~$285–$345 for 3)
- **3 × Waveshare ESP32-S3-PhotoPainter 7.3" (with Battery)** — Includes the 7.3" Spectra 6 display, ESP32-S3, battery charger, RTC, microSD slot, and solid wood frame (you can keep the wood frames OR move the electronics into your 3D-printed filigree magnetic frames!):
  - [Amazon Direct Listing 1 (`B0FWRJD8HZ`)](https://www.amazon.com/dp/B0FWRJD8HZ)
  - [Amazon Direct Listing 2 (`B0G4RJSPJC`)](https://www.amazon.com/dp/B0G4RJSPJC)
  - [Amazon Search: Waveshare ESP32-S3-PhotoPainter 7.3](https://www.amazon.com/s?k=Waveshare+ESP32-S3-PhotoPainter+7.3)
  - [Waveshare Official Product Page](https://www.waveshare.com/esp32-s3-photopainter.htm)

---

## Original Plan: Seeed Raw Display + EE04 (Only If EE04 Comes Back In Stock)
**Estimated Total:** **~$205–$225** for all 3 frames (plus shipping & filament).

---

## Cart 1: Core Electronics (Fast US Distributors + Seeed Studio)
> [!TIP]
> **EE04 backordered at Seeed?** Grab the exact same board (**MPN `100075670`**, ~$9.90/ea) from **DigiKey** or **Mouser** for fast 2–3 day US shipping — zero firmware or 3D print changes needed!

| Qty | Item | Est. Price | Subtotal | Fast US Links / Notes |
|---:|---|---:|---:|---|
| **3** | **7.3" Spectra 6 Raw E-Paper Display (800×480, 50-pin FPC)** | ~$45–$47 | ~$135–$141 | [Seeed Studio](https://www.seeedstudio.com/7-3-inch-spectra-6-e-paper-display-800x480-p-5942.html) · Also check [DigiKey Search](https://www.digikey.com/en/products/result?keywords=seeed%20spectra%206%207.3) / [Mouser Search](https://www.mouser.com/c/?q=seeed+spectra+6+7.3) to combine US shipping. |
| **3** | **XIAO ePaper Display Board EE04** *(MPN: **`100075670`** · XIAO ESP32-S3 Plus, 16MB Flash)* | ~$9.90–$12 | ~$30–$36 | **Fast US Stock:** [DigiKey (`100075670`)](https://www.digikey.com/en/products/result?keywords=100075670) · [Mouser (`100075670`)](https://www.mouser.com/ProductDetail/Seeed-Studio/100075670) · [Seeed Studio](https://www.seeedstudio.com/XIAO-ePaper-Display-Board-EE04-p-6560.html) |

> [!IMPORTANT]
> **Assembly Gotcha #1 (Jumper):** Set the EE04's physical jumper cap to the **50-Pin** position for the 7.3" Spectra 6 display before powering on.

---

## Cart 2: Amazon / Electronics (Batteries, Magnets & Fasteners)

| Qty | Item | Est. Price | Subtotal | Links & Notes |
|---:|---|---:|---:|---|
| **3** | **3.7V 2000mAh LiPo Battery w/ JST-PH 2.0** | ~$8–$12 | ~$24–$36 | [Adafruit 2000mAh LiPo (PID 2011 — guaranteed Adafruit polarity!)](https://www.adafruit.com/product/2011) · [Amazon 2000mAh 103450 JST-PH 2.0](https://www.amazon.com/s?k=3.7V+2000mAh+103450+LiPo+JST+PH+2.0) |
| **1 pack** | **12mm × 3mm N52 Neodymium Disc Magnets** (20–30 pack) | ~$9–$11 | ~$10 | [Amazon 12×3mm N52 Disc Magnets](https://www.amazon.com/s?k=12mm+x+3mm+N52+neodymium+disc+magnets) — 4–6 per frame recessed in backplate. |
| **1 pack** | **Thin Adhesive Silicone Grip Dots** (10mm × 1mm) | ~$5–$7 | ~$6 | [Amazon Thin Silicone Rubber Bumpers 10mm](https://www.amazon.com/s?k=thin+silicone+adhesive+bumpers+10mm+1mm) — stops sliding on vertical van walls/fridges. |
| **1 pack** | **M2.5 × 8mm Screws + M2.5 Heat-Set Inserts** | ~$8 | ~$0–$8 | [Amazon M2.5 Heat-Set Inserts + Screws Kit](https://www.amazon.com/s?k=M2.5+heat+set+inserts+and+screws+kit) — 6 per frame. |
| **3** | **USB-C Charging Cables** *(optional)* | ~$3 | ~$0–$9 | Standard 5V USB-C cables for charging every 6–12 months. |

> [!CAUTION]
> **Assembly Gotcha #2 (Battery Polarity!):** Generic Amazon/AliExpress LiPo batteries frequently have **reversed JST-PH 2.0 polarity** compared to Seeed Studio boards! Before plugging in, verify the **Red (+)** wire matches the **`+`** silkscreen on the EE04 (closer to the outer edge of the board). If reversed, gently lift the plastic tab on the JST housing with a pin and swap the red and black pins.

---

## 3D Printing Supplies (Likely On Hand)
- **PLA or PETG Filament:**
  - **PETG** recommended for the **van-life frame** (a parked van in summer heat can warp PLA!).
  - **Silk Gold / Bronze / Wood-Fill / Matte PLA or PETG** for the ornate filigree front bezel.
- **Thin EVA craft foam or double-sided tape** (1–2mm) to gently cushion the back of the glass e-ink panel away from the battery/electronics.

---

## Quick Pre-Order Sanity Check
- [ ] Double-check Seeed Studio US warehouse availability vs. China shipping lead time (especially if targeting Christmas delivery!).
- [ ] Confirm LiPo pouch dimensions (`L × W × H`) when ordering so we plug exact battery dimensions into our 3D-printed enclosure CAD!
- [ ] Order **1 extra** 7.3" display or EE04 only if you want a spare (e-ink glass panels are thin and fragile during prototyping — optional!).
