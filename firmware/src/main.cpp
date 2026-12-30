/*
 * FrameHub ESP32-S3 Firmware for Waveshare ESP32-S3-PhotoPainter 7.3" (B0FWRJD8HZ)
 *
 * Features:
 *   - Full AXP2101 PMIC management (ALDO4 EPD_VCC rail, hardware fuel gauge, USB VBUS
 *     plug-in wake & charging monitor: Red LED charging, Green LED full, Off unplugged)
 *   - On-screen top-right "LOW BAT" badge when battery <= 20% (cleared immediately on USB plug-in)
 *   - Browser Web-Serial USB provisioning (zero recompiling per frame!)
 *   - Multi-SSID Wi-Fi priority list (Home Wi-Fi, Phone Hotspot, Family Wi-Fi)
 *   - Van-Life open Wi-Fi opportunism (automatically tries open Wi-Fi when charging
 *     or when saved networks are out of range; safely skips captive portals)
 *   - Offline-first 16MB LittleFS cache (~56 full-res Spectra 6 photos)
 *   - Optional 180-degree display rotation toggle (stock wood frame vs 3D-printed frame)
 */

#include <Arduino.h>
#include <ArduinoJson.h>
#include <HTTPClient.h>
#include <LittleFS.h>
#include <Preferences.h>
#if defined(BOARD_INKY_FEATHER_S2) || defined(BOARD_FEATHERS3D_709)
#define BOARD_IS_FEATHER  // no AXP2101 power chip and no SD card slot
#endif
#ifndef BOARD_IS_FEATHER
#include <SD_MMC.h>
#include <XPowersLib.h>
#endif
#include <Update.h>
#include <WiFi.h>
#include <WiFiClientSecure.h>
#include <Wire.h>
#include <algorithm>
#include <driver/rtc_io.h>
#include <esp_ota_ops.h>
#include <esp_sleep.h>
#include <mbedtls/sha256.h>
#include <time.h>
#include <vector>

#include "root_cas.h"
#ifdef BOARD_FEATHERS3D_709
#include "spectra6_709_epd.h"
#else
#include "spectra6_epd.h"
#endif

static constexpr const char *FW_VERSION = "2.4.9";
#ifdef BOARD_INKY_FEATHER_S2
static constexpr const char *BOARD_ID   = "inky-impression-73-feather-s2";
static constexpr size_t MAX_PHOTOS_LITTLEFS = 4;  // 4MB flash dual-OTA layout (~896KB LittleFS)
#elif defined(BOARD_FEATHERS3D_709)
static constexpr const char *BOARD_ID   = "waveshare-709-feathers3d";
static constexpr size_t MAX_PHOTOS_LITTLEFS = 36;  // gzipped, about 300 KB each in 12.5 MB
#else
static constexpr const char *BOARD_ID   = "waveshare-photopainter-73";
static constexpr size_t MAX_PHOTOS_LITTLEFS = 56;
#endif
static constexpr int MAX_WIFI_NETS = 5;
static constexpr int LOW_BATTERY_PCT = 20;
static constexpr int OTA_MIN_BATTERY_PCT = 40;
static constexpr size_t MAX_PHOTOS_SDCARD   = 500;

FS *photoFs = &LittleFS;
bool usingSdCard = false;
size_t maxCachedPhotos = MAX_PHOTOS_LITTLEFS;

struct WifiCred {
  String ssid;
  String pass;
};

struct FrameConfig {
  String serverUrl;
  String slug;
  String token;
  bool allowOpenWifi = false;
  bool rotate180 = false;  // Set true if keeping Waveshare's inverted stock wood frame mount
  bool portrait = false;
  int wifiVersion = 0;
  int refreshHours = 24;
  // Extra "anything new?" check-ins between photo changes. They redraw only when the
  // screen is out of date (a "show next" or a new note). 0 = off.
  int checkinMinutes = 0;      // on battery (the app's battery slider)
  int usbCheckinMinutes = 5;   // plugged in: "live"
  bool shuffle = true;
  String pinnedPhotoId;
  String pinToken;  // changes on every "show next", even for the same photo
  std::vector<WifiCred> wifiNets;
};

struct BatteryReading {
  int mv;
  int pct;
  bool usbCharging;
  bool isFull;
};

Preferences prefs;
FrameConfig cfg;
// Photo chosen during sync (after downloads) so telemetry reports what the screen is
// ABOUT to show; showNextCachedPhoto() then renders exactly this one.
String g_nextPhotoId;
// True while a sync is a check-in between photo changes: the screen keeps its photo
// unless a "show next" is waiting, so that's what telemetry must report.
static bool g_checkinOnly = false;
bool hasPendingPinnedPhoto();
bool isConfigured();
String pickNextPhotoId();
#ifndef BOARD_IS_FEATHER
XPowersAXP2101 pmu;
#endif
bool pmuOk = false;
photopainter::Spectra6Display display;

#ifdef BOARD_FEATHERS3D_709
// ---------- FeatherS3[D] HAL: blue LED, MAX17048 fuel gauge, USB sense, LDO2 for the screen ----------

// The RGB LED shares LDO2 with the screen, so status uses the blue LED: on while charging or
// in setup, off once full.
void setLeds(bool green, bool red) {
  pinMode(photopainter::PIN_LED_BLUE, OUTPUT);
  digitalWrite(photopainter::PIN_LED_BLUE, (red || (green && !isConfigured())) ? HIGH : LOW);
}

static bool gaugeRead16(uint8_t reg, uint16_t &out) {
  Wire.beginTransmission(0x36);
  Wire.write(reg);
  if (Wire.endTransmission(false) != 0) return false;
  if (Wire.requestFrom(static_cast<uint8_t>(0x36), static_cast<uint8_t>(2)) != 2) return false;
  const uint8_t msb = Wire.read();
  out = static_cast<uint16_t>(msb << 8) | static_cast<uint8_t>(Wire.read());
  return true;
}

void setEpdPower(bool on) {
  pinMode(photopainter::PIN_LDO2, OUTPUT);
  digitalWrite(photopainter::PIN_LDO2, on ? HIGH : LOW);
  if (on) delay(100);  // let the HAT's own regulators settle before reset/init
}

bool initPmu() {
  setEpdPower(false);
  pinMode(photopainter::PIN_VBUS, INPUT);
  Wire.begin(photopainter::PIN_I2C_SDA, photopainter::PIN_I2C_SCL, 100000);
  uint16_t ver = 0;
  for (int i = 0; i < 3; i++) {
    if (gaugeRead16(0x08, ver)) return true;
    delay(20);
  }
  Serial.println("[pmu] No answer from the battery gauge (is a battery plugged in?).");
  return false;
}

BatteryReading readBattery() {
  const bool usb = digitalRead(photopainter::PIN_VBUS) == HIGH;
  uint16_t rawV = 0, rawSoc = 0;
  // The gauge runs off the battery, so no answer means no battery: unknown, never 0%.
  if (!pmuOk || !gaugeRead16(0x02, rawV) || !gaugeRead16(0x04, rawSoc)) return {0, -1, usb, false};
  const int mv = static_cast<int>(static_cast<uint32_t>(rawV) * 78125UL / 1000000UL);
  if (mv < 2500) return {0, -1, usb, false};
  const int pct = min(static_cast<int>(rawSoc >> 8), 100);
  return {mv, pct, usb, usb && (pct >= 98 || mv >= 4170)};
}

bool isLowBattery(const BatteryReading &bat) {
  return !bat.usbCharging && bat.mv > 2500 && bat.pct <= LOW_BATTERY_PCT;
}

void preparePmuForDeepSleep() {
  setEpdPower(false);
}
#elif defined(BOARD_INKY_FEATHER_S2)
// ---------- Feather S2 HAL: Onboard NeoPixel LED + MAX17048 I2C Fuel Gauge ----------

void setLeds(bool green, bool red) {
  pinMode(photopainter::PIN_I2C_POWER_PIN, OUTPUT);
  digitalWrite(photopainter::PIN_I2C_POWER_PIN, HIGH);
  pinMode(photopainter::PIN_NEOPIXEL_PWR, OUTPUT);
  digitalWrite(photopainter::PIN_NEOPIXEL_PWR, (green || red) ? HIGH : LOW);
  if (green || red) {
    delay(2);
    neopixelWrite(photopainter::PIN_NEOPIXEL_DATA, red ? 28 : 0, green ? 28 : 0, 0);
  } else {
    neopixelWrite(photopainter::PIN_NEOPIXEL_DATA, 0, 0, 0);
  }
  pinMode(photopainter::PIN_LED_BUILTIN, OUTPUT);
  digitalWrite(photopainter::PIN_LED_BUILTIN, red ? HIGH : LOW);
}

static bool max17048Read16(uint8_t reg, uint16_t &out) {
  Wire.beginTransmission(0x36);
  Wire.write(reg);
  if (Wire.endTransmission(false) != 0) return false;
  if (Wire.requestFrom(static_cast<uint8_t>(0x36), static_cast<uint8_t>(2)) != 2) return false;
  uint8_t msb = Wire.read();
  uint8_t lsb = Wire.read();
  out = (static_cast<uint16_t>(msb) << 8) | lsb;
  return true;
}

bool initPmu() {
  pinMode(photopainter::PIN_I2C_POWER_PIN, OUTPUT);
  digitalWrite(photopainter::PIN_I2C_POWER_PIN, HIGH);
  delay(20);
  Wire.begin(photopainter::PIN_I2C_SDA, photopainter::PIN_I2C_SCL, 100000);
  uint16_t ver = 0;
  if (max17048Read16(0x08, ver)) {
    Serial.printf("[pmu] Feather S2 MAX17048 fuel gauge ready (ver=0x%04X).\n", ver);
    return true;
  }
  Serial.println("[pmu] MAX17048 not detected; continuing without battery telemetry.");
  return false;
}

void setEpdPower(bool on) {
  (void)on;  // PIM773 is powered directly from Feather 3V rail; panel deep-sleeps via CMD 0x07
}

