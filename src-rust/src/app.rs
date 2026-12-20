use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Color32, Margin, RichText, Rounding, Stroke, Vec2,
};

use crate::audio_devices::{
    get_default_playback_device_id, get_endpoint_volume, get_playback_devices, set_endpoint_volume,
};
use crate::audio_mirror::AudioMirrorEngine;
use crate::eq::{EQ_LABELS, EQ_PRESETS};
use crate::models::{AudioDeviceInfo, AudioTransportType, MirrorTargetConfig, ReleaseInfo};
use crate::policy_config::set_default_playback_device;
use crate::settings::{load_settings, save_settings, AppSettings};
use crate::updater::{check_for_updates, download_and_run_installer, CURRENT_VERSION_STR};
use crate::virtual_output::{install_vb_cable_and_rename, rename_endpoint_to_twinaudio};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActiveTab {
    Devices,
    Settings,
    Guide,
}

enum BgEvent {
    DevicesRefreshed(Vec<AudioDeviceInfo>),
    UpdateChecked(Result<Option<ReleaseInfo>, String>, bool),
    UpdateInstalled(Result<(), String>),
    VirtualCableDone(Result<(), String>),
}

pub struct TwinAudioApp {
    settings: AppSettings,
    devices: Vec<AudioDeviceInfo>,
    engine: AudioMirrorEngine,
    active_tab: ActiveTab,
    expanded_balance: HashSet<String>,
    expanded_eq: HashSet<String>,
    primary_balance_open: bool,
    previous_default_id: Option<String>,
    status_message: Option<String>,
    available_release: Option<ReleaseInfo>,
    checking_updates: bool,
    installing_update: bool,
    installing_virtual: bool,
    last_device_poll: Instant,
    rx_bg: Receiver<BgEvent>,
    tx_bg: mpsc::Sender<BgEvent>,
}

