use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use eframe::egui::{self, Color32, Margin, RichText, Rounding, Stroke, Vec2};

use crate::audio_devices::{
    get_default_playback_device_id, get_endpoint_volume, get_playback_devices, set_endpoint_volume,
};
use crate::audio_mirror::AudioMirrorEngine;
use crate::eq::{EQ_LABELS, EQ_PRESETS};
use crate::models::{AudioDeviceInfo, AudioTransportType, MirrorTargetConfig, ReleaseInfo};
use crate::policy_config::set_default_playback_device;
use crate::settings::{load_settings, save_settings, AppSettings};
use crate::tray;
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
    exit_requested: bool,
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
            exit_requested: false,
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

    pub fn trigger_update_check(&mut self, silent: bool) {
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

    /// Starts or stops mirroring; `false` means it could not be started.
    pub fn toggle_mirroring(&mut self) -> bool {
        if self.engine.is_running() {
            self.stop_mirroring();
            true
        } else {
            self.start_mirroring(false);
            self.engine.is_running()
        }
    }

    /// Work that must go on whether or not the window is visible.
    pub fn background_tick(&mut self, ctx: &egui::Context) {
        self.process_bg_events(ctx);
        if !self.engine.is_running() && self.last_device_poll.elapsed() > Duration::from_secs(4) {
            self.last_device_poll = Instant::now();
            self.trigger_device_refresh();
        }
    }

    pub fn shutdown(&mut self) {
        self.stop_mirroring();
        save_settings(&self.settings);
    }

    pub fn exit_requested(&self) -> bool {
        self.exit_requested
    }

    pub fn is_hebrew(&self) -> bool {
        self.settings.language == "he"
    }

    pub fn minimize_to_tray(&self) -> bool {
        self.settings.minimize_to_tray
    }

    pub fn close_to_tray(&self) -> bool {
        self.settings.close_to_tray
    }

    // Tray texts are drawn by Windows, which handles RTL itself: no `tr` / `rtl_visual` here.

    pub fn tray_tooltip(&self) -> String {
        let count = self.engine.active_output_count;
        match (self.engine.is_running(), self.is_hebrew()) {
            (true, true) => format!("TwinAudio — משדר ל־{count} התקנים"),
            (true, false) => format!("TwinAudio — sending to {count} device(s)"),
            (false, true) => "TwinAudio — השידור כבוי".to_string(),
            (false, false) => "TwinAudio — not sending".to_string(),
        }
    }

    /// Open, start/stop, check for updates, exit.
    pub fn tray_menu_labels(&self) -> [&'static str; 4] {
        let running = self.engine.is_running();
        if self.is_hebrew() {
            [
                "פתיחת TwinAudio",
                if running { "עצירת השידור" } else { "התחלת השידור" },
                "בדיקת עדכונים",
                "יציאה",
            ]
        } else {
            [
                "Open TwinAudio",
                if running { "Stop sharing" } else { "Start sharing" },
                "Check for updates",
                "Exit",
            ]
        }
    }

    /// The one-time "still running" notice, or `None` once it has been shown.
    pub fn take_tray_hint(&mut self) -> Option<(&'static str, &'static str)> {
        if self.settings.tray_hint_shown {
            return None;
        }
        self.settings.tray_hint_shown = true;
        save_settings(&self.settings);
        Some(if self.is_hebrew() {
            (
                "TwinAudio ממשיכה לפעול ברקע",
                "לחיצה על הסמל ליד השעון פותחת את החלון. ליציאה: לחיצה ימנית ואז \"יציאה\".",
            )
        } else {
            (
                "TwinAudio is still running",
                "Click the icon near the clock to open it. To quit, right-click it and choose Exit.",
            )
        })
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
                        Ok(()) => {
                            self.exit_requested = true;
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(e) => self.status_message = Some(format!("Update failed: {e}")),
                    }
                }
                BgEvent::VirtualCableDone(res) => {
                    self.installing_virtual = false;
                    match res {
                        Ok(()) => {
                            let devs = get_playback_devices();
                            if let Some(vdev) = devs
                                .iter()
                                .find(|d| d.transport == AudioTransportType::Virtual)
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
        let he = self.settings.language == "he";
        let (title, subtitle) = match self.active_tab {
            ActiveTab::Devices => (
                tr(he, "Audio devices", "התקני שמע"),
                tr(
                    he,
                    "Choose where sound comes from and where it goes.",
                    "בוחרים מאיפה השמע מגיע ולאן הוא נשלח.",
                ),
            ),
            ActiveTab::Settings => (
                tr(he, "Preferences", "העדפות"),
                tr(
                    he,
                    "Tune synchronization and Windows behavior.",
                    "מכוונים סנכרון ואופן פעולה ב־Windows.",
                ),
            ),
            ActiveTab::Guide => (
                tr(he, "Quick guide", "מדריך מהיר"),
                tr(
                    he,
                    "Three steps to shared listening.",
                    "שלושה צעדים להאזנה משותפת.",
                ),
            ),
        };

        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.label(
                    RichText::new(title)
                        .size(25.0)
                        .strong()
                        .color(p.text_primary),
                );
                ui.label(RichText::new(subtitle).size(13.0).color(p.text_secondary));
            });
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let running = self.engine.is_running();
                let badge = if running {
                    if he {
                        rtl_visual(&format!("●  משדר · {}", self.engine.active_output_count))
                    } else {
                        format!("●  Sending · {}", self.engine.active_output_count)
                    }
                } else {
                    format!("○  {}", tr(he, "Ready", "מוכן"))
                };
                let color = if running { p.success } else { p.text_secondary };
                pill_badge(ui, &badge, p.card_bg, color, p.card_border);
                ui.add_space(8.0);
                pill_badge(
                    ui,
                    CURRENT_VERSION_STR,
                    p.card_bg,
                    p.primary_accent,
                    p.card_border,
                );
            });
        });
        ui.add_space(17.0);
    }

    fn render_sidebar(&mut self, ctx: &egui::Context, p: &ThemePalette) {
        let he = self.settings.language == "he";
        egui::SidePanel::new(
            if he {
                egui::panel::Side::Right
            } else {
                egui::panel::Side::Left
            },
            "navigation",
        )
        .exact_width(218.0)
        .resizable(false)
        .frame(
            egui::Frame::none()
                .fill(p.sidebar_bg)
                .inner_margin(Margin::same(18.0)),
        )
        .show(ctx, |ui| {
            ui.horizontal(|ui| {
                egui::Frame::none()
                    .fill(p.primary_accent)
                    .rounding(Rounding::same(11.0))
                    .inner_margin(Margin::symmetric(10.0, 7.0))
                    .show(ui, |ui| {
                        ui.label(RichText::new("TA").size(16.0).strong().color(p.brand_ink));
                    });
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new("TwinAudio")
                            .size(18.0)
                            .strong()
                            .color(p.text_primary),
                    );
                    ui.label(
                            RichText::new(tr(he, "LISTEN TOGETHER", "מקשיבים יחד"))
                            .size(9.0)
                            .strong()
                            .color(p.text_secondary),
                    );
                });
            });

            ui.add_space(31.0);
            ui.label(
                RichText::new(tr(he, "YOUR SPACE", "המרחב שלך"))
                    .size(10.0)
                    .strong()
                    .color(p.text_secondary),
            );
            ui.add_space(9.0);
            for (tab, icon, en, heb) in [
                (ActiveTab::Devices, "◉", "Audio devices", "התקני שמע"),
                (ActiveTab::Settings, "⚙", "Preferences", "העדפות"),
                (ActiveTab::Guide, "◇", "Quick guide", "מדריך מהיר"),
            ] {
                let selected = self.active_tab == tab;
                let fill = if selected {
                    p.nav_selected
                } else {
                    Color32::TRANSPARENT
                };
                let fg = if selected {
                    p.text_primary
                } else {
                    p.text_secondary
                };
                let response = ui.add_sized(
                    [ui.available_width(), 42.0],
                    egui::Button::new(
                        RichText::new(format!("{icon}    {}", tr(he, en, heb)))
                            .size(13.0)
                            .strong()
                            .color(fg),
                    )
                    .fill(fill)
                    .stroke(if selected {
                        Stroke::new(1.0_f32, p.nav_border)
                    } else {
                        Stroke::NONE
                    })
                    .rounding(Rounding::same(9.0)),
                );
                if response.clicked() {
                    self.active_tab = tab;
                }
                ui.add_space(3.0);
            }

            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                ui.separator();
                ui.add_space(8.0);
                let theme_label = if self.settings.theme == "light" {
                    tr(he, "☾  Dark appearance", "☾  מראה כהה")
                } else {
                    tr(he, "☼  Light appearance", "☼  מראה בהיר")
                };
                if ui
                    .add_sized([ui.available_width(), 36.0], egui::Button::new(theme_label))
                    .clicked()
                {
                    self.settings.theme = if self.settings.theme == "light" {
                        "dark"
                    } else {
                        "light"
                    }
                    .to_string();
                    save_settings(&self.settings);
                }
                if ui
                    .add_sized(
                        [ui.available_width(), 36.0],
                        egui::Button::new(if he {
                            "English  ·  EN"
                        } else {
                            "עברית  ·  HE"
                        }),
                    )
                    .clicked()
                {
                    self.settings.language = if he { "en" } else { "he" }.to_string();
                    save_settings(&self.settings);
                }
                let update_label = if self.checking_updates {
                    tr(he, "Checking for updates…", "בודק עדכונים…")
                } else {
                    tr(he, "Check for updates", "בדיקת עדכונים")
                };
                if ui
                    .add_enabled(!self.checking_updates, egui::Button::new(update_label))
                    .clicked()
                {
                    self.trigger_update_check(false);
                }
                ui.add_space(6.0);
                ui.label(
                    RichText::new(format!("TwinAudio  {CURRENT_VERSION_STR}"))
                        .size(10.0)
                        .color(p.text_secondary),
                );
            });
        });
    }

    fn render_update_banner(&mut self, ui: &mut egui::Ui) {
        let he = self.settings.language == "he";
        let light = self.settings.theme == "light";
        if let Some(rel) = self.available_release.clone() {
            egui::Frame::none()
                .fill(if light {
                    Color32::from_rgb(219, 234, 254)
                } else {
                    Color32::from_rgb(23, 37, 84)
                })
                .stroke(Stroke::new(1.0_f32, Color32::from_rgb(59, 130, 246)))
                .rounding(Rounding::same(10.0))
                .inner_margin(Margin::same(10.0))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new(if he {
                                rtl_visual(&format!("עדכון חדש זמין: {}", rel.tag_name))
                            } else {
                                format!("New update available: {}", rel.tag_name)
                            })
                            .strong()
                            .color(if light {
                                Color32::from_rgb(30, 64, 175)
                            } else {
                                Color32::from_rgb(147, 197, 253)
                            }),
                        );
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let lbl = if self.installing_update {
                                tr(he, "Installing…", "מתקין…")
                            } else {
                                tr(he, "Install now", "התקנה")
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
        let he = self.settings.language == "he";
        let live = self.engine.is_running();
        egui::Frame::none()
            .fill(p.card_bg)
            .stroke(Stroke::new(1.0_f32, p.card_border))
            .rounding(Rounding::same(13.0))
            .inner_margin(Margin::symmetric(17.0, 13.0))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let signal = if live { p.success } else { p.text_secondary };
                    ui.painter()
                        .circle_filled(ui.cursor().min + Vec2::new(7.0, 13.0), 5.0, signal);
                    ui.add_space(18.0);
                    ui.vertical(|ui| {
                        ui.label(
                            RichText::new(if live {
                                tr(he, "Audio is being shared", "השמע משותף עכשיו")
                            } else {
                                tr(he, "Ready when you are", "מוכן להתחיל כשנוח לך")
                            })
                            .size(14.0)
                            .strong()
                            .color(p.text_primary),
                        );
                        ui.label(
                            RichText::new(if live {
                                tr(
                                    he,
                                    "Signal is flowing to your listening devices.",
                                    "השמע נשלח אל התקני ההאזנה שלך.",
                                )
                            } else {
                                tr(
                                    he,
                                    "Choose a source and at least one output device.",
                                    "יש לבחור מקור ולפחות התקן פלט אחד.",
                                )
                            })
                            .size(11.5)
                            .color(p.text_secondary),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let peak = if live { self.engine.input_peak() } else { 0.0 };
                        draw_meter_bar(ui, peak, 110.0, 9.0, p.meter_track, p.primary_accent);
                        ui.add_space(17.0);
                        let output_count = self.settings.targets.len();
                        let output_label = if he {
                            rtl_visual(&format!(
                                "{} {}",
                                output_count,
                                if output_count == 1 { "יציאה" } else { "יציאות" }
                            ))
                        } else {
                            format!(
                                "{} {}",
                                output_count,
                                if output_count == 1 { "output" } else { "outputs" }
                            )
                        };
                        pill_badge(
                            ui,
                            &output_label,
                            p.nav_selected,
                            p.primary_accent,
                            p.nav_border,
                        );
                    });
                });
            });
        ui.add_space(12.0);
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
                    RichText::new(tr(
                        he,
                        "SOURCE  ·  Windows playback device",
                        "מקור שמע  ·  התקן ההשמעה של Windows",
                    ))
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
                            pill_badge(
                                ui,
                                &dev.format_badge(),
                                p.window_bg,
                                p.text_secondary,
                                p.card_border,
                            );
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
                    .unwrap_or_else(|| {
                        tr(he, "Choose a source device", "בחירת התקן מקור").to_string()
                    });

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
                    .on_hover_text(tr(
                        he,
                        "Refresh connected audio devices",
                        "רענון התקני שמע מחוברים",
                    ))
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
                    .on_hover_text(tr(he, "Source device volume", "עוצמת התקן המקור"))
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
                    tr(he, "Muted", "מושתק")
                } else {
                    tr(he, "Mute", "השתקה")
                };
                if ui.button(mute_lbl).clicked() {
                    self.settings.is_primary_muted = !self.settings.is_primary_muted;
                    changed_pvol = true;
                }

                if ui
                    .selectable_label(
                        self.primary_balance_open,
                        tr(he, "⚖ Balance", "⚖ איזון ערוצים"),
                    )
                    .on_hover_text(tr(
                        he,
                        "Adjust left and right channels",
                        "כוונון הערוצים הימני והשמאלי",
                    ))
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
                        tr(he, "Installing…", "מתקין…")
                    } else if let Some(ref vd) = vdev {
                        if vd.friendly_name.to_ascii_lowercase().contains("twinaudio") {
                            tr(he, "✓ TwinAudio ready", "✓ TwinAudio מוכן")
                        } else {
                            tr(he, "Rename device", "שינוי שם ההתקן")
                        }
                    } else {
                        tr(he, "Virtual output", "יציאה וירטואלית")
                    };
                    if ui
                        .add_enabled(!self.installing_virtual, egui::Button::new(v_lbl))
                        .on_hover_text(tr(
                            he,
                            "Set up a dedicated TwinAudio output in Windows",
                            "הגדרת יציאת TwinAudio ייעודית ב־Windows",
                        ))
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
                RichText::new(if he {
                    rtl_visual(&format!(
                        "יציאות שמע · {} {}",
                        self.settings.targets.len(),
                        if self.settings.targets.len() == 1 { "התקן" } else { "התקנים" }
                    ))
                } else {
                    format!("LISTENERS  ·  {} devices", self.settings.targets.len())
                })
                .size(12.0)
                .strong()
                .color(p.secondary_accent),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .button(tr(he, "+ Add output", "+ הוספת יציאה"))
                    .on_hover_text(tr(
                        he,
                        "Add another headphone or speaker",
                        "הוספת אוזניות או רמקול",
                    ))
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
                    .button(tr(he, "Add all", "הוספת כולם"))
                    .on_hover_text(tr(
                        he,
                        "Add every connected playback device",
                        "הוספת כל התקני ההשמעה המחוברים",
                    ))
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
                                RichText::new(if he { rtl_visual(&format!("התקן {}", idx + 1)) } else { format!("Output {:02}", idx + 1) })
                                    .size(13.0)
                                    .strong()
                                    .color(p.secondary_accent),
                            );
                            if is_same {
                                pill_badge(
                                    ui,
                                    &tr(he, "Same as source", "זהה למקור"),
                                    Color32::from_rgba_unmultiplied(245, 158, 11, 30),
                                    if p.is_light {
                                        Color32::from_rgb(146, 64, 14)
                                    } else {
                                        Color32::from_rgb(245, 158, 11)
                                    },
                                    Color32::from_rgb(245, 158, 11),
                                );
                            }

                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.button("×").on_hover_text(tr(he, "Remove this output", "הסרת יציאה זו")).clicked() {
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
                            .unwrap_or_else(|| tr(he, "Choose an output device", "בחירת התקן פלט").to_string());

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
                                .on_hover_text(tr(he, "Output volume (0%–150%)", "עוצמת יציאה (0%–150%)"))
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

                            let ml = if target.is_muted { tr(he, "Muted", "מושתק") } else { tr(he, "Mute", "השתקה") };
                            if ui.button(ml).clicked() {
                                target.is_muted = !target.is_muted;
                                t_changed = true;
                            }

                            let bal_open = self.expanded_balance.contains(&target.device_id);
                            if ui
                                .selectable_label(bal_open, tr(he, "Balance & timing", "איזון וסנכרון"))
                                .on_hover_text(tr(he, "Adjust channel balance and device timing", "כוונון איזון הערוצים ותזמון ההתקן"))
                                .clicked()
                            {
                                if bal_open {
                                    self.expanded_balance.remove(&target.device_id);
                                } else {
                                    self.expanded_balance.insert(target.device_id.clone());
                                }
                            }

                            let eq_open = self.expanded_eq.contains(&target.device_id);
                            let eq_lbl = if target.eq_enabled { tr(he, "EQ · on", "אקולייזר · פעיל") } else { tr(he, "Equalizer", "אקולייזר") };
                            if ui
                                .selectable_label(eq_open, eq_lbl)
                                .on_hover_text(tr(he, "Adjust the five-band equalizer", "כוונון האקולייזר בעל חמשת התחומים"))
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
                                        RichText::new(tr(he, "Sync delay", "השהיית סנכרון"))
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
                tr(he, "■   Stop sharing audio", "■   עצירת שיתוף השמע")
            } else {
                tr(he, "▶   Start sharing audio", "▶   התחלת שיתוף השמע")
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
        let he = self.settings.language == "he";
        card_frame(p).show(ui, |ui| {
            ui.label(
                RichText::new(tr(he, "Audio synchronization", "סנכרון שמע"))
                    .size(14.0)
                    .strong()
                    .color(p.primary_accent),
            );
            ui.label(
                RichText::new(tr(
                    he,
                    "Lower values reduce delay. Higher values can smooth Bluetooth audio.",
                    "ערך נמוך מפחית השהיה. ערך גבוה עשוי לשפר את יציבות Bluetooth.",
                ))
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
                ui.label(
                    RichText::new(tr(he, "Presets:", "הגדרות מוכנות:"))
                        .size(12.0)
                        .color(p.text_secondary),
                );
                for (name, ms) in [
                    (tr(he, "USB (25 ms)", "USB ‏(25 מ״ש)"), 25u32),
                    (tr(he, "Mixed (60 ms)", "משולב ‏(60 מ״ש)"), 60),
                    (tr(he, "Bluetooth (120 ms)", "Bluetooth ‏(120 מ״ש)"), 120),
                ] {
                    if ui
                        .selectable_label(self.settings.buffer_latency_ms == ms, name)
                        .clicked()
                    {
                        self.settings.buffer_latency_ms = ms;
                        save_settings(&self.settings);
                    }
                }
            });
        });

        ui.add_space(10.0);

        card_frame(p).show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            ui.label(
                RichText::new(tr(he, "Appearance", "מראה"))
                    .size(14.0)
                    .strong()
                    .color(p.primary_accent),
            );
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                for (theme, name) in [
                    ("light", tr(he, "☼  Light", "☼  בהיר")),
                    ("dark", tr(he, "☾  Dark", "☾  כהה")),
                ] {
                    // Anything but "light" is drawn dark.
                    let selected = (self.settings.theme == "light") == (theme == "light");
                    if ui.selectable_label(selected, name).clicked() {
                        self.settings.theme = theme.to_string();
                        save_settings(&self.settings);
                    }
                }
            });
        });

        ui.add_space(10.0);

        card_frame(p).show(ui, |ui| {
            ui.label(
                RichText::new(tr(he, "Windows behavior", "שילוב עם Windows"))
                    .size(14.0)
                    .strong()
                    .color(p.secondary_accent),
            );
            ui.add_space(6.0);

            if ui
                .checkbox(
                    &mut self.settings.sync_windows_volume,
                    tr(
                        he,
                        "Sync Windows volume across all outputs",
                        "סנכרון עוצמת Windows לכל היציאות",
                    ),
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
                    tr(
                        he,
                        "Temporarily set the source as Windows default output",
                        "הגדרת המקור כפלט ברירת המחדל של Windows בזמן השיקוף",
                    ),
                )
                .changed()
            {
                save_settings(&self.settings);
            }
            if ui
                .checkbox(
                    &mut self.settings.auto_mirror_on_start,
                    tr(
                        he,
                        "Start audio sharing when TwinAudio opens",
                        "התחלת שיתוף שמע עם פתיחת TwinAudio",
                    ),
                )
                .changed()
            {
                save_settings(&self.settings);
            }
            if ui
                .checkbox(
                    &mut self.settings.check_updates_on_start,
                    tr(
                        he,
                        "Check for updates when TwinAudio opens",
                        "בדיקת עדכונים עם פתיחת TwinAudio",
                    ),
                )
                .changed()
            {
                save_settings(&self.settings);
            }
            if ui
                .checkbox(
                    &mut self.settings.minimize_to_tray,
                    tr(
                        he,
                        "Minimize to the system tray",
                        "מזעור החלון מעביר לסמל ליד השעון",
                    ),
                )
                .changed()
            {
                save_settings(&self.settings);
            }
            if ui
                .checkbox(
                    &mut self.settings.close_to_tray,
                    tr(
                        he,
                        "Keep running in the system tray when the window is closed",
                        "סגירת החלון משאירה את TwinAudio פועלת ליד השעון",
                    ),
                )
                .changed()
            {
                save_settings(&self.settings);
            }
        });
    }

    fn render_guide_tab(&mut self, ui: &mut egui::Ui, p: &ThemePalette) {
        let he = self.settings.language == "he";
        let steps = [
            (
                tr(he, "01  ·  Choose a source", "01  ·  בחירת מקור שמע"),
                ("Choose the Windows playback device to share. You can also set up a dedicated TwinAudio virtual output.", "בוחרים את התקן ההשמעה של Windows שרוצים לשתף. אפשר גם להגדיר יציאה וירטואלית ייעודית של TwinAudio."),
                p.primary_accent,
            ),
            (
                tr(he, "02  ·  Add listening devices", "02  ·  הוספת התקני האזנה"),
                ("Add USB or Bluetooth headphones, speakers, or any Windows playback device.", "מוסיפים אוזניות USB או Bluetooth, רמקולים או כל התקן השמעה של Windows."),
                p.secondary_accent,
            ),
            (
                tr(he, "03  ·  Start listening", "03  ·  מתחילים להאזין"),
                ("Start sharing audio, then set each device's volume, balance, and timing.", "מתחילים לשתף שמע, ואז מכוונים עוצמה, איזון ותזמון לכל התקן."),
                p.success,
            ),
        ];

        for (title, body, accent) in steps {
            card_frame(p).show(ui, |ui| {
                ui.label(RichText::new(title).size(14.0).strong().color(accent));
                ui.add_space(4.0);
                paragraph(ui, he, body.0, body.1, 12.5, p.text_primary);
            });
            ui.add_space(8.0);
        }
    }
}

