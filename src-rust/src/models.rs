use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum AudioTransportType {
    Other,
    Usb,
    Bluetooth,
    Virtual,
}

#[derive(Debug, Clone)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub friendly_name: String,
    pub is_default: bool,
    pub transport: AudioTransportType,
    pub sample_rate: u32,
    pub channels: u16,
}

impl AudioDeviceInfo {
    pub fn display_label(&self) -> String {
        if self.is_default {
            format!("{} (Default)", self.friendly_name)
        } else {
            self.friendly_name.clone()
        }
    }

    pub fn format_badge(&self) -> String {
        let kind = match self.transport {
            AudioTransportType::Usb => "USB",
            AudioTransportType::Bluetooth => "Bluetooth",
            AudioTransportType::Virtual => "Virtual",
            AudioTransportType::Other => "Audio",
        };
        format!(
            "{} • {:.1} kHz • {}ch",
            kind,
            self.sample_rate as f64 / 1000.0,
            self.channels
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MirrorTargetConfig {
    pub device_id: String,
    pub volume: f32,
    pub left_volume: f32,
    pub right_volume: f32,
    pub is_muted: bool,
    pub delay_ms: u32,
    pub eq_enabled: bool,
    pub eq_bands: [f32; 5],
}

impl Default for MirrorTargetConfig {
    fn default() -> Self {
        Self {
            device_id: String::new(),
            volume: 1.0,
            left_volume: 1.0,
            right_volume: 1.0,
            is_muted: false,
            delay_ms: 0,
            eq_enabled: false,
            eq_bands: [0.0; 5],
        }
    }
}

#[derive(Debug, Clone)]
pub struct ReleaseInfo {
    pub tag_name: String,
    #[allow(dead_code)]
    pub version: (u32, u32, u32),
    pub html_url: String,
    pub installer_download_url: Option<String>,
    #[allow(dead_code)]
    pub installer_file_name: Option<String>,
}