impl TwinAudioApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_windows_font(&cc.egui_ctx);
        let settings = load_settings();
        let devices = get_playback_devices();
        let (tx_bg, rx_bg) = mpsc::channel();

        let mut app = Self {
            settings,
            devices,
            engine: AudioMirrorEngine::new(),
            active_tab: ActiveTab::Devices,
            expanded_balance: HashSet::new(),
            expanded_eq: HashSet::new(),
            primary_balance_open: false,
            previous_default_id: None,
            status_message: None,
            available_release: None,
            checking_updates: false,
            installing_update: false,
            installing_virtual: false,
            last_device_poll: Instant::now(),
            rx_bg,
            tx_bg,
        };

        app.reconcile_devices();

        if app.settings.auto_mirror_on_start {
            app.start_mirroring(true);
        }

        if app.settings.check_updates_on_start {
            app.trigger_update_check(true);
        }

        app
    }

    fn reconcile_devices(&mut self) {
        if self.devices.is_empty() {
            return;
        }

        let primary_valid = self
            .settings
            .primary_device_id
            .as_ref()
            .is_some_and(|id| self.devices.iter().any(|d| &d.id == id));

        if !primary_valid {
            let pick = self
                .devices
                .iter()
                .find(|d| d.transport == AudioTransportType::Virtual)
                .or_else(|| self.devices.iter().find(|d| d.is_default))
                .or_else(|| self.devices.first())
                .map(|d| d.id.clone());
            self.settings.primary_device_id = pick;
        }

        if let Some(pid) = &self.settings.primary_device_id {
            let (m, l, r, muted) = get_endpoint_volume(pid);
            self.settings.primary_volume = m;
            self.settings.primary_left_volume = l;
            self.settings.primary_right_volume = r;
            self.settings.is_primary_muted = muted;
        }

        self.settings
            .targets
            .retain(|t| self.devices.iter().any(|d| d.id == t.device_id));

        if self.settings.targets.is_empty() {
            let primary_id = self.settings.primary_device_id.as_deref();
            if let Some(second) = self
                .devices
                .iter()
                .find(|d| {
                    Some(d.id.as_str()) != primary_id
                        && matches!(
                            d.transport,
                            AudioTransportType::Usb | AudioTransportType::Bluetooth
                        )
                })
                .or_else(|| {
                    self.devices
                        .iter()
                        .find(|d| Some(d.id.as_str()) != primary_id)
                })
            {
                self.settings.targets.push(MirrorTargetConfig {
                    device_id: second.id.clone(),
                    ..Default::default()
                });
            }
        }
    }

    fn trigger_device_refresh(&self) {
        let tx = self.tx_bg.clone();
        thread::spawn(move || {
            let devs = get_playback_devices();
            let _ = tx.send(BgEvent::DevicesRefreshed(devs));
        });
    }

    fn trigger_update_check(&mut self, silent: bool) {
        if self.checking_updates {
            return;
        }
        self.checking_updates = true;
        let tx = self.tx_bg.clone();
        thread::spawn(move || {
            let res = check_for_updates();
            let _ = tx.send(BgEvent::UpdateChecked(res, silent));
        });
    }

    fn trigger_update_install(&mut self, release: ReleaseInfo) {
        if self.installing_update {
            return;
        }
        self.installing_update = true;
        let tx = self.tx_bg.clone();
        thread::spawn(move || {
            let res = download_and_run_installer(&release);
            let _ = tx.send(BgEvent::UpdateInstalled(res));
        });
    }

    fn start_mirroring(&mut self, silent: bool) {
        let Some(primary_id) = self.settings.primary_device_id.clone() else {
            if !silent {
                self.status_message = Some("Please select a Primary Source device.".to_string());
            }
            return;
        };

        if self.settings.auto_switch_default_device {
            if let Some(cur_def) = get_default_playback_device_id() {
                if cur_def != primary_id {
                    self.previous_default_id.get_or_insert(cur_def);
                    set_default_playback_device(&primary_id);
                }
            }
        }

        let transports: HashMap<String, AudioTransportType> = self
            .devices
            .iter()
            .map(|d| (d.id.clone(), d.transport))
            .collect();

        match self.engine.start(
            &primary_id,
            &self.settings.targets,
            self.settings.buffer_latency_ms,
            self.settings.sync_windows_volume,
            &transports,
        ) {
            Ok(()) => {
                if !self.engine.last_failed_outputs.is_empty() && !silent {
                    let failed: Vec<String> = self
                        .engine
                        .last_failed_outputs
                        .iter()
                        .map(|(id, err)| {
                            let name = self
                                .devices
                                .iter()
                                .find(|d| &d.id == id)
                                .map(|d| d.friendly_name.as_str())
                                .unwrap_or(id.as_str());
                            format!("{name}: {err}")
                        })
                        .collect();
                    self.status_message = Some(format!("Warning: {}", failed.join(" | ")));
                } else {
                    self.status_message = None;
                }
                save_settings(&self.settings);
            }
            Err(e) => {
                self.restore_default_if_needed();
                if !silent {
                    self.status_message = Some(e);
                }
            }
        }
    }

    fn stop_mirroring(&mut self) {
        self.engine.stop();
        self.restore_default_if_needed();
        self.status_message = None;
    }

    fn restore_default_if_needed(&mut self) {
        if let Some(prev) = self.previous_default_id.take() {
            set_default_playback_device(&prev);
        }
    }

    fn process_bg_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.rx_bg.try_recv() {
            match ev {
                BgEvent::DevicesRefreshed(devs) => {
                    self.devices = devs;
                    self.reconcile_devices();
                }
                BgEvent::UpdateChecked(res, silent) => {
                    self.checking_updates = false;
                    match res {
                        Ok(Some(rel)) => self.available_release = Some(rel),
                        Ok(None) => {
                            if !silent {
                                self.status_message = Some(format!(
                                    "You are running the latest version ({CURRENT_VERSION_STR})."
                                ));
                            }
                        }
                        Err(e) => {
                            if !silent {
                                self.status_message = Some(format!("Update check failed: {e}"));
                            }
                        }
                    }
                }
                BgEvent::UpdateInstalled(res) => {
                    self.installing_update = false;
                    match res {
                        Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                        Err(e) => self.status_message = Some(format!("Update failed: {e}")),
                    }
                }
                BgEvent::VirtualCableDone(res) => {
                    self.installing_virtual = false;
                    match res {
                        Ok(()) => {
                            let devs = get_playback_devices();
                            if let Some(vdev) =
                                devs.iter().find(|d| d.transport == AudioTransportType::Virtual)
                            {
                                let _ = rename_endpoint_to_twinaudio(&vdev.id);
                            }
                            self.devices = get_playback_devices();
                            if let Some(vdev) = self
                                .devices
                                .iter()
                                .find(|d| d.transport == AudioTransportType::Virtual)
                            {
                                self.settings.primary_device_id = Some(vdev.id.clone());
                                save_settings(&self.settings);
                            }
                            self.status_message =
                                Some("TwinAudio Virtual Output is ready in Windows!".to_string());
                        }
                        Err(e) => self.status_message = Some(e),
                    }
                }
            }
        }
    }

    fn render_header(&mut self, ui: &mut egui::Ui, p: &ThemePalette) {
        ui.horizontal(|ui| {
            // App Title + Live Status Pill
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("TwinAudio")
                            .size(22.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    pill_badge(ui, CURRENT_VERSION_STR, p.card_bg, p.primary_accent, p.card_border);

                    let running = self.engine.is_running();
                    if running {
                        pill_badge(
                            ui,
                            &format!("● Live ({})", self.engine.active_output_count),
                            Color32::from_rgba_unmultiplied(16, 185, 129, 30),
                            Color32::from_rgb(16, 185, 129),
                            Color32::from_rgb(16, 185, 129),
                        );
                    }
                });
                ui.label(
                    RichText::new("Play identical audio on 2, 3, or 10+ headphones & speakers")
                        .size(12.0)
                        .color(p.text_secondary),
                );
            });

            // Right-side quick actions
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let is_light = self.settings.theme == "light";
                let theme_lbl = if is_light { "🌙 Dark" } else { "☀ Light" };
                if ui
                    .button(theme_lbl)
                    .on_hover_text("Switch between Dark and Light theme")
                    .clicked()
                {
                    self.settings.theme = if is_light {
                        "dark".to_string()
                    } else {
                        "light".to_string()
                    };
                    save_settings(&self.settings);
                }

                let upd_lbl = if self.checking_updates {
                    "Checking..."
                } else if self.available_release.is_some() {
                    "Update Ready!"
                } else {
                    "Updates"
                };
                if ui
                    .add_enabled(!self.checking_updates, egui::Button::new(upd_lbl))
                    .on_hover_text("Check GitHub Releases for a newer version")
                    .clicked()
                {
                    self.trigger_update_check(false);
                }
            });
        });

        ui.add_space(12.0);

        // Segmented Navigation Bar
        egui::Frame::none()
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0_f32, p.card_border))
            .rounding(Rounding::same(10.0))
            .inner_margin(Margin::same(4.0))
            .show(ui, |ui| {
                ui.columns(3, |cols| {
                    self.nav_tab_button(&mut cols[0], ActiveTab::Devices, "🎧  Devices", p);
                    self.nav_tab_button(&mut cols[1], ActiveTab::Settings, "⚙  Settings", p);
                    self.nav_tab_button(&mut cols[2], ActiveTab::Guide, "❓  Quick Guide", p);
                });
            });
    }

    fn nav_tab_button(
        &mut self,
        ui: &mut egui::Ui,
        tab: ActiveTab,
        label: &str,
        p: &ThemePalette,
    ) {
        let selected = self.active_tab == tab;
        let fill = if selected {
            p.primary_accent
        } else {
            Color32::TRANSPARENT
        };
        let text_color = if selected {
            Color32::WHITE
        } else {
            p.text_secondary
        };

        let btn = egui::Button::new(RichText::new(label).size(13.0).strong().color(text_color))
            .fill(fill)
            .stroke(Stroke::NONE)
            .rounding(Rounding::same(7.0))
            .min_size(Vec2::new(ui.available_width(), 32.0));

        if ui.add(btn).clicked() {
            self.active_tab = tab;
        }
    }

    fn render_update_banner(&mut self, ui: &mut egui::Ui) {
        if let Some(rel) = self.available_release.clone() {
            egui::Frame::none()
                .fill(Color32::from_rgb(23, 37, 84))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(59, 130, 246)))
                .rounding(Rounding::same(10.0))
                .inner_margin(Margin::same(10.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(format!("New update available: {}", rel.tag_name))
                                .strong()
                                .color(Color32::from_rgb(147, 197, 253)),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let lbl = if self.installing_update {
                                "Installing..."
                            } else {
                                "Install Now"
                            };
                            if ui
                                .add_enabled(!self.installing_update, egui::Button::new(lbl))
                                .clicked()
                            {
                                self.trigger_update_install(rel);
                            }
                        });
                    });
                });
            ui.add_space(10.0);
        }
    }

    fn render_devices_tab(&mut self, ui: &mut egui::Ui, p: &ThemePalette) {
        // Optional warning/status strip
        if let Some(msg) = &self.status_message {
            egui::Frame::none()
                .fill(Color32::from_rgba_unmultiplied(245, 158, 11, 24))
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(245, 158, 11)))
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::symmetric(12.0, 8.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(msg).size(12.0).color(p.text_primary));
                    });
                });
            ui.add_space(8.0);
        }

        // Section 1: Primary Source
        card_frame(p).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("SOURCE  •  Where Windows plays sound")
                        .size(11.5)
                        .strong()
                        .color(p.primary_accent),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let peak = if self.engine.is_running() {
                        self.engine.input_peak()
                    } else {
                        0.0
                    };
                    draw_meter_bar(ui, peak, 90.0, 7.0, p.meter_track, p.primary_accent);

                    if let Some(pid) = &self.settings.primary_device_id {
                        if let Some(dev) = self.devices.iter().find(|d| &d.id == pid) {
                            pill_badge(ui, &dev.format_badge(), p.window_bg, p.text_secondary, p.card_border);
                        }
                    }
                });
            });

            ui.add_space(6.0);

            ui.horizontal(|ui| {
                let selected_label = self
                    .settings
                    .primary_device_id
                    .as_ref()
                    .and_then(|id| self.devices.iter().find(|d| &d.id == id))
                    .map(|d| d.display_label())
                    .unwrap_or_else(|| "Select Primary Device".to_string());

                let mut changed_primary = false;
                egui::ComboBox::from_id_salt("primary_combo_v3")
                    .width(ui.available_width() - 44.0)
                    .selected_text(selected_label)
                    .show_ui(ui, |ui| {
                        for dev in &self.devices {
                            let sel = self.settings.primary_device_id.as_deref() == Some(&dev.id);
                            if ui.selectable_label(sel, dev.display_label()).clicked() {
                                self.settings.primary_device_id = Some(dev.id.clone());
                                changed_primary = true;
                            }
                        }
                    });

                if ui
                    .button("↻")
                    .on_hover_text("Refresh connected audio devices")
                    .clicked()
                {
                    self.trigger_device_refresh();
                }

                if changed_primary {
                    if let Some(pid) = &self.settings.primary_device_id {
                        let (m, l, r, muted) = get_endpoint_volume(pid);
                        self.settings.primary_volume = m;
                        self.settings.primary_left_volume = l;
                        self.settings.primary_right_volume = r;
                        self.settings.is_primary_muted = muted;
                    }
                    save_settings(&self.settings);
                    if self.engine.is_running() {
                        self.start_mirroring(true);
                    }
                }
            });

            ui.add_space(8.0);

            // Primary Volume + Mute + Optional Balance + Virtual Output setup
            let mut vol_pct = (self.settings.primary_volume * 100.0).round();
            let mut changed_pvol = false;

            ui.horizontal(|ui| {
                ui.label(RichText::new("🔊").size(14.0));
                if ui
                    .add(egui::Slider::new(&mut vol_pct, 0.0..=100.0).show_value(false))
                    .on_hover_text("Primary device volume")
                    .changed()
                {
                    self.settings.primary_volume = vol_pct / 100.0;
                    changed_pvol = true;
                }
                ui.label(
                    RichText::new(format!("{:>3}%", vol_pct as i32))
                        .size(12.0)
                        .strong()
                        .color(p.text_primary),
                );

                let mute_lbl = if self.settings.is_primary_muted {
                    "Muted"
                } else {
                    "Mute"
                };
                if ui.button(mute_lbl).clicked() {
                    self.settings.is_primary_muted = !self.settings.is_primary_muted;
                    changed_pvol = true;
                }

                if ui
                    .selectable_label(self.primary_balance_open, "⚖ L/R")
                    .on_hover_text("Adjust Left / Right channel balance")
                    .clicked()
                {
                    self.primary_balance_open = !self.primary_balance_open;
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let vdev = self
                        .devices
                        .iter()
                        .find(|d| d.transport == AudioTransportType::Virtual)
                        .cloned();
                    let v_lbl = if self.installing_virtual {
                        "Installing..."
                    } else if let Some(ref vd) = vdev {
                        if vd.friendly_name.to_ascii_lowercase().contains("twinaudio") {
                            "✓ TwinAudio"
                        } else {
                            "Rename to TwinAudio"
                        }
                    } else {
                        "⚡ Virtual Output"
                    };
                    if ui
                        .add_enabled(!self.installing_virtual, egui::Button::new(v_lbl))
                        .on_hover_text("Setup a dedicated 'TwinAudio' output in Windows Sound Settings")
                        .clicked()
                    {
                        if let Some(vd) = vdev {
                            self.settings.primary_device_id = Some(vd.id.clone());
                            if !vd.friendly_name.to_ascii_lowercase().contains("twinaudio") {
                                let _ = rename_endpoint_to_twinaudio(&vd.id);
                                self.trigger_device_refresh();
                            }
                            save_settings(&self.settings);
                        } else {
                            self.installing_virtual = true;
                            let tx = self.tx_bg.clone();
                            thread::spawn(move || {
                                let res = install_vb_cable_and_rename();
                                let _ = tx.send(BgEvent::VirtualCableDone(res));
                            });
                        }
                    }
                });
            });

            if self.primary_balance_open {
                ui.add_space(6.0);
                let mut l_pct = (self.settings.primary_left_volume * 100.0).round();
                let mut r_pct = (self.settings.primary_right_volume * 100.0).round();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("L").strong().color(p.primary_accent));
                    if ui
                        .add(egui::Slider::new(&mut l_pct, 0.0..=100.0).show_value(false))
                        .changed()
                    {
                        self.settings.primary_left_volume = l_pct / 100.0;
                        changed_pvol = true;
                    }
                    ui.label(format!("{}%", l_pct as i32));
                    ui.add_space(8.0);
                    ui.label(RichText::new("R").strong().color(p.primary_accent));
                    if ui
                        .add(egui::Slider::new(&mut r_pct, 0.0..=100.0).show_value(false))
                        .changed()
                    {
                        self.settings.primary_right_volume = r_pct / 100.0;
                        changed_pvol = true;
                    }
                    ui.label(format!("{}%", r_pct as i32));
                    if ui.button("Reset").clicked() {
                        self.settings.primary_volume = 1.0;
                        self.settings.primary_left_volume = 1.0;
                        self.settings.primary_right_volume = 1.0;
                        self.settings.is_primary_muted = false;
                        changed_pvol = true;
                    }
                });
            }

            if changed_pvol {
                if let Some(pid) = &self.settings.primary_device_id {
                    set_endpoint_volume(
                        pid,
                        self.settings.primary_volume,
                        self.settings.primary_left_volume,
                        self.settings.primary_right_volume,
                        self.settings.is_primary_muted,
                    );
                }
                save_settings(&self.settings);
            }
        });

        ui.add_space(12.0);

        // Section 2: Outputs Header
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "OUTPUTS  •  Play together on ({})",
                    self.settings.targets.len()
                ))
                .size(12.0)
                .strong()
                .color(p.secondary_accent),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button("+ Add Device")
                    .on_hover_text("Add another pair of headphones or speaker")
                    .clicked()
                {
                    let used: HashSet<String> = self
                        .settings
                        .targets
                        .iter()
                        .map(|t| t.device_id.clone())
                        .collect();
                    let pid = self.settings.primary_device_id.as_deref();
                    if let Some(next) = self
                        .devices
                        .iter()
                        .find(|d| Some(d.id.as_str()) != pid && !used.contains(&d.id))
                        .or_else(|| self.devices.iter().find(|d| Some(d.id.as_str()) != pid))
                    {
                        self.settings.targets.push(MirrorTargetConfig {
                            device_id: next.id.clone(),
                            ..Default::default()
                        });
                        save_settings(&self.settings);
                        if self.engine.is_running() {
                            self.start_mirroring(true);
                        }
                    }
                }

                if ui
                    .button("+ Add All")
                    .on_hover_text("Add every connected playback device at once")
                    .clicked()
                {
                    let used: HashSet<String> = self
                        .settings
                        .targets
                        .iter()
                        .map(|t| t.device_id.clone())
                        .collect();
                    let pid = self.settings.primary_device_id.as_deref();
                    let mut added = false;
                    for dev in &self.devices {
                        if Some(dev.id.as_str()) != pid && !used.contains(&dev.id) {
                            self.settings.targets.push(MirrorTargetConfig {
                                device_id: dev.id.clone(),
                                ..Default::default()
                            });
                            added = true;
                        }
                    }
                    if added {
                        save_settings(&self.settings);
                        if self.engine.is_running() {
                            self.start_mirroring(true);
                        }
                    }
                }
            });
        });

        ui.add_space(6.0);

        // Scrollable Output Cards
        let scroll_height = (ui.available_height() - 62.0).max(160.0);
        let mut remove_idx: Option<usize> = None;
        let mut restart_needed = false;
        let mut save_needed = false;

        egui::ScrollArea::vertical()
            .max_height(scroll_height)
            .show(ui, |ui| {
                for idx in 0..self.settings.targets.len() {
                    card_frame(p).show(ui, |ui| {
                        let target = &mut self.settings.targets[idx];
                        let is_same = self.settings.primary_device_id.as_deref()
                            == Some(target.device_id.as_str());

                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("Device #{}", idx + 1))
                                    .size(13.0)
                                    .strong()
                                    .color(p.secondary_accent),
                            );
                            if is_same {
                                pill_badge(
                                    ui,
                                    "Same as Source",
                                    Color32::from_rgba_unmultiplied(245, 158, 11, 30),
                                    Color32::from_rgb(245, 158, 11),
                                    Color32::from_rgb(245, 158, 11),
                                );
                            }

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("✕").on_hover_text("Remove this output").clicked() {
                                    remove_idx = Some(idx);
                                }
                                if let Some(dev) =
                                    self.devices.iter().find(|d| d.id == target.device_id)
                                {
                                    pill_badge(
                                        ui,
                                        &dev.format_badge(),
                                        p.window_bg,
                                        p.text_secondary,
                                        p.card_border,
                                    );
                                }
                                let peak = if self.engine.is_running() {
                                    self.engine.target_peak(&target.device_id)
                                } else {
                                    0.0
                                };
                                draw_meter_bar(
                                    ui,
                                    peak,
                                    60.0,
                                    6.0,
                                    p.meter_track,
                                    Color32::from_rgb(16, 185, 129),
                                );
                            });
                        });

                        ui.add_space(6.0);

                        let cur_label = self
                            .devices
                            .iter()
                            .find(|d| d.id == target.device_id)
                            .map(|d| d.display_label())
                            .unwrap_or_else(|| "Select Output Device".to_string());

                        egui::ComboBox::from_id_salt(format!("target_v3_{idx}"))
                            .width(ui.available_width())
                            .selected_text(cur_label)
                            .show_ui(ui, |ui| {
                                for dev in &self.devices {
                                    let sel = dev.id == target.device_id;
                                    if ui.selectable_label(sel, dev.display_label()).clicked() {
                                        target.device_id = dev.id.clone();
                                        restart_needed = true;
                                        save_needed = true;
                                    }
                                }
                            });

                        ui.add_space(6.0);

                        let mut t_vol = (target.volume * 100.0).round();
                        let mut t_changed = false;

                        ui.horizontal(|ui| {
                            ui.label(RichText::new("🔊").size(14.0));
                            if ui
                                .add(egui::Slider::new(&mut t_vol, 0.0..=150.0).show_value(false))
                                .on_hover_text("Relative volume for this device (0% - 150%)")
                                .changed()
                            {
                                target.volume = t_vol / 100.0;
                                t_changed = true;
                            }
                            ui.label(
                                RichText::new(format!("{:>3}%", t_vol as i32))
                                    .size(12.0)
                                    .strong()
                                    .color(p.text_primary),
                            );

                            let ml = if target.is_muted { "Muted" } else { "Mute" };
                            if ui.button(ml).clicked() {
                                target.is_muted = !target.is_muted;
                                t_changed = true;
                            }

                            let bal_open = self.expanded_balance.contains(&target.device_id);
                            if ui
                                .selectable_label(bal_open, "⚖ L/R & Sync")
                                .on_hover_text("Adjust Left/Right balance and Sync Delay (ms) to eliminate delay between devices")
                                .clicked()
                            {
                                if bal_open {
                                    self.expanded_balance.remove(&target.device_id);
                                } else {
                                    self.expanded_balance.insert(target.device_id.clone());
                                }
                            }

                            let eq_open = self.expanded_eq.contains(&target.device_id);
                            let eq_lbl = if target.eq_enabled { "🎚 EQ ●" } else { "🎚 EQ" };
                            if ui
                                .selectable_label(eq_open, eq_lbl)
                                .on_hover_text("Customize 5-band Equalizer (Bass / Mids / Treble) for this device")
                                .clicked()
                            {
                                if eq_open {
                                    self.expanded_eq.remove(&target.device_id);
                                } else {
                                    self.expanded_eq.insert(target.device_id.clone());
                                }
                            }
                        });

                        if self.expanded_balance.contains(&target.device_id) {
                            ui.add_space(6.0);
                            let mut t_left = (target.left_volume * 100.0).round();
                            let mut t_right = (target.right_volume * 100.0).round();
                            ui.horizontal(|ui| {
                                ui.label(RichText::new("L").strong().color(p.secondary_accent));
                                if ui
                                    .add(
                                        egui::Slider::new(&mut t_left, 0.0..=100.0)
                                            .show_value(false),
                                    )
                                    .changed()
                                {
                                    target.left_volume = t_left / 100.0;
                                    t_changed = true;
                                }
                                ui.label(format!("{}%", t_left as i32));
                                ui.add_space(8.0);
                                ui.label(RichText::new("R").strong().color(p.secondary_accent));
                                if ui
                                    .add(
                                        egui::Slider::new(&mut t_right, 0.0..=100.0)
                                            .show_value(false),
                                    )
                                    .changed()
                                {
                                    target.right_volume = t_right / 100.0;
                                    t_changed = true;
                                }
                                ui.label(format!("{}%", t_right as i32));
                                if ui.button("Reset").clicked() {
                                    target.volume = 1.0;
                                    target.left_volume = 1.0;
                                    target.right_volume = 1.0;
                                    target.delay_ms = 0;
                                    target.is_muted = false;
                                    self.engine.update_target_delay(&target.device_id, 0);
                                    t_changed = true;
                                }
                            });
                            ui.add_space(4.0);
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new("Sync Delay")
                                        .size(11.5)
                                        .color(p.text_secondary),
                                );
                                let mut d_ms = target.delay_ms as f32;
                                if ui
                                    .add(egui::Slider::new(&mut d_ms, 0.0..=300.0).show_value(false))
                                    .on_hover_text("Add delay (ms) to this device if it plays earlier than another device (e.g. USB + Bluetooth)")
                                    .changed()
                                {
                                    target.delay_ms = d_ms.round() as u32;
                                    self.engine.update_target_delay(&target.device_id, target.delay_ms);
                                    save_needed = true;
                                }
                                ui.label(
                                    RichText::new(format!("{} ms", target.delay_ms))
                                        .size(11.5)
                                        .strong()
                                        .color(p.primary_accent),
                                );
                            });
                        }

                        if t_changed {
                            self.engine.update_target_volume(
                                &target.device_id,
                                target.volume,
                                target.left_volume,
                                target.right_volume,
                                target.is_muted,
                            );
                            save_needed = true;
                        }

                        if self.expanded_eq.contains(&target.device_id) {
                            ui.add_space(6.0);
                            let mut eq_changed = false;
                            egui::Frame::none()
                                .fill(p.window_bg)
                                .stroke(Stroke::new(1.0_f32, p.card_border))
                                .rounding(Rounding::same(8.0))
                                .inner_margin(Margin::same(10.0))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        if ui.checkbox(&mut target.eq_enabled, "Enable EQ").changed() {
                                            eq_changed = true;
                                        }
                                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                            for &(pname, pbands) in EQ_PRESETS.iter().rev() {
                                                if ui.small_button(pname).clicked() {
                                                    target.eq_bands = pbands;
                                                    target.eq_enabled = pname != "Flat";
                                                    eq_changed = true;
                                                }
                                            }
                                        });
                                    });
                                    ui.add_space(4.0);
                                    for b in 0..5 {
                                        ui.horizontal(|ui| {
                                            ui.label(
                                                RichText::new(format!("{:<11}", EQ_LABELS[b]))
                                                    .size(11.5)
                                                    .color(p.text_secondary),
                                            );
                                            if ui
                                                .add(
                                                    egui::Slider::new(&mut target.eq_bands[b], -12.0..=12.0)
                                                        .step_by(0.5)
                                                        .show_value(false),
                                                )
                                                .changed()
                                            {
                                                target.eq_enabled = true;
                                                eq_changed = true;
                                            }
                                            ui.label(
                                                RichText::new(format!("{:+.1} dB", target.eq_bands[b]))
                                                    .size(11.0)
                                                    .strong()
                                                    .color(p.secondary_accent),
                                            );
                                        });
                                    }
                                });

                            if eq_changed {
                                self.engine.update_target_eq(
                                    &target.device_id,
                                    target.eq_enabled,
                                    target.eq_bands,
                                );
                                save_needed = true;
                            }
                        }
                    });
                    ui.add_space(8.0);
                }
            });

        if let Some(idx) = remove_idx {
            self.settings.targets.remove(idx);
            save_needed = true;
            restart_needed = true;
        }
        if save_needed {
            save_settings(&self.settings);
        }
        if restart_needed && self.engine.is_running() {
            if self.settings.targets.is_empty() {
                self.stop_mirroring();
            } else {
                self.start_mirroring(true);
            }
        }

        // Big Bottom Start/Stop Action Button
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
            let running = self.engine.is_running();
            let btn_color = if running {
                Color32::from_rgb(225, 29, 72)
            } else {
                Color32::from_rgb(14, 165, 233)
            };
            let btn_text = if running {
                "⏹   Stop Mirroring"
            } else {
                "▶   Start Mirroring"
            };

            let btn = egui::Button::new(
                RichText::new(btn_text)
                    .size(16.0)
                    .strong()
                    .color(Color32::WHITE),
            )
            .fill(btn_color)
            .rounding(Rounding::same(12.0))
            .min_size(Vec2::new(ui.available_width(), 48.0));

            if ui.add(btn).clicked() {
                if running {
                    self.stop_mirroring();
                } else {
                    self.start_mirroring(false);
                }
            }
        });
    }

    fn render_settings_tab(&mut self, ui: &mut egui::Ui, p: &ThemePalette) {
        card_frame(p).show(ui, |ui| {
            ui.label(
                RichText::new("Audio & Sync Buffer")
                    .size(14.0)
                    .strong()
                    .color(p.primary_accent),
            );
            ui.label(
                RichText::new("Lower buffer = tighter lip-sync. Higher buffer = smoother wireless Bluetooth.")
                    .size(11.5)
                    .color(p.text_secondary),
            );
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                let mut lat = self.settings.buffer_latency_ms as f32;
                if ui
                    .add(egui::Slider::new(&mut lat, 10.0..=300.0).show_value(false))
                    .changed()
                {
                    self.settings.buffer_latency_ms = lat.round() as u32;
                    save_settings(&self.settings);
                }
                ui.label(
                    RichText::new(format!("{} ms", self.settings.buffer_latency_ms))
                        .strong()
                        .color(p.primary_accent),
                );
            });

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("Presets:").size(12.0).color(p.text_secondary));
                for (name, ms) in [("USB (25ms)", 25u32), ("Mixed (60ms)", 60), ("Bluetooth (120ms)", 120)] {
                    if ui.selectable_label(self.settings.buffer_latency_ms == ms, name).clicked() {
                        self.settings.buffer_latency_ms = ms;
                        save_settings(&self.settings);
                    }
                }
            });
        });

        ui.add_space(10.0);

        card_frame(p).show(ui, |ui| {
            ui.label(
                RichText::new("Windows Integration & Volume")
                    .size(14.0)
                    .strong()
                    .color(p.secondary_accent),
            );
            ui.add_space(6.0);

            if ui
                .checkbox(
                    &mut self.settings.sync_windows_volume,
                    "Sync Windows volume slider to all outputs (50% on PC = 50% everywhere)",
                )
                .changed()
            {
                save_settings(&self.settings);
                if self.engine.is_running() {
                    self.start_mirroring(true);
                }
            }
            if ui
                .checkbox(
                    &mut self.settings.auto_switch_default_device,
                    "Auto-switch Windows default output to Primary Source while mirroring",
                )
                .changed()
            {
                save_settings(&self.settings);
            }
            if ui
                .checkbox(
                    &mut self.settings.auto_mirror_on_start,
                    "Automatically start mirroring when TwinAudio opens",
                )
                .changed()
            {
                save_settings(&self.settings);
            }
            if ui
                .checkbox(
                    &mut self.settings.check_updates_on_start,
                    "Check GitHub Releases for updates on startup",
                )
                .changed()
            {
                save_settings(&self.settings);
            }
        });
    }

    fn render_guide_tab(&mut self, ui: &mut egui::Ui, p: &ThemePalette) {
        let steps = [
            (
                "1. Pick Your Primary Source",
                "Select where Windows sends sound. Click '⚡ Virtual Output' on the Devices tab to install a dedicated 'TwinAudio' output in Windows Sound Settings.",
                p.primary_accent,
            ),
            (
                "2. Add 2, 3, or 10+ Outputs",
                "Click '+ Add Device' or '+ Add All' to select every pair of USB headphones, Bluetooth headsets, or speakers you want to play together.",
                p.secondary_accent,
            ),
            (
                "3. Press Start & Use Normal Volume",
                "Press 'Start Mirroring'. Your Windows taskbar volume slider and keyboard Vol+/Vol-/Mute keys will control all connected devices together!",
                Color32::from_rgb(16, 185, 129),
            ),
        ];

        for (title, body, accent) in steps {
            card_frame(p).show(ui, |ui| {
                ui.label(RichText::new(title).size(14.0).strong().color(accent));
                ui.add_space(4.0);
                ui.label(RichText::new(body).size(12.5).color(p.text_primary));
            });
            ui.add_space(8.0);
        }
    }
}

