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
 *   EPD_VCC = AXP2101 ALDO3 (3.3V)
 *   Buttons = BOOT (GPIO 0), KEY (GPIO 4)
 *   LEDs    = GREEN (GPIO 42, active-low), RED (GPIO 45, active-low)
 */

#include <Arduino.h>
#include <FS.h>
#include <SPI.h>

namespace photopainter {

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

constexpr size_t E6_WIDTH     = 800;
constexpr size_t E6_HEIGHT    = 480;
constexpr size_t E6_BIN_BYTES = (E6_WIDTH * E6_HEIGHT) / 2;  // 192,000 bytes (4-bit packed)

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

  bool displayBinFile(File &file, bool rotate180 = false) {
    if (!file || file.size() < E6_BIN_BYTES) return false;
    if (!initPanel()) return false;

    sendCmd(0x10);  // Data Start Transmission (DTM)
    uint8_t chunk[2048];
    digitalWrite(PIN_DC, HIGH);
    digitalWrite(PIN_CS, LOW);

    if (!rotate180) {
      size_t remaining = E6_BIN_BYTES;
      while (remaining > 0) {
        size_t toRead = remaining < sizeof(chunk) ? remaining : sizeof(chunk);
        size_t got = file.read(chunk, toRead);
        if (got == 0) break;
        spi_.transferBytes(chunk, nullptr, got);
        remaining -= got;
      }
      digitalWrite(PIN_CS, HIGH);
      if (remaining != 0) return false;
    } else {
      // Stream from end to start, reversing byte order & swapping 4-bit pixel nibbles
      size_t offset = E6_BIN_BYTES;
      uint8_t rev[2048];
      while (offset > 0) {
        size_t n = offset < sizeof(chunk) ? offset : sizeof(chunk);
        offset -= n;
        file.seek(offset);
        size_t got = file.read(chunk, n);
        if (got != n) {
          digitalWrite(PIN_CS, HIGH);
          return false;
        }
        for (size_t i = 0; i < n; i++) {
          uint8_t b = chunk[n - 1 - i];
          rev[i] = static_cast<uint8_t>(((b & 0x0F) << 4) | ((b >> 4) & 0x0F));
        }
        spi_.transferBytes(rev, nullptr, n);
      }
      digitalWrite(PIN_CS, HIGH);
    }

    return refreshAndSleep();
  }

 private:
  SPIClass spi_{FSPI};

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

  bool refreshAndSleep() {
    sendCmd(0x12);  // Display Refresh (DRF)
    sendData(0x00);
    delay(50);
    bool ok = waitBusy(35000);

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