/// What eframe runs. The app itself is shared with the tray, which also works while
/// the window is hidden.
pub struct AppShell(Rc<RefCell<TwinAudioApp>>);

impl AppShell {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let app = Rc::new(RefCell::new(TwinAudioApp::new(cc)));
        tray::install(cc, app.clone());
        Self(app)
    }
}

impl eframe::App for AppShell {
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Ok(mut app) = self.0.try_borrow_mut() {
            app.shutdown();
        }
        tray::remove();
    }

    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if tray::in_tray() {
            // Nothing to draw; the tray does the background work. See `settle_event_loop`.
            ctx.request_repaint_after(Duration::from_secs(3600));
            return;
        }
        match self.0.try_borrow_mut() {
            Ok(mut app) => app.draw(ctx),
            // A tray command is still being carried out further up the stack.
            Err(_) => ctx.request_repaint_after(Duration::from_millis(50)),
        }
    }
}

impl TwinAudioApp {
    fn draw(&mut self, ctx: &egui::Context) {
        self.background_tick(ctx);

        if self.engine.is_running() {
            ctx.request_repaint_after(Duration::from_millis(45));
        }

        let is_light = self.settings.theme == "light";
        let palette = ThemePalette::new(is_light);
        apply_egui_theme(ctx, &palette);

        self.render_sidebar(ctx, &palette);

        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(palette.window_bg)
                    .inner_margin(Margin::symmetric(26.0, 22.0)),
            )
            .show(ctx, |ui| {
                ui.with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                    self.render_header(ui, &palette);
                    self.render_update_banner(ui);
                    match self.active_tab {
                        ActiveTab::Devices => self.render_devices_tab(ui, &palette),
                        ActiveTab::Settings => self.render_settings_tab(ui, &palette),
                        ActiveTab::Guide => self.render_guide_tab(ui, &palette),
                    }
                });
            });
    }
}

