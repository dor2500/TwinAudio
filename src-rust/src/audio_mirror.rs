use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use ringbuf::traits::{Consumer, Observer, Producer, Split};
use ringbuf::HeapRb;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    IAudioCaptureClient, IAudioClient, IAudioRenderClient, AUDCLNT_BUFFERFLAGS_SILENT,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, WAVEFORMATEX,
};
use windows::Win32::System::Com::{CoTaskMemFree, CLSCTX_ALL};

use crate::audio_devices::{ensure_com_init, get_device_by_id};
use crate::eq::EqProcessor;
use crate::models::{AudioTransportType, MirrorTargetConfig};

struct OutputControls {
    master: AtomicU32,
    left: AtomicU32,
    right: AtomicU32,
    muted: AtomicBool,
    peak: AtomicU32,
    delay_ms: AtomicU32,
    eq_enabled: AtomicBool,
    eq_bands: [AtomicU32; 5],
}

impl OutputControls {
    fn new(cfg: &MirrorTargetConfig) -> Self {
        Self {
            master: AtomicU32::new(cfg.volume.clamp(0.0, 1.5).to_bits()),
            left: AtomicU32::new(cfg.left_volume.clamp(0.0, 1.0).to_bits()),
            right: AtomicU32::new(cfg.right_volume.clamp(0.0, 1.0).to_bits()),
            muted: AtomicBool::new(cfg.is_muted),
            peak: AtomicU32::new(0.0f32.to_bits()),
            delay_ms: AtomicU32::new(cfg.delay_ms.min(300)),
            eq_enabled: AtomicBool::new(cfg.eq_enabled),
            eq_bands: [
                AtomicU32::new(cfg.eq_bands[0].clamp(-12.0, 12.0).to_bits()),
                AtomicU32::new(cfg.eq_bands[1].clamp(-12.0, 12.0).to_bits()),
                AtomicU32::new(cfg.eq_bands[2].clamp(-12.0, 12.0).to_bits()),
                AtomicU32::new(cfg.eq_bands[3].clamp(-12.0, 12.0).to_bits()),
                AtomicU32::new(cfg.eq_bands[4].clamp(-12.0, 12.0).to_bits()),
            ],
        }
    }