impl eframe::App for TwinAudioApp {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.stop_mirroring();
        save_settings(&self.settings);
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.process_bg_events(ctx);

        if self.engine.is_running() {
            ctx.request_repaint_after(Duration::from_millis(45));
        } else if self.last_device_poll.elapsed() > Duration::from_secs(4) {
            self.last_device_poll = Instant::now();
            self.trigger_device_refresh();
        }

        let is_light = self.settings.theme == "light";
        let palette = ThemePalette::new(is_light);
        apply_egui_theme(ctx, &palette);

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(palette.window_bg).inner_margin(Margin::same(18.0)))
            .show(ctx, |ui| {
                self.render_header(ui, &palette);
                ui.add_space(10.0);
                self.render_update_banner(ui);

                match self.active_tab {
                    ActiveTab::Devices => self.render_devices_tab(ui, &palette),
                    ActiveTab::Settings => self.render_settings_tab(ui, &palette),
                    ActiveTab::Guide => self.render_guide_tab(ui, &palette),
                }
            });
    }
}

struct ThemePalette {
    window_bg: Color32,
    card_bg: Color32,
    card_border: Color32,
    text_primary: Color32,
    text_secondary: Color32,
    meter_track: Color32,
    primary_accent: Color32,
    secondary_accent: Color32,
    is_light: bool,
}