struct ThemePalette {
    window_bg: Color32,
    sidebar_bg: Color32,
    card_bg: Color32,
    card_border: Color32,
    text_primary: Color32,
    text_secondary: Color32,
    meter_track: Color32,
    primary_accent: Color32,
    secondary_accent: Color32,
    success: Color32,
    brand_ink: Color32,
    nav_selected: Color32,
    nav_border: Color32,
    is_light: bool,
}

impl ThemePalette {
    fn new(is_light: bool) -> Self {
        if is_light {
            Self {
                window_bg: Color32::from_rgb(242, 246, 249),
                sidebar_bg: Color32::from_rgb(232, 239, 243),
                card_bg: Color32::from_rgb(251, 253, 254),
                card_border: Color32::from_rgb(207, 220, 226),
                text_primary: Color32::from_rgb(15, 23, 42),
                text_secondary: Color32::from_rgb(71, 85, 105),
                meter_track: Color32::from_rgb(226, 232, 240),
                primary_accent: Color32::from_rgb(0, 132, 143),
                secondary_accent: Color32::from_rgb(92, 92, 173),
                success: Color32::from_rgb(0, 132, 100),
                brand_ink: Color32::from_rgb(5, 28, 35),
                nav_selected: Color32::from_rgb(214, 234, 236),
                nav_border: Color32::from_rgb(176, 211, 214),
                is_light: true,
            }
        } else {
            Self {
                window_bg: Color32::from_rgb(11, 18, 29),
                sidebar_bg: Color32::from_rgb(10, 16, 25),
                card_bg: Color32::from_rgb(19, 29, 43),
                card_border: Color32::from_rgb(37, 53, 70),
                text_primary: Color32::from_rgb(238, 246, 249),
                text_secondary: Color32::from_rgb(147, 166, 181),
                meter_track: Color32::from_rgb(11, 18, 29),
                primary_accent: Color32::from_rgb(83, 217, 224),
                secondary_accent: Color32::from_rgb(173, 161, 231),
                success: Color32::from_rgb(101, 220, 170),
                brand_ink: Color32::from_rgb(5, 28, 35),
                nav_selected: Color32::from_rgb(25, 43, 55),
                nav_border: Color32::from_rgb(41, 72, 83),
                is_light: false,
            }
        }
    }
}

