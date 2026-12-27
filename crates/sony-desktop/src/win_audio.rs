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
const E_CAPTURE: i32 = 1;
const E_CONSOLE: i32 = 0;
const E_COMMUNICATIONS: i32 = 2;
const DEVICE_STATE_ACTIVE: u32 = 1;
const DEVICE_STATE_UNPLUGGED: u32 = 8;
const STGM_READ: u32 = 0;
const VT_LPWSTR: u16 = 31;
const IID_IDEVICE_TOPOLOGY: GUID = GUID::from_u128(0x2A07407E_6497_4A18_9787_32F79BD0D98F);
const IID_IKS_CONTROL: GUID = GUID::from_u128(0x28F54685_06FD_11D2_B27A_00A0C9223196);
const KSPROPSETID_BT_AUDIO: GUID = GUID::from_u128(0x7FA06C40_B8F6_4C7E_8556_E8C33A12E54D);
const KSPROPERTY_ONESHOT_RECONNECT: u32 = 0;
const KSPROPERTY_ONESHOT_DISCONNECT: u32 = 1;
const KSPROPERTY_TYPE_GET: u32 = 1;

#[repr(C)]
struct KsIdentifier {
    set: GUID,
    id: u32,
    flags: u32,
}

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

fn is_headset_label(lower_name: &str) -> bool {
    lower_name.contains("hands-free")
        || lower_name.contains("headset")
        || lower_name.contains("머리에 거는 수화기")
}

/// Pure helper: return true when `friendly_name` is the stereo LE Audio headphones
/// render endpoint (not Classic A2DP and not the HFP/headset endpoint).
pub fn is_matching_le_audio_endpoint(friendly_name: &str, model_hint: &str) -> bool {
    let lower = friendly_name.to_ascii_lowercase();
    if !lower.contains("le audio") || is_headset_label(&lower) {
        return false;
    }
    let hint = normalize_hint(model_hint);
    hint.is_empty() || lower.contains(&hint)
}

/// Pure helper: return true when `friendly_name` is the stereo Classic A2DP
/// headphones render endpoint (not LE Audio and not HFP/Hands-Free).
pub fn is_matching_classic_audio_endpoint(friendly_name: &str, model_hint: &str) -> bool {
    let lower = friendly_name.to_ascii_lowercase();
    if lower.contains("le audio") || is_headset_label(&lower) {
        return false;
    }
    let hint = normalize_hint(model_hint);
    !hint.is_empty() && lower.contains(&hint)
}

unsafe fn open_enumerator() -> Option<ComPtr> {
    let enum_iface: windows::core::IUnknown =
        CoCreateInstance(&CLSID_MM_DEVICE_ENUMERATOR, None, CLSCTX_ALL).ok()?;
    let mut raw: *mut c_void = ptr::null_mut();
    let qi: extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 =
        ComPtr_vtable_fn_raw(windows::core::Interface::as_raw(&enum_iface), 0);
    (qi(
        windows::core::Interface::as_raw(&enum_iface),
        &IID_IMM_DEVICE_ENUMERATOR,
        &mut raw,
    ) >= 0
        && !raw.is_null())
    .then_some(ComPtr(raw))
}

unsafe fn open_policy_config() -> Option<ComPtr> {
    let policy_unk: windows::core::IUnknown =
        CoCreateInstance(&CLSID_POLICY_CONFIG_CLIENT, None, CLSCTX_ALL).ok()?;
    let mut raw: *mut c_void = ptr::null_mut();
    let qi: extern "system" fn(*mut c_void, *const GUID, *mut *mut c_void) -> i32 =
        ComPtr_vtable_fn_raw(windows::core::Interface::as_raw(&policy_unk), 0);
    (qi(
        windows::core::Interface::as_raw(&policy_unk),
        &IID_IPOLICY_CONFIG,
        &mut raw,
    ) >= 0
        && !raw.is_null())
    .then_some(ComPtr(raw))
}

