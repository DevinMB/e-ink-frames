#pragma once
/*
 * Direct SPI driver for the 7.3" E Ink Spectra 6 (GDEP073E01, 800x480) panel
 * on the Waveshare ESP32-S3-PhotoPainter 7.3" board (B0FWRJD8HZ).
 *
 * Verified PhotoPainter GPIO Pinout:
 *   SCK  = GPIO 10
 *   MOSI = GPIO 11
 *   CS   = GPIO 9
 *   DC   = GPIO 8
 *   RST  = GPIO 12
 *   BUSY = GPIO 13
 *   I2C  = SDA GPIO 47, SCL GPIO 48 (AXP2101 PMIC @ 0x34, IRQ GPIO 21)
 *   EPD_VCC = AXP2101 ALDO4 (3.3V)  [ALDO3 is Audio_VCC]
 *   Buttons = BOOT (GPIO 0), KEY (GPIO 4)
 *   LEDs    = GREEN (GPIO 42, active-low), RED (GPIO 45, active-low)
 */

#include <Arduino.h>
#include <FS.h>
#include <SPI.h>

namespace photopainter {

#ifdef BOARD_INKY_FEATHER_S2
// Adafruit ESP32-S2 Feather -> Pimoroni Inky Impression 7.3" Spectra 6 (PIM773 40-pin header):
//   SCK  (GPIO 36) -> Pin 23 (GPIO 11 / SCLK)
//   MOSI (GPIO 35) -> Pin 19 (GPIO 10 / MOSI)
//   D10  (GPIO 10) -> Pin 24 (GPIO 8  / CS0)
//   D9   (GPIO 9)  -> Pin 15 (GPIO 22 / DC)
//   D6   (GPIO 6)  -> Pin 13 (GPIO 27 / RST)
//   D5   (GPIO 5)  -> Pin 11 (GPIO 17 / BUSY)
//   3V             -> Pin 1 / 17 (3.3V)
//   GND            -> Pin 6 / 9  (GND)
constexpr int PIN_SCK  = 36;
constexpr int PIN_MOSI = 35;
constexpr int PIN_CS   = 10;
constexpr int PIN_DC   = 9;
constexpr int PIN_RST  = 6;
constexpr int PIN_BUSY = 5;

constexpr int PIN_I2C_SDA       = 3;
constexpr int PIN_I2C_SCL       = 4;
constexpr int PIN_I2C_POWER_PIN = 7;   // Feather S2 STEMMA/I2C & NeoPixel power rail
constexpr int PIN_NEOPIXEL_DATA = 33;  // Feather S2 onboard RGB NeoPixel
constexpr int PIN_NEOPIXEL_PWR  = 21;  // Feather S2 NeoPixel power enable (rev B/C)
constexpr int PIN_LED_BUILTIN   = 13;

constexpr int PIN_BTN_BOOT = 0;   // Built-in BOOT button on Feather S2
constexpr int PIN_BTN_KEY  = 11;  // Optional external next-photo button on D11
#else
constexpr int PIN_SCK  = 10;
constexpr int PIN_MOSI = 11;
constexpr int PIN_CS   = 9;
constexpr int PIN_DC   = 8;
constexpr int PIN_RST  = 12;
constexpr int PIN_BUSY = 13;

constexpr int PIN_I2C_SDA = 47;
constexpr int PIN_I2C_SCL = 48;
constexpr int PIN_PMU_IRQ = 21;

constexpr int PIN_BTN_BOOT = 0;  // Hold on boot for USB config / Force Sync
constexpr int PIN_BTN_KEY  = 4;  // Wake & advance to next cached photo

constexpr int PIN_LED_GREEN = 42;  // Active LOW
constexpr int PIN_LED_RED   = 45;  // Active LOW

// Onboard 4-bit SDIO microSD card pins on Waveshare PhotoPainter
constexpr int PIN_SD_CLK = 39;
constexpr int PIN_SD_CMD = 41;
constexpr int PIN_SD_D0  = 40;
constexpr int PIN_SD_D1  = 1;
constexpr int PIN_SD_D2  = 2;
constexpr int PIN_SD_D3  = 38;
#endif

constexpr size_t E6_WIDTH     = 800;
constexpr size_t E6_HEIGHT    = 480;
constexpr size_t E6_ROW_BYTES = E6_WIDTH / 2;              // 400 bytes per scanline
constexpr size_t E6_BIN_BYTES = (E6_WIDTH * E6_HEIGHT) / 2;  // 192,000 bytes (4-bit packed)

// Native 4-bit Spectra 6 (E6) pigment color codes
constexpr uint8_t E6_BLACK  = 0x0;
constexpr uint8_t E6_WHITE  = 0x1;
constexpr uint8_t E6_YELLOW = 0x2;
constexpr uint8_t E6_RED    = 0x3;
constexpr uint8_t E6_BLUE   = 0x5;
constexpr uint8_t E6_GREEN  = 0x6;

class Spectra6Display {
 public:
  void begin() {
    pinMode(PIN_CS, OUTPUT);
    pinMode(PIN_DC, OUTPUT);
    pinMode(PIN_RST, OUTPUT);
    pinMode(PIN_BUSY, INPUT);

    digitalWrite(PIN_CS, HIGH);
    digitalWrite(PIN_DC, HIGH);
    digitalWrite(PIN_RST, HIGH);

    spi_.begin(PIN_SCK, -1, PIN_MOSI, PIN_CS);
    spi_.beginTransaction(SPISettings(10000000, MSBFIRST, SPI_MODE0));
  }