BatteryReading readBattery() {
  if (!pmuOk) {
    bool usb = static_cast<bool>(Serial);
    return {0, 0, usb, false};
  }
  uint16_t rawV = 0, rawSoc = 0, rawRate = 0;
  if (!max17048Read16(0x02, rawV) || !max17048Read16(0x04, rawSoc)) {
    return {0, 0, static_cast<bool>(Serial), false};
  }
  // MAX17048 VCELL = 78.125 uV/LSB; SOC = 1/256 %/LSB; CRATE = signed 0.208 %/hr/LSB
  int mv = static_cast<int>((static_cast<uint32_t>(rawV) * 78125UL) / 1000000UL);
  int pct = constrain(static_cast<int>(rawSoc >> 8), 0, 100);
  int16_t crate = 0;
  if (max17048Read16(0x16, rawRate)) {
    crate = static_cast<int16_t>(rawRate);
  }
  bool usb = static_cast<bool>(Serial) || (crate > 2) || (mv >= 4180);
  bool full = usb && (pct >= 98 || mv >= 4170);
  return {mv, pct, usb, full};
}

bool isLowBattery(const BatteryReading &bat) {
  return !bat.usbCharging && bat.mv > 2500 && bat.pct <= LOW_BATTERY_PCT;
}

void preparePmuForDeepSleep() {
  setLeds(false, false);
  // Power down Feather S2 STEMMA/I2C/NeoPixel rail for ultra-low deep-sleep draw
  digitalWrite(photopainter::PIN_I2C_POWER_PIN, LOW);
}
#else
// ---------- Status LEDs (active-low on PhotoPainter) ----------

void setLeds(bool green, bool red) {
  pinMode(photopainter::PIN_LED_GREEN, OUTPUT);
  pinMode(photopainter::PIN_LED_RED, OUTPUT);
  digitalWrite(photopainter::PIN_LED_GREEN, green ? LOW : HIGH);
  digitalWrite(photopainter::PIN_LED_RED, red ? LOW : HIGH);
}

// ---------- AXP2101 PMIC Initialization, Telemetry & Ultra-Low-Power Sleep ----------

void recoverI2cBus() {
  pinMode(photopainter::PIN_I2C_SCL, OUTPUT_OPEN_DRAIN);
  pinMode(photopainter::PIN_I2C_SDA, OUTPUT_OPEN_DRAIN);
  digitalWrite(photopainter::PIN_I2C_SDA, HIGH);
  for (int i = 0; i < 9; i++) {
    digitalWrite(photopainter::PIN_I2C_SCL, LOW);
    delayMicroseconds(5);
    digitalWrite(photopainter::PIN_I2C_SCL, HIGH);
    delayMicroseconds(5);
  }
  // STOP condition
  digitalWrite(photopainter::PIN_I2C_SDA, LOW);
  delayMicroseconds(5);
  digitalWrite(photopainter::PIN_I2C_SCL, HIGH);
  delayMicroseconds(5);
  digitalWrite(photopainter::PIN_I2C_SDA, HIGH);
  delayMicroseconds(5);
}

bool initPmu() {
  // Pulse AXP2101 IRQ pin low >16ms to wake PMIC I2C after deep sleep
  pinMode(photopainter::PIN_PMU_IRQ, OUTPUT);
  digitalWrite(photopainter::PIN_PMU_IRQ, LOW);
  delay(100);
  digitalWrite(photopainter::PIN_PMU_IRQ, HIGH);
  delay(200);
  pinMode(photopainter::PIN_PMU_IRQ, INPUT);

  // The AXP2101 shares ESP_I2C with the RTC, SHTC3 and the ES8311/ES7210 audio codecs.
  // Retry with bus recovery: a single failed probe used to leave the frame with no
  // EPD_VCC, no USB detection and a phantom 0% battery for the whole wake.
  bool found = false;
  for (int attempt = 1; attempt <= 5 && !found; attempt++) {
    recoverI2cBus();
    Wire.begin(photopainter::PIN_I2C_SDA, photopainter::PIN_I2C_SCL, 100000);
    found = pmu.begin(Wire, AXP2101_SLAVE_ADDRESS, photopainter::PIN_I2C_SDA, photopainter::PIN_I2C_SCL);
    if (!found) {
      Serial.printf("[pmu] AXP2101 probe %d/5 failed, retrying...\n", attempt);
      Wire.end();
      delay(60 * attempt);
    }
  }
  if (!found) {
    Serial.println("[pmu] AXP2101 init failed after 5 attempts!");
    // Diagnostics: idle line levels + which I2C devices still answer.
    Wire.end();
    pinMode(photopainter::PIN_I2C_SDA, INPUT);
    pinMode(photopainter::PIN_I2C_SCL, INPUT);
    delay(2);
    Serial.printf("[pmu] idle levels SDA=%d SCL=%d\n", digitalRead(photopainter::PIN_I2C_SDA),
                  digitalRead(photopainter::PIN_I2C_SCL));
    Wire.begin(photopainter::PIN_I2C_SDA, photopainter::PIN_I2C_SCL, 100000);
    String seen;
    for (uint8_t a = 0x08; a < 0x78; a++) {
      Wire.beginTransmission(a);
      if (Wire.endTransmission() == 0) seen += String(" 0x") + String(a, HEX);
    }
    Serial.printf("[pmu] i2c scan:%s\n", seen.length() ? seen.c_str() : " (none)");
    return false;
  }

  pmu.disableTSPinMeasure();
  pmu.enableWakeup();
  pmu.wakeupControl(XPOWERS_AXP2101_WAKEUP_PWROK_TO_LOW, false);
  pmu.setPowerKeyPressOffTime(XPOWERS_POWEROFF_4S);
  pmu.setPowerKeyPressOnTime(XPOWERS_POWERON_128MS);
  pmu.setChargingLedMode(XPOWERS_CHG_LED_OFF);
  pmu.setChargeTargetVoltage(XPOWERS_AXP2101_CHG_VOL_4V2);
  pmu.setVbusCurrentLimit(XPOWERS_AXP2101_VBUS_CUR_LIM_500MA);
  pmu.setChargerConstantCurr(XPOWERS_AXP2101_CHG_CUR_500MA);
  pmu.setPrechargeCurr(XPOWERS_AXP2101_PRECHARGE_50MA);
  pmu.setChargerTerminationCurr(XPOWERS_AXP2101_CHG_ITERM_25MA);
  pmu.setSysPowerDownVoltage(2900);

  // Enable RTC coin/backup battery trickle charge + core 3.3V rails
  pmu.setButtonBatteryChargeVoltage(3300);
  pmu.enableButtonBatteryCharge();
  pmu.setDC1Voltage(3300);
  // Rail map per Waveshare ESP32-S3-PhotoPainter schematic:
  //   ALDO3 = Audio_VCC (ES8311 + ES7210 codecs). FrameHub doesn't use audio, but both
  //           codecs hang on the shared ESP_I2C bus: unpowered, they clamp SDA/SCL and
  //           the AXP2101 stops answering. Keep ALDO3 on at all times (incl. deep sleep).
  //   ALDO4 = EPD_VCC   (panel logic + high-voltage booster feed)
  // The AXP2101 stays powered through ESP32 deep sleep, so rail state persists:
  // EPD_VCC MUST be explicitly re-enabled on every wake (see setEpdPower). If it
  // stays off, the panel is parasitically fed through its SPI pins and renders
  // badly wrong colors (e.g. white snow drawn blue).
  pmu.setALDO3Voltage(3300);
  pmu.enableALDO3();
  pmu.setALDO4Voltage(3300);
  pmu.enableBattVoltageMeasure();
  pmu.enableBattDetection();

  // Rails with nothing attached on this board stay powered down
  pmu.disableDC2();
  pmu.disableDC3();
  pmu.disableDC4();
  pmu.disableDC5();
  pmu.disableALDO1();
  pmu.disableALDO2();
  pmu.disableBLDO1();
  pmu.disableBLDO2();
  pmu.disableCPUSLDO();
  pmu.disableDLDO1();
  pmu.disableDLDO2();

  Serial.println("[pmu] AXP2101 initialized cleanly.");
  return true;
}

void setEpdPower(bool on) {
  if (!pmuOk) return;
  if (on) {
    pmu.setALDO4Voltage(3300);
    pmu.enableALDO4();
    delay(50);  // let EPD_VCC and the panel booster input settle before reset/init
  } else {
    pmu.disableALDO4();
  }
}

BatteryReading readBattery() {
  if (!pmuOk) return {0, 0, false, false};
  // Battery ADC + gauge are disabled before deep sleep and re-enabled in initPmu();
  // the first conversions after that read 0 mV. Wait (bounded) for a real sample so
  // we never report a phantom 0% battery.
  int mv = static_cast<int>(pmu.getBattVoltage());
  for (int i = 0; i < 20 && mv < 2500 && pmu.isBatteryConnect(); i++) {
    delay(25);
    mv = static_cast<int>(pmu.getBattVoltage());
  }
  if (mv < 2500) {
    // Still no valid sample (or no battery): report unknown rather than 0%.
    return {0, -1, pmu.isVbusIn(), false};
  }
  int pct = static_cast<int>(pmu.getBatteryPercent());
  if (pct < 0 || pct > 100) {
    pct = constrain(map(mv, 3300, 4180, 0, 100), 0, 100);
  }
  bool usb = pmu.isVbusIn();
  bool full = false;
  if (usb) {
    auto st = pmu.getChargerStatus();
    full = (st == XPOWERS_AXP2101_CHG_DONE_STATE) ||
           (!pmu.isCharging() && (pct >= 98 || mv >= 4150));
  }
  return {mv, pct, usb, full};
}

bool isLowBattery(const BatteryReading &bat) {
  return !bat.usbCharging && bat.mv > 2500 && bat.pct <= LOW_BATTERY_PCT;
}

void preparePmuForDeepSleep() {
  if (!pmuOk) return;
  pmu.disableIRQ(XPOWERS_AXP2101_ALL_IRQ);
  pmu.clearIrqStatus();
  // Arm VBUS_INSERT_IRQ so plugging in USB-C pulls PIN_PMU_IRQ (GPIO 21) LOW to wake ESP32
  pmu.enableIRQ(XPOWERS_AXP2101_VBUS_INSERT_IRQ);
  pmu.disableBattVoltageMeasure();
  pmu.disableBattDetection();

  pmu.disableDC2();
  pmu.disableDC3();
  pmu.disableDC4();
  pmu.disableDC5();
  pmu.disableALDO1();
  pmu.disableALDO2();
  // ALDO3 (Audio_VCC) deliberately stays ON: see initPmu() - it keeps the shared I2C
  // bus healthy so the AXP2101 answers reliably on the next wake.
  pmu.disableALDO4();
  pmu.disableBLDO1();
  pmu.disableBLDO2();
  pmu.disableCPUSLDO();
  pmu.disableDLDO1();
  pmu.disableDLDO2();
}
#endif