unsafe fn read_device_id(dev: &ComPtr) -> Option<(Vec<u16>, String)> {
    let get_id: extern "system" fn(*mut c_void, *mut *mut u16) -> i32 = dev.vtable_fn(5);
    let mut id_raw: *mut u16 = ptr::null_mut();
    if get_id(dev.0, &mut id_raw) < 0 || id_raw.is_null() {
        return None;
    }
    let utf16 = CoTaskMemStr(id_raw).to_utf16_vec();
    let id = String::from_utf16_lossy(utf16.strip_suffix(&[0]).unwrap_or(&utf16));
    Some((utf16, id))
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
                is_matching_classic_audio_endpoint(&name, model_hint)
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

pub fn has_classic_audio_endpoint(model_hint: &str) -> bool {
    matches!(active_endpoint(model_hint, false), Ok(Some(_)))
}

/// Trigger a clean Windows Bluetooth audio driver connect (`KSPROPERTY_ONESHOT_RECONNECT`)
/// or disconnect (`KSPROPERTY_ONESHOT_DISCONNECT`) via `IKsControl` on the matching
/// stereo render endpoint (works for both Classic A2DP and Windows 11 LE Audio).
pub fn ks_bt_audio_control(model_hint: &str, le: bool, connect: bool) -> Result<String, String> {
    let started = std::time::Instant::now();
    let op = format!("ks le={le} connect={connect}");
    crate::route_log::record(&format!("{op} begin"));
    let result = ks_control_inner(model_hint, le, connect);
    let status = match &result {
        Ok(_) => "ok",
        Err(error) => error.as_str(),
    };
    crate::route_log::record(&format!("{op} end ms={} result={status}", started.elapsed().as_millis()));
    result
}

fn ks_control_inner(model_hint: &str, le: bool, connect: bool) -> Result<String, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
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
        let get_device: extern "system" fn(*mut c_void, *const u16, *mut *mut c_void) -> i32 =
            enumerator.vtable_fn(5);
        let mut col_raw: *mut c_void = ptr::null_mut();
        let hr = enum_endpoints(
            enumerator.0,
            E_RENDER,
            DEVICE_STATE_ACTIVE | DEVICE_STATE_UNPLUGGED,
            &mut col_raw,
        );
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
                is_matching_classic_audio_endpoint(&name, model_hint)
            };
            if !matches {
                continue;
            }

            // IMMDevice::Activate(IID_IDeviceTopology, CLSCTX_ALL, NULL, &topo)
            let activate: extern "system" fn(
                *mut c_void,
                *const GUID,
                u32,
                *const c_void,
                *mut *mut c_void,
            ) -> i32 = dev.vtable_fn(3);
            let mut topo_raw: *mut c_void = ptr::null_mut();
            let hr = activate(dev.0, &IID_IDEVICE_TOPOLOGY, CLSCTX_ALL.0, ptr::null(), &mut topo_raw);
            if hr < 0 || topo_raw.is_null() {
                return Err(format!("IDeviceTopology Activate 실패 (0x{:08X})", hr as u32));
            }
            let topo = ComPtr(topo_raw);

            // IDeviceTopology::GetConnector(0, &connector) -> vtable slot 4
            let get_conn: extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 =
                topo.vtable_fn(4);
            let mut conn_raw: *mut c_void = ptr::null_mut();
            let hr = get_conn(topo.0, 0, &mut conn_raw);
            if hr < 0 || conn_raw.is_null() {
                return Err(format!("GetConnector(0) 실패 (0x{:08X})", hr as u32));
            }
            let conn = ComPtr(conn_raw);

            // IConnector::GetDeviceIdConnectedTo(&adapter_id) -> vtable slot 10
            let get_conn_dev_id: extern "system" fn(*mut c_void, *mut *mut u16) -> i32 =
                conn.vtable_fn(10);
            let mut adapter_id_raw: *mut u16 = ptr::null_mut();
            let hr = get_conn_dev_id(conn.0, &mut adapter_id_raw);
            if hr < 0 || adapter_id_raw.is_null() {
                return Err(format!("GetDeviceIdConnectedTo 실패 (0x{:08X})", hr as u32));
            }
            let adapter_id = CoTaskMemStr(adapter_id_raw);

            let mut adapter_raw: *mut c_void = ptr::null_mut();
            let hr = get_device(enumerator.0, adapter_id.0, &mut adapter_raw);
            if hr < 0 || adapter_raw.is_null() {
                return Err(format!("GetDevice(adapter) 실패 (0x{:08X})", hr as u32));
            }
            let adapter = ComPtr(adapter_raw);

            let adapter_activate: extern "system" fn(
                *mut c_void,
                *const GUID,
                u32,
                *const c_void,
                *mut *mut c_void,
            ) -> i32 = adapter.vtable_fn(3);
            let mut ks_raw: *mut c_void = ptr::null_mut();
            let hr = adapter_activate(
                adapter.0,
                &IID_IKS_CONTROL,
                CLSCTX_ALL.0,
                ptr::null(),
                &mut ks_raw,
            );
            if hr < 0 || ks_raw.is_null() {
                return Err(format!("IKsControl Activate 실패 (0x{:08X})", hr as u32));
            }
            let ks = ComPtr(ks_raw);

            // IKsControl::KsProperty -> vtable slot 3
            let ks_property: extern "system" fn(
                *mut c_void,
                *const KsIdentifier,
                u32,
                *mut c_void,
                u32,
                *mut u32,
            ) -> i32 = ks.vtable_fn(3);
            let prop = KsIdentifier {
                set: KSPROPSETID_BT_AUDIO,
                id: if connect {
                    KSPROPERTY_ONESHOT_RECONNECT
                } else {
                    KSPROPERTY_ONESHOT_DISCONNECT
                },
                flags: KSPROPERTY_TYPE_GET,
            };
            let mut bytes_ret = 0u32;
            let hr = ks_property(
                ks.0,
                &prop,
                std::mem::size_of::<KsIdentifier>() as u32,
                ptr::null_mut(),
                0,
                &mut bytes_ret,
            );
            if hr < 0 {
                return Err(format!("KsProperty 실패 (0x{:08X})", hr as u32));
            }
            return Ok(name);
        }

        Err("일치하는 블루투스 오디오 장치를 찾지 못했습니다".to_string())
    }
}

