//! Native Windows COM helper to restore default render output to the LE Audio
//! headphones endpoint after entering Classic + LE Audio dual-link coexistence.

use std::ffi::c_void;
use std::ptr;

use windows::core::GUID;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CLSCTX_ALL, COINIT_MULTITHREADED,
};

const CLSID_MM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);
const IID_IMM_DEVICE_ENUMERATOR: GUID = GUID::from_u128(0xA95664D2_9614_4F35_A746_DE8DB63617E6);
const CLSID_POLICY_CONFIG_CLIENT: GUID = GUID::from_u128(0x870AF99C_171D_4F9E_AF0D_E63DF40C2BC9);
const IID_IPOLICY_CONFIG: GUID = GUID::from_u128(0xF8679F50_850A_41CF_9C72_430F290290C8);

const E_RENDER: i32 = 0;
const DEVICE_STATE_ACTIVE: u32 = 1;
const STGM_READ: u32 = 0;
const VT_LPWSTR: u16 = 31;

#[repr(C)]
struct PropertyKey {
    fmtid: GUID,
    pid: u32,
}

const DEVPKEY_DEVICE_FRIENDLY_NAME: PropertyKey = PropertyKey {
    fmtid: GUID::from_u128(0xA45C254E_DF1C_4EFD_8020_67D146A850E0),
    pid: 14,
};

#[repr(C)]
struct PropVariant {
    vt: u16,
    w_reserved1: u16,
    w_reserved2: u16,
    w_reserved3: u16,
    pwsz_val: *mut u16,
    pad: u64,
}

impl Default for PropVariant {
    fn default() -> Self {
        Self {
            vt: 0,
            w_reserved1: 0,
            w_reserved2: 0,
            w_reserved3: 0,
            pwsz_val: ptr::null_mut(),
            pad: 0,
        }
    }
}

#[link(name = "ole32")]
extern "system" {
    fn PropVariantClear(pvar: *mut PropVariant) -> i32;
}

struct PropVariantGuard(PropVariant);

impl Drop for PropVariantGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = PropVariantClear(&mut self.0);
        }
    }
}

struct ComPtr(*mut c_void);

impl ComPtr {
    unsafe fn vtable_fn<T: Copy>(&self, index: usize) -> T {
        let vtbl = *(self.0 as *const *const usize);
        let addr = *vtbl.add(index);
        std::mem::transmute_copy(&addr)
    }
}

impl Drop for ComPtr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                let release: extern "system" fn(*mut c_void) -> u32 = self.vtable_fn(2);
                release(self.0);
            }
        }
    }
}

struct CoTaskMemStr(*mut u16);

impl CoTaskMemStr {
    unsafe fn to_utf16_vec(&self) -> Vec<u16> {
        if self.0.is_null() {
            return Vec::new();
        }
        let mut len = 0usize;
        while *self.0.add(len) != 0 {
            len += 1;
        }
        std::slice::from_raw_parts(self.0, len + 1).to_vec()
    }
}

impl Drop for CoTaskMemStr {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                CoTaskMemFree(Some(self.0 as *const c_void));
            }
        }
    }
}

/// Normalize a headset name by stripping LE Audio suffixes (`(LE Audio)_L` / `_R`).
fn normalize_hint(name: &str) -> String {
    let lower = name.to_ascii_lowercase();
    let trimmed = if let Some(idx) = lower.find("(le audio)") {
        &name[..idx]
    } else {
        name
    };
    trimmed.trim().to_ascii_lowercase()
}

/// Pure helper: return true when `friendly_name` is the stereo LE Audio headphones
/// render endpoint (not Classic A2DP and not the HFP/headset endpoint).
pub fn is_matching_le_audio_endpoint(friendly_name: &str, model_hint: &str) -> bool {
    let lower = friendly_name.to_ascii_lowercase();
    if !lower.contains("le audio") {
        return false;
    }
    if lower.contains("hands-free") || friendly_name.contains("머리에 거는 수화기") {
        return false;
    }
    let hint = normalize_hint(model_hint);
    hint.is_empty() || lower.contains(&hint)
}