// ---------- NVS Config Persistence ----------

void loadConfig() {
  prefs.begin("framehub", true);
  cfg.serverUrl = prefs.getString("server_url", "");
  cfg.slug = prefs.getString("slug", "");
  cfg.token = prefs.getString("token", "");
  cfg.allowOpenWifi = prefs.getBool("open_wifi", false);
  cfg.rotate180 = prefs.getBool("rot180", false);
  cfg.portrait = prefs.getBool("portrait", false);
  cfg.wifiVersion = prefs.getInt("wifi_ver", 0);
  cfg.refreshHours = prefs.getInt("refresh_h", 24);
  cfg.checkinMinutes = prefs.getInt("chk_m", 0);
  cfg.usbCheckinMinutes = prefs.getInt("usbchk_m", 5);
  cfg.shuffle = prefs.getBool("shuffle", true);
  cfg.pinnedPhotoId = prefs.getString("pinned_id", "");
  cfg.pinToken = prefs.getString("pin_tok", "");

  cfg.wifiNets.clear();
  for (int i = 0; i < MAX_WIFI_NETS; i++) {
    String sKey = "ssid_" + String(i);
    if (!prefs.isKey(sKey.c_str())) continue;
    String s = prefs.getString(sKey.c_str(), "");
    if (s.length() > 0) {
      String pKey = "pass_" + String(i);
      cfg.wifiNets.push_back({s, prefs.isKey(pKey.c_str()) ? prefs.getString(pKey.c_str(), "") : ""});
    }
  }
  prefs.end();
}

void saveConfig() {
  prefs.begin("framehub", false);
  prefs.putString("server_url", cfg.serverUrl);
  prefs.putString("slug", cfg.slug);
  prefs.putString("token", cfg.token);
  prefs.putBool("open_wifi", cfg.allowOpenWifi);
  prefs.putBool("rot180", cfg.rotate180);
  prefs.putBool("portrait", cfg.portrait);
  prefs.putInt("wifi_ver", cfg.wifiVersion);
  prefs.putInt("refresh_h", cfg.refreshHours);
  prefs.putInt("chk_m", cfg.checkinMinutes);
  prefs.putInt("usbchk_m", cfg.usbCheckinMinutes);
  prefs.putBool("shuffle", cfg.shuffle);
  prefs.putString("pinned_id", cfg.pinnedPhotoId);
  prefs.putString("pin_tok", cfg.pinToken);

  for (int i = 0; i < MAX_WIFI_NETS; i++) {
    String sKey = "ssid_" + String(i);
    String pKey = "pass_" + String(i);
    if (i < static_cast<int>(cfg.wifiNets.size())) {
      prefs.putString(sKey.c_str(), cfg.wifiNets[i].ssid);
      prefs.putString(pKey.c_str(), cfg.wifiNets[i].pass);
    } else {
      if (prefs.isKey(sKey.c_str())) prefs.remove(sKey.c_str());
      if (prefs.isKey(pKey.c_str())) prefs.remove(pKey.c_str());
    }
  }
  prefs.end();
}

// Replace the saved Wi-Fi list. A blank password for a network that is already saved
// keeps its existing password, so nobody has to retype a password the frame already
// knows (the app lists saved network names but never sees the passwords).
void applyWifiList(JsonArray incoming) {
  std::vector<WifiCred> previous = cfg.wifiNets;
  cfg.wifiNets.clear();
  for (JsonObject n : incoming) {
    if (cfg.wifiNets.size() >= MAX_WIFI_NETS) break;
    String s = String(n["ssid"] | "");
    String p = String(n["pass"] | "");
    if (s.length() == 0) continue;
    bool dup = false;
    for (const auto &c : cfg.wifiNets) dup = dup || c.ssid == s;
    if (dup) continue;
    if (p.length() == 0) {
      for (const auto &old : previous) {
        if (old.ssid == s) { p = old.pass; break; }
      }
    }
    cfg.wifiNets.push_back({s, p});
  }
}

// Saved network names only (never passwords), for the app.
void addSavedSsids(JsonDocument &doc, const char *key) {
  JsonArray arr = doc[key].to<JsonArray>();
  for (const auto &c : cfg.wifiNets) arr.add(c.ssid);
}

bool isConfigured() {
  return cfg.serverUrl.length() > 0 && cfg.slug.length() > 0 && cfg.token.length() > 0;
}

// ---------- Local Photo Storage (MicroSD SDIO if present, else 16MB LittleFS) ----------

void initPhotoStorage() {
#ifndef BOARD_IS_FEATHER
  // Try 4-bit SDIO microSD card first (gives 500+ offline cached photos for van life!)
  SD_MMC.setPins(
      photopainter::PIN_SD_CLK,
      photopainter::PIN_SD_CMD,
      photopainter::PIN_SD_D0,
      photopainter::PIN_SD_D1,
      photopainter::PIN_SD_D2,
      photopainter::PIN_SD_D3);
  if (SD_MMC.begin("/sdcard", false, false, SDMMC_FREQ_DEFAULT)) {
    if (SD_MMC.cardType() != CARD_NONE) {
      photoFs = &SD_MMC;
      usingSdCard = true;
      maxCachedPhotos = MAX_PHOTOS_SDCARD;
      if (!photoFs->exists("/photos")) photoFs->mkdir("/photos");
      Serial.println("[fs] Mounted 4-bit SDIO microSD card (/photos).");
      return;
    }
    SD_MMC.end();
  }
#endif

  // Internal LittleFS photo cache (56 photos on 16MB PhotoPainter, 4 photos on 4MB Feather S2)
  if (!LittleFS.begin(true)) {
    Serial.println("[fs] LittleFS mount failed!");
  }
  photoFs = &LittleFS;
  usingSdCard = false;
  maxCachedPhotos = MAX_PHOTOS_LITTLEFS;
  if (!photoFs->exists("/photos")) photoFs->mkdir("/photos");
  Serial.println("[fs] Using internal LittleFS (/photos).");
}