fn tr(he: bool, en: &str, heb: &str) -> String {
    if he {
        rtl_visual(heb)
    } else {
        en.to_owned()
    }
}

fn rtl_visual(text: &str) -> String {
    // Always a right-to-left sentence, even when it opens with a word such as "USB".
    let bidi = unicode_bidi::BidiInfo::new(text, Some(unicode_bidi::Level::rtl()));
    // Reordering moves characters but does not mirror them, so a bracket inside a
    // right-to-left run has to be swapped for its counterpart.
    let (chars, levels): (Vec<char>, Vec<unicode_bidi::Level>) = text
        .char_indices()
        .filter(|(_, c)| !matches!(c, '\u{200E}' | '\u{200F}'))
        .map(|(i, c)| {
            let level = bidi.levels[i];
            let c = match c {
                '(' if level.is_rtl() => ')',
                ')' if level.is_rtl() => '(',
                _ => c,
            };
            (c, level)
        })
        .unzip();
    unicode_bidi::BidiInfo::reorder_visual(&levels)
        .into_iter()
        .map(|i| chars[i])
        .collect()
}

/// A paragraph that may wrap. Hebrew has to be broken into lines before it is reordered;
/// otherwise egui wraps the reordered text and the sentence starts on the last line.
fn paragraph(ui: &mut egui::Ui, he: bool, en: &str, heb: &str, size: f32, color: Color32) {
    if !he {
        ui.label(RichText::new(en).size(size).color(color));
        return;
    }
    let max = ui.available_width();
    let font = egui::FontId::proportional(size);
    let fits = |line: &str| {
        ui.fonts(|f| f.layout_no_wrap(line.to_owned(), font.clone(), color).size().x) <= max
    };
    let mut lines = vec![String::new()];
    for word in heb.split_whitespace() {
        let last = lines.last_mut().expect("never empty");
        let candidate = if last.is_empty() {
            word.to_owned()
        } else {
            format!("{last} {word}")
        };
        if last.is_empty() || fits(&candidate) {
            *last = candidate;
        } else {
            lines.push(word.to_owned());
        }
    }
    let visual: Vec<String> = lines.iter().map(|l| rtl_visual(l)).collect();
    let align = if visual.len() > 1 { egui::Align::Max } else { egui::Align::Min };
    let mut job = egui::text::LayoutJob::simple(visual.join("\n"), font.clone(), color, f32::INFINITY);
    job.halign = align;
    if align == egui::Align::Max {
        let galley = ui.fonts(|f| f.layout_job(job));
        let (rect, _) = ui.allocate_exact_size(galley.size(), egui::Sense::hover());
        ui.painter().galley(rect.right_top(), galley, color);
    } else {
        ui.label(job);
    }
}