pub fn restore_le_audio_default_endpoint(model_hint: &str) -> Result<String, String> {
    let out = select_endpoint(model_hint, true)?;
    disable_bt_headset_endpoints();
    preserve_non_bt_comm_capture();
    Ok(out)
}

pub(crate) fn is_bt_headset_topology(flow: i32, instance_path: &str) -> bool {
    let path = instance_path.to_ascii_uppercase();
    match flow {
        E_CAPTURE => {
            path.starts_with(r"{1}.APXENUM\") || path.starts_with(r"{1}.BTHHFENUM\")
        }
        E_RENDER => path.starts_with(r"{1}.BTHHFENUM\"),
        _ => false,
    }
}

fn device_topology_properties(flow: i32, id: &str) -> Option<(String, String)> {
    let kind = if flow == E_CAPTURE { "Capture" } else { "Render" };
    let guid = id.rsplit_once('.')?.1;
    let props = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE)
        .open_subkey(format!(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\{kind}\{guid}\Properties"
        ))
        .ok()?;
    let model = props
        .get_value::<String, _>("{b3f8fa53-0004-438e-9003-51a46e139bfc},6")
        .ok()?;
    let instance = props
        .get_value::<String, _>("{b3f8fa53-0004-438e-9003-51a46e139bfc},2")
        .ok()?;
    Some((model, instance))
}

fn should_disable_bt_headset_endpoint(
    flow: i32,
    id: &str,
    model: &str,
    instance_path: &str,
    console_capture_id: Option<&str>,
    console_capture_is_bt: bool,
) -> bool {
    if !sony_ui::is_likely_sony(&sony_ui::normalize_sony_name(model)) {
        return false;
    }
    if !is_bt_headset_topology(flow, instance_path) {
        return false;
    }
    if flow == E_CAPTURE {
        if console_capture_is_bt {
            return false;
        }
        if console_capture_id.is_none_or(|c| c.is_empty() || c.eq_ignore_ascii_case(id)) {
            return false;
        }
    }
    true
}

fn should_restore_comm_capture(
    console_id: &str,
    console_instance: &str,
    comm_id: &str,
    comm_instance: &str,
) -> bool {
    !console_id.is_empty()
        && !comm_id.is_empty()
        && !console_id.eq_ignore_ascii_case(comm_id)
        && is_bt_headset_topology(E_CAPTURE, comm_instance)
        && !is_bt_headset_topology(E_CAPTURE, console_instance)
}

/// Disable enabled Sony Bluetooth Headset ("머리에 거는 수화기") endpoints:
/// Capture (LE Audio `APXENUM` + Classic `BTHHFENUM`) when a non-Bluetooth
/// default microphone exists, and Render Hands-Free (`BTHHFENUM`).
/// Stereo `헤드폰` Render endpoints are never touched.
pub(crate) fn active_bt_headset_capture_count() -> usize {
    unsafe {
        let Some(enumerator) = open_enumerator() else {
            return 0;
        };
        let enum_endpoints: extern "system" fn(*mut c_void, i32, u32, *mut *mut c_void) -> i32 =
            enumerator.vtable_fn(3);
        let mut col_raw: *mut c_void = ptr::null_mut();
        if enum_endpoints(enumerator.0, E_CAPTURE, DEVICE_STATE_ACTIVE, &mut col_raw) < 0
            || col_raw.is_null()
        {
            return 0;
        }
        let collection = ComPtr(col_raw);
        let get_count: extern "system" fn(*mut c_void, *mut u32) -> i32 = collection.vtable_fn(3);
        let item_fn: extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 =
            collection.vtable_fn(4);
        let mut count = 0u32;
        if get_count(collection.0, &mut count) < 0 {
            return 0;
        }
        let mut active = 0usize;
        for i in 0..count {
            let mut dev_raw: *mut c_void = ptr::null_mut();
            if item_fn(collection.0, i, &mut dev_raw) < 0 || dev_raw.is_null() {
                continue;
            }
            let dev = ComPtr(dev_raw);
            let Some((_, id)) = read_device_id(&dev) else {
                continue;
            };
            if let Some((model, inst)) = device_topology_properties(E_CAPTURE, &id) {
                if sony_ui::is_likely_sony(&sony_ui::normalize_sony_name(&model))
                    && is_bt_headset_topology(E_CAPTURE, &inst)
                {
                    active += 1;
                }
            }
        }
        active
    }
}

pub(crate) fn disable_bt_headset_endpoints() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Some(enumerator) = open_enumerator() else {
            return;
        };
        let enum_endpoints: extern "system" fn(*mut c_void, i32, u32, *mut *mut c_void) -> i32 =
            enumerator.vtable_fn(3);
        let get_default: extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 =
            enumerator.vtable_fn(4);

        let console_cap = {
            let mut dev_raw: *mut c_void = ptr::null_mut();
            if get_default(enumerator.0, E_CAPTURE, E_CONSOLE, &mut dev_raw) >= 0
                && !dev_raw.is_null()
            {
                let dev = ComPtr(dev_raw);
                read_device_id(&dev).map(|(_, id)| {
                    let is_bt = device_topology_properties(E_CAPTURE, &id)
                        .is_some_and(|(_, inst)| is_bt_headset_topology(E_CAPTURE, &inst));
                    (id, is_bt)
                })
            } else {
                None
            }
        };
        let console_id = console_cap.as_ref().map(|(id, _)| id.as_str());
        let console_is_bt = console_cap.as_ref().is_some_and(|(_, bt)| *bt);

        let mut policy: Option<ComPtr> = None;
        for flow in [E_CAPTURE, E_RENDER] {
            let mut col_raw: *mut c_void = ptr::null_mut();
            if enum_endpoints(
                enumerator.0,
                flow,
                DEVICE_STATE_ACTIVE | DEVICE_STATE_UNPLUGGED,
                &mut col_raw,
            ) < 0
                || col_raw.is_null()
            {
                continue;
            }
            let collection = ComPtr(col_raw);
            let get_count: extern "system" fn(*mut c_void, *mut u32) -> i32 =
                collection.vtable_fn(3);
            let item_fn: extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 =
                collection.vtable_fn(4);
            let mut count = 0u32;
            if get_count(collection.0, &mut count) < 0 {
                continue;
            }
            for i in 0..count {
                let mut dev_raw: *mut c_void = ptr::null_mut();
                if item_fn(collection.0, i, &mut dev_raw) < 0 || dev_raw.is_null() {
                    continue;
                }
                let dev = ComPtr(dev_raw);
                let Some((utf16, id)) = read_device_id(&dev) else {
                    continue;
                };
                let Some((model, instance)) = device_topology_properties(flow, &id) else {
                    continue;
                };
                if !should_disable_bt_headset_endpoint(
                    flow,
                    &id,
                    &model,
                    &instance,
                    console_id,
                    console_is_bt,
                ) {
                    continue;
                }
                if policy.is_none() {
                    policy = open_policy_config();
                    if policy.is_none() {
                        return;
                    }
                }
                let p = policy.as_ref().unwrap();
                let set_visible: extern "system" fn(*mut c_void, *const u16, i32) -> i32 =
                    p.vtable_fn(14);
                let hr = set_visible(p.0, utf16.as_ptr(), 0);
                let flow_label = if flow == E_CAPTURE { "capture" } else { "render" };
                crate::route_log::record(&format!(
                    "bt_headset_disabled flow={flow_label} model={} hr=0x{:08X}",
                    sony_ui::normalize_sony_name(&model),
                    hr as u32
                ));
            }
        }
    }
}