  void endAndLowPowerPins() {
    spi_.endTransaction();
    spi_.end();
    digitalWrite(PIN_CS, LOW);
    digitalWrite(PIN_DC, LOW);
    digitalWrite(PIN_RST, LOW);
  }

  bool initPanel() {
    reset();
    if (!waitBusy(5000)) return false;

    // Official GDEP073E01 (7.3" Spectra 6 800x480) initialization sequence
    sendCmd(0xAA);  // CMDH
    sendData(0x49); sendData(0x55); sendData(0x20); sendData(0x08); sendData(0x09); sendData(0x18);

    sendCmd(0x01);  // PWR
    sendData(0x3F);

    sendCmd(0x00);  // PSR
    sendData(0x5F); sendData(0x69);

    sendCmd(0x03);  // POFS
    sendData(0x00); sendData(0x54); sendData(0x00); sendData(0x44);

    sendCmd(0x05);  // BTST1
    sendData(0x40); sendData(0x1F); sendData(0x1F); sendData(0x2C);

    sendCmd(0x06);  // BTST2
    sendData(0x6F); sendData(0x1F); sendData(0x17); sendData(0x49);

    sendCmd(0x08);  // BTST3
    sendData(0x6F); sendData(0x1F); sendData(0x1F); sendData(0x22);

    sendCmd(0x30);  // PLL
    sendData(0x08);

    sendCmd(0x50);  // CDI
    sendData(0x3F);

    sendCmd(0x60);  // TCON
    sendData(0x02); sendData(0x00);

    sendCmd(0x61);  // TRES (800 x 480)
    sendData(0x03); sendData(0x20);
    sendData(0x01); sendData(0xE0);

    sendCmd(0x84);  // T_VDCS
    sendData(0x01);

    sendCmd(0xE3);  // PWS
    sendData(0x2F);

    // Power on panel driver
    sendCmd(0x04);
    return waitBusy(5000);
  }