impl ThemePalette {
    fn new(is_light: bool) -> Self {
        if is_light {
            Self {
                window_bg: Color32::from_rgb(241, 245, 249),
                card_bg: Color32::WHITE,
                card_border: Color32::from_rgb(203, 213, 225),
                text_primary: Color32::from_rgb(15, 23, 42),
                text_secondary: Color32::from_rgb(71, 85, 105),
                meter_track: Color32::from_rgb(226, 232, 240),
                primary_accent: Color32::from_rgb(2, 132, 199),
                secondary_accent: Color32::from_rgb(124, 58, 237),
                is_light: true,
            }
        } else {
            Self {
                window_bg: Color32::from_rgb(15, 23, 42),
                card_bg: Color32::from_rgb(30, 41, 59),
                card_border: Color32::from_rgb(51, 65, 85),
                text_primary: Color32::from_rgb(248, 250, 252),
                text_secondary: Color32::from_rgb(148, 163, 184),
                meter_track: Color32::from_rgb(15, 23, 42),
                primary_accent: Color32::from_rgb(56, 189, 248),
                secondary_accent: Color32::from_rgb(167, 139, 250),
                is_light: false,
            }
        }
    }
}

fn card_frame(p: &ThemePalette) -> egui::Frame {
    egui::Frame::none()
        .fill(p.card_bg)
        .stroke(Stroke::new(1.0_f32, p.card_border))
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::same(14.0))
}

