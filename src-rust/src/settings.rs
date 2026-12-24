use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

use crate::models::MirrorTargetConfig;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub primary_device_id: Option<String>,
    pub targets: Vec<MirrorTargetConfig>,
    pub primary_volume: f32,
    pub primary_left_volume: f32,
    pub primary_right_volume: f32,
    pub is_primary_muted: bool,
    pub buffer_latency_ms: u32,
    pub auto_mirror_on_start: bool,
    pub auto_reconnect: bool,
    pub auto_switch_default_device: bool,
    pub sync_windows_volume: bool,
    pub check_updates_on_start: bool,
    pub minimize_to_tray: bool,
    pub close_to_tray: bool,
    pub tray_hint_shown: bool,
    pub language: String,
    pub theme: String,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            primary_device_id: None,
            targets: Vec::new(),
            primary_volume: 1.0,
            primary_left_volume: 1.0,
            primary_right_volume: 1.0,
            is_primary_muted: false,
            buffer_latency_ms: 25,
            auto_mirror_on_start: false,
            auto_reconnect: true,
            auto_switch_default_device: true,
            sync_windows_volume: true,
            check_updates_on_start: true,
            minimize_to_tray: true,
            close_to_tray: true,
            tray_hint_shown: false,
            language: "en".to_string(),
            theme: "dark".to_string(),
        }
    }
}

fn settings_path() -> PathBuf {
    let app_data = std::env::var("APPDATA").unwrap_or_else(|_| ".".to_string());
    let dir = PathBuf::from(app_data).join("TwinAudio");
    let _ = fs::create_dir_all(&dir);
    dir.join("settings-rust.json")
}

pub fn load_settings() -> AppSettings {
    let path = settings_path();
    if let Ok(data) = fs::read_to_string(path) {
        let clean = data.trim_start_matches('\u{feff}');
        if let Ok(parsed) = serde_json::from_str::<AppSettings>(clean) {
            return parsed;
        }
    }
    AppSettings::default()
}

pub fn save_settings(settings: &AppSettings) {
    let path = settings_path();
    if let Ok(json) = serde_json::to_string_pretty(settings) {
        let _ = fs::write(path, json);
    }
}
