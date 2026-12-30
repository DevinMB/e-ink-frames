use std::collections::HashSet;
use std::path::PathBuf;

pub const FIRMWARE_VERSION: &str = "2.4.9";
pub const FIRMWARE_BOARD_ID: &str = "waveshare-photopainter-73";
pub const MAX_UPLOAD_BYTES: usize = 15 * 1024 * 1024; // 15 MiB hard cap
pub const MAX_IMAGE_PIXELS: u64 = 40_000_000; // 40 MP decompression-bomb cap
pub const MAX_IMAGE_DIM: u32 = 12_000;

#[derive(Clone, Copy)]
pub struct BoardFirmwareSpec {
    pub key: &'static str,
    pub board_id: &'static str,
    pub name: &'static str,
    pub short_name: &'static str,
    pub chip_family: &'static str,
    pub subdir: &'static str,
    pub flash_budget_bytes: i64,
    pub usb_vendor_ids: &'static [u16],
    pub usb_product_ids: &'static [u16],
    pub parts: &'static [(&'static str, u32)],
}

pub const FIRMWARE_PARTS_S3: &[(&str, u32)] = &[
    ("bootloader.bin", 0x0000),
    ("partitions.bin", 0x8000),
    ("boot_app0.bin", 0xE000),
    ("firmware.bin", 0x10000),
];

pub const FIRMWARE_PARTS_S2: &[(&str, u32)] = &[
    ("bootloader.bin", 0x1000),
    ("partitions.bin", 0x8000),
    ("boot_app0.bin", 0xE000),
    ("firmware.bin", 0x10000),
];

pub const BOARD_ID_709: &str = "waveshare-709-feathers3d";

pub const BOARD_SPECS: &[BoardFirmwareSpec] = &[
    BoardFirmwareSpec {
        key: "photopainter_73",
        board_id: "waveshare-photopainter-73",
        name: "Waveshare ESP32-S3-PhotoPainter 7.3\" (16MB Flash + MicroSD + AXP2101)",
        short_name: "PhotoPainter S3 (16MB)",
        chip_family: "ESP32-S3",
        subdir: "",
        flash_budget_bytes: 11_500_000,
        usb_vendor_ids: &[0x303A, 0x1A86, 0x10C4],
        usb_product_ids: &[0x1001, 0x0009],
        parts: FIRMWARE_PARTS_S3,
    },
    BoardFirmwareSpec {
        key: "inky_feather_s2",
        board_id: "inky-impression-73-feather-s2",
        name: "Pimoroni Inky Impression 7.3\" + Adafruit ESP32-S2 Feather (4MB + MAX17048)",
        short_name: "Inky + Feather S2 (4MB)",
        chip_family: "ESP32-S2",
        subdir: "inky_feather_s2",
        flash_budget_bytes: 850_000,
        usb_vendor_ids: &[0x239A, 0x303A],
        usb_product_ids: &[0x80EB, 0x80EC, 0x00EB, 0x0002],
        parts: FIRMWARE_PARTS_S2,
    },
    BoardFirmwareSpec {
        key: "feathers3d_709",
        board_id: BOARD_ID_709,
        name: "Waveshare 7.09\" HAT+ (E) + FeatherS3[D] (16MB + MAX17048)",
        short_name: "7.09\" + FeatherS3[D] (16MB)",
        chip_family: "ESP32-S3",
        subdir: "feathers3d_709",
        flash_budget_bytes: 11_500_000,
        usb_vendor_ids: &[0x303A],
        usb_product_ids: &[0x80D6],
        parts: FIRMWARE_PARTS_S3,
    },
];

pub fn resolve_board_spec(key_or_id: Option<&str>) -> &'static BoardFirmwareSpec {
    if let Some(q) = key_or_id {
        if let Some(b) = BOARD_SPECS
            .iter()
            .find(|b| b.key == q || b.board_id == q)
        {
            return b;
        }
    }
    &BOARD_SPECS[0]
}

#[derive(Clone)]
pub struct AppConfig {
    pub data_dir: PathBuf,
    pub media_dir: PathBuf,
    pub db_path: PathBuf,
    pub static_dir: PathBuf,
    pub firmware_dir: PathBuf,
    pub app_commit: String,
    pub fallback_secret: String,
    pub admin_password_override: Option<String>,
    pub google_client_id_override: Option<String>,
    pub google_client_secret_override: Option<String>,
    pub admin_emails_override: Option<String>,
    pub auth_secret_override: Option<String>,
    pub public_base_url_override: Option<String>,
    pub wifi_key_override: Option<String>,
    pub low_battery_threshold: i64,
    pub low_battery_webhook_url: String,
}

