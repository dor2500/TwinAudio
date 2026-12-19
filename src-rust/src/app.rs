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
use crate::models::{AudioDeviceInfo, AudioTransportType, MirrorTargetConfig, ReleaseInfo};
use crate::policy_config::set_default_playback_device;
use crate::settings::{load_settings, save_settings, AppSettings};
use crate::updater::{check_for_updates, download_and_run_installer, CURRENT_VERSION_STR};
use crate::virtual_output::{install_vb_cable_and_rename, rename_endpoint_to_twinaudio};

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
    previous_default_id: Option<String>,
    status_message: Option<String>,
    available_release: Option<ReleaseInfo>,
    checking_updates: bool,
    installing_update: bool,
    installing_virtual: bool,
    show_help: bool,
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
            previous_default_id: None,
            status_message: None,
            available_release: None,
            checking_updates: false,
            installing_update: false,
            installing_virtual: false,
            show_help: false,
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
                                    "You are on the latest version ({CURRENT_VERSION_STR})."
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
                                Some("TwinAudio Virtual Output is ready!".to_string());
                        }
                        Err(e) => self.status_message = Some(e),
                    }
                }
            }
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
                // Header
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("TwinAudio")
                                    .size(21.0)
                                    .strong()
                                    .color(palette.text_primary),
                            );
                            egui::Frame::none()
                                .fill(palette.card_bg)
                                .stroke(Stroke::new(1.0_f32, palette.card_border))
                                .rounding(Rounding::same(6.0))
                                .inner_margin(Margin::symmetric(7.0, 2.0))
                                .show(ui, |ui| {
                                    ui.label(
                                        RichText::new(CURRENT_VERSION_STR)
                                            .size(11.0)
                                            .strong()
                                            .color(palette.primary_accent),
                                    );
                                });
                        });
                        ui.label(
                            RichText::new("Mirror audio to 2, 3, or 10+ USB & Bluetooth devices")
                                .size(12.0)
                                .color(palette.text_secondary),
                        );
                    });

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let upd_label = if self.checking_updates {
                            "Checking..."
                        } else {
                            "Updates"
                        };
                        if ui
                            .add_enabled(!self.checking_updates, egui::Button::new(upd_label))
                            .clicked()
                        {
                            self.trigger_update_check(false);
                        }

                        let theme_label = if is_light { "🌙 Dark" } else { "☀ Light" };
                        if ui
                            .button(theme_label)
                            .on_hover_text("Switch between Dark and Light themes")
                            .clicked()
                        {
                            self.settings.theme = if is_light {
                                "dark".to_string()
                            } else {
                                "light".to_string()
                            };
                            save_settings(&self.settings);
                        }

                        if ui
                            .button("? Help")
                            .on_hover_text("Show/hide quick 3-step user guide")
                            .clicked()
                        {
                            self.show_help = !self.show_help;
                        }
                    });
                });

                ui.add_space(10.0);

                // Quick-Start Help Guide (toggleable)
                if self.show_help {
                    card_frame(&palette).show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new("Quick Guide — How TwinAudio Works")
                                    .size(13.5)
                                    .strong()
                                    .color(palette.primary_accent),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("✕").clicked() {
                                    self.show_help = false;
                                }
                            });
                        });
                        ui.add_space(4.0);
                        ui.label(RichText::new("1. Primary Source: Pick where Windows sends audio (or click 'Setup TwinAudio Output' once).").size(11.5).color(palette.text_primary));
                        ui.label(RichText::new("2. Mirrored Outputs: Click '+ Add Output' or '+ Add All' for 2, 3, or 10+ USB/Bluetooth devices.").size(11.5).color(palette.text_primary));
                        ui.label(RichText::new("3. Start Mirroring: Use your normal Windows volume slider to control all devices together!").size(11.5).color(palette.text_primary));
                        ui.label(RichText::new("Tip: Hover over any button or slider for details. Use Sync Buffer 60-150ms for Bluetooth.").size(11.0).color(palette.text_secondary));
                    });
                    ui.add_space(8.0);
                }

                // Update banner
                if let Some(rel) = self.available_release.clone() {
                    egui::Frame::none()
                        .fill(Color32::from_rgb(23, 37, 84))
                        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(59, 130, 246)))
                        .rounding(Rounding::same(10.0))
                        .inner_margin(Margin::same(10.0))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("New version available: {}", rel.tag_name))
                                        .strong()
                                        .color(Color32::from_rgb(147, 197, 253)),
                                );
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        let btn_lbl = if self.installing_update {
                                            "Installing..."
                                        } else {
                                            "Install Update"
                                        };
                                        if ui
                                            .add_enabled(
                                                !self.installing_update,
                                                egui::Button::new(btn_lbl),
                                            )
                                            .clicked()
                                        {
                                            self.trigger_update_install(rel);
                                        }
                                    },
                                );
                            });
                        });
                    ui.add_space(8.0);
                }

                // Status Card
                card_frame(&palette).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        let running = self.engine.is_running();
                        let dot_color = if running {
                            Color32::from_rgb(52, 211, 153)
                        } else if self.status_message.is_some() {
                            Color32::from_rgb(245, 158, 11)
                        } else {
                            Color32::from_rgb(100, 116, 139)
                        };

                        let (rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
                        ui.painter().circle_filled(rect.center(), 5.0, dot_color);

                        ui.vertical(|ui| {
                            let title = if running {
                                format!("Mirroring Active ({} outputs)", self.engine.active_output_count)
                            } else {
                                "Ready".to_string()
                            };
                            ui.label(RichText::new(title).size(14.0).strong().color(palette.text_primary));
                            let detail = self.status_message.clone().unwrap_or_else(|| {
                                if running {
                                    "Streaming audio to all selected outputs".to_string()
                                } else {
                                    "Select Primary Source & outputs, then press Start Mirroring".to_string()
                                }
                            });
                            ui.label(RichText::new(detail).size(11.5).color(palette.text_secondary));
                        });

                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let peak = if self.engine.is_running() {
                                self.engine.input_peak()
                            } else {
                                0.0
                            };
                            draw_meter_bar(ui, peak, 110.0, 8.0, palette.meter_track, palette.primary_accent);
                            ui.label(RichText::new("SRC").size(10.0).strong().color(palette.primary_accent));
                        });
                    });
                });

                ui.add_space(8.0);

                // Primary Source Card
                card_frame(&palette).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Primary Source (Main Output)")
                                .size(13.5)
                                .strong()
                                .color(palette.primary_accent),
                        );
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
                                    "TwinAudio Ready"
                                } else {
                                    "Rename to TwinAudio"
                                }
                            } else {
                                "Setup TwinAudio Output"
                            };
                            if ui
                                .add_enabled(!self.installing_virtual, egui::Button::new(v_lbl))
                                .on_hover_text("Install VB-Cable & name it 'TwinAudio' so Windows shows TwinAudio as an output device")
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

                            if let Some(pid) = &self.settings.primary_device_id {
                                if let Some(dev) = self.devices.iter().find(|d| &d.id == pid) {
                                    ui.label(
                                        RichText::new(dev.format_badge())
                                            .size(11.0)
                                            .color(palette.text_secondary),
                                    );
                                }
                            }
                        });
                    });

                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let selected_label = self
                            .settings
                            .primary_device_id
                            .as_ref()
                            .and_then(|id| self.devices.iter().find(|d| &d.id == id))
                            .map(|d| d.display_label())
                            .unwrap_or_else(|| "Select Primary Device".to_string());

                        let mut changed_primary = false;
                        egui::ComboBox::from_id_salt("primary_combo")
                            .width(ui.available_width() - 40.0)
                            .selected_text(selected_label)
                            .show_ui(ui, |ui| {
                                for dev in &self.devices {
                                    let selected =
                                        self.settings.primary_device_id.as_deref() == Some(&dev.id);
                                    if ui.selectable_label(selected, dev.display_label()).clicked() {
                                        self.settings.primary_device_id = Some(dev.id.clone());
                                        changed_primary = true;
                                    }
                                }
                            });

                        if ui.button("↻").clicked() {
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

                    ui.add_space(6.0);
                    let mut vol_pct = (self.settings.primary_volume * 100.0).round();
                    let mut left_pct = (self.settings.primary_left_volume * 100.0).round();
                    let mut right_pct = (self.settings.primary_right_volume * 100.0).round();
                    let mut changed_pvol = false;

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Volume").size(12.0).color(palette.text_secondary));
                        if ui
                            .add(egui::Slider::new(&mut vol_pct, 0.0..=100.0).show_value(false))
                            .changed()
                        {
                            self.settings.primary_volume = vol_pct / 100.0;
                            changed_pvol = true;
                        }
                        ui.label(format!("{}%", vol_pct as i32));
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
                            .button("Reset")
                            .on_hover_text("Reset Volume and L/R balance to 100%")
                            .clicked()
                        {
                            self.settings.primary_volume = 1.0;
                            self.settings.primary_left_volume = 1.0;
                            self.settings.primary_right_volume = 1.0;
                            self.settings.is_primary_muted = false;
                            changed_pvol = true;
                        }
                    });

                    ui.horizontal(|ui| {
                        ui.label(RichText::new("L").strong().color(palette.primary_accent));
                        if ui
                            .add(egui::Slider::new(&mut left_pct, 0.0..=100.0).show_value(false))
                            .changed()
                        {
                            self.settings.primary_left_volume = left_pct / 100.0;
                            changed_pvol = true;
                        }
                        ui.label(RichText::new(format!("{}%", left_pct as i32)).size(11.0));
                        ui.add_space(8.0);
                        ui.label(RichText::new("R").strong().color(palette.primary_accent));
                        if ui
                            .add(egui::Slider::new(&mut right_pct, 0.0..=100.0).show_value(false))
                            .changed()
                        {
                            self.settings.primary_right_volume = right_pct / 100.0;
                            changed_pvol = true;
                        }
                        ui.label(RichText::new(format!("{}%", right_pct as i32)).size(11.0));
                    });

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

                ui.add_space(8.0);

                // Outputs Header
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Mirrored Outputs ({})", self.settings.targets.len()))
                            .size(13.5)
                            .strong()
                            .color(palette.secondary_accent),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button("+ Add Output").clicked() {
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

                        if ui.button("+ Add All").clicked() {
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

                // Scrollable Outputs List
                let footer_reserved = 160.0;
                let scroll_height = (ui.available_height() - footer_reserved).max(160.0);
                let mut remove_idx: Option<usize> = None;
                let mut restart_needed = false;
                let mut save_needed = false;

                egui::ScrollArea::vertical()
                    .max_height(scroll_height)
                    .show(ui, |ui| {
                        for idx in 0..self.settings.targets.len() {
                            card_frame(&palette).show(ui, |ui| {
                                let target = &mut self.settings.targets[idx];
                                let is_same_as_primary = self
                                    .settings
                                    .primary_device_id
                                    .as_deref()
                                    == Some(target.device_id.as_str());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!("Mirrored Output #{}", idx + 1))
                                            .size(13.0)
                                            .strong()
                                            .color(palette.secondary_accent),
                                    );
                                    if is_same_as_primary {
                                        ui.label(
                                            RichText::new("(Same as Primary - skipped)")
                                                .size(11.0)
                                                .color(Color32::from_rgb(245, 158, 11)),
                                        );
                                    }
                                    ui.with_layout(
                                        egui::Layout::right_to_left(egui::Align::Center),
                                        |ui| {
                                            if ui.button("✕").clicked() {
                                                remove_idx = Some(idx);
                                            }
                                            if let Some(dev) =
                                                self.devices.iter().find(|d| d.id == target.device_id)
                                            {
                                                ui.label(
                                                    RichText::new(dev.format_badge())
                                                        .size(10.5)
                                                        .color(palette.text_secondary),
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
                                                64.0,
                                                6.0,
                                                palette.meter_track,
                                                Color32::from_rgb(52, 211, 153),
                                            );
                                        },
                                    );
                                });

                                ui.add_space(4.0);
                                let cur_label = self
                                    .devices
                                    .iter()
                                    .find(|d| d.id == target.device_id)
                                    .map(|d| d.display_label())
                                    .unwrap_or_else(|| "Select Output".to_string());

                                egui::ComboBox::from_id_salt(format!("target_combo_{idx}"))
                                    .width(ui.available_width())
                                    .selected_text(cur_label)
                                    .show_ui(ui, |ui| {
                                        for dev in &self.devices {
                                            let sel = dev.id == target.device_id;
                                            if ui.selectable_label(sel, dev.display_label()).clicked()
                                            {
                                                target.device_id = dev.id.clone();
                                                restart_needed = true;
                                                save_needed = true;
                                            }
                                        }
                                    });

                                ui.add_space(4.0);
                                let mut t_vol = (target.volume * 100.0).round();
                                let mut t_left = (target.left_volume * 100.0).round();
                                let mut t_right = (target.right_volume * 100.0).round();
                                let mut t_changed = false;

                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Volume").size(12.0).color(palette.text_secondary));
                                    if ui
                                        .add(
                                            egui::Slider::new(&mut t_vol, 0.0..=150.0)
                                                .show_value(false),
                                        )
                                        .changed()
                                    {
                                        target.volume = t_vol / 100.0;
                                        t_changed = true;
                                    }
                                    ui.label(format!("{}%", t_vol as i32));
                                    let ml = if target.is_muted { "Muted" } else { "Mute" };
                                    if ui.button(ml).clicked() {
                                        target.is_muted = !target.is_muted;
                                        t_changed = true;
                                    }
                                    if ui
                                        .button("Reset")
                                        .on_hover_text("Reset Volume and L/R balance to 100%")
                                        .clicked()
                                    {
                                        target.volume = 1.0;
                                        target.left_volume = 1.0;
                                        target.right_volume = 1.0;
                                        target.is_muted = false;
                                        t_changed = true;
                                    }
                                });

                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("L").strong().color(palette.secondary_accent));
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
                                    ui.label(RichText::new(format!("{}%", t_left as i32)).size(11.0));
                                    ui.add_space(8.0);
                                    ui.label(RichText::new("R").strong().color(palette.secondary_accent));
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
                                    ui.label(RichText::new(format!("{}%", t_right as i32)).size(11.0));
                                });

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
                            });
                            ui.add_space(6.0);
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

                ui.add_space(6.0);

                // Sync & Preferences Card
                card_frame(&palette).show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new("Sync Buffer").size(12.0).color(palette.text_secondary))
                            .on_hover_text("25ms for USB headphones; 60-150ms recommended when using Bluetooth");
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
                                .color(palette.primary_accent),
                        );
                    });
                    ui.horizontal(|ui| {
                        if ui
                            .checkbox(&mut self.settings.auto_mirror_on_start, "Auto-start")
                            .changed()
                        {
                            save_settings(&self.settings);
                        }
                        if ui
                            .checkbox(
                                &mut self.settings.auto_switch_default_device,
                                "Auto-switch Windows output",
                            )
                            .on_hover_text("Automatically routes all Windows sound to Primary Source when mirroring starts")
                            .changed()
                        {
                            save_settings(&self.settings);
                        }
                        if ui
                            .checkbox(&mut self.settings.sync_windows_volume, "Sync Windows volume")
                            .on_hover_text("Your Windows volume slider & Vol+/Vol-/Mute keys control all devices together")
                            .changed()
                        {
                            save_settings(&self.settings);
                            if self.engine.is_running() {
                                self.start_mirroring(true);
                            }
                        }
                        if ui
                            .checkbox(&mut self.settings.check_updates_on_start, "Auto-updates")
                            .changed()
                        {
                            save_settings(&self.settings);
                        }
                    });
                });

                ui.add_space(10.0);

                // Main Action Button
                let running = self.engine.is_running();
                let btn_color = if running {
                    Color32::from_rgb(225, 29, 72)
                } else {
                    Color32::from_rgb(14, 165, 233)
                };
                let btn_text = if running {
                    "⏹  Stop Mirroring"
                } else {
                    "▶  Start Mirroring"
                };

                let btn = egui::Button::new(RichText::new(btn_text).size(15.0).strong().color(Color32::WHITE))
                    .fill(btn_color)
                    .rounding(Rounding::same(10.0))
                    .min_size(Vec2::new(ui.available_width(), 44.0));

                if ui.add(btn).clicked() {
                    if running {
                        self.stop_mirroring();
                    } else {
                        self.start_mirroring(false);
                    }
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
        .inner_margin(Margin::same(12.0))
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
    ctx.set_visuals(visuals);
    let mut style = (*ctx.style()).clone();
    style.spacing.slider_width = 210.0;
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