/// If Windows moved Default Communications Capture to a Bluetooth LE/Hands-Free
/// headset while a non-Bluetooth Default Capture microphone is active, restore
/// Communications Capture to match Default Capture so voice apps don't force
/// bidirectional LE Audio capture mode.
pub(crate) fn preserve_non_bt_comm_capture() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let Some(enumerator) = open_enumerator() else {
            return;
        };
        let get_default: extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 =
            enumerator.vtable_fn(4);

        let read_role = |role: i32| -> Option<(Vec<u16>, String, String)> {
            let mut dev_raw: *mut c_void = ptr::null_mut();
            if get_default(enumerator.0, E_CAPTURE, role, &mut dev_raw) < 0 || dev_raw.is_null() {
                return None;
            }
            let dev = ComPtr(dev_raw);
            let (id_utf16, id_str) = read_device_id(&dev)?;
            let instance = device_topology_properties(E_CAPTURE, &id_str)
                .map(|(_, inst)| inst)
                .unwrap_or_default();
            Some((id_utf16, id_str, instance))
        };

        let Some((console_utf16, console_id, console_instance)) = read_role(E_CONSOLE) else {
            return;
        };
        let Some((_, comm_id, comm_instance)) = read_role(E_COMMUNICATIONS) else {
            return;
        };
        if !should_restore_comm_capture(&console_id, &console_instance, &comm_id, &comm_instance) {
            return;
        }
        let Some(policy) = open_policy_config() else {
            return;
        };
        let set_default: extern "system" fn(*mut c_void, *const u16, i32) -> i32 =
            policy.vtable_fn(13);
        let hr = set_default(policy.0, console_utf16.as_ptr(), E_COMMUNICATIONS);
        crate::route_log::record(&format!(
            "comm_capture restore hr=0x{:08X}",
            hr as u32
        ));
    }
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
        assert_eq!(std::mem::size_of::<KsIdentifier>(), 24);
    }

    #[test]
    fn restores_comm_capture_only_when_bt_hijacks_non_bt_mic() {
        let usb = r"{1}.USB\VID_3142&PID_A010&MI_00\9&36A2EFAF&0&0000";
        let le_cap = r"{1}.APXENUM\{2D68507B-1813-40EF-A1D6-DB4A25EF1408}&AUDIO\D&1587DD42&0&MIC";
        let hfp = r"{1}.BTHHFENUM\BTHHFPAUDIO\C&9E6F970&5&97";
        let a2dp = r"{1}.BTHENUM\{0000110B-0000-1000-8000-00805F9B34FB}_VID&0002054C";
        assert!(should_restore_comm_capture("{3342}", usb, "{2de1}", le_cap));
        assert!(should_restore_comm_capture("{3342}", usb, "{6e48}", hfp));
        assert!(!should_restore_comm_capture("{3342}", usb, "{3342}", usb));
        assert!(!should_restore_comm_capture("{2de1}", le_cap, "{9999}", hfp));
        assert!(should_disable_bt_headset_endpoint(
            E_CAPTURE,
            "{d6ac}",
            "WF-1000XM6",
            le_cap,
            Some("{3342}"),
            false
        ));
        assert!(!should_disable_bt_headset_endpoint(
            E_CAPTURE,
            "{d6ac}",
            "WF-1000XM6",
            le_cap,
            Some("{d6ac}"),
            true
        ));
        assert!(!should_disable_bt_headset_endpoint(
            E_CAPTURE,
            "{d6ac}",
            "OtherBrand",
            le_cap,
            Some("{3342}"),
            false
        ));
        assert!(should_disable_bt_headset_endpoint(
            E_RENDER,
            "{6934}",
            "WF-1000XM4 Hands-Free",
            hfp,
            None,
            false
        ));
        assert!(!should_disable_bt_headset_endpoint(
            E_RENDER,
            "{9fe2}",
            "WF-1000XM4(LE Audio)_R",
            le_cap,
            Some("{3342}"),
            false
        ));
        assert!(!should_disable_bt_headset_endpoint(
            E_RENDER,
            "{e0ca}",
            "WF-1000XM4",
            a2dp,
            Some("{3342}"),
            false
        ));
    }

    #[test]
    fn matches_only_stereo_classic_audio_endpoint() {
        assert!(is_matching_classic_audio_endpoint(
            "헤드폰 (WF-1000XM4)",
            "WF-1000XM4"
        ));
        assert!(!is_matching_classic_audio_endpoint(
            "헤드폰 (2- WF-1000XM4(LE Audio)_L)",
            "WF-1000XM4"
        ));
        assert!(!is_matching_classic_audio_endpoint(
            "머리에 거는 수화기 (WF-1000XM4)",
            "WF-1000XM4"
        ));
        assert!(!is_matching_classic_audio_endpoint(
            "WF-1000XM4 Hands-Free",
            "WF-1000XM4"
        ));
    }
}