unsafe fn read_friendly_name(device: &ComPtr) -> Option<String> {
    let open_store: extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 =
        device.vtable_fn(4);
    let mut store_raw: *mut c_void = ptr::null_mut();
    let hr = open_store(device.0, STGM_READ, &mut store_raw);
    if hr < 0 || store_raw.is_null() {
        return None;
    }
    let store = ComPtr(store_raw);
    let get_value: extern "system" fn(*mut c_void, *const PropertyKey, *mut PropVariant) -> i32 =
        store.vtable_fn(5);
    let mut pv = PropVariantGuard(PropVariant::default());
    let hr = get_value(store.0, &DEVPKEY_DEVICE_FRIENDLY_NAME, &mut pv.0);
    if hr < 0 || pv.0.vt != VT_LPWSTR || pv.0.pwsz_val.is_null() {
        return None;
    }
    let mut len = 0usize;
    while *pv.0.pwsz_val.add(len) != 0 {
        len += 1;
    }
    let slice = std::slice::from_raw_parts(pv.0.pwsz_val, len);
    Some(String::from_utf16_lossy(slice))
}

// The Bluetooth worker already initialized COM. Listing active endpoints is read-only.
fn active_endpoint(model_hint: &str, le: bool) -> Result<Option<(Vec<u16>, String)>, String> {
    unsafe {
        let enum_iface: windows::core::IUnknown =
            CoCreateInstance(&CLSID_MM_DEVICE_ENUMERATOR, None, CLSCTX_ALL)
                .map_err(|e| format!("MMDeviceEnumerator 생성 실패: {e}"))?;
        let mut enum_raw: *mut c_void = ptr::null_mut();
        let qi: extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 =
            ComPtr_vtable_fn_raw(windows::core::Interface::as_raw(&enum_iface), 0);
        let hr = qi(
            windows::core::Interface::as_raw(&enum_iface),
            &IID_IMM_DEVICE_ENUMERATOR,
            &mut enum_raw,
        );
        if hr < 0 || enum_raw.is_null() {
            return Err(format!("IMMDeviceEnumerator QI 실패 (0x{:08X})", hr as u32));
        }
        let enumerator = ComPtr(enum_raw);

        let enum_endpoints: extern "system" fn(*mut c_void, i32, u32, *mut *mut c_void) -> i32 =
            enumerator.vtable_fn(3);
        let mut col_raw: *mut c_void = ptr::null_mut();
        let hr = enum_endpoints(enumerator.0, E_RENDER, DEVICE_STATE_ACTIVE, &mut col_raw);
        if hr < 0 || col_raw.is_null() {
            return Err(format!("EnumAudioEndpoints 실패 (0x{:08X})", hr as u32));
        }
        let collection = ComPtr(col_raw);

        let get_count: extern "system" fn(*mut c_void, *mut u32) -> i32 = collection.vtable_fn(3);
        let item_fn: extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 =
            collection.vtable_fn(4);
        let mut count = 0u32;
        if get_count(collection.0, &mut count) < 0 {
            return Err("IMMDeviceCollection::GetCount 실패".to_string());
        }

        let mut target: Option<(Vec<u16>, String)> = None;
        for i in 0..count {
            let mut dev_raw: *mut c_void = ptr::null_mut();
            if item_fn(collection.0, i, &mut dev_raw) < 0 || dev_raw.is_null() {
                continue;
            }
            let dev = ComPtr(dev_raw);
            let Some(name) = read_friendly_name(&dev) else {
                continue;
            };
            let matches = if le {
                is_matching_le_audio_endpoint(&name, model_hint)
            } else {
                let lower = name.to_ascii_lowercase();
                lower.contains(&normalize_hint(model_hint)) && !lower.contains("le audio")
                    && !lower.contains("hands-free") && !lower.contains("머리에 거는 수화기")
            };
            if !matches {
                continue;
            }
            let get_id: extern "system" fn(*mut c_void, *mut *mut u16) -> i32 = dev.vtable_fn(5);
            let mut id_raw: *mut u16 = ptr::null_mut();
            if get_id(dev.0, &mut id_raw) >= 0 && !id_raw.is_null() {
                let guard = CoTaskMemStr(id_raw);
                let id_utf16 = guard.to_utf16_vec();
                if !id_utf16.is_empty() {
                    target = Some((id_utf16, name));
                    break;
                }
            }
        }

        Ok(target)
    }
}