fn pill_badge(ui: &mut egui::Ui, text: &str, bg: Color32, fg: Color32, border: Color32) {
    egui::Frame::none()
        .fill(bg)
        .stroke(Stroke::new(1.0_f32, border))
        .rounding(Rounding::same(99.0))
        .inner_margin(Margin::symmetric(8.0, 2.0))
        .show(ui, |ui| {
            ui.label(RichText::new(text).size(10.5).strong().color(fg));
        });
}

fn draw_meter_bar(
    ui: &mut egui::Ui,
    peak: f32,
    width: f32,
    height: f32,
    track: Color32,
    fill: Color32,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), egui::Sense::hover());
    let rounding = Rounding::same(height * 0.5);
    ui.painter().rect_filled(rect, rounding, track);
    let clamped = peak.clamp(0.0, 1.0);
    if clamped > 0.01 {
        let mut fill_rect = rect;
        fill_rect.set_width(width * clamped);
        ui.painter().rect_filled(fill_rect, rounding, fill);
    }
}

fn apply_egui_theme(ctx: &egui::Context, p: &ThemePalette) {
    let mut visuals = if p.is_light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    visuals.window_fill = p.card_bg;
    visuals.panel_fill = p.window_bg;
    visuals.widgets.noninteractive.fg_stroke.color = p.text_primary;
    visuals.widgets.inactive.bg_fill = if p.is_light {
        Color32::from_rgb(226, 232, 240)
    } else {
        Color32::from_rgb(30, 41, 59)
    };
    visuals.selection.bg_fill = p.primary_accent;
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.slider_width = 240.0;
    style.spacing.button_padding = Vec2::new(10.0, 5.0);
    style.spacing.item_spacing = Vec2::new(8.0, 7.0);
    ctx.set_style(style);
}

fn install_windows_font(ctx: &egui::Context) {
    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf") {
        let mut fonts = egui::FontDefinitions::default();
        fonts
            .font_data
            .insert("segoeui".to_owned(), egui::FontData::from_owned(bytes));
        fonts
            .families
            .entry(egui::FontFamily::Proportional)
            .or_default()
            .insert(0, "segoeui".to_owned());
        ctx.set_fonts(fonts);
    }
}
