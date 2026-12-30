#pragma once
/*
 * Waveshare 7.09" e-Paper HAT+ (E): 1200x1600 Spectra 6, two controllers side by side,
 * driven by an Unexpected Maker FeatherS3[D].
 *
 * Every wire sits on the board's long (16-pin) side:
 *   3V3.2 -> VCC and PWR     (LDO2, switched by GPIO 39)
 *   GND   -> GND
 *   17    -> BUSY
 *   18    -> RST
 *   14    -> DC
 *   12    -> CS_S            (right half)
 *   6     -> CS_M            (left half)
 *   5     -> button to GND   (optional "next photo")
 *   SCK   -> SCLK
 *   MO    -> DIN
 *
 * The HAT's regulators pull a large surge when they switch on, enough to reset the ESP32 if
 * they share its 3.3 V. LDO2 is a second regulator fed straight from the battery/USB, and the
 * board gates it off by itself in deep sleep.
 */

#include <Arduino.h>
#include <FS.h>
#include <SPI.h>
#include <esp_heap_caps.h>
#include <initializer_list>
#include <memory>
#include <rom/miniz.h>

namespace photopainter {

constexpr int PIN_SCK  = 36;
constexpr int PIN_MOSI = 35;
constexpr int PIN_CS_M = 6;
constexpr int PIN_CS_S = 12;
constexpr int PIN_DC   = 14;
constexpr int PIN_RST  = 18;
constexpr int PIN_BUSY = 17;
constexpr int PIN_LDO2 = 39;  // active high; also feeds the RGB LED, which we leave dark

constexpr int PIN_I2C_SDA  = 8;
constexpr int PIN_I2C_SCL  = 9;
constexpr int PIN_VBUS     = 34;  // high while USB power is present (not a wake-capable pin)
constexpr int PIN_LED_BLUE = 13;

constexpr int PIN_BTN_BOOT = 0;
constexpr int PIN_BTN_KEY  = 5;

constexpr int E6_WIDTH        = 1200;
constexpr int E6_HEIGHT       = 1600;
constexpr size_t E6_ROW_BYTES = E6_WIDTH / 2;
constexpr size_t E6_BIN_BYTES = E6_ROW_BYTES * E6_HEIGHT;  // 960,000 bytes unpacked

constexpr uint8_t E6_BLACK = 0x0;
constexpr uint8_t E6_WHITE = 0x1;
constexpr uint8_t E6_RED   = 0x3;

struct PsramFree {
  void operator()(uint8_t *p) const { heap_caps_free(p); }
};
using PsramBuf = std::unique_ptr<uint8_t, PsramFree>;

inline PsramBuf psramAlloc(size_t n) {
  return PsramBuf(static_cast<uint8_t *>(heap_caps_malloc(n, MALLOC_CAP_SPIRAM)));
}

// Files are kept gzipped: about a third of the size, so far more photos fit and the radio is
// on for less time. Returns null unless the file unpacks to exactly one screen.
inline PsramBuf unpackScreen(File &file) {
  const size_t n = file.size();
  if (n < 20 || n > E6_BIN_BYTES + 4096) return nullptr;
  PsramBuf gz = psramAlloc(n);
  PsramBuf out = psramAlloc(E6_BIN_BYTES);
  std::unique_ptr<tinfl_decompressor> inf(new (std::nothrow) tinfl_decompressor);
  if (!gz || !out || !inf) {
    Serial.println("[display] Not enough memory to unpack the picture.");
    return nullptr;
  }
  file.seek(0);
  if (file.read(gz.get(), n) != n) return nullptr;

  // The server writes a bare 10-byte header (no name, no extras) and an 8-byte trailer.
  const uint8_t *z = gz.get();
  if (z[0] != 0x1F || z[1] != 0x8B || z[2] != 8 || z[3] != 0) return nullptr;
  size_t inLen = n - 18, outLen = E6_BIN_BYTES;
  tinfl_init(inf.get());
  const tinfl_status st = tinfl_decompress(inf.get(), z + 10, &inLen, out.get(), out.get(), &outLen,
                                           TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF);
  if (st != TINFL_STATUS_DONE || outLen != E6_BIN_BYTES) return nullptr;
  uint32_t want;
  memcpy(&want, z + n - 8, 4);
  if (static_cast<uint32_t>(mz_crc32(MZ_CRC32_INIT, out.get(), outLen)) != want) return nullptr;
  return out;
}

class Spectra6Display {
 public:
  void begin() {
    for (int p : {PIN_CS_M, PIN_CS_S, PIN_DC, PIN_RST}) pinMode(p, OUTPUT);
    pinMode(PIN_BUSY, INPUT_PULLDOWN);  // reads "busy" if the screen is missing or unpowered
    digitalWrite(PIN_CS_M, HIGH);
    digitalWrite(PIN_CS_S, HIGH);
    digitalWrite(PIN_DC, HIGH);
    spi_.begin(PIN_SCK, -1, PIN_MOSI, -1);
    pinMode(PIN_LED_BLUE, OUTPUT);  // begin() takes GPIO 13 as its default input; take it back
    spi_.beginTransaction(SPISettings(4000000, MSBFIRST, SPI_MODE0));
  }

