use std::cmp::Ordering;
use windows::core::{GUID, PWSTR};
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::UI::Shell::PropertiesSystem::PROPERTYKEY;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::{
    eMultimedia, eRender, IAudioClient, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
    DEVICE_STATE_ACTIVE,
};
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED, STGM_READ,
};

use crate::models::{AudioDeviceInfo, AudioTransportType};

const PKEY_DEVICE_ENUMERATOR_NAME: PROPERTYKEY = PROPERTYKEY {
    fmtid: GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0),
    pid: 24,
};

pub fn ensure_com_init() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}

pub fn get_default_playback_device_id() -> Option<String> {
    ensure_com_init();
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let dev = enumerator.GetDefaultAudioEndpoint(eRender, eMultimedia).ok()?;
        let id_pwstr = dev.GetId().ok()?;
        let id = id_pwstr.to_string().ok();
        CoTaskMemFree(Some(id_pwstr.0 as *const _));
        id
    }
}

pub fn get_playback_devices() -> Vec<AudioDeviceInfo> {
    ensure_com_init();
    let default_id = get_default_playback_device_id();
    let mut result = Vec::new();

    unsafe {
        let Ok(enumerator): Result<IMMDeviceEnumerator, _> =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)
        else {
            return result;
        };

        let Ok(collection) = enumerator.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE) else {
            return result;
        };

        let count = collection.GetCount().unwrap_or(0);
        for i in 0..count {
            let Ok(device) = collection.Item(i) else {
                continue;
            };

            let Ok(id_pwstr) = device.GetId() else {
                continue;
            };
            let id = id_pwstr.to_string().unwrap_or_default();
            CoTaskMemFree(Some(id_pwstr.0 as *const _));
            if id.is_empty() {
                continue;
            }

            let friendly_name = read_device_property(&device, &PKEY_Device_FriendlyName)
                .unwrap_or_else(|| "Audio Device".to_string());
            let enumerator_name =
                read_device_property(&device, &PKEY_DEVICE_ENUMERATOR_NAME).unwrap_or_default();

            let transport = classify_transport(&friendly_name, &enumerator_name);

            let (sample_rate, channels) = match device.Activate::<IAudioClient>(CLSCTX_ALL, None) {
                Ok(client) => match client.GetMixFormat() {
                    Ok(fmt_ptr) if !fmt_ptr.is_null() => {
                        let sr = (*fmt_ptr).nSamplesPerSec;
                        let ch = (*fmt_ptr).nChannels;
                        CoTaskMemFree(Some(fmt_ptr as *const _));
                        (sr, ch)
                    }
                    _ => (48000, 2),
                },
                Err(_) => (48000, 2),
            };

            let is_default = default_id.as_deref() == Some(id.as_str());
            result.push(AudioDeviceInfo {
                id,
                friendly_name,
                is_default,
                transport,
                sample_rate,
                channels,
            });
        }
    }

    result.sort_by(|a, b| {
        b.is_default
            .cmp(&a.is_default)
            .then_with(|| {
                let a_pri = matches!(
                    a.transport,
                    AudioTransportType::Virtual | AudioTransportType::Usb | AudioTransportType::Bluetooth
                );
                let b_pri = matches!(
                    b.transport,
                    AudioTransportType::Virtual | AudioTransportType::Usb | AudioTransportType::Bluetooth
                );
                b_pri.cmp(&a_pri)
            })
            .then_with(|| {
                let a_hf = a.friendly_name.to_ascii_lowercase().contains("hands-free");
                let b_hf = b.friendly_name.to_ascii_lowercase().contains("hands-free");
                a_hf.cmp(&b_hf)
            })
            .then_with(|| {
                a.friendly_name
                    .to_ascii_lowercase()
                    .cmp(&b.friendly_name.to_ascii_lowercase())
            })
            .then(Ordering::Equal)
    });

    result
}

pub fn classify_transport(friendly_name: &str, enumerator_name: &str) -> AudioTransportType {
    let lower_name = friendly_name.to_ascii_lowercase();
    let lower_enum = enumerator_name.to_ascii_lowercase();

    if lower_name.contains("twinaudio")
        || lower_name.contains("cable input")
        || lower_name.contains("vb-audio")
        || lower_name.contains("virtual")
    {
        return AudioTransportType::Virtual;
    }

    if lower_enum.contains("bth")
        || lower_name.contains("bluetooth")
        || lower_name.contains("hands-free")
    {
        return AudioTransportType::Bluetooth;
    }

    if lower_enum.contains("usb") || lower_name.contains("usb") {
        return AudioTransportType::Usb;
    }

    AudioTransportType::Other
}

unsafe fn read_device_property(device: &IMMDevice, key: &PROPERTYKEY) -> Option<String> {
    let store = device.OpenPropertyStore(STGM_READ).ok()?;
    let prop = store.GetValue(key).ok()?;
    let pwstr: PWSTR = PropVariantToStringAlloc(&prop).ok()?;
    let s = pwstr.to_string().ok();
    CoTaskMemFree(Some(pwstr.0 as *const _));
    s
}

pub fn get_device_by_id(device_id: &str) -> Option<IMMDevice> {
    ensure_com_init();
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let wide: Vec<u16> = device_id.encode_utf16().chain(Some(0)).collect();
        enumerator.GetDevice(windows::core::PCWSTR(wide.as_ptr())).ok()
    }
}

pub fn get_endpoint_volume(device_id: &str) -> (f32, f32, f32, bool) {
    let Some(device) = get_device_by_id(device_id) else {
        return (1.0, 1.0, 1.0, false);
    };

    unsafe {
        let Ok(vol) = device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) else {
            return (1.0, 1.0, 1.0, false);
        };
        let master = vol.GetMasterVolumeLevelScalar().unwrap_or(1.0);
        let muted = vol.GetMute().map(|b| b.as_bool()).unwrap_or(false);
        let ch_count = vol.GetChannelCount().unwrap_or(0);
        let mut left = 1.0f32;
        let mut right = 1.0f32;
        if ch_count >= 2 && master > 0.001 {
            if let Ok(l) = vol.GetChannelVolumeLevelScalar(0) {
                left = (l / master).clamp(0.0, 1.0);
            }
            if let Ok(r) = vol.GetChannelVolumeLevelScalar(1) {
                right = (r / master).clamp(0.0, 1.0);
            }
        }
        (master, left, right, muted)
    }
}

pub fn set_endpoint_volume(device_id: &str, master: f32, left: f32, right: f32, muted: bool) {
    let Some(device) = get_device_by_id(device_id) else {
        return;
    };

    unsafe {
        let Ok(vol) = device.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None) else {
            return;
        };
        let _ = vol.SetMute(muted, std::ptr::null());
        let m = master.clamp(0.0, 1.0);
        let l = left.clamp(0.0, 1.0);
        let r = right.clamp(0.0, 1.0);
        let ch_count = vol.GetChannelCount().unwrap_or(0);
        if ch_count >= 2 {
            let _ = vol.SetChannelVolumeLevelScalar(0, m * l, std::ptr::null());
            let _ = vol.SetChannelVolumeLevelScalar(1, m * r, std::ptr::null());
        } else {
            let _ = vol.SetMasterVolumeLevelScalar(m, std::ptr::null());
        }
    }
}