fn card_frame(p: &ThemePalette) -> egui::Frame {
    egui::Frame::none()
        .fill(p.card_bg)
        .stroke(Stroke::new(1.0_f32, p.card_border))
        .rounding(Rounding::same(13.0))
        .inner_margin(Margin::same(17.0))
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
    let (idle, hover, pressed) = if p.is_light {
        (
            Color32::from_rgb(222, 231, 237),
            Color32::from_rgb(205, 220, 228),
            Color32::from_rgb(188, 208, 218),
        )
    } else {
        (
            Color32::from_rgb(30, 41, 59),
            Color32::from_rgb(41, 56, 78),
            Color32::from_rgb(52, 70, 96),
        )
    };
    for (widget, fill) in [
        (&mut visuals.widgets.inactive, idle),
        (&mut visuals.widgets.hovered, hover),
        (&mut visuals.widgets.active, pressed),
        (&mut visuals.widgets.open, hover),
    ] {
        widget.bg_fill = fill;
        widget.weak_bg_fill = fill;
        widget.fg_stroke.color = p.text_primary;
    }
    visuals.selection.bg_fill = p.primary_accent;
    visuals.selection.stroke.color = if p.is_light {
        Color32::WHITE
    } else {
        p.brand_ink
    };
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.slider_width = 280.0;
    style.spacing.button_padding = Vec2::new(12.0, 7.0);
    style.spacing.item_spacing = Vec2::new(10.0, 9.0);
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
        // Segoe UI lacks symbols such as ◉ ◇ ☾ ☼, and so do egui's own fonts.
        if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\seguisym.ttf") {
            fonts
                .font_data
                .insert("seguisym".to_owned(), egui::FontData::from_owned(bytes));
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .push("seguisym".to_owned());
        }
        ctx.set_fonts(fonts);
    }
}

#[cfg(test)]
mod tests {
    use super::rtl_visual;

    #[test]
    fn hebrew_is_reordered_for_display() {
        assert_eq!(rtl_visual("התקן 12"), "12 ןקתה");
        // A leading English word stays on the right, where a Hebrew sentence starts.
        assert_eq!(rtl_visual("USB (25 מ״ש)"), "(ש״מ 25) USB");
        assert_eq!(rtl_visual("עדכון: v3.2.4"), "v3.2.4 :ןוכדע");
        assert_eq!(rtl_visual("USB \u{200F}(א)"), "(א) USB");
    }
}