pub fn has_le_audio_endpoint(model_hint: &str) -> bool {
    matches!(active_endpoint(model_hint, true), Ok(Some(_)))
}

pub fn restore_le_audio_default_endpoint(model_hint: &str) -> Result<String, String> {
    select_endpoint(model_hint, true)
}

pub fn select_endpoint(model_hint: &str, le: bool) -> Result<String, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Some((id_utf16, friendly_name)) = active_endpoint(model_hint, le)? else {
            return Err("활성 오디오 출력 장치를 찾지 못했습니다".to_string());
        };
        let policy_unk: windows::core::IUnknown =
            CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL)
                .map_err(|e| format!("PolicyConfigClient 생성 실패: {e}"))?;
        let mut policy_raw: *mut c_void = ptr::null_mut();
        let qi_p: extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 =
            ComPtr_vtable_fn_raw(windows::core::Interface::as_raw(&policy_unk), 0);
        let hr = qi_p(
            windows::core::Interface::as_raw(&policy_unk),
            &IID_IPOLICY_CONFIG,
            &mut policy_raw,
        );
        if hr < 0 || policy_raw.is_null() {
            return Err(format!("IPolicyConfig QI 실패 (0x{:08X})", hr as u32));
        }
        let policy = ComPtr(policy_raw);
        let set_default: extern "system" fn(*mut c_void, *const u16, i32) -> i32 =
            policy.vtable_fn(13);

        let hr_console = set_default(policy.0, id_utf16.as_ptr(), 0);
        let hr_media = set_default(policy.0, id_utf16.as_ptr(), 1);
        let _hr_comm = set_default(policy.0, id_utf16.as_ptr(), 2);

        if hr_console < 0 || hr_media < 0 {
            return Err(format!(
                "기본 출력 전환 실패 (console=0x{:08X}, media=0x{:08X})",
                hr_console as u32, hr_media as u32
            ));
        }
        Ok(friendly_name)
    }
}

#[allow(non_snake_case)]
unsafe fn ComPtr_vtable_fn_raw<T: Copy>(raw: *mut c_void, index: usize) -> T {
    let vtbl = *(raw as *const *const usize);
    let addr = *vtbl.add(index);
    std::mem::transmute_copy(&addr)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_only_stereo_le_audio_endpoint() {
        assert!(is_matching_le_audio_endpoint(
            "헤드폰 (2- WF-1000XM4(LE Audio)_L)",
            "WF-1000XM4"
        ));
        assert!(is_matching_le_audio_endpoint(
            "헤드폰 (2- WF-1000XM4(LE Audio)_L)",
            "WF-1000XM4(LE Audio)_L"
        ));
        assert!(!is_matching_le_audio_endpoint(
            "헤드폰 (WF-1000XM4)",
            "WF-1000XM4"
        ));
        assert!(!is_matching_le_audio_endpoint(
            "머리에 거는 수화기 (WF-1000XM4(LE Audio)_L)",
            "WF-1000XM4"
        ));
        assert!(!is_matching_le_audio_endpoint(
            "WF-1000XM4 Hands-Free (LE Audio)",
            "WF-1000XM4"
        ));
        assert!(!is_matching_le_audio_endpoint(
            "헤드폰 (2- WF-1000XM6(LE Audio)_L)",
            "WF-1000XM4"
        ));
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn propvariant_size_matches_win64_abi() {
        assert_eq!(std::mem::size_of::<PropVariant>(), 24);
    }
}