    fn update(&self, master: f32, left: f32, right: f32, muted: bool) {
        self.master
            .store(master.clamp(0.0, 1.5).to_bits(), Ordering::Relaxed);
        self.left
            .store(left.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.right
            .store(right.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.muted.store(muted, Ordering::Relaxed);
    }

    fn update_eq(&self, enabled: bool, bands: [f32; 5]) {
        self.eq_enabled.store(enabled, Ordering::Relaxed);
        for i in 0..5 {
            self.eq_bands[i].store(bands[i].clamp(-12.0, 12.0).to_bits(), Ordering::Relaxed);
        }
    }
}

pub struct AudioMirrorEngine {
    stop_flag: Arc<AtomicBool>,
    is_running: Arc<AtomicBool>,
    input_peak: Arc<AtomicU32>,
    system_volume: Arc<AtomicU32>,
    system_muted: Arc<AtomicBool>,
    controls: Arc<Mutex<HashMap<String, Arc<OutputControls>>>>,
    threads: Vec<JoinHandle<()>>,
    pub active_output_count: usize,
    pub last_failed_outputs: Vec<(String, String)>,
}

impl AudioMirrorEngine {
    pub fn new() -> Self {
        Self {
            stop_flag: Arc::new(AtomicBool::new(false)),
            is_running: Arc::new(AtomicBool::new(false)),
            input_peak: Arc::new(AtomicU32::new(0.0f32.to_bits())),
            system_volume: Arc::new(AtomicU32::new(1.0f32.to_bits())),
            system_muted: Arc::new(AtomicBool::new(false)),
            controls: Arc::new(Mutex::new(HashMap::new())),
            threads: Vec::new(),
            active_output_count: 0,
            last_failed_outputs: Vec::new(),
        }
    }

    pub fn is_running(&self) -> bool {
        self.is_running.load(Ordering::Relaxed)
    }

    pub fn input_peak(&self) -> f32 {
        f32::from_bits(self.input_peak.load(Ordering::Relaxed))
    }

    pub fn target_peak(&self, device_id: &str) -> f32 {
        let guard = self.controls.lock().unwrap();
        guard
            .get(device_id)
            .map(|c| f32::from_bits(c.peak.load(Ordering::Relaxed)))
            .unwrap_or(0.0)
    }

    pub fn update_target_volume(
        &self,
        device_id: &str,
        master: f32,
        left: f32,
        right: f32,
        muted: bool,
    ) {
        let guard = self.controls.lock().unwrap();
        if let Some(ctrl) = guard.get(device_id) {
            ctrl.update(master, left, right, muted);
        }
    }

    pub fn update_target_eq(&self, device_id: &str, enabled: bool, bands: [f32; 5]) {
        let guard = self.controls.lock().unwrap();
        if let Some(ctrl) = guard.get(device_id) {
            ctrl.update_eq(enabled, bands);
        }
    }

    pub fn update_target_delay(&self, device_id: &str, delay_ms: u32) {
        let guard = self.controls.lock().unwrap();
        if let Some(ctrl) = guard.get(device_id) {
            ctrl.delay_ms.store(delay_ms.min(300), Ordering::Relaxed);
        }
    }

    pub fn start(
        &mut self,
        primary_id: &str,
        targets: &[MirrorTargetConfig],
        latency_ms: u32,
        sync_windows_volume: bool,
        device_transports: &HashMap<String, AudioTransportType>,
    ) -> Result<(), String> {
        self.stop();

        if primary_id.is_empty() {
            return Err("Primary device must be selected.".to_string());
        }

        let mut distinct_targets = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for t in targets {
            if !t.device_id.is_empty() && t.device_id != primary_id && seen.insert(t.device_id.clone())
            {
                distinct_targets.push(t.clone());
            }
        }

        if distinct_targets.is_empty() {
            return Err("Select at least one output device different from Primary.".to_string());
        }

        // Inspect primary device mix format
        let (cap_rate, cap_channels) = get_mix_format(primary_id)
            .ok_or_else(|| "Primary audio device is not active or unavailable.".to_string())?;

        let stop_flag = Arc::new(AtomicBool::new(false));
        let is_running = Arc::new(AtomicBool::new(true));
        let (init_vol, _, _, init_mute) = crate::audio_devices::get_endpoint_volume(primary_id);
        self.stop_flag = stop_flag.clone();
        self.is_running = is_running.clone();
        self.system_volume
            .store(init_vol.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
        self.system_muted.store(init_mute, Ordering::Relaxed);
        self.last_failed_outputs.clear();

        let mut producers = Vec::new();
        let mut ctrl_map = HashMap::new();

        for target in &distinct_targets {
            let ctrl = Arc::new(OutputControls::new(target));
            let is_bt = device_transports
                .get(&target.device_id)
                .copied()
                .unwrap_or(AudioTransportType::Other)
                == AudioTransportType::Bluetooth;

            // 2 seconds stereo float ringbuffer
            let rb_capacity = (cap_rate as usize) * 2 * 2;
            let rb = HeapRb::<f32>::new(rb_capacity);
            let (prod, cons) = rb.split();

            let (tx_ready, rx_ready) = std::sync::mpsc::channel::<Result<(), String>>();
            let dev_id = target.device_id.clone();
            let stop_c = stop_flag.clone();
            let ctrl_c = ctrl.clone();
            let sys_vol_c = self.system_volume.clone();
            let sys_mute_c = self.system_muted.clone();

            let handle = thread::Builder::new()
                .name(format!("twinaudio-out-{}", producers.len()))
                .spawn(move || {
                    run_output_thread(
                        dev_id,
                        cap_rate,
                        latency_ms,
                        is_bt,
                        sync_windows_volume,
                        cons,
                        ctrl_c,
                        sys_vol_c,
                        sys_mute_c,
                        stop_c,
                        tx_ready,
                    );
                })
                .map_err(|e| e.to_string())?;

            match rx_ready.recv_timeout(Duration::from_secs(3)) {
                Ok(Ok(())) => {
                    producers.push(prod);
                    ctrl_map.insert(target.device_id.clone(), ctrl);
                    self.threads.push(handle);
                }
                Ok(Err(err)) => {
                    self.last_failed_outputs.push((target.device_id.clone(), err));
                    self.threads.push(handle);
                }
                Err(_) => {
                    self.last_failed_outputs
                        .push((target.device_id.clone(), "Output init timed out".to_string()));
                    self.threads.push(handle);
                }
            }
        }

        if producers.is_empty() {
            let summary = self
                .last_failed_outputs
                .iter()
                .map(|(_, e)| e.as_str())
                .collect::<Vec<_>>()
                .join("; ");
            self.stop();
            return Err(if summary.is_empty() {
                "Could not initialize any output device.".to_string()
            } else {
                summary
            });
        }

        self.active_output_count = producers.len();
        *self.controls.lock().unwrap() = ctrl_map;

        let primary_owned = primary_id.to_string();
        let stop_cap = stop_flag.clone();
        let running_cap = is_running.clone();
        let peak_cap = self.input_peak.clone();
        let sys_vol_cap = self.system_volume.clone();
        let sys_mute_cap = self.system_muted.clone();

        let cap_handle = thread::Builder::new()
            .name("twinaudio-capture".to_string())
            .spawn(move || {
                run_capture_thread(
                    primary_owned,
                    cap_rate,
                    cap_channels,
                    sync_windows_volume,
                    producers,
                    peak_cap,
                    sys_vol_cap,
                    sys_mute_cap,
                    stop_cap,
                    running_cap,
                );
            })
            .map_err(|e| e.to_string())?;

        self.threads.push(cap_handle);

        if sync_windows_volume {
            let target_ids: Vec<String> = distinct_targets.iter().map(|t| t.device_id.clone()).collect();
            let sys_vol_vs = self.system_volume.clone();
            let sys_mute_vs = self.system_muted.clone();
            let stop_vs = stop_flag.clone();
            if let Ok(vs_handle) = thread::Builder::new()
                .name("twinaudio-volsync".to_string())
                .spawn(move || {
                    run_volume_sync_thread(target_ids, sys_vol_vs, sys_mute_vs, stop_vs);
                })
            {
                self.threads.push(vs_handle);
            }
        }

        Ok(())
    }

    pub fn stop(&mut self) {
        self.stop_flag.store(true, Ordering::SeqCst);
        self.is_running.store(false, Ordering::SeqCst);
        for h in self.threads.drain(..) {
            let _ = h.join();
        }
        self.active_output_count = 0;
        self.input_peak.store(0.0f32.to_bits(), Ordering::Relaxed);
        self.controls.lock().unwrap().clear();
    }
}

impl Drop for AudioMirrorEngine {
    fn drop(&mut self) {
        self.stop();
    }
}

fn get_mix_format(device_id: &str) -> Option<(u32, u16)> {
    let device = get_device_by_id(device_id)?;
    unsafe {
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None).ok()?;
        let fmt_ptr = client.GetMixFormat().ok()?;
        if fmt_ptr.is_null() {
            return None;
        }
        let sr = (*fmt_ptr).nSamplesPerSec;
        let ch = (*fmt_ptr).nChannels;
        CoTaskMemFree(Some(fmt_ptr as *const _));
        Some((sr, ch))
    }
}

fn run_capture_thread(
    device_id: String,
    _expected_rate: u32,
    _expected_channels: u16,
    sync_windows_volume: bool,
    mut producers: Vec<ringbuf::HeapProd<f32>>,
    input_peak: Arc<AtomicU32>,
    system_volume: Arc<AtomicU32>,
    system_muted: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    is_running: Arc<AtomicBool>,
) {
    ensure_com_init();

    let Some(device) = get_device_by_id(&device_id) else {
        is_running.store(false, Ordering::SeqCst);
        return;
    };

    unsafe {
        let Ok(client): Result<IAudioClient, _> = device.Activate(CLSCTX_ALL, None) else {
            is_running.store(false, Ordering::SeqCst);
            return;
        };

        let Ok(fmt_ptr) = client.GetMixFormat() else {
            is_running.store(false, Ordering::SeqCst);
            return;
        };

        let channels = (*fmt_ptr).nChannels as usize;
        let bits = (*fmt_ptr).wBitsPerSample;

        // 100ms buffer in 100-ns units
        let hns_buffer = 1_000_000i64;
        if client
            .Initialize(
                AUDCLNT_SHAREMODE_SHARED,
                AUDCLNT_STREAMFLAGS_LOOPBACK,
                hns_buffer,
                0,
                fmt_ptr,
                None,
            )
            .is_err()
        {
            CoTaskMemFree(Some(fmt_ptr as *const _));
            is_running.store(false, Ordering::SeqCst);
            return;
        }
        CoTaskMemFree(Some(fmt_ptr as *const _));

        let Ok(capture): Result<IAudioCaptureClient, _> = client.GetService() else {
            is_running.store(false, Ordering::SeqCst);
            return;
        };

        if client.Start().is_err() {
            is_running.store(false, Ordering::SeqCst);
            return;
        }

        let endpoint_vol: Option<IAudioEndpointVolume> = if sync_windows_volume {
            device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok()
        } else {
            None
        };
        let mut last_vol_poll = Instant::now() - Duration::from_secs(1);
        let mut stereo_scratch: Vec<f32> = Vec::with_capacity(4096);

        while !stop_flag.load(Ordering::Relaxed) {
            if let Some(ref ev) = endpoint_vol {
                if last_vol_poll.elapsed() >= Duration::from_millis(40) {
                    last_vol_poll = Instant::now();
                    if let Ok(v) = ev.GetMasterVolumeLevelScalar() {
                        system_volume.store(v.clamp(0.0, 1.0).to_bits(), Ordering::Relaxed);
                    }
                    if let Ok(m) = ev.GetMute() {
                        system_muted.store(m.as_bool(), Ordering::Relaxed);
                    }
                }
            }

            let mut packet_len = capture.GetNextPacketSize().unwrap_or(0);
            if packet_len == 0 {
                thread::sleep(Duration::from_millis(2));
                continue;
            }

            while packet_len > 0 && !stop_flag.load(Ordering::Relaxed) {
                let mut data_ptr: *mut u8 = std::ptr::null_mut();
                let mut num_frames: u32 = 0;
                let mut flags: u32 = 0;

                if capture
                    .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                    .is_err()
                {
                    break;
                }

                let frames = num_frames as usize;
                stereo_scratch.clear();
                let mut max_peak = 0.0f32;

                if (flags & (AUDCLNT_BUFFERFLAGS_SILENT.0 as u32)) != 0 || data_ptr.is_null() {
                    stereo_scratch.resize(frames * 2, 0.0);
                } else if bits == 32 {
                    let slice =
                        std::slice::from_raw_parts(data_ptr as *const f32, frames * channels);
                    for f in 0..frames {
                        let base = f * channels;
                        let l = slice[base];
                        let r = if channels >= 2 { slice[base + 1] } else { l };
                        max_peak = max_peak.max(l.abs()).max(r.abs());
                        stereo_scratch.push(l);
                        stereo_scratch.push(r);
                    }
                } else if bits == 16 {
                    let slice =
                        std::slice::from_raw_parts(data_ptr as *const i16, frames * channels);
                    for f in 0..frames {
                        let base = f * channels;
                        let l = slice[base] as f32 / 32768.0;
                        let r = if channels >= 2 {
                            slice[base + 1] as f32 / 32768.0
                        } else {
                            l
                        };
                        max_peak = max_peak.max(l.abs()).max(r.abs());
                        stereo_scratch.push(l);
                        stereo_scratch.push(r);
                    }
                }

                let _ = capture.ReleaseBuffer(num_frames);
                input_peak.store(max_peak.min(1.0).to_bits(), Ordering::Relaxed);

                if !stereo_scratch.is_empty() {
                    for prod in &mut producers {
                        let _ = prod.push_slice(&stereo_scratch);
                    }
                }

                packet_len = capture.GetNextPacketSize().unwrap_or(0);
            }
        }

        let _ = client.Stop();
    }

    input_peak.store(0.0f32.to_bits(), Ordering::Relaxed);
    is_running.store(false, Ordering::SeqCst);
}

fn run_output_thread(
    device_id: String,
    source_rate: u32,
    latency_ms: u32,
    is_bluetooth: bool,
    sync_windows_volume: bool,
    mut cons: ringbuf::HeapCons<f32>,
    controls: Arc<OutputControls>,
    _system_volume: Arc<AtomicU32>,
    system_muted: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
    tx_ready: std::sync::mpsc::Sender<Result<(), String>>,
) {
    ensure_com_init();

    let Some(device) = get_device_by_id(&device_id) else {
        let _ = tx_ready.send(Err("Device not found or disconnected".to_string()));
        return;
    };

    unsafe {
        let client: IAudioClient = match device.Activate(CLSCTX_ALL, None) {
            Ok(c) => c,
            Err(e) => {
                let _ = tx_ready.send(Err(format!("Activate failed: {e}")));
                return;
            }
        };

        let fmt_ptr: *mut WAVEFORMATEX = match client.GetMixFormat() {
            Ok(f) => f,
            Err(e) => {
                let _ = tx_ready.send(Err(format!("GetMixFormat failed: {e}")));
                return;
            }
        };

        let target_rate = (*fmt_ptr).nSamplesPerSec;
        let target_channels = (*fmt_ptr).nChannels as usize;
        let bits = (*fmt_ptr).wBitsPerSample;

        let effective_ms = if is_bluetooth {
            latency_ms.max(60)
        } else {
            latency_ms.max(10)
        };
        let hns_buffer = (effective_ms as i64).max(20) * 10_000;

        if let Err(e) = client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            0,
            hns_buffer,
            0,
            fmt_ptr,
            None,
        ) {
            CoTaskMemFree(Some(fmt_ptr as *const _));
            let _ = tx_ready.send(Err(format!("Initialize failed: {e}")));
            return;
        }
        CoTaskMemFree(Some(fmt_ptr as *const _));

        let buffer_frames = client.GetBufferSize().unwrap_or(2048);
        let render: IAudioRenderClient = match client.GetService() {
            Ok(r) => r,
            Err(e) => {
                let _ = tx_ready.send(Err(format!("GetService failed: {e}")));
                return;
            }
        };

        if let Err(e) = client.Start() {
            let _ = tx_ready.send(Err(format!("Start failed: {e}")));
            return;
        }

        let _ = tx_ready.send(Ok(()));

        let max_drift_samples = ((effective_ms as usize * 3).max(80) * source_rate as usize / 1000) * 2;
        let ratio = source_rate as f64 / target_rate as f64;
        let mut src_buf: Vec<f32> = Vec::with_capacity(4096);
        let mut prev_l = 0.0f32;
        let mut prev_r = 0.0f32;
        let mut eq = EqProcessor::new(target_rate);
        let mut delay_line: VecDeque<f32> = VecDeque::with_capacity(32768);

        while !stop_flag.load(Ordering::Relaxed) {
            let padding = client.GetCurrentPadding().unwrap_or(0);
            let available_frames = buffer_frames.saturating_sub(padding) as usize;
            if available_frames < 32 {
                thread::sleep(Duration::from_millis(2));
                continue;
            }

            // Drift protection: drop excess buffered stereo samples only if genuinely drifting
            let queued = cons.occupied_len();
            if queued > max_drift_samples {
                let drop_count = (queued - max_drift_samples / 2) & !1;
                cons.skip(drop_count);
            }

            let avail_src_frames = cons.occupied_len() / 2;
            if avail_src_frames == 0 {
                // Only write silence if hardware buffer is getting low, avoiding premature silence during 2ms capture gaps
                if padding < (buffer_frames / 4) {
                    let silent_frames = available_frames.min(256);
                    if let Ok(out_ptr) = render.GetBuffer(silent_frames as u32) {
                        if !out_ptr.is_null() {
                            if bits == 32 {
                                let out = std::slice::from_raw_parts_mut(
                                    out_ptr as *mut f32,
                                    silent_frames * target_channels,
                                );
                                out.fill(0.0);
                            } else if bits == 16 {
                                let out = std::slice::from_raw_parts_mut(
                                    out_ptr as *mut i16,
                                    silent_frames * target_channels,
                                );
                                out.fill(0);
                            }
                            let _ = render.ReleaseBuffer(
                                silent_frames as u32,
                                AUDCLNT_BUFFERFLAGS_SILENT.0 as u32,
                            );
                        }
                    }
                    controls.peak.store(0.0f32.to_bits(), Ordering::Relaxed);
                } else {
                    thread::sleep(Duration::from_millis(1));
                }
                continue;
            }

            let frames_to_render = if source_rate == target_rate {
                available_frames.min(avail_src_frames)
            } else {
                available_frames.min(((avail_src_frames as f64 / ratio).floor() as usize).max(1))
            };
            let needed_src_frames = if source_rate == target_rate {
                frames_to_render
            } else {
                ((frames_to_render as f64 * ratio).ceil() as usize).min(avail_src_frames)
            };

            src_buf.clear();
            src_buf.resize(needed_src_frames * 2, 0.0);
            let popped = cons.pop_slice(&mut src_buf);
            src_buf.truncate(popped);

            let Ok(out_ptr) = render.GetBuffer(frames_to_render as u32) else {
                thread::sleep(Duration::from_millis(2));
                continue;
            };
            if out_ptr.is_null() {
                thread::sleep(Duration::from_millis(2));
                continue;
            }

            let master = f32::from_bits(controls.master.load(Ordering::Relaxed));
            let left_g = f32::from_bits(controls.left.load(Ordering::Relaxed));
            let right_g = f32::from_bits(controls.right.load(Ordering::Relaxed));
            let muted = controls.muted.load(Ordering::Relaxed);
            let sys_mute = system_muted.load(Ordering::Relaxed);

            let gain_l = if muted || (sync_windows_volume && sys_mute) {
                0.0
            } else {
                master * left_g
            };
            let gain_r = if muted || (sync_windows_volume && sys_mute) {
                0.0
            } else {
                master * right_g
            };

            let eq_on = controls.eq_enabled.load(Ordering::Relaxed);
            let eq_gains = [
                f32::from_bits(controls.eq_bands[0].load(Ordering::Relaxed)),
                f32::from_bits(controls.eq_bands[1].load(Ordering::Relaxed)),
                f32::from_bits(controls.eq_bands[2].load(Ordering::Relaxed)),
                f32::from_bits(controls.eq_bands[3].load(Ordering::Relaxed)),
                f32::from_bits(controls.eq_bands[4].load(Ordering::Relaxed)),
            ];
            eq.update_gains(eq_on, eq_gains);

            let delay_ms = controls.delay_ms.load(Ordering::Relaxed) as usize;
            let target_delay_samples = (delay_ms * target_rate as usize / 1000) * 2;
            let mut max_peak = 0.0f32;
            let src_frames = src_buf.len() / 2;

            for f in 0..frames_to_render {
                let (l, r) = if source_rate == target_rate && f < src_frames {
                    (src_buf[f * 2], src_buf[f * 2 + 1])
                } else {
                    let pos = (f as f64) * ratio;
                    let idx = (pos.floor() as usize).min(src_frames.saturating_sub(1));
                    let next = (idx + 1).min(src_frames.saturating_sub(1));
                    let frac = (pos - (idx as f64)) as f32;
                    let l0 = if idx == 0 { prev_l } else { src_buf[idx * 2] };
                    let r0 = if idx == 0 { prev_r } else { src_buf[idx * 2 + 1] };
                    let l1 = src_buf[next * 2];
                    let r1 = src_buf[next * 2 + 1];
                    (l0 + (l1 - l0) * frac, r0 + (r1 - r0) * frac)
                };

                let (eq_l, eq_r) = eq.process_stereo(l, r);
                let (delayed_l, delayed_r) = if target_delay_samples == 0 {
                    if !delay_line.is_empty() {
                        delay_line.clear();
                    }
                    (eq_l, eq_r)
                } else {
                    delay_line.push_back(eq_l);
                    delay_line.push_back(eq_r);
                    while delay_line.len() > target_delay_samples + 2 {
                        let _ = delay_line.pop_front();
                        let _ = delay_line.pop_front();
                    }
                    if delay_line.len() >= target_delay_samples {
                        let dl = delay_line.pop_front().unwrap_or(0.0);
                        let dr = delay_line.pop_front().unwrap_or(0.0);
                        (dl, dr)
                    } else {
                        (0.0, 0.0)
                    }
                };
                let out_l = delayed_l * gain_l;
                let out_r = delayed_r * gain_r;
                max_peak = max_peak.max(out_l.abs()).max(out_r.abs());

                if bits == 32 {
                    let out = std::slice::from_raw_parts_mut(
                        out_ptr as *mut f32,
                        frames_to_render * target_channels,
                    );
                    let base = f * target_channels;
                    if target_channels == 1 {
                        out[base] = (out_l + out_r) * 0.5;
                    } else {
                        out[base] = out_l;
                        out[base + 1] = out_r;
                        for ch in 2..target_channels {
                            out[base + ch] = if ch % 2 == 0 { out_l } else { out_r };
                        }
                    }
                } else if bits == 16 {
                    let out = std::slice::from_raw_parts_mut(
                        out_ptr as *mut i16,
                        frames_to_render * target_channels,
                    );
                    let base = f * target_channels;
                    let s_l = (out_l.clamp(-1.0, 1.0) * 32767.0) as i16;
                    let s_r = (out_r.clamp(-1.0, 1.0) * 32767.0) as i16;
                    if target_channels == 1 {
                        out[base] = (((out_l + out_r) * 0.5).clamp(-1.0, 1.0) * 32767.0) as i16;
                    } else {
                        out[base] = s_l;
                        out[base + 1] = s_r;
                        for ch in 2..target_channels {
                            out[base + ch] = if ch % 2 == 0 { s_l } else { s_r };
                        }
                    }
                }
            }

            if src_frames > 0 {
                prev_l = src_buf[(src_frames - 1) * 2];
                prev_r = src_buf[(src_frames - 1) * 2 + 1];
            }

            controls.peak.store(max_peak.min(1.0).to_bits(), Ordering::Relaxed);
            let _ = render.ReleaseBuffer(frames_to_render as u32, 0);
        }

        let _ = client.Stop();
    }
    controls.peak.store(0.0f32.to_bits(), Ordering::Relaxed);
}

fn run_volume_sync_thread(
    target_ids: Vec<String>,
    system_volume: Arc<AtomicU32>,
    system_muted: Arc<AtomicBool>,
    stop_flag: Arc<AtomicBool>,
) {
    ensure_com_init();
    let endpoints: Vec<IAudioEndpointVolume> = target_ids
        .iter()
        .filter_map(|id| {
            let dev = get_device_by_id(id)?;
            unsafe { dev.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None).ok() }
        })
        .collect();