  // Everything low, so nothing feeds the unpowered screen through its signal pins.
  void endAndLowPowerPins() {
    spi_.endTransaction();
    spi_.end();
    for (int p : {PIN_SCK, PIN_MOSI, PIN_CS_M, PIN_CS_S, PIN_DC, PIN_RST}) {
      pinMode(p, OUTPUT);
      digitalWrite(p, LOW);
    }
  }

  // overlay (optional): a same-size picture laid over the photo; nibble 0xF = see-through.
  // `fileOk` tells a damaged file (worth fetching again) from a screen problem.
  bool displayBinFile(File &file, bool rotate180, bool showLowBat, bool portrait, File *overlay, bool &fileOk) {
    PsramBuf img = unpackScreen(file);
    fileOk = static_cast<bool>(img);
    if (!img) return false;
    if (overlay && *overlay) {
      if (PsramBuf ov = unpackScreen(*overlay)) blend(img.get(), ov.get());
    }
    if (showLowBat) drawLowBat(img.get(), portrait);
    if (rotate180) turnAround(img.get());

    if (!initPanel()) return false;
    sendCmd(LEFT, 0x10);
    for (int y = 0; y < E6_HEIGHT; y++) sendBulk(LEFT, img.get() + y * E6_ROW_BYTES, E6_ROW_BYTES / 2);
    sendCmd(RIGHT, 0x10);
    for (int y = 0; y < E6_HEIGHT; y++) {
      sendBulk(RIGHT, img.get() + y * E6_ROW_BYTES + E6_ROW_BYTES / 2, E6_ROW_BYTES / 2);
    }
    return refreshAndPowerOff();
  }

 private:
  static constexpr int LEFT = 1, RIGHT = 2, BOTH = 3;
  static constexpr uint32_t REFRESH_TIMEOUT_MS = 180000;  // about 49 s when warm, longer when cold
  static constexpr uint32_t REFRESH_MIN_MS = 5000;
  SPIClass spi_{FSPI};

  static void blend(uint8_t *img, const uint8_t *ov) {
    for (size_t i = 0; i < E6_BIN_BYTES; i++) {
      const uint8_t o = ov[i];
      if (o == 0xFF) continue;
      if ((o & 0xF0) != 0xF0) img[i] = (o & 0xF0) | (img[i] & 0x0F);
      if ((o & 0x0F) != 0x0F) img[i] = (img[i] & 0xF0) | (o & 0x0F);
    }
  }

  static void turnAround(uint8_t *img) {
    auto swapNibbles = [](uint8_t b) { return static_cast<uint8_t>((b << 4) | (b >> 4)); };
    for (size_t a = 0, b = E6_BIN_BYTES - 1; a < b; a++, b--) {
      const uint8_t t = swapNibbles(img[a]);
      img[a] = swapNibbles(img[b]);
      img[b] = t;
    }
  }

  // Red "LOW BAT" badge in the viewer's top-right corner, about as big as on the 7.3".
  static void drawLowBat(uint8_t *img, bool portrait) {
    static constexpr uint8_t GLYPHS[7][7] = {
      {0x10, 0x10, 0x10, 0x10, 0x10, 0x10, 0x1F},  // L
      {0x0E, 0x11, 0x11, 0x11, 0x11, 0x11, 0x0E},  // O
      {0x11, 0x11, 0x11, 0x15, 0x15, 0x1B, 0x11},  // W
      {0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00},  // (space)
      {0x1E, 0x11, 0x11, 0x1E, 0x11, 0x11, 0x1E},  // B
      {0x0E, 0x11, 0x11, 0x1F, 0x11, 0x11, 0x11},  // A
      {0x1F, 0x04, 0x04, 0x04, 0x04, 0x04, 0x04},  // T
    };
    constexpr int S = 6, W = 7 * 6 * S + 42, H = 7 * S + 42, MARGIN = 30;
    const int viewW = portrait ? E6_WIDTH : E6_HEIGHT;
    for (int by = 0; by < H; by++) {
      for (int bx = 0; bx < W; bx++) {
        const int edge = min(min(bx, by), min(W - 1 - bx, H - 1 - by));
        uint8_t c = edge < 4 ? E6_BLACK : edge < 8 ? E6_WHITE : E6_RED;
        const int tx = bx - 24, ty = by - 21;
        if (tx >= 0 && ty >= 0 && ty < 7 * S && tx < 7 * 6 * S) {
          const int col = (tx / S) % 6;
          if (col < 5 && ((GLYPHS[tx / (6 * S)][ty / S] >> (4 - col)) & 1)) c = E6_WHITE;
        }
        const int vx = viewW - MARGIN - W + bx, vy = MARGIN + by;
        // Landscape pictures are stored turned: the viewer's top is the panel's right side.
        const int px = portrait ? vx : E6_WIDTH - 1 - vy;
        const int py = portrait ? vy : vx;
        uint8_t &slot = img[py * E6_ROW_BYTES + (px >> 1)];
        slot = (px & 1) ? ((slot & 0xF0) | c) : ((c << 4) | (slot & 0x0F));
      }
    }
  }

