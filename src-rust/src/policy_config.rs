use std::ffi::c_void;
use windows::core::{GUID, HRESULT, PCWSTR};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_ALL};

use crate::audio_devices::ensure_com_init;

const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xf8679f50_850a_41cf_9c72_430f290290c8);

#[repr(C)]
struct IPolicyConfigVtbl {
    // IUnknown
    query_interface: unsafe extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT,
    add_ref: unsafe extern "system" fn(*mut c_void) -> u32,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    // IPolicyConfig (10 methods before SetDefaultEndpoint)
    get_mix_format: *const c_void,
    get_device_format: *const c_void,
    reset_device_format: *const c_void,
    set_device_format: *const c_void,
    get_processing_period: *const c_void,
    set_processing_period: *const c_void,
    get_share_mode: *const c_void,
    set_share_mode: *const c_void,
    get_property_value: *const c_void,
    set_property_value: *const c_void,
    set_default_endpoint: unsafe extern "system" fn(*mut c_void, PCWSTR, u32) -> HRESULT,
    set_endpoint_visibility: *const c_void,
}

#[repr(C)]
struct RawIPolicyConfig {
    vtbl: *const IPolicyConfigVtbl,
}

pub fn set_default_playback_device(device_id: &str) -> bool {
    if device_id.is_empty() {
        return false;
    }
    ensure_com_init();

    unsafe {
        let Ok(unknown): Result<windows::core::IUnknown, _> =
            CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)
        else {
            return false;
        };

        let mut raw_ptr: *mut c_void = std::ptr::null_mut();
        let hr = windows::core::Interface::query(&unknown, &IID_IPOLICY_CONFIG, &mut raw_ptr);
        if hr.is_err() || raw_ptr.is_null() {
            return false;
        }

        let policy = raw_ptr as *mut RawIPolicyConfig;
        let vtbl = (*policy).vtbl;
        let wide: Vec<u16> = device_id.encode_utf16().chain(Some(0)).collect();
        let pcw = PCWSTR(wide.as_ptr());

        // eConsole = 0, eMultimedia = 1, eCommunications = 2
        let _ = ((*vtbl).set_default_endpoint)(raw_ptr, pcw, 0);
        let _ = ((*vtbl).set_default_endpoint)(raw_ptr, pcw, 1);
        let _ = ((*vtbl).set_default_endpoint)(raw_ptr, pcw, 2);
        ((*vtbl).release)(raw_ptr);

        true
    }
}