std::vector<String> listCachedPhotoIds() {
  std::vector<String> ids;
  File dir = photoFs->open("/photos");
  if (!dir || !dir.isDirectory()) return ids;
  File entry = dir.openNextFile();
  while (entry) {
    if (!entry.isDirectory()) {
      String name = String(entry.name());
      int slash = name.lastIndexOf('/');
      if (slash >= 0) name = name.substring(slash + 1);
#ifdef BOARD_FEATHERS3D_709
      if (name.endsWith(".bin") && entry.size() > 0) {  // gzipped, so sizes vary
#else
      if (name.endsWith(".bin") && entry.size() == photopainter::E6_BIN_BYTES) {
#endif
        ids.push_back(name.substring(0, name.length() - 4));
      }
    }
    entry = dir.openNextFile();
  }
  return ids;
}

String photoPath(const String &id) {
  return "/photos/" + id + ".bin";
}

// Each cached .bin has a tiny ".sha" sidecar holding the server's SHA-256 for that
// render. When a photo is edited or re-rendered server-side its id stays the same but
// its hash changes, so comparing sidecars is how edits actually reach the frame.
String photoShaPath(const String &id) {
  return "/photos/" + id + ".sha";
}

String readCachedSha(const String &id) {
  if (!photoFs->exists(photoShaPath(id))) return "";
  File f = photoFs->open(photoShaPath(id), FILE_READ);
  if (!f) return "";
  String sha = f.readString();
  f.close();
  sha.trim();
  return sha;
}

void writeCachedSha(const String &id, const String &sha) {
  if (sha.isEmpty()) return;
  File f = photoFs->open(photoShaPath(id), FILE_WRITE);
  if (!f) return;
  f.print(sha);
  f.close();
}

// ---------- TLS Clock Sync, Multi-SSID & Captive-Portal-Safe Open Wi-Fi ----------

void ensureSystemClockForTls() {
  if (!cfg.serverUrl.startsWith("https://")) return;
  time_t now = time(nullptr);
  if (now >= 1700000000) return;  // RTC already holds valid epoch time across deep sleep
  configTime(0, 0, "time.cloudflare.com", "pool.ntp.org");
  uint32_t start = millis();
  while (time(nullptr) < 1700000000 && (millis() - start) < 4000) {
    delay(150);
  }
  Serial.printf("[tls] Clock synced epoch=%ld\n", static_cast<long>(time(nullptr)));
}

void beginHttp(HTTPClient &http, WiFiClient &plainClient, WiFiClientSecure &tlsClient, const String &url) {
  if (url.startsWith("https://")) {
    ensureSystemClockForTls();
    tlsClient.setCACert(FRAMEHUB_ROOT_CAS);
    http.begin(tlsClient, url);
  } else {
    http.begin(plainClient, url);
  }
  http.setTimeout(15000);
  http.addHeader("Authorization", "Bearer " + cfg.token);
}

bool probeServerHealth() {
  String url = cfg.serverUrl;
  while (url.endsWith("/")) url.remove(url.length() - 1);
  url += "/health";

  WiFiClient plainClient;
  WiFiClientSecure tlsClient;
  HTTPClient http;
  beginHttp(http, plainClient, tlsClient, url);
  http.setTimeout(6000);
  int code = http.GET();
  String body = (code == 200) ? http.getString() : "";
  http.end();
  bool ok = (code == 200 && body.indexOf("\"ok\"") >= 0);
  Serial.printf("[wifi] Health probe HTTP %d -> %s\n", code, ok ? "verified" : "captive/blocked");
  return ok;
}

bool connectToNetwork(const String &ssid, const String &pass, uint32_t timeoutMs = 10000) {
  Serial.printf("[wifi] Trying '%s'...\n", ssid.c_str());
  WiFi.disconnect(true);
  delay(80);
  if (pass.length() > 0) {
    WiFi.begin(ssid.c_str(), pass.c_str());
  } else {
    WiFi.begin(ssid.c_str());
  }
  uint32_t start = millis();
  while (WiFi.status() != WL_CONNECTED && (millis() - start) < timeoutMs) {
    delay(200);
  }
  if (WiFi.status() == WL_CONNECTED) {
    Serial.printf("[wifi] Connected to '%s' (IP %s, RSSI %d)\n",
                  ssid.c_str(), WiFi.localIP().toString().c_str(), WiFi.RSSI());
    return true;
  }
  Serial.printf("[wifi] Failed '%s' (status=%d)\n", ssid.c_str(), static_cast<int>(WiFi.status()));
  return false;
}

bool connectWifi(bool usbCharging) {
  WiFi.mode(WIFI_STA);
  WiFi.setAutoReconnect(false);

  int found = WiFi.scanNetworks(false, false);
  if (found <= 0) {
    Serial.println("[wifi] No networks found.");
    return false;
  }

  // 1. Priority pass: saved known networks in configured priority order
  for (const auto &cred : cfg.wifiNets) {
    for (int i = 0; i < found; i++) {
      if (WiFi.SSID(i) == cred.ssid) {
        if (connectToNetwork(cred.ssid, cred.pass, 11000)) {
          WiFi.scanDelete();
          return true;
        }
        break;
      }
    }
  }

  // 2. Van-life opportunism: try strongest open Wi-Fi networks & skip captive portals via verified HTTPS probe
  // Only with an https server: on an open network everything else would travel in the clear.
  if (cfg.allowOpenWifi && cfg.serverUrl.startsWith("https://")) {
    Serial.printf("[wifi] Trying open Wi-Fi (usbCharging=%s)...\n", usbCharging ? "yes" : "no");
    std::vector<int> openIdx;
    for (int i = 0; i < found; i++) {
      if (WiFi.encryptionType(i) == WIFI_AUTH_OPEN && WiFi.RSSI(i) > -82) {
        openIdx.push_back(i);
      }
    }
    std::sort(openIdx.begin(), openIdx.end(), [](int a, int b) {
      return WiFi.RSSI(a) > WiFi.RSSI(b);
    });

    int tried = 0;
    for (int idx : openIdx) {
      if (tried >= 4) break;
      String ssid = WiFi.SSID(idx);
      if (ssid.isEmpty()) continue;
      tried++;
      if (connectToNetwork(ssid, "", 8000)) {
        if (probeServerHealth()) {
          WiFi.scanDelete();
          return true;
        }
        Serial.printf("[wifi] Skipping '%s' (captive portal or TLS verification failed).\n", ssid.c_str());
        WiFi.disconnect(true);
      }
    }
  }

  WiFi.scanDelete();
  return false;
}

// Marks "Wi-Fi was just set over USB" until the next manifest (see syncWithServer).
static constexpr int WIFI_VER_FROM_USB = -1;

// ---------- FrameHub HTTP/HTTPS Sync & Brick-Proof A/B OTA ----------

// Arduino marks a freshly installed update as good before setup() unless we say otherwise.
// We confirm it ourselves only after it has fetched a valid manifest, so an update that
// can't reach Wi-Fi or the server rolls back to the previous firmware on the next reset.
// Must be extern "C": it overrides a weak C function in esp32-hal-misc.c.
extern "C" bool verifyRollbackLater() { return true; }

void confirmRunningOtaIfPending() {
  const esp_partition_t *running = esp_ota_get_running_partition();
  esp_ota_img_states_t otaState;
  if (running && esp_ota_get_state_partition(running, &otaState) == ESP_OK) {
    if (otaState == ESP_OTA_IMG_PENDING_VERIFY) {
      if (esp_ota_mark_app_valid_cancel_rollback() == ESP_OK) {
        Serial.printf("[ota] Confirmed v%s on partition '%s' (rollback cancelled).\n",
                      FW_VERSION, running->label);
      }
    }
  }
}

bool isSemverNewer(const String &remoteVer, const String &localVer) {
  int rMaj = 0, rMin = 0, rPat = 0;
  int lMaj = 0, lMin = 0, lPat = 0;
  if (sscanf(remoteVer.c_str(), "%d.%d.%d", &rMaj, &rMin, &rPat) < 2) return false;
  if (sscanf(localVer.c_str(), "%d.%d.%d", &lMaj, &lMin, &lPat) < 2) return false;
  if (rMaj != lMaj) return rMaj > lMaj;
  if (rMin != lMin) return rMin > lMin;
  return rPat > lPat;
}

bool performOtaUpdate(const String &url, const String &expectedSha256, size_t expectedSize,
                      const String &targetVer) {
  if (url.isEmpty() || expectedSha256.length() != 64 || expectedSize < 65536) {
    Serial.println("[ota] Invalid OTA metadata; skipping.");
    return false;
  }
  if (cfg.serverUrl.startsWith("https://") && !url.startsWith("https://")) {
    Serial.println("[ota] Refusing non-HTTPS OTA URL for HTTPS server.");
    return false;
  }

  Serial.printf("[ota] Downloading v%s (%u bytes)...\n", targetVer.c_str(), static_cast<unsigned>(expectedSize));
  WiFiClient plainClient;
  WiFiClientSecure tlsClient;
  HTTPClient http;
  beginHttp(http, plainClient, tlsClient, url);
  http.setTimeout(30000);

  int code = http.GET();
  if (code != 200) {
    Serial.printf("[ota] HTTP %d fetching firmware.\n", code);
    http.end();
    return false;
  }

  int contentLen = http.getSize();
  if (contentLen > 0 && static_cast<size_t>(contentLen) != expectedSize) {
    Serial.printf("[ota] Size mismatch: got %d expected %u.\n", contentLen, static_cast<unsigned>(expectedSize));
    http.end();
    return false;
  }

  if (!Update.begin(expectedSize, U_FLASH)) {
    Serial.printf("[ota] Update.begin failed: %s\n", Update.errorString());
    http.end();
    return false;
  }

  mbedtls_sha256_context shaCtx;
  mbedtls_sha256_init(&shaCtx);
  mbedtls_sha256_starts(&shaCtx, 0);

  WiFiClient *stream = http.getStreamPtr();
  static uint8_t otaIoBuf[2048];
  size_t total = 0;
  uint32_t lastData = millis();

  while (total < expectedSize && (millis() - lastData) < 20000) {
    size_t avail = stream->available();
    if (avail > 0) {
      size_t toRead = min(avail, min(sizeof(otaIoBuf), expectedSize - total));
      size_t got = stream->readBytes(otaIoBuf, toRead);
      if (got > 0) {
        mbedtls_sha256_update(&shaCtx, otaIoBuf, got);
        if (Update.write(otaIoBuf, got) != got) {
          Serial.printf("[ota] Flash write failed: %s\n", Update.errorString());
          Update.abort();
          mbedtls_sha256_free(&shaCtx);
          http.end();
          return false;
        }
        total += got;
        lastData = millis();
      }
    } else if (!http.connected()) {
      break;
    } else {
      delay(5);
    }
  }
  http.end();

  uint8_t digest[32];
  mbedtls_sha256_finish(&shaCtx, digest);
  mbedtls_sha256_free(&shaCtx);

  char hexBuf[65];
  for (int i = 0; i < 32; i++) {
    snprintf(hexBuf + i * 2, 3, "%02x", digest[i]);
  }
  hexBuf[64] = '\0';
  String actualSha(hexBuf);

  if (total != expectedSize || !actualSha.equalsIgnoreCase(expectedSha256)) {
    Serial.printf("[ota] Integrity check FAILED (bytes %u/%u, sha=%s)\n",
                  static_cast<unsigned>(total), static_cast<unsigned>(expectedSize), actualSha.c_str());
    Update.abort();
    return false;
  }

  if (!Update.end(true)) {
    Serial.printf("[ota] Update.end failed: %s\n", Update.errorString());
    return false;
  }

  Serial.printf("[ota] SHA-256 verified! Rebooting into v%s...\n", targetVer.c_str());
  Serial.flush();
  delay(200);
  ESP.restart();
  return true;
}

#ifdef BOARD_FEATHERS3D_709
// Set when the next photo doesn't fit, so a wake stops asking for more it can't store.
static bool g_storageFull = false;

// Fetch a gzipped screen into `finalPath`, replacing it only once the whole file has arrived.
bool downloadGz(const String &path, const String &tmpPath, const String &finalPath) {
  String url = cfg.serverUrl;
  while (url.endsWith("/")) url.remove(url.length() - 1);
  url += "/api/device/" + cfg.slug + path;

  WiFiClient plainClient;
  WiFiClientSecure tlsClient;
  HTTPClient http;
  beginHttp(http, plainClient, tlsClient, url);
  const int code = http.GET();
  const int size = http.getSize();
  if (code != 200 || size < 20 || size > static_cast<int>(photopainter::E6_BIN_BYTES + 4096)) {
    Serial.printf("[sync] %s: HTTP %d, %d bytes\n", path.c_str(), code, size);
    http.end();
    return false;
  }
  const size_t want = static_cast<size_t>(size);
  if (LittleFS.totalBytes() - LittleFS.usedBytes() < want + 65536) {
    Serial.println("[sync] Photo storage is full.");
    g_storageFull = true;
    http.end();
    return false;
  }
  File f = photoFs->open(tmpPath, FILE_WRITE);
  if (!f) {
    http.end();
    return false;
  }
  WiFiClient *stream = http.getStreamPtr();
  static uint8_t gzIoBuf[4096];
  size_t written = 0;
  uint32_t lastData = millis();
  while (written < want && (millis() - lastData) < 15000) {
    const size_t avail = stream->available();
    if (avail > 0) {
      const size_t n = stream->readBytes(gzIoBuf, min(min(avail, sizeof(gzIoBuf)), want - written));
      if (f.write(gzIoBuf, n) != n) break;
      written += n;
      lastData = millis();
    } else if (!http.connected()) {
      break;
    } else {
      delay(2);
    }
  }
  f.close();
  http.end();
  if (written != want) {
    photoFs->remove(tmpPath);
    return false;
  }
  if (photoFs->exists(finalPath)) photoFs->remove(finalPath);
  return photoFs->rename(tmpPath, finalPath);
}

bool downloadPhotoBin(const String &photoId, const String &sha) {
  if (!downloadGz("/photos/" + photoId + ".bin.gz", "/photos/" + photoId + ".tmp", photoPath(photoId))) return false;
  writeCachedSha(photoId, sha);
  Serial.printf("[sync] Cached %s\n", photoId.c_str());
  return true;
}
#else
bool downloadPhotoBin(const String &photoId, const String &sha) {
  String url = cfg.serverUrl;
  while (url.endsWith("/")) url.remove(url.length() - 1);
  url += "/api/device/" + cfg.slug + "/photos/" + photoId + ".bin";

  WiFiClient plainClient;
  WiFiClientSecure tlsClient;
  HTTPClient http;
  beginHttp(http, plainClient, tlsClient, url);

  int code = http.GET();
  if (code != 200) {
    Serial.printf("[sync] Photo %s HTTP %d\n", photoId.c_str(), code);
    http.end();
    return false;
  }

  String tmpPath = "/photos/" + photoId + ".tmp";
  File f = photoFs->open(tmpPath, FILE_WRITE);
  if (!f) {
    http.end();
    return false;
  }

  WiFiClient *stream = http.getStreamPtr();
  static uint8_t photoIoBuf[2048];
  size_t written = 0;
  uint32_t lastData = millis();

  while (http.connected() && written < photopainter::E6_BIN_BYTES && (millis() - lastData) < 15000) {
    size_t avail = stream->available();
    if (avail > 0) {
      size_t n = stream->readBytes(photoIoBuf, min(avail, sizeof(photoIoBuf)));
      size_t w = f.write(photoIoBuf, n);
      written += w;
      lastData = millis();
      if (w != n) {
        Serial.println("[sync] Storage full or write error; photo not saved.");
        break;
      }
    } else {
      delay(5);
    }
  }
  f.close();
  http.end();

  bool complete = written == photopainter::E6_BIN_BYTES;
  if (complete) {
    File chk = photoFs->open(tmpPath, FILE_READ);
    complete = chk && chk.size() == photopainter::E6_BIN_BYTES;
    if (chk) chk.close();
  }
  if (complete) {
    String finalPath = photoPath(photoId);
    if (photoFs->exists(finalPath)) photoFs->remove(finalPath);
    photoFs->rename(tmpPath, finalPath);
    writeCachedSha(photoId, sha);
    Serial.printf("[sync] Cached %s (%u bytes)\n", photoId.c_str(), static_cast<unsigned>(written));
    return true;
  }

  photoFs->remove(tmpPath);
  return false;
}
#endif

// ---------- Power baseline (reported with telemetry, firmware 2.4.6+) ----------
// The previous battery wake's totals survive deep sleep in RTC memory; this wake's
// Wi-Fi join time and screen time are measured as they happen.
RTC_DATA_ATTR static uint32_t g_prevAwakeMs = 0;
RTC_DATA_ATTR static uint32_t g_prevRefreshMs = 0;
static uint32_t g_refreshMsThisWake = 0;
static bool g_usbThisWake = false;  // spent time in the USB charging monitor this wake
static uint32_t g_wifiMsThisWake = 0;
static const char *g_wakeReason = "boot";  // "timer" | "key" | "usb" | "boot"
static bool g_resetReasonSent = false;

// Why the chip last started, in words the server understands. Crashes, brownouts and
// watchdog resets show up in Admin -> Frames, so a flaky frame is visible remotely.
const char *resetReasonWord() {
  switch (esp_reset_reason()) {
    case ESP_RST_DEEPSLEEP: return "deepsleep";
    case ESP_RST_POWERON: return "poweron";
    case ESP_RST_PANIC: return "crash";
    case ESP_RST_BROWNOUT: return "brownout";
    case ESP_RST_INT_WDT:
    case ESP_RST_TASK_WDT:
    case ESP_RST_WDT: return "watchdog";
    case ESP_RST_SW: return "software";
    default: return "other";
  }
}

void postTelemetry(const BatteryReading &bat, size_t cachedCount, const String &currentPhotoId) {
  String url = cfg.serverUrl;
  while (url.endsWith("/")) url.remove(url.length() - 1);
  url += "/api/device/" + cfg.slug + "/telemetry";

  WiFiClient plainClient;
  WiFiClientSecure tlsClient;
  HTTPClient http;
  beginHttp(http, plainClient, tlsClient, url);
  http.addHeader("Content-Type", "application/json");

  JsonDocument doc;
  if (bat.pct >= 0 && bat.mv > 0) {
    doc["battery_pct"] = bat.pct;
    doc["battery_mv"] = bat.mv;
  }
  doc["rssi"] = WiFi.RSSI();
  doc["wifi_ssid"] = WiFi.SSID();
  addSavedSsids(doc, "wifi_saved");
  doc["cached_count"] = static_cast<int>(cachedCount);
  doc["firmware_version"] = FW_VERSION;
  doc["board_id"] = BOARD_ID;
  doc["usb_power"] = bat.usbCharging;
  doc["wake_reason"] = g_wakeReason;
  if (!g_resetReasonSent) {
    // Once per boot, so a crash isn't counted again on every check-in while plugged in.
    doc["reset_reason"] = resetReasonWord();
    g_resetReasonSent = true;
  }
  if (g_wifiMsThisWake > 0) doc["wifi_ms"] = g_wifiMsThisWake;
  if (g_prevAwakeMs > 0) {
    // Report the last battery wake once, then forget it.
    doc["awake_ms"] = g_prevAwakeMs;
    doc["refresh_ms"] = g_prevRefreshMs;
    g_prevAwakeMs = 0;
    g_prevRefreshMs = 0;
  }
  // Photo storage so the app can show "room for N more photos".
  uint64_t totalB = 0, usedB = 0;
#ifndef BOARD_IS_FEATHER
  if (usingSdCard) {
    totalB = SD_MMC.totalBytes();
    usedB = SD_MMC.usedBytes();
  } else
#endif
  {
    totalB = LittleFS.totalBytes();
    usedB = LittleFS.usedBytes();
  }
  if (totalB > 0) {
    doc["storage"] = usingSdCard ? "sdcard" : "littlefs";
    doc["storage_total_kb"] = static_cast<long long>(totalB / 1024ULL);
    doc["storage_used_kb"] = static_cast<long long>(usedB / 1024ULL);
  }
  if (currentPhotoId.length() > 0) {
    doc["current_photo_id"] = currentPhotoId;
  }
  String payload;
  serializeJson(doc, payload);

  int code = http.POST(payload);
  Serial.printf("[telemetry] POST HTTP %d (bat=%d%%, %dmV, usb=%d, cached=%u, showing=%s, storage=%lluKB/%lluKB)\n",
                code, bat.pct, bat.mv, bat.usbCharging ? 1 : 0, static_cast<unsigned>(cachedCount),
                currentPhotoId.c_str(), static_cast<unsigned long long>(usedB / 1024ULL),
                static_cast<unsigned long long>(totalB / 1024ULL));
  http.end();
}

// ---------- On-screen note overlay ----------
// The server sends the current board note as a transparent screen-sized .bin; the frame
// lays it over whichever photo it shows (see Spectra6Display::displayBinFile).
static const char *NOTE_OVERLAY_PATH = "/note_overlay.bin";
static const char *NOTE_OVERLAY_TMP = "/note_overlay.tmp";

// Set when this sync changed something that's already on screen (the note), so a
// check-in can redraw only when it has to.
static bool g_screenStale = false;

void syncNoteOverlay(bool present, const String &sha, const String &url) {
  prefs.begin("framehub", true);
  String haveSha = prefs.getString("ov_sha", "");
  prefs.end();

  if (!present || url.isEmpty()) {
    if (photoFs->exists(NOTE_OVERLAY_PATH)) photoFs->remove(NOTE_OVERLAY_PATH);
    if (haveSha.length()) {
      prefs.begin("framehub", false);
      prefs.remove("ov_sha");
      prefs.end();
      g_screenStale = true;
      Serial.println("[note] Overlay cleared");
    }
    return;
  }
  if (haveSha == sha && photoFs->exists(NOTE_OVERLAY_PATH)) return;

#ifdef BOARD_FEATHERS3D_709
  if (!downloadGz("/note-overlay.bin.gz", NOTE_OVERLAY_TMP, NOTE_OVERLAY_PATH)) return;
#else
  WiFiClient plainClient;
  WiFiClientSecure tlsClient;
  HTTPClient http;
  beginHttp(http, plainClient, tlsClient, url);
  int code = http.GET();
  if (code != 200) {
    Serial.printf("[note] Overlay HTTP %d\n", code);
    http.end();
    return;
  }
  File f = photoFs->open(NOTE_OVERLAY_TMP, FILE_WRITE);
  if (!f) {
    http.end();
    return;
  }
  WiFiClient *stream = http.getStreamPtr();
  static uint8_t ovIoBuf[2048];
  size_t written = 0;
  uint32_t lastData = millis();
  while (http.connected() && written < photopainter::E6_BIN_BYTES && (millis() - lastData) < 15000) {
    size_t avail = stream->available();
    if (avail > 0) {
      size_t n = stream->readBytes(ovIoBuf, min(avail, sizeof(ovIoBuf)));
      size_t w = f.write(ovIoBuf, n);
      written += w;
      lastData = millis();
      if (w != n) break;
    } else {
      delay(5);
    }
  }
  f.close();
  http.end();
  if (written != photopainter::E6_BIN_BYTES) {
    photoFs->remove(NOTE_OVERLAY_TMP);
    return;
  }
  if (photoFs->exists(NOTE_OVERLAY_PATH)) photoFs->remove(NOTE_OVERLAY_PATH);
  photoFs->rename(NOTE_OVERLAY_TMP, NOTE_OVERLAY_PATH);
#endif
  prefs.begin("framehub", false);
  prefs.putString("ov_sha", sha);
  prefs.end();
  g_screenStale = true;
  Serial.println("[note] Overlay updated");
}

bool syncWithServer(const BatteryReading &bat) {
  if (!isConfigured()) return false;
  uint32_t wifiStart = millis();
  if (!connectWifi(bat.usbCharging)) return false;
  g_wifiMsThisWake = millis() - wifiStart;

  setLeds(true, false);

  String url = cfg.serverUrl;
  while (url.endsWith("/")) url.remove(url.length() - 1);
  url += "/api/device/" + cfg.slug + "/manifest";

  String body;
  {
    WiFiClient plainClient;
    WiFiClientSecure tlsClient;
    HTTPClient http;
    beginHttp(http, plainClient, tlsClient, url);

    int code = http.GET();
    if (code != 200) {
      Serial.printf("[sync] Manifest HTTP %d (captive portal or server offline)\n", code);
      http.end();
      WiFi.disconnect(true);
      setLeds(false, true);
      delay(250);
      setLeds(false, false);
      return false;
    }

    body = http.getString();
    http.end();
  }

  JsonDocument doc;
  DeserializationError jsonErr = deserializeJson(doc, body);
  body = "";
  if (jsonErr) {
    Serial.println("[sync] Invalid JSON manifest (likely captive portal).");
    WiFi.disconnect(true);
    setLeds(false, false);
    return false;
  }

  // Networking, TLS and the server all work on this firmware: keep it.
  confirmRunningOtaIfPending();

  JsonObject frameObj = doc["frame"];
  if (!frameObj.isNull()) {
    cfg.refreshHours = frameObj["refresh_hours"] | cfg.refreshHours;
    cfg.checkinMinutes = constrain(static_cast<int>(frameObj["checkin_minutes"] | cfg.checkinMinutes), 0, 24 * 60);
    cfg.usbCheckinMinutes = constrain(static_cast<int>(frameObj["usb_checkin_minutes"] | cfg.usbCheckinMinutes), 0, 24 * 60);
    cfg.shuffle = frameObj["shuffle"] | cfg.shuffle;
    if (!frameObj["orientation"].isNull()) {
      cfg.portrait = (String(frameObj["orientation"].as<const char *>()) == "portrait");
    }
    cfg.pinnedPhotoId = frameObj["pinned_photo_id"].isNull()
                            ? ""
                            : String(frameObj["pinned_photo_id"].as<const char *>());
    // Older servers don't send a token: fall back to the photo id.
    cfg.pinToken = frameObj["pin_token"].isNull() ? cfg.pinnedPhotoId
                                                  : String(frameObj["pin_token"].as<const char *>());

    // OTA sync of server-managed Wi-Fi credentials + Van-Mode toggle
    int remoteWifiVer = frameObj["wifi_version"] | 0;
    if (cfg.wifiVersion == WIFI_VER_FROM_USB) {
      // Just set up over USB: the networks typed there are newer than the server's list.
      // Adopt the server's version without replacing them; later app edits still apply.
      cfg.wifiVersion = remoteWifiVer;
    } else if (remoteWifiVer > 0 && remoteWifiVer != cfg.wifiVersion) {
      cfg.allowOpenWifi = frameObj["allow_open_wifi"] | cfg.allowOpenWifi;
      JsonArray remoteWifi = doc["wifi"].as<JsonArray>();
      if (!remoteWifi.isNull() && remoteWifi.size() > 0) {
        applyWifiList(remoteWifi);
      }
      cfg.wifiVersion = remoteWifiVer;
      Serial.printf("[wifi] Synced OTA Wi-Fi config v%d (%u networks, openWifi=%d)\n",
                    cfg.wifiVersion, static_cast<unsigned>(cfg.wifiNets.size()),
                    cfg.allowOpenWifi ? 1 : 0);
    }
    saveConfig();
  }

  // Check for OTA firmware update (safe: USB-powered or battery >= 40%, SHA-256 verified, A/B rollback)
  JsonObject fwObj = doc["firmware"];
  if (!fwObj.isNull()) {
    String remoteVer = String(fwObj["version"] | "");
    String remoteBoard = String(fwObj["board"] | "");
    String remoteSha = String(fwObj["sha256"] | "");
    String remoteUrl = String(fwObj["url"] | "");
    size_t remoteSize = static_cast<size_t>(fwObj["size"] | 0);
    bool powerOk = bat.usbCharging || bat.pct >= OTA_MIN_BATTERY_PCT;

    if (remoteVer.length() > 0 && isSemverNewer(remoteVer, FW_VERSION) && remoteBoard == BOARD_ID) {
      // Each image gets 2 tries. One that keeps failing, rolls back, or is mislabelled
      // (installs but still reports an older version) is not downloaded again and again.
      prefs.begin("framehub", true);
      String triedSha = prefs.getString("ota_sha", "");
      int tries = prefs.getInt("ota_tries", 0);
      prefs.end();
      if (!triedSha.equalsIgnoreCase(remoteSha)) tries = 0;
      if (tries >= 2) {
        Serial.printf("[ota] Skipping v%s: this image already failed %d times.\n", remoteVer.c_str(), tries);
      } else if (powerOk) {
        prefs.begin("framehub", false);
        prefs.putString("ota_sha", remoteSha);
        prefs.putInt("ota_tries", tries + 1);
        prefs.end();
        performOtaUpdate(remoteUrl, remoteSha, remoteSize, remoteVer);
      } else {
        Serial.printf("[ota] Update v%s deferred (battery %d%% < %d%% and unplugged).\n",
                      remoteVer.c_str(), bat.pct, OTA_MIN_BATTERY_PCT);
      }
    }
  }

  // On-screen note (newer servers only; a missing key means "no note").
  JsonObject ovObj = doc["note_overlay"];
  bool ovPresent = !ovObj.isNull();
  String ovSha = ovPresent ? String(ovObj["sha256"] | "") : String("");
  String ovUrl = ovPresent ? String(ovObj["url"] | "") : String("");

  std::vector<String> remoteIds;
  std::vector<String> remoteShas;
  JsonArray photos = doc["photos"].as<JsonArray>();
  // The pinned ("show next") photo goes first, so the storage cap or the per-wake download
  // limit can never leave it out.
  if (cfg.pinnedPhotoId.length() > 0) {
    for (JsonObject p : photos) {
      const char *id = p["id"];
      if (id && cfg.pinnedPhotoId == id) {
        remoteIds.push_back(String(id));
        remoteShas.push_back(String(p["sha256"] | ""));
        break;
      }
    }
  }
  for (JsonObject p : photos) {
    if (remoteIds.size() >= maxCachedPhotos) break;
    const char *id = p["id"];
    if (!id) continue;
    if (cfg.pinnedPhotoId.length() > 0 && cfg.pinnedPhotoId == id) continue;
    remoteIds.push_back(String(id));
    remoteShas.push_back(String(p["sha256"] | ""));
  }
  doc.clear();
  Serial.printf("[sync] Manifest OK (%u photos on server)\n", static_cast<unsigned>(remoteIds.size()));

  // Prune deleted photos first
  auto localIds = listCachedPhotoIds();
  for (const auto &lid : localIds) {
    bool keep = false;
    for (const auto &rid : remoteIds) {
      if (rid == lid) { keep = true; break; }
    }
    if (!keep) {
      photoFs->remove(photoPath(lid));
      photoFs->remove(photoShaPath(lid));
    }
  }

#ifndef BOARD_INKY_FEATHER_S2
  if (ovPresent) {
    // Fetch from the configured server (same scheme and host as the manifest), never a URL
    // the manifest names: the request carries the frame's token.
    String base = cfg.serverUrl;
    while (base.endsWith("/")) base.remove(base.length() - 1);
    ovUrl = base + "/api/device/" + cfg.slug + "/note-overlay.bin";
  }
  syncNoteOverlay(ovPresent, ovSha, ovUrl);
#endif

  // Download missing photos (allow full batch while USB charging, up to 12 on battery)
  // On battery: at most 12 tries and about 90 s of downloading per wake, whether or not
  // the downloads succeed, so a failing server or full card can't keep the radio on.
  int maxBatch = bat.usbCharging ? static_cast<int>(maxCachedPhotos) : 12;
  uint32_t dlStart = millis();
#ifdef BOARD_FEATHERS3D_709
  g_storageFull = false;
#endif
  int attempts = 0;
  int downloaded = 0;
  int refreshed = 0;
  for (size_t i = 0; i < remoteIds.size(); i++) {
    const String &rid = remoteIds[i];
    const String &rsha = remoteShas[i];
    bool missing = !photoFs->exists(photoPath(rid));
    // Stale = cached render no longer matches the server (edited / re-rendered photo).
    // Legacy caches without a sidecar count as stale once, so they pick up new renders.
    bool stale = !missing && rsha.length() > 0 && readCachedSha(rid) != rsha;
    if (missing || stale) {
      attempts++;
      if (downloadPhotoBin(rid, rsha)) {
        downloaded++;
        if (stale) refreshed++;
      }
      if (attempts >= maxBatch) break;
#ifdef BOARD_FEATHERS3D_709
      if (g_storageFull) break;
#endif
      if (!bat.usbCharging && millis() - dlStart > 90000) {
        Serial.println("[sync] Download time budget used; the rest next wake.");
        break;
      }
    }
  }
  if (refreshed > 0) {
    Serial.printf("[sync] Refreshed %d edited photo(s)\n", refreshed);
  }

  auto afterIds = listCachedPhotoIds();
  if (g_checkinOnly) {
    g_nextPhotoId = "";
    String onScreen;
    if (hasPendingPinnedPhoto()) {
      onScreen = cfg.pinnedPhotoId;
    } else {
      prefs.begin("framehub", true);
      onScreen = prefs.getString("last_id", "");
      prefs.end();
    }
    postTelemetry(bat, afterIds.size(), onScreen);
  } else {
    g_nextPhotoId = pickNextPhotoId();
    postTelemetry(bat, afterIds.size(), g_nextPhotoId);
  }

  WiFi.disconnect(true);
  WiFi.mode(WIFI_OFF);
  setLeds(false, false);
  return true;
}

// ---------- Pick & Render Next Photo ----------

String pickNextPhotoId() {
  auto ids = listCachedPhotoIds();
  if (ids.empty()) return "";

  prefs.begin("framehub", true);
  String lastShown = prefs.getString("last_id", "");
  String lastPinnedShown = prefs.getString("last_pin", "");
  prefs.end();

  if (cfg.pinnedPhotoId.length() > 0 && cfg.pinToken != lastPinnedShown) {
    // Marked as shown in renderPhotoById once it's actually on screen.
    if (photoFs->exists(photoPath(cfg.pinnedPhotoId))) return cfg.pinnedPhotoId;
  }

  if (ids.size() == 1) return ids[0];

  if (cfg.shuffle) {
    for (int tries = 0; tries < 6; tries++) {
      String candidate = ids[esp_random() % ids.size()];
      if (candidate != lastShown) return candidate;
    }
    return ids[0];
  }

  for (size_t i = 0; i < ids.size(); i++) {
    if (ids[i] == lastShown) return ids[(i + 1) % ids.size()];
  }
  return ids[0];
}

bool renderPhotoById(const String &photoId, bool showLowBat) {
  if (photoId.isEmpty() || !photoFs->exists(photoPath(photoId))) return false;
  File f = photoFs->open(photoPath(photoId), FILE_READ);
  if (!f) return false;

  Serial.printf("[display] Powering EPD_VCC (ALDO4) & rendering %s (rot180=%d, portrait=%d, lowBat=%d)...\n",
                photoId.c_str(), cfg.rotate180 ? 1 : 0, cfg.portrait ? 1 : 0, showLowBat ? 1 : 0);
  File ov;
#ifndef BOARD_INKY_FEATHER_S2
  if (photoFs->exists(NOTE_OVERLAY_PATH)) ov = photoFs->open(NOTE_OVERLAY_PATH, FILE_READ);
#endif
  uint32_t drawStart = millis();
  setEpdPower(true);
  display.begin();
#ifdef BOARD_FEATHERS3D_709
  bool fileOk = true;
  bool ok = display.displayBinFile(f, cfg.rotate180, showLowBat, cfg.portrait, ov ? &ov : nullptr, fileOk);
  if (!fileOk) {
    Serial.println("[display] Saved photo is damaged; it will be fetched again.");
    f.close();
    photoFs->remove(photoPath(photoId));
    photoFs->remove(photoShaPath(photoId));
  }
#else
  bool ok = display.displayBinFile(f, cfg.rotate180, showLowBat, cfg.portrait, ov ? &ov : nullptr);
#endif
  f.close();
  if (ov) ov.close();
  display.endAndLowPowerPins();
  setEpdPower(false);
  g_refreshMsThisWake += millis() - drawStart;

  if (ok) {
    prefs.begin("framehub", false);
    prefs.putString("last_id", photoId);
    prefs.putBool("low_bat_shown", showLowBat);
    if (photoId == cfg.pinnedPhotoId && cfg.pinToken.length() > 0) prefs.putString("last_pin", cfg.pinToken);
    prefs.end();
    Serial.println("[display] Refresh complete!");
  } else {
    Serial.println("[display] Refresh failed or timed out.");
  }
  return ok;
}

void showNextCachedPhoto(bool showLowBat) {
  String nextId = g_nextPhotoId;
  g_nextPhotoId = "";
  if (nextId.isEmpty() || !photoFs->exists(photoPath(nextId))) nextId = pickNextPhotoId();
  if (nextId.isEmpty()) {
    Serial.println("[display] No cached photos yet.");
    return;
  }
  renderPhotoById(nextId, showLowBat);
}

bool hasPendingPinnedPhoto() {
  if (cfg.pinnedPhotoId.isEmpty() || !photoFs->exists(photoPath(cfg.pinnedPhotoId))) return false;
  prefs.begin("framehub", true);
  String lastPinnedShown = prefs.getString("last_pin", "");
  prefs.end();
  return cfg.pinToken != lastPinnedShown;
}

// After a check-in: redraw only if the screen is out of date. A pending "show next"
// wins; otherwise a changed note is redrawn over the photo already showing.
// Returns true if it drew (a "show next" counts as a new photo).
bool redrawIfStale(bool showLowBat) {
  bool stale = g_screenStale;
  g_screenStale = false;
  if (hasPendingPinnedPhoto()) {
    showNextCachedPhoto(showLowBat);
    return true;
  }
  if (!stale) return false;
  prefs.begin("framehub", true);
  String lastId = prefs.getString("last_id", "");
  prefs.end();
  if (lastId.isEmpty() || !photoFs->exists(photoPath(lastId))) return false;
  renderPhotoById(lastId, showLowBat);
  return false;
}

// ---------- Browser Web-Serial USB Provisioning ----------

void goToDeepSleepFor(uint64_t seconds);

void handleSerialCommand(const String &line) {
  JsonDocument doc;
  if (deserializeJson(doc, line)) return;
  const char *cmd = doc["cmd"];
  if (!cmd) return;

  if (strcmp(cmd, "ping") == 0) {
    auto bat = readBattery();
    JsonDocument resp;
    resp["ok"] = true;
    resp["board"] = BOARD_ID;
    resp["version"] = FW_VERSION;
    resp["configured"] = isConfigured();
    resp["slug"] = cfg.slug;
    resp["server_url"] = cfg.serverUrl;
    resp["battery_mv"] = bat.mv;
    resp["battery_pct"] = bat.pct;
    resp["usb_charging"] = bat.usbCharging;
    resp["pmu_ok"] = pmuOk;
    resp["storage"] = usingSdCard ? "sdcard" : "littlefs";
    resp["cached_count"] = static_cast<int>(listCachedPhotoIds().size());
    addSavedSsids(resp, "wifi_ssids");
    serializeJson(resp, Serial);
    Serial.println();
    return;
  }

  if (strcmp(cmd, "scan") == 0) {
    // Nearby 2.4 GHz networks (names, signal, secured) so setup can offer a pick list.
    WiFi.mode(WIFI_STA);
    int found = WiFi.scanNetworks(false, false);
    JsonDocument resp;
    resp["ok"] = found >= 0;
    JsonArray arr = resp["networks"].to<JsonArray>();
    std::vector<int> order;
    for (int i = 0; i < found; i++) order.push_back(i);
    std::sort(order.begin(), order.end(), [](int a, int b) { return WiFi.RSSI(a) > WiFi.RSSI(b); });
    std::vector<String> seen;
    for (int idx : order) {
      String ssid = WiFi.SSID(idx);
      if (ssid.isEmpty() || std::find(seen.begin(), seen.end(), ssid) != seen.end()) continue;
      seen.push_back(ssid);
      JsonObject n = arr.add<JsonObject>();
      n["ssid"] = ssid;
      n["rssi"] = WiFi.RSSI(idx);
      n["secure"] = WiFi.encryptionType(idx) != WIFI_AUTH_OPEN;
      if (seen.size() >= 15) break;
    }
    WiFi.scanDelete();
    serializeJson(resp, Serial);
    Serial.println();
    return;
  }

  if (strcmp(cmd, "sleep_test") == 0) {
    // Diagnostic: exercise a real deep-sleep -> wake -> render cycle while on USB.
    int secs = constrain(static_cast<int>(doc["seconds"] | 15), 5, 300);
    Serial.printf("{\"ok\":true,\"sleep_test\":%d}\n", secs);
    Serial.flush();
    goToDeepSleepFor(static_cast<uint64_t>(secs));
    return;
  }

  if (strcmp(cmd, "configure") == 0) {
    cfg.serverUrl = String(doc["server_url"] | "");
    cfg.slug = String(doc["slug"] | "");
    cfg.token = String(doc["token"] | "");
    cfg.allowOpenWifi = doc["allow_open_wifi"] | false;
    cfg.rotate180 = doc["rotate_180"] | false;
    applyWifiList(doc["wifi"].as<JsonArray>());
    cfg.wifiVersion = WIFI_VER_FROM_USB;
    saveConfig();

    JsonDocument resp;
    resp["ok"] = true;
    resp["saved"] = true;
    resp["board"] = BOARD_ID;
    resp["slug"] = cfg.slug;
    resp["wifi_count"] = static_cast<int>(cfg.wifiNets.size());
    addSavedSsids(resp, "wifi_ssids");
    serializeJson(resp, Serial);
    Serial.println();
    return;
  }

  if (strcmp(cmd, "show") == 0) {
    // Render a specific cached photo now (diagnostics / "show this on the frame").
    String id = String(doc["id"] | "");
    bool ok = id.length() > 0 && renderPhotoById(id, false);
    JsonDocument resp;
    resp["ok"] = ok;
    resp["id"] = id;
    serializeJson(resp, Serial);
    Serial.println();
    return;
  }

  if (strcmp(cmd, "sync") == 0) {
    auto bat = readBattery();
    bool synced = syncWithServer(bat);
    showNextCachedPhoto(isLowBattery(bat));
    JsonDocument resp;
    resp["ok"] = synced;
    resp["cached_count"] = static_cast<int>(listCachedPhotoIds().size());
    serializeJson(resp, Serial);
    Serial.println();
    return;
  }
}

void runUsbConfigWindow(uint32_t durationMs) {
  Serial.printf("{\"event\":\"ready\",\"board\":\"%s\",\"version\":\"%s\"}\n", BOARD_ID, FW_VERSION);
  uint32_t start = millis();
  String line;
  while (millis() - start < durationMs) {
    while (Serial.available()) {
      char c = static_cast<char>(Serial.read());
      if (c == '\n') {
        line.trim();
        if (line.length() > 0) {
          handleSerialCommand(line);
          start = millis();
        }
        line = "";
      } else if (c != '\r') {
        line += c;
      }
    }
    delay(15);
  }
}

// ---------- Deep Sleep & USB Charging LED Monitor ----------

void goToDeepSleepFor(uint64_t seconds) {
  uint64_t sleepUs = seconds * 1000000ULL;
  // Battery wakes only: a plugged-in stretch can last hours and would skew the baseline,
  // including the stretch that just ended with the cable being pulled.
  if (!g_usbThisWake && !readBattery().usbCharging) {
    g_prevAwakeMs = millis();
    g_prevRefreshMs = g_refreshMsThisWake;
  } else {
    g_prevAwakeMs = 0;
    g_prevRefreshMs = 0;
  }
  Serial.printf("[sleep] Entering ultra-low-power deep sleep for %llu s.\n",
                static_cast<unsigned long long>(seconds));
  Serial.flush();

  setLeds(false, false);
  preparePmuForDeepSleep();

  // Wake on RTC timer + button (and AXP2101 VBUS IRQ on PhotoPainter)
  esp_sleep_enable_timer_wakeup(sleepUs);
#ifdef BOARD_FEATHERS3D_709
  // Neither button has a pull-up of its own, so keep the RTC pull-ups powered while asleep.
  // USB sense isn't a wake-capable pin: plugging in is noticed at the next wake.
  esp_sleep_pd_config(ESP_PD_DOMAIN_RTC_PERIPH, ESP_PD_OPTION_ON);
  for (int p : {photopainter::PIN_BTN_KEY, photopainter::PIN_BTN_BOOT}) {
    rtc_gpio_init(static_cast<gpio_num_t>(p));
    rtc_gpio_set_direction(static_cast<gpio_num_t>(p), RTC_GPIO_MODE_INPUT_ONLY);
    rtc_gpio_pulldown_dis(static_cast<gpio_num_t>(p));
    rtc_gpio_pullup_en(static_cast<gpio_num_t>(p));
  }
  esp_sleep_enable_ext1_wakeup((1ULL << photopainter::PIN_BTN_KEY) | (1ULL << photopainter::PIN_BTN_BOOT),
                               ESP_EXT1_WAKEUP_ANY_LOW);
#elif defined(BOARD_INKY_FEATHER_S2)
  esp_sleep_enable_ext0_wakeup(static_cast<gpio_num_t>(photopainter::PIN_BTN_BOOT), 0);
#else
  uint64_t wakeMask = (1ULL << photopainter::PIN_BTN_KEY) | (1ULL << photopainter::PIN_BTN_BOOT);

  pinMode(photopainter::PIN_PMU_IRQ, INPUT_PULLUP);
  rtc_gpio_pullup_en(static_cast<gpio_num_t>(photopainter::PIN_PMU_IRQ));
  rtc_gpio_pulldown_dis(static_cast<gpio_num_t>(photopainter::PIN_PMU_IRQ));
  delay(5);
  if (digitalRead(photopainter::PIN_PMU_IRQ) == HIGH) {
    wakeMask |= (1ULL << photopainter::PIN_PMU_IRQ);
  } else {
    Serial.println("[sleep] PMU IRQ pin is LOW; skipping IRQ ext1 wake to avoid wake loop.");
  }

  esp_sleep_enable_ext1_wakeup(wakeMask, ESP_EXT1_WAKEUP_ANY_LOW);
#endif
  esp_deep_sleep_start();
}

// Battery check-ins between photo changes. RTC memory survives deep sleep (not power
// loss): how long until the next photo change, and whether the coming wake is only a
// check-in. The magic value guards against garbage after power-on.
static constexpr uint32_t SCHED_MAGIC = 0xC0FFEE48;
RTC_DATA_ATTR static uint32_t g_schedMagic = 0;
RTC_DATA_ATTR static int64_t g_rotateDueS = 0;   // seconds until the next photo change
RTC_DATA_ATTR static uint32_t g_lastSleepS = 0;  // what we last slept for
RTC_DATA_ATTR static bool g_checkinWake = false;

int64_t rotationPeriodS() { return static_cast<int64_t>(max(1, cfg.refreshHours)) * 3600LL; }

// Called on a timer wake: true if this wake is a check-in only (no photo change due).
bool isCheckinOnlyWake() {
  if (g_schedMagic != SCHED_MAGIC || !g_checkinWake) return false;
  g_rotateDueS -= g_lastSleepS;
  return g_rotateDueS > 120;  // close enough to the change: just do it now
}

// rotatedNow: a photo change just happened, so the full period starts again.
void goToDeepSleep(bool rotatedNow = true, bool lowBattery = false) {
  if (rotatedNow || g_schedMagic != SCHED_MAGIC || g_rotateDueS <= 0) {
    g_rotateDueS = rotationPeriodS();
  }
  g_rotateDueS = min(g_rotateDueS, rotationPeriodS());  // the period may have shortened
  int64_t next = g_rotateDueS;
  if (cfg.checkinMinutes > 0 && !lowBattery) {
    next = min<int64_t>(next, static_cast<int64_t>(cfg.checkinMinutes) * 60LL);
  }
  g_checkinWake = next < g_rotateDueS;
  g_lastSleepS = static_cast<uint32_t>(next);
  g_schedMagic = SCHED_MAGIC;
  goToDeepSleepFor(static_cast<uint64_t>(next));
}

// Stays awake on USB wall power to drive charging status LEDs without touching the screen:
//   - Solid RED LED while charging
//   - Solid GREEN LED when fully charged (ready to unplug)
//   - Both LEDs OFF immediately when USB-C is unplugged -> enters deep sleep
void monitorUsbCharging() {
  Serial.println("[usb] Entering charging monitor (RED=charging, GREEN=full, OFF=unplugged).");
  g_usbThisWake = true;
  uint32_t lastRefreshMs = millis();
  uint32_t lastCheckinMs = millis();
  const uint32_t refreshIntervalMs = static_cast<uint32_t>(max(1, cfg.refreshHours)) * 3600000UL;
  String line;
  int unplugStreak = 0;

  while (true) {
    auto bat = readBattery();
    if (!bat.usbCharging) {
      unplugStreak++;
      if (unplugStreak >= 2) {
        Serial.printf("[usb] USB unplugged at %d%% (%dmV). Turning LEDs off.\n", bat.pct, bat.mv);
        setLeds(false, false);
        // If unplugged early while still <= 20%, restore LOW BAT badge on current photo
        if (isLowBattery(bat)) {
          prefs.begin("framehub", true);
          String lastId = prefs.getString("last_id", "");
          prefs.end();
          if (!lastId.isEmpty() && photoFs->exists(photoPath(lastId))) {
            renderPhotoById(lastId, true);
          }
        }
        return;
      }
    } else {
      unplugStreak = 0;
      if (bat.isFull) {
        setLeds(true, false);   // Solid GREEN = full
      } else {
        setLeds(false, true);   // Solid RED = charging
      }
    }

    // Keep Web-Serial responsive while plugged into a PC
    while (Serial.available()) {
      char c = static_cast<char>(Serial.read());
      if (c == '\n') {
        line.trim();
        if (line.length() > 0) handleSerialCommand(line);
        line = "";
      } else if (c != '\r') {
        line += c;
      }
    }

    // KEY while charging: check in with the server first (new photos, "show next",
    // the on-screen note), then show the next photo, same as a KEY wake on battery.
    if (digitalRead(photopainter::PIN_BTN_KEY) == LOW) {
      delay(40);
      if (digitalRead(photopainter::PIN_BTN_KEY) == LOW) {
        bat = readBattery();
        g_wakeReason = "key";
        syncWithServer(bat);
        showNextCachedPhoto(false);
        lastRefreshMs = millis();
        lastCheckinMs = millis();
        while (digitalRead(photopainter::PIN_BTN_KEY) == LOW) delay(20);
      }
    }

    // If left plugged in continuously, still sync & rotate on schedule
    if (millis() - lastRefreshMs >= refreshIntervalMs) {
      bat = readBattery();
      g_wakeReason = "timer";
      syncWithServer(bat);
      showNextCachedPhoto(false);
      lastRefreshMs = millis();
      lastCheckinMs = millis();
    } else if (cfg.usbCheckinMinutes > 0 &&
               millis() - lastCheckinMs >= static_cast<uint32_t>(cfg.usbCheckinMinutes) * 60000UL) {
      // Plugged in = live: check in every few minutes so "show next" and notes land
      // quickly. The screen only redraws when something on it changed.
      bat = readBattery();
      g_wakeReason = "checkin";
      g_checkinOnly = true;
      syncWithServer(bat);
      g_checkinOnly = false;
      if (redrawIfStale(false)) lastRefreshMs = millis();
      lastCheckinMs = millis();
    }

    delay(250);
  }
}

// ---------- Entry Points ----------

void setup() {
  Serial.begin(115200);
#ifndef BOARD_IS_FEATHER
  rtc_gpio_deinit(static_cast<gpio_num_t>(photopainter::PIN_PMU_IRQ));
#endif
#ifdef BOARD_FEATHERS3D_709
  rtc_gpio_deinit(static_cast<gpio_num_t>(photopainter::PIN_BTN_KEY));
  rtc_gpio_deinit(static_cast<gpio_num_t>(photopainter::PIN_BTN_BOOT));
#endif
  pinMode(photopainter::PIN_BTN_BOOT, INPUT_PULLUP);
  pinMode(photopainter::PIN_BTN_KEY, INPUT_PULLUP);
  setLeds(false, false);

  auto wakeCause = esp_sleep_get_wakeup_cause();
#ifndef BOARD_IS_FEATHER
  uint64_t ext1Status = (wakeCause == ESP_SLEEP_WAKEUP_EXT1) ? esp_sleep_get_ext1_wakeup_status() : 0;
  bool wokeFromPmuIrq = (ext1Status & (1ULL << photopainter::PIN_PMU_IRQ)) != 0;
#else
  bool wokeFromPmuIrq = false;
#endif
  if (wakeCause == ESP_SLEEP_WAKEUP_TIMER) {
    g_wakeReason = "timer";
  } else if (wokeFromPmuIrq) {
    g_wakeReason = "usb";
  } else if (wakeCause == ESP_SLEEP_WAKEUP_EXT0 || wakeCause == ESP_SLEEP_WAKEUP_EXT1) {
    g_wakeReason = "key";
  } else {
    g_wakeReason = "boot";
  }

  pmuOk = initPmu();
#ifndef BOARD_IS_FEATHER
  if (pmuOk) {
    pmu.clearIrqStatus();
  }
#endif
  initPhotoStorage();

  loadConfig();
  auto bat = readBattery();

  // Stay awake in USB provisioning mode if unconfigured OR BOOT button held on boot
  if (!isConfigured() || digitalRead(photopainter::PIN_BTN_BOOT) == LOW) {
    Serial.println("[boot] Entering USB Web-Serial provisioning mode.");
    setLeds(true, false);
    runUsbConfigWindow(180000);
    setLeds(false, false);
  } else if (wakeCause == ESP_SLEEP_WAKEUP_UNDEFINED || bat.usbCharging) {
    // Give FrameHub browser 4s to connect when plugged into USB-C
    runUsbConfigWindow(4000);
  }

  bat = readBattery();
  Serial.printf("[boot] %s | '%s' | Battery %d%% (%dmV, usb=%d, full=%d, pmuWake=%d)\n",
                BOARD_ID, cfg.slug.c_str(), bat.pct, bat.mv,
                bat.usbCharging ? 1 : 0, bat.isFull ? 1 : 0, wokeFromPmuIrq ? 1 : 0);

  // A battery check-in between photo changes: sync, redraw only if needed, sleep again.
  if (wakeCause == ESP_SLEEP_WAKEUP_TIMER && !bat.usbCharging && isCheckinOnlyWake()) {
    g_wakeReason = "checkin";
    Serial.printf("[sched] Check-in wake (%llds until the next photo).\n",
                  static_cast<long long>(g_rotateDueS));
    g_checkinOnly = true;
    syncWithServer(bat);
    g_checkinOnly = false;
    bool rotated = redrawIfStale(isLowBattery(bat));
    goToDeepSleep(rotated, isLowBattery(bat));
  }

  syncWithServer(bat);

  prefs.begin("framehub", true);
  bool lowBatShown = prefs.getBool("low_bat_shown", false);
  String lastId = prefs.getString("last_id", "");
  prefs.end();

  if (bat.usbCharging) {
    // Plugged into USB-C: remove LOW BAT immediately and stay in LED charging monitor
    if (hasPendingPinnedPhoto() || lastId.isEmpty() || !wokeFromPmuIrq) {
      showNextCachedPhoto(false);
    } else if (lowBatShown && photoFs->exists(photoPath(lastId))) {
      // Woke directly from USB plug-in with LOW BAT on screen: re-render current photo cleanly
      renderPhotoById(lastId, false);
    }
    monitorUsbCharging();
  } else {
    showNextCachedPhoto(isLowBattery(bat));
  }

  goToDeepSleep(true, isLowBattery(bat));
}

void loop() {}