  // overlay (optional): a same-size .bin laid over the photo; nibble 0xF = see-through.
  // Used for the on-screen board note so it stays up whichever photo is showing.
  bool displayBinFile(File &file, bool rotate180 = false, bool showLowBat = false,
                      bool portrait = false, File *overlay = nullptr) {
    if (!file || file.size() < E6_BIN_BYTES) return false;
    if (overlay && (!*overlay || overlay->size() < E6_BIN_BYTES)) overlay = nullptr;
    if (!initPanel()) return false;

    sendCmd(0x10);  // Data Start Transmission (DTM)
    uint8_t rowBuf[E6_ROW_BYTES];
    uint8_t txBuf[E6_ROW_BYTES];
    uint8_t ovBuf[E6_ROW_BYTES];
    if (overlay) overlay->seek(0);
    digitalWrite(PIN_DC, HIGH);
    digitalWrite(PIN_CS, LOW);

    // Precompute file-coordinate bounding box for the LOW BAT badge
    constexpr int BADGE_W = 156;
    constexpr int BADGE_H = 42;
    constexpr int MARGIN  = 14;
    const int fyMin = MARGIN;
    const int fyMax = portrait ? (MARGIN + BADGE_W - 1) : (MARGIN + BADGE_H - 1);
    const int fxMin = portrait ? MARGIN : (static_cast<int>(E6_WIDTH) - MARGIN - BADGE_W);
    const int fxMax = portrait ? (MARGIN + BADGE_H - 1) : (static_cast<int>(E6_WIDTH) - MARGIN - 1);

    for (int outRow = 0; outRow < static_cast<int>(E6_HEIGHT); outRow++) {
      const int fy = rotate180 ? (static_cast<int>(E6_HEIGHT) - 1 - outRow) : outRow;
      if (rotate180) {
        file.seek(static_cast<size_t>(fy) * E6_ROW_BYTES);
      }
      if (file.read(rowBuf, E6_ROW_BYTES) != E6_ROW_BYTES) {
        digitalWrite(PIN_CS, HIGH);
        return false;
      }

      if (overlay) {
        if (rotate180) overlay->seek(static_cast<size_t>(fy) * E6_ROW_BYTES);
        if (overlay->read(ovBuf, E6_ROW_BYTES) == E6_ROW_BYTES) {
          for (size_t i = 0; i < E6_ROW_BYTES; i++) {
            const uint8_t ob = ovBuf[i];
            if (ob == 0xFF) continue;
            uint8_t b = rowBuf[i];
            if ((ob & 0xF0) != 0xF0) b = static_cast<uint8_t>((ob & 0xF0) | (b & 0x0F));
            if ((ob & 0x0F) != 0x0F) b = static_cast<uint8_t>((b & 0xF0) | (ob & 0x0F));
            rowBuf[i] = b;
          }
        } else {
          overlay = nullptr;  // short read: just show the photo
        }
      }

      if (showLowBat && fy >= fyMin && fy <= fyMax) {
        for (int fx = fxMin; fx <= fxMax; fx++) {
          uint8_t color = E6_BLACK;
          if (sampleLowBatBadge(fx, fy, portrait, color)) {
            uint8_t &slot = rowBuf[fx >> 1];
            if ((fx & 1) == 0) {
              slot = static_cast<uint8_t>((color << 4) | (slot & 0x0F));
            } else {
              slot = static_cast<uint8_t>((slot & 0xF0) | (color & 0x0F));
            }
          }
        }
      }

      if (!rotate180) {
        spi_.transferBytes(rowBuf, nullptr, E6_ROW_BYTES);
      } else {
        for (size_t i = 0; i < E6_ROW_BYTES; i++) {
          uint8_t b = rowBuf[E6_ROW_BYTES - 1 - i];
          txBuf[i] = static_cast<uint8_t>(((b & 0x0F) << 4) | ((b >> 4) & 0x0F));
        }
        spi_.transferBytes(txBuf, nullptr, E6_ROW_BYTES);
      }
    }

    digitalWrite(PIN_CS, HIGH);
    return refreshAndSleep();
  }

 private:
  SPIClass spi_{FSPI};