  void select(int who, bool on) {
    if (who & LEFT) digitalWrite(PIN_CS_M, on ? LOW : HIGH);
    if (who & RIGHT) digitalWrite(PIN_CS_S, on ? LOW : HIGH);
  }

  void sendByte(int who, bool isData, uint8_t v) {
    digitalWrite(PIN_DC, isData ? HIGH : LOW);
    select(who, true);
    spi_.transfer(v);
    select(who, false);
  }

  void sendCmd(int who, uint8_t cmd, std::initializer_list<uint8_t> data = {}) {
    sendByte(who, false, cmd);
    for (uint8_t v : data) sendByte(who, true, v);
  }

  // One byte per select, like the vendor's code and the bench tool that proved this panel.
  void sendBulk(int who, const uint8_t *p, size_t n) {
    digitalWrite(PIN_DC, HIGH);
    for (size_t i = 0; i < n; i++) {
      select(who, true);
      spi_.write(p[i]);
      select(who, false);
    }
  }

  bool waitReady(const char *step, uint32_t timeoutMs) {
    const uint32_t start = millis();
    while (digitalRead(PIN_BUSY) == LOW) {
      if (millis() - start > timeoutMs) {
        Serial.printf("[display] Screen still busy: %s\n", step);
        return false;
      }
      delay(10);
    }
    delay(10);
    return true;
  }

  bool initPanel() {
    digitalWrite(PIN_RST, HIGH);
    delay(20);
    digitalWrite(PIN_RST, LOW);
    delay(20);
    digitalWrite(PIN_RST, HIGH);
    delay(20);
    if (!waitReady("reset", 5000)) return false;

    sendCmd(LEFT, 0x74, {0x00, 0x0C, 0x0C, 0xD9, 0xDD, 0xDD, 0x15, 0x15, 0x55});
    sendCmd(BOTH, 0xF0, {0x49, 0x55, 0x13, 0x5D, 0x05, 0x10});
    sendCmd(BOTH, 0x00, {0xDF, 0x6B});
    sendCmd(BOTH, 0x50, {0x37});
    sendCmd(BOTH, 0x60, {0x03, 0x03});
    sendCmd(BOTH, 0x86, {0x10});
    sendCmd(BOTH, 0xE3, {0x22});
    sendCmd(BOTH, 0xE0, {0x01});
    sendCmd(BOTH, 0x61, {0x04, 0xB0, 0x03, 0x20});
    delay(5);
    if (!waitReady("setup", 5000)) return false;  // it ignores commands while busy here

    sendCmd(LEFT, 0x01, {0x0F, 0x00, 0x28, 0x2C, 0x28, 0x38});
    sendCmd(LEFT, 0xB6, {0x07});
    sendCmd(LEFT, 0x06, {0xE0, 0x20});
    sendCmd(LEFT, 0xB7, {0x01});
    sendCmd(LEFT, 0x05, {0xE0, 0x20});
    sendCmd(LEFT, 0xB0, {0x01});
    sendCmd(LEFT, 0xB1, {0x02});
    return true;
  }

  bool refreshAndPowerOff() {
    sendCmd(BOTH, 0x04);
    delay(100);
    if (!waitReady("power on", 10000)) return false;
    sendCmd(BOTH, 0x12);
    delay(30);
    sendByte(BOTH, true, 0x00);
    delay(100);
    const uint32_t start = millis();
    bool ok = waitReady("refresh", REFRESH_TIMEOUT_MS);
    if (ok && millis() - start < REFRESH_MIN_MS) {
      Serial.println("[display] Refresh ended too soon; nothing was drawn.");
      ok = false;
    }
    sendCmd(BOTH, 0x02, {0x01});
    delay(100);
    waitReady("power off", 10000);
    return ok;  // the caller cuts LDO2 next, so no deep-sleep command is needed
  }
};

}  // namespace photopainter