impl AppConfig {
    pub fn from_env() -> Self {
        let data_dir = PathBuf::from(
            std::env::var("DATA_DIR")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| "/data".to_string()),
        );
        let static_dir = PathBuf::from(
            std::env::var("STATIC_DIR")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    if PathBuf::from("/app/static").is_dir() {
                        "/app/static".to_string()
                    } else if PathBuf::from("server/app/static").is_dir() {
                        "server/app/static".to_string()
                    } else {
                        "../server/app/static".to_string()
                    }
                }),
        );
        let firmware_dir = PathBuf::from(
            std::env::var("FIRMWARE_DIR")
                .ok()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or_else(|| {
                    if PathBuf::from("/app/firmware_dist").is_dir() {
                        "/app/firmware_dist".to_string()
                    } else if PathBuf::from("server/app/firmware_dist").is_dir() {
                        "server/app/firmware_dist".to_string()
                    } else {
                        "../server/app/firmware_dist".to_string()
                    }
                }),
        );
        let app_commit = std::env::var("APP_COMMIT").unwrap_or_else(|_| "dev".to_string());
        let low_battery_threshold = std::env::var("LOW_BATTERY_THRESHOLD")
            .ok()
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(20);
        let low_battery_webhook_url = std::env::var("LOW_BATTERY_WEBHOOK_URL")
            .unwrap_or_default()
            .trim()
            .to_string();

        let mut rng_bytes = [0u8; 32];
        crate::crypto::fill_random(&mut rng_bytes);
        let fallback_secret = hex::encode(rng_bytes);

        let media_dir = data_dir.join("media");
        let db_path = data_dir.join("framehub.db");

        Self {
            data_dir,
            media_dir,
            db_path,
            static_dir,
            firmware_dir,
            app_commit,
            fallback_secret,
            admin_password_override: None,
            google_client_id_override: None,
            google_client_secret_override: None,
            admin_emails_override: None,
            auth_secret_override: None,
            public_base_url_override: None,
            wifi_key_override: None,
            low_battery_threshold,
            low_battery_webhook_url,
        }
    }

    pub fn for_test(data_dir: PathBuf, static_dir: PathBuf, firmware_dir: PathBuf) -> Self {
        let mut cfg = Self::from_env();
        cfg.media_dir = data_dir.join("media");
        cfg.db_path = data_dir.join("framehub.db");
        cfg.data_dir = data_dir;
        cfg.static_dir = static_dir;
        cfg.firmware_dir = firmware_dir;
        cfg.admin_password_override = Some(String::new());
        cfg.google_client_id_override = Some(String::new());
        cfg.google_client_secret_override = Some(String::new());
        cfg.admin_emails_override = Some(String::new());
        cfg.auth_secret_override = Some("test-auth-secret-framehub-rust-v3".to_string());
        cfg.public_base_url_override = Some(String::new());
        cfg.wifi_key_override = Some("test-wifi-key-framehub-rust-v3".to_string());
        cfg
    }

    pub fn admin_password(&self) -> String {
        if let Some(ref v) = self.admin_password_override {
            return v.trim().to_string();
        }
        std::env::var("ADMIN_PASSWORD")
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    pub fn google_client_id(&self) -> String {
        if let Some(ref v) = self.google_client_id_override {
            return v.trim().to_string();
        }
        std::env::var("GOOGLE_CLIENT_ID")
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    pub fn google_client_secret(&self) -> String {
        if let Some(ref v) = self.google_client_secret_override {
            return v.trim().to_string();
        }
        std::env::var("GOOGLE_CLIENT_SECRET")
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    pub fn google_enabled(&self) -> bool {
        !self.google_client_id().is_empty() && !self.google_client_secret().is_empty()
    }

    pub fn auth_required(&self) -> bool {
        !self.admin_password().is_empty() || self.google_enabled()
    }

    pub fn admin_emails(&self) -> HashSet<String> {
        let raw = if let Some(ref v) = self.admin_emails_override {
            v.clone()
        } else {
            std::env::var("ADMIN_EMAILS").unwrap_or_default()
        };
        raw.split(',')
            .map(|s| s.trim().to_lowercase())
            .filter(|s| !s.is_empty())
            .collect()
    }

    pub fn auth_secret(&self) -> Vec<u8> {
        let s = if let Some(ref v) = self.auth_secret_override {
            v.trim().to_string()
        } else {
            std::env::var("AUTH_SECRET")
                .unwrap_or_default()
                .trim()
                .to_string()
        };
        if s.is_empty() {
            self.fallback_secret.as_bytes().to_vec()
        } else {
            s.into_bytes()
        }
    }

    pub fn public_base_url(&self) -> String {
        if let Some(ref v) = self.public_base_url_override {
            return v.trim().trim_end_matches('/').to_string();
        }
        std::env::var("PUBLIC_BASE_URL")
            .unwrap_or_default()
            .trim()
            .trim_end_matches('/')
            .to_string()
    }

    pub fn wifi_encryption_key(&self) -> String {
        if let Some(ref v) = self.wifi_key_override {
            return v.trim().to_string();
        }
        std::env::var("WIFI_ENCRYPTION_KEY")
            .unwrap_or_default()
            .trim()
            .to_string()
    }

    pub fn metrics_token(&self) -> String {
        std::env::var("METRICS_TOKEN")
            .unwrap_or_default()
            .trim()
            .to_string()
    }
}