    let mut last_vol: f32 = -1.0;
    let mut last_mute: Option<bool> = None;

    while !stop_flag.load(Ordering::Relaxed) {
        let sys_vol = f32::from_bits(system_volume.load(Ordering::Relaxed)).clamp(0.0, 1.0);
        let sys_mute = system_muted.load(Ordering::Relaxed);

        if (sys_vol - last_vol).abs() > 0.005 || last_mute != Some(sys_mute) {
            for ev in &endpoints {
                unsafe {
                    let _ = ev.SetMasterVolumeLevelScalar(sys_vol, std::ptr::null());
                    let _ = ev.SetMute(sys_mute, std::ptr::null());
                }
            }
            last_vol = sys_vol;
            last_mute = Some(sys_mute);
        }

        thread::sleep(Duration::from_millis(40));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio_devices::get_playback_devices;

    #[test]
    fn test_eq_bypass_and_boost_bounds() {
        let mut eq = EqProcessor::new(48000);
        eq.update_gains(false, [12.0, 12.0, 12.0, 12.0, 12.0]);
        assert_eq!(eq.process_stereo(0.25, -0.25), (0.25, -0.25));

        eq.update_gains(true, [9.0, 0.0, 0.0, 0.0, -6.0]);
        for _ in 0..200 {
            let (l, r) = eq.process_stereo(0.5, -0.5);
            assert!(l.is_finite() && l >= -1.0 && l <= 1.0);
            assert!(r.is_finite() && r >= -1.0 && r <= 1.0);
        }
    }

    #[test]
    fn test_ringbuffer_four_simultaneous_streams_zero_drops() {
        // Simulates 1 capture producer feeding 4 simultaneous 48kHz stereo output consumers for 200ms
        let rb_cap = 48000 * 2 * 2;
        let mut prods = Vec::new();
        let mut cons = Vec::new();
        for _ in 0..4 {
            let (p, c) = HeapRb::<f32>::new(rb_cap).split();
            prods.push(p);
            cons.push(c);
        }

        let chunk = vec![0.15_f32; 480 * 2]; // 10ms stereo chunk
        for _ in 0..20 {
            for p in &mut prods {
                let pushed = p.push_slice(&chunk);
                assert_eq!(pushed, chunk.len());
            }
            for c in &mut cons {
                let mut out = vec![0.0_f32; 480 * 2];
                let popped = c.pop_slice(&mut out);
                assert_eq!(popped, chunk.len());
            }
        }
    }

    #[test]
    fn test_live_wasapi_multi_device_mirroring_no_stall() {
        let devices = get_playback_devices();
        if devices.len() < 2 {
            return; // Skip hardware test if fewer than 2 devices
        }

        let primary = devices[0].id.clone();
        let mut targets = Vec::new();
        let mut transports = HashMap::new();
        for d in &devices {
            transports.insert(d.id.clone(), d.transport);
        }
        for d in devices.iter().skip(1).take(3) {
            targets.push(MirrorTargetConfig {
                device_id: d.id.clone(),
                ..Default::default()
            });
        }

        let mut engine = AudioMirrorEngine::new();
        engine
            .start(&primary, &targets, 25, false, &transports)
            .expect("Multi-device WASAPI engine should start cleanly");
        assert!(engine.is_running());
        assert_eq!(engine.active_output_count, targets.len());

        thread::sleep(Duration::from_millis(800));
        assert!(engine.is_running(), "Engine should stay running without dropping");

        engine.stop();
        assert!(!engine.is_running());
    }
}