  // Renders a high-contrast 156x42 "LOW BAT" rectangle in the viewer's top-right corner.
  // Coordinates are evaluated in source .bin space so rotate180 automatically keeps it
  // right-side up in the viewer's top-right corner on inverted panel mounts.
  static bool sampleLowBatBadge(int fx, int fy, bool portrait, uint8_t &outColor) {
    constexpr int BADGE_W = 156;
    constexpr int BADGE_H = 42;
    constexpr int MARGIN  = 14;

    int bx, by;
    if (!portrait) {
      bx = fx - (static_cast<int>(E6_WIDTH) - MARGIN - BADGE_W);
      by = fy - MARGIN;
    } else {
      // Portrait images (480x800) are rotated 90 deg CCW into 800x480 by server:
      // (px, py) -> (fx = py, fy = 479 - px), so px = 479 - fy and py = fx.
      const int px = (static_cast<int>(E6_HEIGHT) - 1) - fy;
      const int py = fx;
      bx = px - (static_cast<int>(E6_HEIGHT) - MARGIN - BADGE_W);
      by = py - MARGIN;
    }

    if (bx < 0 || bx >= BADGE_W || by < 0 || by >= BADGE_H) return false;

    // 2px Black outer border + 2px White inner frame + Red fill + bold 3x White text
    if (bx < 2 || bx >= BADGE_W - 2 || by < 2 || by >= BADGE_H - 2) {
      outColor = E6_BLACK;
      return true;
    }
    if (bx < 4 || bx >= BADGE_W - 4 || by < 4 || by >= BADGE_H - 4) {
      outColor = E6_WHITE;
      return true;
    }

    // 5x7 bitmaps for "LOW BAT" scaled 3x (15x21 px per letter, 9px space, 4px gap)
    static constexpr uint8_t GLYPHS[7][7] = {
      {0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F},  // L
      {0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E},  // O
      {0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11},  // W
      {0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},  // (space)
      {0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E},  // B
      {0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11},  // A
      {0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04},  // T
    };
    static constexpr int CHAR_X[7] = {16, 35, 54, 73, 86, 105, 124};
    static constexpr int CHAR_W[7] = {15, 15, 15,  9, 15,  15,  15};
    constexpr int TEXT_Y0 = 10;
    constexpr int SCALE   = 3;

    if (by >= TEXT_Y0 && by < TEXT_Y0 + 7 * SCALE) {
      const int gy = (by - TEXT_Y0) / SCALE;
      for (int c = 0; c < 7; c++) {
        if (bx >= CHAR_X[c] && bx < CHAR_X[c] + CHAR_W[c]) {
          if (c != 3) {
            const int gx = (bx - CHAR_X[c]) / SCALE;
            if ((GLYPHS[c][gy] >> (4 - gx)) & 1) {
              outColor = E6_WHITE;
              return true;
            }
          }
          break;
        }
      }
    }

    outColor = E6_RED;
    return true;
  }

  void reset() {
    digitalWrite(PIN_RST, HIGH);
    delay(20);
    digitalWrite(PIN_RST, LOW);
    delay(5);
    digitalWrite(PIN_RST, HIGH);
    delay(20);
  }

  bool waitBusy(uint32_t timeoutMs) {
    uint32_t start = millis();
    while (digitalRead(PIN_BUSY) == LOW) {
      if (millis() - start > timeoutMs) return false;
      delay(10);
    }
    return true;
  }

  void sendCmd(uint8_t cmd) {
    digitalWrite(PIN_DC, LOW);
    digitalWrite(PIN_CS, LOW);
    spi_.transfer(cmd);
    digitalWrite(PIN_CS, HIGH);
  }

  void sendData(uint8_t data) {
    digitalWrite(PIN_DC, HIGH);
    digitalWrite(PIN_CS, LOW);
    spi_.transfer(data);
    digitalWrite(PIN_CS, HIGH);
  }

  static constexpr uint32_t REFRESH_TIMEOUT_MS = 120000;

  bool refreshAndSleep() {
    sendCmd(0x12);  // Display Refresh (DRF)
    sendData(0x00);
    delay(50);
    // A full Spectra 6 refresh takes ~29 s at room temperature and much longer when
    // cold. Never cut it short: powering off mid-waveform leaves pixels stuck partway
    // through the colour flash (e.g. a white note strip that lands blue).
    bool ok = waitBusy(REFRESH_TIMEOUT_MS);
    if (!ok) Serial.println("[display] Refresh still busy after timeout; powering off anyway");

    sendCmd(0x02);  // Power OFF
    sendData(0x00);
    waitBusy(5000);

    sendCmd(0x07);  // Deep Sleep
    sendData(0xA5);
    delay(20);
    return ok;
  }
};

}  // namespace photopainter
