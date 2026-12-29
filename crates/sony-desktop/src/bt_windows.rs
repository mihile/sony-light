//! Windows native Bluetooth (Classic RFCOMM + WinRT BLE GATT) backend.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use sony_mdr_core::*;
use sony_ui::{DesktopPrefs, SonyBackend, WindowCommand};

use crate::prefs;

#[cfg(windows)]
pub(crate) mod win_bt {
    use super::*;
    use std::ffi::c_void;
    use std::mem::{size_of, zeroed};
    use windows::core::{GUID, PWSTR};
    use windows::Devices::Bluetooth::GenericAttributeProfile::{
        GattCharacteristic, GattCharacteristicProperties,
        GattClientCharacteristicConfigurationDescriptorValue, GattCommunicationStatus,
        GattDeviceService, GattValueChangedEventArgs, GattWriteOption,
    };
    use windows::Devices::Bluetooth::{
        BluetoothAddressType, BluetoothCacheMode, BluetoothConnectionStatus, BluetoothDevice,
        BluetoothLEDevice,
    };
    use windows::Devices::Enumeration::{
        DeviceInformation, DeviceInformationCustomPairing, DevicePairingKinds,
        DevicePairingRequestedEventArgs, DevicePairingResultStatus,
    };
    use windows::Foundation::TypedEventHandler;
    use windows::Storage::Streams::{DataReader, DataWriter};
    use windows::Win32::Devices::Bluetooth::{
        BluetoothFindDeviceClose, BluetoothFindFirstDevice, BluetoothFindFirstRadio,
        BluetoothFindNextDevice, BluetoothFindRadioClose, BluetoothGetRadioInfo,
        BLUETOOTH_DEVICE_INFO, BLUETOOTH_DEVICE_SEARCH_PARAMS, BLUETOOTH_FIND_RADIO_PARAMS,
        BLUETOOTH_RADIO_INFO,
    };
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Networking::WinSock::{
        closesocket, connect, getsockopt, ioctlsocket, recv, select, send, setsockopt, shutdown,
        socket, WSALookupServiceBeginW, WSALookupServiceEnd, WSALookupServiceNextW, WSAStartup,
        FD_SET, FIONBIO, INVALID_SOCKET, LUP_RETURN_ADDR, SD_BOTH, SOCKET, SOCKET_ERROR,
        SOCK_STREAM, SOL_SOCKET, SO_ERROR, TIMEVAL, WSADATA, WSAQUERYSETW,
    };
    use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

    const AF_BTH: i32 = 32;
    const BTHPROTO_RFCOMM: i32 = 3;
    const NS_BTH: u32 = 16;
    const SOL_RFCOMM: i32 = 0x03;
    const SO_BTH_AUTHENTICATE: i32 = 0x80000001u32 as i32;
    const SO_BTH_ENCRYPT: i32 = 0x00000002;
    const WSAEWOULDBLOCK: i32 = 10035;
    const WSAEINPROGRESS: i32 = 10036;

    #[repr(C, packed)]
    struct SockAddrBth {
        address_family: u16,
        bt_addr: u64,
        service_class_id: GUID,
        port: u32,
    }

    pub fn init_com_mta() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
    }

    pub fn init_winsock() -> Result<(), String> {
        unsafe {
            let mut data: WSADATA = zeroed();
            let res = WSAStartup(0x0202, &mut data);
            if res != 0 {
                return Err(if is_ko() { format!("WSAStartup 실패 (코드 {res})") } else { format!("WSAStartup failed (code {res})") });
            }
        }
        Ok(())
    }

    pub fn list_all_devices() -> Vec<BluetoothDeviceEntry> {
        merge_device_lists(list_classic_devices(), list_ble_devices())
    }

    pub(super) fn merge_device_lists(
        mut out: Vec<BluetoothDeviceEntry>,
        mut ble_list: Vec<BluetoothDeviceEntry>,
    ) -> Vec<BluetoothDeviceEntry> {
        // Stabilize companion bud ordering (_L/_R) so collapsed MACs never flap across scans.
        ble_list.sort_by(|a, b| {
            b.connected
                .cmp(&a.connected)
                .then_with(|| a.mac.cmp(&b.mac))
        });

        for mut ble in ble_list {
            ble.name = normalize_sony_name(&ble.name);
            if let Some(existing) = out.iter_mut().find(|d| d.mac == ble.mac) {
                if ble.connected && !existing.connected {
                    existing.connected = true;
                    existing.is_ble = true;
                }
            } else {
                // TWS LE Audio earbuds expose secondary/companion BLE MACs under the same model name;
                // collapse them into the primary entry (connect_smart / LE Audio bridge probes matching MACs).
                if let Some(same_name) = out
                    .iter_mut()
                    .find(|d| normalize_sony_name(&d.name).eq_ignore_ascii_case(&ble.name))
                {
                    if ble.connected && !same_name.connected {
                        same_name.connected = true;
                        same_name.is_ble = true;
                    }
                } else {
                    out.push(ble);
                }
            }
        }

        out.sort_by(|a, b| {
            b.connected
                .cmp(&a.connected)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.is_ble.cmp(&b.is_ble))
        });
        out
    }

    fn list_classic_devices() -> Vec<BluetoothDeviceEntry> {
        let mut out = Vec::new();
        unsafe {
            let params = BLUETOOTH_DEVICE_SEARCH_PARAMS {
                dwSize: size_of::<BLUETOOTH_DEVICE_SEARCH_PARAMS>() as u32,
                fReturnAuthenticated: true.into(),
                fReturnRemembered: true.into(),
                fReturnUnknown: false.into(),
                fReturnConnected: true.into(),
                fIssueInquiry: false.into(),
                cTimeoutMultiplier: 0,
                hRadio: Default::default(),
            };
            let mut info: BLUETOOTH_DEVICE_INFO = zeroed();
            info.dwSize = size_of::<BLUETOOTH_DEVICE_INFO>() as u32;

            let Ok(handle) = BluetoothFindFirstDevice(&params, &mut info) else {
                return out;
            };
            loop {
                let raw_name = info.szName;
                let end = raw_name.iter().position(|&c| c == 0).unwrap_or(raw_name.len());
                let name = String::from_utf16_lossy(&raw_name[..end]);
                let b = info.Address.Anonymous.rgBytes;
                let mac = format!(
                    "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                    b[5], b[4], b[3], b[2], b[1], b[0]
                );
                if is_likely_sony(&name) {
                    out.push(BluetoothDeviceEntry {
                        name,
                        mac,
                        connected: info.fConnected.as_bool(),
                        is_ble: false,
                    });
                }
                if BluetoothFindNextDevice(handle, &mut info).is_err() {
                    break;
                }
            }
            let _ = BluetoothFindDeviceClose(handle);
        }
        out
    }

    pub fn list_ble_devices() -> Vec<BluetoothDeviceEntry> {
        paired_devices(false)
    }

    pub(crate) fn paired_devices(known_status_only: bool) -> Vec<BluetoothDeviceEntry> {
        init_com_mta();
        let mut out = Vec::new();
        let Ok(selector) = BluetoothLEDevice::GetDeviceSelectorFromPairingState(true) else {
            return out;
        };
        let Ok(op) = DeviceInformation::FindAllAsyncAqsFilter(&selector) else {
            return out;
        };
        let Ok(devs) = op.get() else {
            return out;
        };
        let count = devs.Size().unwrap_or(0);
        for i in 0..count {
            let Ok(info) = devs.GetAt(i) else { continue };
            let name = info.Name().map(|s| s.to_string()).unwrap_or_default();
            if !is_likely_sony(&name) {
                continue;
            }
            let Ok(id) = info.Id() else { continue };
            let Ok(ble_op) = BluetoothLEDevice::FromIdAsync(&id) else {
                continue;
            };
            let Ok(ble_dev) = ble_op.get() else { continue };
            let Ok(addr) = ble_dev.BluetoothAddress() else {
                continue;
            };
            let connected = ble_dev.ConnectionStatus().map(|s| s.0 == 1);
            let _ = ble_dev.Close();
            if known_status_only && connected.is_err() { continue; }
            let connected = connected.unwrap_or(false);
            let mac = format!(
                "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                (addr >> 40) & 0xFF,
                (addr >> 32) & 0xFF,
                (addr >> 24) & 0xFF,
                (addr >> 16) & 0xFF,
                (addr >> 8) & 0xFF,
                addr & 0xFF
            );
            out.push(BluetoothDeviceEntry {
                name,
                mac,
                connected,
                is_ble: true,
            });
        }
        out
    }

    pub(super) use sony_ui::{is_likely_sony, normalize_sony_name};
    pub fn parse_mac_u64(mac: &str) -> Result<u64, String> {
        let hex: String = mac.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        if hex.len() != 12 {
            return Err(if is_ko() { format!("잘못된 MAC 주소 형식: {mac}") } else { format!("Invalid MAC address: {mac}") });
        }
        u64::from_str_radix(&hex, 16).map_err(|e| if is_ko() { format!("MAC 파싱 오류: {e}") } else { format!("MAC parse error: {e}") })
    }

    pub fn parse_guid(uuid: &str) -> Result<GUID, String> {
        let clean: String = uuid.chars().filter(|c| c.is_ascii_hexdigit()).collect();
        if clean.len() != 32 {
            return Err(if is_ko() { format!("잘못된 UUID: {uuid}") } else { format!("Invalid UUID: {uuid}") });
        }
        let d1 = u32::from_str_radix(&clean[0..8], 16).map_err(|e| e.to_string())?;
        let d2 = u16::from_str_radix(&clean[8..12], 16).map_err(|e| e.to_string())?;
        let d3 = u16::from_str_radix(&clean[12..16], 16).map_err(|e| e.to_string())?;
        let mut d4 = [0u8; 8];
        for i in 0..8 {
            d4[i] = u8::from_str_radix(&clean[16 + i * 2..18 + i * 2], 16)
                .map_err(|e| e.to_string())?;
        }
        Ok(GUID::from_values(d1, d2, d3, d4))
    }

    /// Read the primary Windows Bluetooth radio MAC address (uppercase `XX:XX:XX:XX:XX:XX`).
    pub fn local_radio_mac() -> Option<String> {
        unsafe {
            let params = BLUETOOTH_FIND_RADIO_PARAMS {
                dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
            };
            let mut h_radio = HANDLE::default();
            let h_find = BluetoothFindFirstRadio(&params, &mut h_radio).ok()?;
            let mut info: BLUETOOTH_RADIO_INFO = zeroed();
            info.dwSize = size_of::<BLUETOOTH_RADIO_INFO>() as u32;
            let rc = BluetoothGetRadioInfo(h_radio, &mut info);
            let _ = CloseHandle(h_radio);
            let _ = BluetoothFindRadioClose(h_find);
            if rc != 0 {
                return None;
            }
            let b = info.address.Anonymous.rgBytes;
            Some(format!(
                "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
                b[5], b[4], b[3], b[2], b[1], b[0]
            ))
        }
    }

    /// Look up the cached RFCOMM server channel for `(mac, uuid)` from Windows' local SDP cache
    /// without `LUP_FLUSHCACHE` (~2ms vs 15-30s over-the-air SDP during multipoint A2DP playback).
    fn resolve_cached_rfcomm_port(mac: &str, uuid: &str) -> Option<u32> {
        let mut svc_guid = parse_guid(uuid).ok()?;
        let mut ctx_wide: Vec<u16> = format!("({mac})\0").encode_utf16().collect();
        unsafe {
            let mut qs: WSAQUERYSETW = zeroed();
            qs.dwSize = size_of::<WSAQUERYSETW>() as u32;
            qs.dwNameSpace = NS_BTH;
            qs.lpServiceClassId = &mut svc_guid;
            qs.lpszContext = PWSTR(ctx_wide.as_mut_ptr());

            let mut handle = HANDLE::default();
            if WSALookupServiceBeginW(&qs, LUP_RETURN_ADDR, &mut handle) != 0 {
                return None;
            }

            let mut buf = vec![0u64; 512]; // 4096 bytes, 8-byte aligned
            let mut buf_len = (buf.len() * size_of::<u64>()) as u32;
            let mut found = None;
            if WSALookupServiceNextW(
                handle,
                LUP_RETURN_ADDR,
                &mut buf_len,
                Some(buf.as_mut_ptr() as *mut WSAQUERYSETW),
            ) == 0
            {
                let res = &*(buf.as_ptr() as *const WSAQUERYSETW);
                if res.dwNumberOfCsAddrs > 0 && !res.lpcsaBuffer.is_null() {
                    let addrs = std::slice::from_raw_parts(
                        res.lpcsaBuffer,
                        res.dwNumberOfCsAddrs as usize,
                    );
                    for csa in addrs {
                        if !csa.RemoteAddr.lpSockaddr.is_null()
                            && csa.RemoteAddr.iSockaddrLength as usize >= size_of::<SockAddrBth>()
                        {
                            let sa = std::ptr::read_unaligned(
                                csa.RemoteAddr.lpSockaddr as *const SockAddrBth,
                            );
                            let family = sa.address_family;
                            let port = sa.port;
                            if family == AF_BTH as u16 && (1..=30).contains(&port) {
                                found = Some(port);
                                break;
                            }
                        }
                    }
                }
            }
            let _ = WSALookupServiceEnd(handle);
            found
        }
    }

    // -------------------------------------------------------------------------
    // Classic RFCOMM Transport
    // -------------------------------------------------------------------------
    struct RfcommConnectErr {
        msg: String,
        timed_out: bool,
        addr_in_use: bool,
        net_unreach: bool,
        conn_reset: bool,
    }

    /// True if AltA2DP reports active audio streaming or SCO on this Classic device.
    /// Avoids resetting a Classic ACL while Windows itself is actively playing audio.
    pub fn is_classic_audio_busy(mac: &str) -> bool {
        let hex: String = mac
            .chars()
            .filter(|c| c.is_ascii_hexdigit())
            .collect::<String>()
            .to_ascii_uppercase();
        if hex.len() != 12 {
            return false;
        }
        let path = format!(
            r"SYSTEM\CurrentControlSet\Services\AltA2DP\Parameters\Devices\Current\0000{hex}"
        );
        let Ok(key) = winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).open_subkey(path)
        else {
            return false;
        };
        let opened = key.get_value::<u32, _>("Opened").unwrap_or(0);
        let sco = key.get_value::<u32, _>("ScoActive").unwrap_or(0);
        opened != 0 || sco != 0
    }

    pub struct RfcommSocket {
        sock: SOCKET,
    }

    unsafe impl Send for RfcommSocket {}

    impl RfcommSocket {
        fn connect_cached_port(
            mac: &str,
            port: u32,
            uuid: &str,
            label: &'static str,
            tag: &str,
        ) -> Result<(Self, &'static str), String> {
            let mut reset_acl = false;
            let mut retried_in_use = false;
            loop {
                let timeout_secs = if reset_acl { 12 } else { 10 };
                match Self::connect_direct_port(mac, port, timeout_secs) {
                    Ok(s) => return Ok((s, label)),
                    Err(e) => {
                        if e.addr_in_use && !retried_in_use {
                            retried_in_use = true;
                            thread::sleep(Duration::from_millis(1500));
                            continue;
                        }
                        // On multipoint Classic links (e.g. phone streaming A2DP while PC ACL is idle),
                        // Windows bthport/RFCOMM can wedge in timeout, WSAENETUNREACH (10051), or
                        // WSAECONNRESET (10054) while the Classic ACL still reports Connected. Resetting only
                        // the idle local Classic ACL clears the wedged RFCOMM mux without touching phone audio.
                        if (e.timed_out || e.net_unreach || e.conn_reset) && !reset_acl {
                            if is_classic_connected(mac) && !is_classic_audio_busy(mac) {
                                reset_acl = true;
                                log::info!(
                                    "RFCOMM {tag} ch.{port} stalled on idle Classic ACL ({}); resetting local ACL once",
                                    e.msg
                                );
                                if disconnect_classic_acl(mac).is_ok() {
                                    thread::sleep(Duration::from_millis(1000));
                                    continue;
                                }
                            } else if is_classic_audio_busy(mac) {
                                reset_acl = true;
                                log::info!(
                                    "RFCOMM {tag} ch.{port} stalled while A2DP active ({}); retrying once without ACL reset",
                                    e.msg
                                );
                                thread::sleep(Duration::from_millis(750));
                                continue;
                            }
                        }
                        if e.timed_out || e.net_unreach || e.conn_reset {
                            return Err(if is_ko() { format!("RFCOMM {tag} 연결 실패 (ch.{port}: {})", e.msg) } else { format!("RFCOMM {tag} connect failed (ch.{port}: {})", e.msg) });
                        }
                        return Self::connect_uuid(mac, uuid, 15)
                            .map(|s| (s, label))
                            .map_err(|e2| {
                                    if is_ko() {
                                        format!("RFCOMM {tag} 연결 실패 (ch.{port}: {} / SDP: {})", e.msg, e2.msg)
                                    } else {
                                        format!("RFCOMM {tag} connect failed (ch.{port}: {} / SDP: {})", e.msg, e2.msg)
                                    }
                            });
                    }
                }
            }
        }

        pub fn connect_auto(mac: &str) -> Result<(Self, &'static str), String> {
            init_winsock()?;
            let cached_v2 = resolve_cached_rfcomm_port(mac, SERVICE_UUID_V2);
            let cached_v1 = if cached_v2.is_none() {
                resolve_cached_rfcomm_port(mac, SERVICE_UUID_V1)
            } else {
                None
            };
            if let Some(port) = cached_v2 {
                return Self::connect_cached_port(
                    mac,
                    port,
                    SERVICE_UUID_V2,
                    "Windows RFCOMM v2",
                    "v2",
                );
            }
            if let Some(port) = cached_v1 {
                return Self::connect_cached_port(
                    mac,
                    port,
                    SERVICE_UUID_V1,
                    "Windows RFCOMM v1",
                    "v1",
                );
            }
            match Self::connect_uuid(mac, SERVICE_UUID_V2, 20) {
                Ok(s) => Ok((s, "Windows RFCOMM v2")),
                Err(err_v2) => match Self::connect_uuid(mac, SERVICE_UUID_V1, 10) {
                    Ok(s) => Ok((s, "Windows RFCOMM v1")),
                    Err(err_v1) => Err(if is_ko() {
                        format!("RFCOMM 연결 실패 (v2: {} / v1: {})", err_v2.msg, err_v1.msg)
                    } else {
                        format!("RFCOMM connect failed (v2: {} / v1: {})", err_v2.msg, err_v1.msg)
                    }),
                },
            }
        }

        /// Fast path for LE Audio bridge/coexistence: try cached/direct MDR v2 channel
        /// (skipping live SDP lookup) and fall back to standard UUID lookup.
        pub fn connect_fast_v2(mac: &str) -> Result<(Self, &'static str), String> {
            init_winsock()?;
            let port = resolve_cached_rfcomm_port(mac, SERVICE_UUID_V2).unwrap_or(9);
            match Self::connect_direct_port(mac, port, 15) {
                Ok(s) => Ok((s, "Windows RFCOMM v2 (direct)")),
                Err(_) => Self::connect_auto(mac),
            }
        }

        /// Brief on-demand Classic ACL pull via cached RFCOMM v2 channel.
        /// Used when Classic A2DP (`AltA2DP`) is disabled so clicking LC3 on PC can still
        /// cleanly pull XM4 off Mobile LC3 without exposing an always-on Classic audio sink.
        pub fn pull_classic_acl(mac: &str, timeout_secs: i32) -> Result<Self, String> {
            init_winsock()?;
            let port = resolve_cached_rfcomm_port(mac, SERVICE_UUID_V2).unwrap_or(9);
            Self::connect_direct_port(mac, port, timeout_secs).map_err(|e| e.msg)
        }

        fn connect_direct_port(
            mac: &str,
            port: u32,
            timeout_secs: i32,
        ) -> Result<Self, RfcommConnectErr> {
            let bt_addr = parse_mac_u64(mac).map_err(|msg| RfcommConnectErr {
                msg,
                timed_out: false,
                addr_in_use: false,
                net_unreach: false,
                conn_reset: false,
            })?;
            Self::connect_sockaddr(bt_addr, GUID::zeroed(), port, timeout_secs)
        }

        fn connect_uuid(
            mac: &str,
            uuid: &str,
            timeout_secs: i32,
        ) -> Result<Self, RfcommConnectErr> {
            let bt_addr = parse_mac_u64(mac).map_err(|msg| RfcommConnectErr {
                msg,
                timed_out: false,
                addr_in_use: false,
                net_unreach: false,
                conn_reset: false,
            })?;
            let guid = parse_guid(uuid).map_err(|msg| RfcommConnectErr {
                msg,
                timed_out: false,
                addr_in_use: false,
                net_unreach: false,
                conn_reset: false,
            })?;
            Self::connect_sockaddr(bt_addr, guid, 0, timeout_secs)
        }

        fn connect_sockaddr(
            bt_addr: u64,
            service_class_id: GUID,
            port: u32,
            timeout_secs: i32,
        ) -> Result<Self, RfcommConnectErr> {
            unsafe {
                let sock = socket(AF_BTH, SOCK_STREAM, BTHPROTO_RFCOMM).map_err(|e| {
                    RfcommConnectErr {
                        msg: if is_ko() { format!("RFCOMM 소켓 생성 실패: {e}") } else { format!("Failed to create RFCOMM socket: {e}") },
                        timed_out: false,
                        addr_in_use: false,
                        net_unreach: false,
                        conn_reset: false,
                    }
                })?;
                if sock == INVALID_SOCKET {
                    return Err(RfcommConnectErr {
                        msg: tr("RFCOMM 소켓 핸들 생성 실패", "Failed to create RFCOMM socket handle").to_string(),
                        timed_out: false,
                        addr_in_use: false,
                        net_unreach: false,
                        conn_reset: false,
                    });
                }

                let mut nonblock: u32 = 1;
                if ioctlsocket(sock, FIONBIO, &mut nonblock) != 0 {
                    let err = windows::Win32::Networking::WinSock::WSAGetLastError().0;
                    let _ = closesocket(sock);
                    return Err(RfcommConnectErr {
                        msg: if is_ko() { format!("논블로킹 모드 설정 실패 (WSA {err})") } else { format!("Failed to set non-blocking mode (WSA {err})") },
                        timed_out: false,
                        addr_in_use: false,
                        net_unreach: false,
                        conn_reset: false,
                    });
                }

                let enable: u32 = 1;
                let _ = setsockopt(
                    sock,
                    SOL_RFCOMM,
                    SO_BTH_AUTHENTICATE,
                    Some(std::slice::from_raw_parts(
                        &enable as *const u32 as *const u8,
                        size_of::<u32>(),
                    )),
                );
                let _ = setsockopt(
                    sock,
                    SOL_RFCOMM,
                    SO_BTH_ENCRYPT,
                    Some(std::slice::from_raw_parts(
                        &enable as *const u32 as *const u8,
                        size_of::<u32>(),
                    )),
                );

                let addr = SockAddrBth {
                    address_family: AF_BTH as u16,
                    bt_addr,
                    service_class_id,
                    port,
                };
                let ret = connect(
                    sock,
                    &addr as *const SockAddrBth as *const _,
                    size_of::<SockAddrBth>() as i32,
                );
                if ret == SOCKET_ERROR {
                    let err = windows::Win32::Networking::WinSock::WSAGetLastError().0;
                    if err != WSAEWOULDBLOCK && err != WSAEINPROGRESS {
                        let _ = closesocket(sock);
                        return Err(RfcommConnectErr {
                            msg: if is_ko() { format!("RFCOMM 연결 실패 (WSA {err})") } else { format!("RFCOMM connect failed (WSA {err})") },
                            timed_out: false,
                            addr_in_use: err == 10048,
                            net_unreach: err == 10051,
                            conn_reset: err == 10054,
                        });
                    }
                    let mut writefds = single_fd_set(sock);
                    let mut exceptfds = single_fd_set(sock);
                    let tv = TIMEVAL {
                        tv_sec: timeout_secs.max(1),
                        tv_usec: 0,
                    };
                    let sel = select(0, None, Some(&mut writefds), Some(&mut exceptfds), Some(&tv));
                    if sel <= 0 {
                        let _ = closesocket(sock);
                        return Err(RfcommConnectErr {
                            msg: tr("RFCOMM 연결 시간 초과", "RFCOMM connection timed out").to_string(),
                            timed_out: true,
                            addr_in_use: false,
                            net_unreach: false,
                            conn_reset: false,
                        });
                    }
                    if exceptfds.fd_count > 0 {
                        let mut so_err: i32 = 0;
                        let mut len = size_of::<i32>() as i32;
                        let _ = getsockopt(
                            sock,
                            SOL_SOCKET,
                            SO_ERROR,
                            windows::core::PSTR(&mut so_err as *mut i32 as *mut u8),
                            &mut len,
                        );
                        let _ = closesocket(sock);
                        return Err(RfcommConnectErr {
                            msg: if is_ko() { format!("RFCOMM 연결 거부 (WSA {so_err})") } else { format!("RFCOMM connection refused (WSA {so_err})") },
                            timed_out: so_err == 10060,
                            addr_in_use: so_err == 10048,
                            net_unreach: so_err == 10051,
                            conn_reset: so_err == 10054,
                        });
                    }
                }
                Ok(Self { sock })
            }
        }

        pub fn send_all(&self, data: &[u8]) -> Result<(), String> {
            let mut offset = 0;
            while offset < data.len() {
                let n = unsafe { send(self.sock, &data[offset..], Default::default()) };
                if n > 0 {
                    offset += n as usize;
                } else if n == 0 {
                    return Err(tr("블루투스 전송 실패 (연결 끊김)", "Bluetooth send failed (disconnected)").to_string());
                } else {
                    let err = unsafe { windows::Win32::Networking::WinSock::WSAGetLastError().0 };
                    if err == WSAEWOULDBLOCK || err == WSAEINPROGRESS {
                        let mut writefds = single_fd_set(self.sock);
                        let tv = TIMEVAL {
                            tv_sec: 2,
                            tv_usec: 0,
                        };
                        let sel = unsafe { select(0, None, Some(&mut writefds), None, Some(&tv)) };
                        if sel <= 0 {
                            return Err(tr("블루투스 전송 시간 초과", "Bluetooth send timed out").to_string());
                        }
                    } else {
                        return Err(if is_ko() { format!("블루투스 전송 오류 (WSA {err})") } else { format!("Bluetooth send error (WSA {err})") });
                    }
                }
            }
            Ok(())
        }

        pub fn recv_bytes(&self, timeout_ms: i32) -> Result<Option<Vec<u8>>, String> {
            let mut buf = [0u8; 2048];
            match self.recv_chunk(&mut buf, timeout_ms)? {
                Some(n) => Ok(Some(buf[..n].to_vec())),
                None => Ok(None),
            }
        }

        pub fn recv_chunk(&self, buf: &mut [u8], timeout_ms: i32) -> Result<Option<usize>, String> {
            unsafe {
                let mut readfds = single_fd_set(self.sock);
                let mut exceptfds = single_fd_set(self.sock);
                let tv = TIMEVAL {
                    tv_sec: timeout_ms / 1000,
                    tv_usec: (timeout_ms % 1000) * 1000,
                };
                let sel = select(0, Some(&mut readfds), None, Some(&mut exceptfds), Some(&tv));
                if sel == 0 {
                    return Ok(None);
                }
                if sel < 0 {
                    let err = windows::Win32::Networking::WinSock::WSAGetLastError().0;
                    return Err(if is_ko() { format!("블루투스 폴링 오류 (WSA {err})") } else { format!("Bluetooth poll error (WSA {err})") });
                }
                if exceptfds.fd_count > 0 {
                    let mut so_err: i32 = 0;
                    let mut len = size_of::<i32>() as i32;
                    let _ = getsockopt(
                        self.sock,
                        SOL_SOCKET,
                        SO_ERROR,
                        windows::core::PSTR(&mut so_err as *mut i32 as *mut u8),
                        &mut len,
                    );
                    return Err(if is_ko() { format!("블루투스 연결 중단 (WSA {so_err})") } else { format!("Bluetooth connection aborted (WSA {so_err})") });
                }
                let n = recv(self.sock, buf, Default::default());
                if n > 0 {
                    Ok(Some(n as usize))
                } else if n == 0 {
                    Err(tr("기기가 연결을 종료했습니다.", "Device closed the connection.").to_string())
                } else {
                    let err = windows::Win32::Networking::WinSock::WSAGetLastError().0;
                    if err == WSAEWOULDBLOCK || err == WSAEINPROGRESS {
                        Ok(None)
                    } else {
                        Err(if is_ko() { format!("블루투스 수신 오류 (WSA {err})") } else { format!("Bluetooth receive error (WSA {err})") })
                    }
                }
            }
        }
    }

    impl Drop for RfcommSocket {
        fn drop(&mut self) {
            unsafe {
                let _ = shutdown(self.sock, SD_BOTH);
                let _ = closesocket(self.sock);
            }
        }
    }

    // -------------------------------------------------------------------------
    // WinRT BLE GATT Transport (for WF/WH-1000XM5, XM6, LE Audio devices)
    // -------------------------------------------------------------------------
    pub struct BleTransport {
        pub mac: String,
        _device: BluetoothLEDevice,
        _service: GattDeviceService,
        write_char: GattCharacteristic,
        notify_char: GattCharacteristic,
        notify_token: i64,
        write_without_response: bool,
        last_write: std::sync::Mutex<Option<Instant>>,
        rx: Receiver<Vec<u8>>,
    }

    impl BleTransport {
        pub fn connect(mac: &str) -> Result<Self, String> {
            init_com_mta();
            let bt_addr = parse_mac_u64(mac)?;
            let target_uuid = parse_guid(SERVICE_UUID_BLE)?;

            let device = BluetoothLEDevice::FromBluetoothAddressAsync(bt_addr)
                .map_err(|e| if is_ko() { format!("BLE 장치 열기 실패: {e}") } else { format!("Failed to open BLE device: {e}") })?
                .get()
                .map_err(|e| if is_ko() { format!("BLE 장치 응답 실패: {e}") } else { format!("BLE device open failed: {e}") })?;

            let find_service_and_chars = |mode: BluetoothCacheMode| -> Result<(GattDeviceService, GattCharacteristic, GattCharacteristic, bool), String> {
                let services_res = device
                    .GetGattServicesWithCacheModeAsync(mode)
                    .map_err(|e| if is_ko() { format!("GATT 서비스 조회 실패: {e}") } else { format!("GATT service query failed: {e}") })?
                    .get()
                    .map_err(|e| if is_ko() { format!("GATT 서비스 응답 실패: {e}") } else { format!("GATT service response failed: {e}") })?;

                if services_res.Status().map_err(|e| e.to_string())?
                    != GattCommunicationStatus::Success
                {
                    return Err(tr("BLE GATT 서비스 검색 실패 (기기 연결 상태를 확인하세요)", "BLE GATT service discovery failed (check device connection)").to_string());
                }

                let services = services_res.Services().map_err(|e| e.to_string())?;
                let mut target_svc: Option<GattDeviceService> = None;
                for i in 0..services.Size().unwrap_or(0) {
                    let svc = services.GetAt(i).map_err(|e| e.to_string())?;
                    let uuid = svc.Uuid().map_err(|e| e.to_string())?;
                    if uuid == target_uuid {
                        target_svc = Some(svc);
                        break;
                    }
                }
                let service = target_svc.ok_or_else(|| {
                    if is_ko() { format!("Sony BLE MDR 서비스({SERVICE_UUID_BLE})를 찾을 수 없습니다.") } else { format!("Sony BLE MDR service ({SERVICE_UUID_BLE}) not found.") }
                })?;

                let chars_res = service
                    .GetCharacteristicsWithCacheModeAsync(mode)
                    .map_err(|e| if is_ko() { format!("GATT 특성 조회 실패: {e}") } else { format!("GATT characteristic query failed: {e}") })?
                    .get()
                    .map_err(|e| if is_ko() { format!("GATT 특성 응답 실패: {e}") } else { format!("GATT characteristic response failed: {e}") })?;

                if chars_res.Status().map_err(|e| e.to_string())?
                    != GattCommunicationStatus::Success
                {
                    return Err(tr("GATT 특성 목록 획득 실패", "Failed to list GATT characteristics").to_string());
                }

                let chars = chars_res.Characteristics().map_err(|e| e.to_string())?;
                let mut write_char: Option<GattCharacteristic> = None;
                let mut notify_char: Option<GattCharacteristic> = None;
                let mut write_without_response = false;

                for i in 0..chars.Size().unwrap_or(0) {
                    let ch = chars.GetAt(i).map_err(|e| e.to_string())?;
                    let props = ch.CharacteristicProperties().map_err(|e| e.to_string())?;
                    let has_write = (props & GattCharacteristicProperties::Write).0 != 0;
                    let has_wnr =
                        (props & GattCharacteristicProperties::WriteWithoutResponse).0 != 0;
                    let has_notify = (props & GattCharacteristicProperties::Notify).0 != 0;
                    let has_indicate = (props & GattCharacteristicProperties::Indicate).0 != 0;

                    if write_char.is_none() && (has_write || has_wnr) {
                        write_char = Some(ch.clone());
                        write_without_response = has_wnr;
                    }
                    if notify_char.is_none() && (has_notify || has_indicate) {
                        notify_char = Some(ch);
                    }
                }

                let write_char = write_char.ok_or_else(|| tr("쓰기 가능한 BLE 특성을 찾지 못했습니다.", "Writable BLE characteristic not found.").to_string())?;
                let notify_char = notify_char.ok_or_else(|| tr("알림 가능한 BLE 특성을 찾지 못했습니다.", "Notifiable BLE characteristic not found.").to_string())?;
                Ok((service, write_char, notify_char, write_without_response))
            };

            // Try Windows GATT cache first for fast XM6 takeover/rebind; fall back to uncached OTA discovery.
            let (service, write_char, notify_char, write_without_response) =
                match find_service_and_chars(BluetoothCacheMode::Cached)
                    .or_else(|_| find_service_and_chars(BluetoothCacheMode::Uncached))
                {
                    Ok(found) => found,
                    Err(e) => {
                        let _ = device.Close();
                        return Err(e);
                    }
                };

            let (tx, rx) = mpsc::channel::<Vec<u8>>();
            let handler = TypedEventHandler::<GattCharacteristic, GattValueChangedEventArgs>::new(
                move |_sender, args| {
                    if let Some(args) = args.as_ref() {
                        if let Ok(buf) = args.CharacteristicValue() {
                            if let Ok(reader) = DataReader::FromBuffer(&buf) {
                                let len = reader.UnconsumedBufferLength().unwrap_or(0) as usize;
                                if len > 0 {
                                    let mut bytes = vec![0u8; len];
                                    if reader.ReadBytes(&mut bytes).is_ok() {
                                        let _ = tx.send(bytes);
                                    }
                                }
                            }
                        }
                    }
                    Ok(())
                },
            );

            let notify_token = notify_char
                .ValueChanged(&handler)
                .map_err(|e| if is_ko() { format!("BLE 알림 핸들러 등록 실패: {e}") } else { format!("Failed to register BLE notify handler: {e}") })?;

            let cccd = notify_char
                .WriteClientCharacteristicConfigurationDescriptorAsync(
                    GattClientCharacteristicConfigurationDescriptorValue::Notify,
                )
                .map_err(|e| if is_ko() { format!("BLE Notify 구독 실패: {e}") } else { format!("Failed to subscribe BLE Notify: {e}") })?
                .get()
                .map_err(|e| if is_ko() { format!("BLE Notify 구독 응답 실패: {e}") } else { format!("BLE Notify subscribe response failed: {e}") })?;

            if cccd != GattCommunicationStatus::Success {
                let cccd2 = notify_char
                    .WriteClientCharacteristicConfigurationDescriptorAsync(
                        GattClientCharacteristicConfigurationDescriptorValue::Indicate,
                    )
                    .map_err(|e| if is_ko() { format!("BLE Indicate 구독 실패: {e}") } else { format!("Failed to subscribe BLE Indicate: {e}") })?
                    .get()
                    .map_err(|e| if is_ko() { format!("BLE Indicate 구독 응답 실패: {e}") } else { format!("BLE Indicate subscribe response failed: {e}") })?;
                if cccd2 != GattCommunicationStatus::Success {
                    let _ = notify_char.RemoveValueChanged(notify_token);
                    return Err(tr("BLE 알림(CCCD) 활성화 실패", "Failed to enable BLE notifications (CCCD)").to_string());
                }
            }

            Ok(Self {
                mac: mac.to_owned(),
                _device: device,
                _service: service,
                write_char,
                notify_char,
                notify_token,
                write_without_response,
                last_write: std::sync::Mutex::new(None),
                rx,
            })
        }

        pub fn send_all(&self, data: &[u8]) -> Result<(), String> {
            // WF-1000XM6 BLE GATT uses WriteWithoutResponse; pace consecutive writes >=35ms
            // so back-to-back ACK + DATA frames never collide in the same BLE connection interval.
            if self.write_without_response {
                if let Ok(guard) = self.last_write.lock() {
                    if let Some(prev) = *guard {
                        let elapsed = prev.elapsed();
                        let min_gap = Duration::from_millis(35);
                        if elapsed < min_gap {
                            thread::sleep(min_gap - elapsed);
                        }
                    }
                }
            }
            let writer = DataWriter::new().map_err(|e| e.to_string())?;
            writer.WriteBytes(data).map_err(|e| e.to_string())?;
            let buffer = writer.DetachBuffer().map_err(|e| e.to_string())?;
            let opt = if self.write_without_response {
                GattWriteOption::WriteWithoutResponse
            } else {
                GattWriteOption::WriteWithResponse
            };
            let status = self
                .write_char
                .WriteValueWithOptionAsync(&buffer, opt)
                .map_err(|e| if is_ko() { format!("BLE 전송 오류: {e}") } else { format!("BLE write error: {e}") })?
                .get()
                .map_err(|e| if is_ko() { format!("BLE 전송 응답 오류: {e}") } else { format!("BLE write response error: {e}") })?;
            if status != GattCommunicationStatus::Success {
                return Err(if is_ko() { format!("BLE GATT 쓰기 실패 (status={})", status.0) } else { format!("BLE GATT write failed (status={})", status.0) });
            }
            if let Ok(mut guard) = self.last_write.lock() {
                *guard = Some(Instant::now());
            }
            Ok(())
        }

        pub fn recv_chunk(&self, timeout_ms: u64) -> Result<Option<Vec<u8>>, String> {
            match self.rx.recv_timeout(Duration::from_millis(timeout_ms)) {
                Ok(mut bytes) => {
                    while let Ok(more) = self.rx.try_recv() {
                        bytes.extend_from_slice(&more);
                    }
                    Ok(Some(bytes))
                }
                Err(mpsc::RecvTimeoutError::Timeout) => Ok(None),
                Err(mpsc::RecvTimeoutError::Disconnected) => {
                    Err(tr("BLE 알림 채널이 종료되었습니다.", "BLE notification channel closed.").to_string())
                }
            }
        }
    }

    impl Drop for BleTransport {
        fn drop(&mut self) {
            let _ = self.notify_char.RemoveValueChanged(self.notify_token);
            let _ = self._service.Close();
            let _ = self._device.Close();
        }
    }

    pub enum WinTransport {
        Rfcomm(RfcommSocket),
        Ble(BleTransport),
    }

    impl WinTransport {
        pub fn is_secondary(&self, primary: &str) -> bool {
            matches!(self, Self::Ble(ble) if !ble.mac.eq_ignore_ascii_case(primary))
        }

        pub fn send_all(&self, data: &[u8]) -> Result<(), String> {
            match self {
                Self::Rfcomm(s) => s.send_all(data),
                Self::Ble(b) => b.send_all(data),
            }
        }

        pub fn recv_bytes(&self, timeout_ms: u64) -> Result<Option<Vec<u8>>, String> {
            match self {
                Self::Rfcomm(s) => {
                    let mut buf = [0u8; 2048];
                    match s.recv_chunk(&mut buf, timeout_ms as i32)? {
                        Some(n) => Ok(Some(buf[..n].to_vec())),
                        None => Ok(None),
                    }
                }
                Self::Ble(b) => b.recv_chunk(timeout_ms),
            }
        }
    }

    /// Try connecting with smart fallback:
    /// - If `prefer_ble` is true, try BLE GATT first (and matching-name BLE MACs), then RFCOMM.
    /// - Otherwise, try RFCOMM first; if RFCOMM fails or aborts on initial handshake (common on XM5/XM6 LE Audio),
    ///   automatically fall back to BLE GATT!
    pub fn connect_smart(
        mac: &str,
        device_name: &str,
        prefer_ble: bool,
    ) -> Result<(WinTransport, &'static str), String> {
        let target_norm = normalize_sony_name(device_name);
        if prefer_ble {
            let mut last_ble_err = match BleTransport::connect(mac) {
                Ok(ble) => return Ok((WinTransport::Ble(ble), "Windows BLE GATT")),
                Err(e) => e,
            };
            // Try any other connected paired BLE address sharing the same model name (e.g. TWS L/R LE address)
            for dev in list_ble_devices() {
                if dev.connected
                    && normalize_sony_name(&dev.name).eq_ignore_ascii_case(&target_norm)
                    && !dev.mac.eq_ignore_ascii_case(mac)
                {
                    match BleTransport::connect(&dev.mac) {
                        Ok(ble) => return Ok((WinTransport::Ble(ble), "Windows BLE GATT")),
                        Err(e) => last_ble_err = e,
                    }
                }
            }
            // Only fall back to Classic RFCOMM if a matching Classic BR/EDR device is actually paired;
            // trying RFCOMM on a pure BLE LE Audio address hangs ~20s in Windows SDP/page timeout.
            if let Some(classic) = list_classic_devices().into_iter().find(|d| {
                d.mac.eq_ignore_ascii_case(mac)
                    || normalize_sony_name(&d.name).eq_ignore_ascii_case(&target_norm)
            }) {
                let (sock, label) = RfcommSocket::connect_auto(&classic.mac)?;
                return Ok((WinTransport::Rfcomm(sock), label));
            }
            return Err(if is_ko() {
                format!(
                    "이 LE 오디오 기기는 BLE 앱 제어를 지원하지 않습니다.\nWindows 블루투스 설정에서 클래식 '{target_norm}' 기기도 함께 페어링해 주세요.\n({last_ble_err})"
                )
            } else {
                format!(
                    "This LE Audio device does not support BLE app control.\nPlease also pair the classic '{target_norm}' device in Windows Bluetooth settings.\n({last_ble_err})"
                )
            });
        }

        match RfcommSocket::connect_auto(mac) {
            Ok((sock, label)) => Ok((WinTransport::Rfcomm(sock), label)),
            Err(rfcomm_err) => {
                for dev in list_ble_devices() {
                    if dev.connected
                        && (dev.mac.eq_ignore_ascii_case(mac)
                            || normalize_sony_name(&dev.name).eq_ignore_ascii_case(&target_norm))
                    {
                        if let Ok(ble) = BleTransport::connect(&dev.mac) {
                            return Ok((WinTransport::Ble(ble), "Windows BLE GATT"));
                        }
                    }
                }
                Err(if is_ko() {
                    format!("기기에 연결할 수 없습니다.\n({rfcomm_err})")
                } else {
                    format!("Unable to connect to device.\n({rfcomm_err})")
                })
            }
        }
    }

    pub fn try_ble_fallback(mac: &str, device_name: &str) -> Result<WinTransport, String> {
        if let Ok(ble) = BleTransport::connect(mac) {
            return Ok(WinTransport::Ble(ble));
        }
        let target_norm = normalize_sony_name(device_name);
        for dev in list_ble_devices() {
            if dev.connected
                && normalize_sony_name(&dev.name).eq_ignore_ascii_case(&target_norm)
                && !dev.mac.eq_ignore_ascii_case(mac)
            {
                if let Ok(ble) = BleTransport::connect(&dev.mac) {
                    return Ok(WinTransport::Ble(ble));
                }
            }
        }
        Err(tr("BLE GATT 폴백 연결 실패", "BLE GATT fallback connection failed").to_string())
    }

    const UUID_GATT_BATTERY_SVC: &str = "0000180F-0000-1000-8000-00805F9B34FB";
    const UUID_GATT_BATTERY_LEVEL: &str = "00002A19-0000-1000-8000-00805F9B34FB";
    const UUID_GATT_DEVICE_INFO_SVC: &str = "0000180A-0000-1000-8000-00805F9B34FB";
    const UUID_GATT_MODEL_NUMBER: &str = "00002A24-0000-1000-8000-00805F9B34FB";
    const UUID_GATT_FW_REVISION: &str = "00002A26-0000-1000-8000-00805F9B34FB";

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum BudSide {
        Left,
        Right,
        Unknown,
    }

    impl BudSide {
        fn from_raw_name(name: &str) -> Self {
            let up = name.trim().to_ascii_uppercase();
            if up.ends_with("_L") || up.contains(")_L") {
                Self::Left
            } else if up.ends_with("_R") || up.contains(")_R") {
                Self::Right
            } else {
                Self::Unknown
            }
        }
    }

    const IOCTL_BTH_DISCONNECT_DEVICE: u32 = 0x0041000C;

    #[link(name = "kernel32")]
    extern "system" {
        fn DeviceIoControl(
            h_device: HANDLE,
            dw_io_control_code: u32,
            lp_in_buffer: *const c_void,
            n_in_buffer_size: u32,
            lp_out_buffer: *mut c_void,
            n_out_buffer_size: u32,
            lp_bytes_returned: *mut u32,
            lp_overlapped: *mut c_void,
        ) -> i32;
    }

    pub fn is_classic_connected(mac: &str) -> bool {
        init_com_mta();
        parse_mac_u64(mac)
            .ok()
            .and_then(|addr| BluetoothDevice::FromBluetoothAddressAsync(addr).ok())
            .and_then(|op| op.get().ok())
            .map(|dev| {
                let ok = dev.ConnectionStatus().ok() == Some(BluetoothConnectionStatus::Connected);
                let _ = dev.Close();
                ok
            })
            .unwrap_or(false)
    }

    fn bud_connected_u64(addr: u64) -> Option<bool> {
        let dev = BluetoothLEDevice::FromBluetoothAddressAsync(addr).ok()?.get().ok()?;
        let status = dev.ConnectionStatus().ok();
        let _ = dev.Close();
        status.map(|s| s == BluetoothConnectionStatus::Connected)
    }

    fn bud_connected(mac: &str) -> Option<bool> {
        let addr = parse_mac_u64(mac).ok()?;
        bud_connected_u64(addr)
    }

    pub fn are_all_buds_connected(buds: &[(String, String)]) -> bool {
        !buds.is_empty() && buds.iter().all(|(_, mac)| bud_connected(mac) == Some(true))
    }

    pub fn any_bud_connected(buds: &[(String, String)]) -> bool {
        buds.iter().any(|(_, mac)| bud_connected(mac) == Some(true))
    }

    pub fn pair_state(buds: &[(String, String)]) -> PairState {
        let [(_, a), (_, b)] = buds else { return PairState::Unknown };
        PairState::from_links(bud_connected(a), bud_connected(b))
    }

    pub fn disconnect_classic_acl(mac: &str) -> Result<(), String> {
        let started = Instant::now();
        let res = disconnect_classic_acl_inner(mac);
        let status = match &res {
            Ok(()) => "ok",
            Err(e) => e.as_str(),
        };
        crate::route_log::record(&format!(
            "classic_acl_disconnect ms={} result={status}",
            started.elapsed().as_millis()
        ));
        res
    }

    fn disconnect_classic_acl_inner(mac: &str) -> Result<(), String> {
        let addr = parse_mac_u64(mac)?;
        unsafe {
            let params = BLUETOOTH_FIND_RADIO_PARAMS {
                dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
            };
            let mut h_radio = HANDLE::default();
            let h_find = BluetoothFindFirstRadio(&params, &mut h_radio)
                .map_err(|e| format!("BluetoothFindFirstRadio 실패: {e}"))?;
            let mut bytes_ret: u32 = 0;
            let ok = DeviceIoControl(
                h_radio,
                IOCTL_BTH_DISCONNECT_DEVICE,
                &addr as *const u64 as *const c_void,
                size_of::<u64>() as u32,
                std::ptr::null_mut(),
                0,
                &mut bytes_ret,
                std::ptr::null_mut(),
            );
            let err = windows::Win32::Foundation::GetLastError().0;
            let _ = CloseHandle(h_radio);
            let _ = BluetoothFindRadioClose(h_find);
            if ok == 0 {
                Err(format!("IOCTL_BTH_DISCONNECT_DEVICE 실패 (win32={err})"))
            } else {
                Ok(())
            }
        }
    }

    pub struct LeBridgeTarget {
        pub classic_mac: String,
        /// True if the Classic BR/EDR link is already active alongside LE Audio buds.
        pub classic_already_connected: bool,
        /// All paired `(raw_name, mac)` LE Audio buds sharing this model (e.g. `_L` & `_R`).
        pub lea_buds: Vec<(String, String)>,
    }

    /// Detect a Classic-MDR headset currently connected via separate `(LE Audio)_L/_R` endpoints
    /// (whether Classic BR/EDR is idle or already coexisting).
    pub fn find_le_audio_bridge_target(mac: &str, device_name: &str) -> Option<LeBridgeTarget> {
        let target_norm = normalize_sony_name(device_name);
        let classic = list_classic_devices().into_iter().find(|d| {
            d.mac.eq_ignore_ascii_case(mac)
                || normalize_sony_name(&d.name).eq_ignore_ascii_case(&target_norm)
        })?;
        let mut lea_buds = Vec::new();
        let mut any_lea_connected = false;
        for d in list_ble_devices() {
            if d.name.to_ascii_lowercase().contains("(le audio)")
                && normalize_sony_name(&d.name).eq_ignore_ascii_case(&target_norm)
            {
                if d.connected {
                    any_lea_connected = true;
                }
                lea_buds.push((d.name, d.mac));
            }
        }
        if !any_lea_connected || lea_buds.is_empty() {
            return None;
        }
        if classic.connected && !crate::win_audio::has_le_audio_endpoint(&target_norm) {
            return None;
        }
        lea_buds.sort_by(|a, b| a.1.cmp(&b.1));
        Some(LeBridgeTarget {
            classic_mac: classic.mac,
            classic_already_connected: classic.connected,
            lea_buds,
        })
    }

    fn read_gatt_bytes(ch: &GattCharacteristic, cache: BluetoothCacheMode) -> Option<Vec<u8>> {
        let res = ch.ReadValueWithCacheModeAsync(cache).ok()?.get().ok()?;
        if res.Status().ok()? != GattCommunicationStatus::Success {
            return None;
        }
        let buf = res.Value().ok()?;
        let reader = DataReader::FromBuffer(&buf).ok()?;
        let len = reader.UnconsumedBufferLength().ok()? as usize;
        if len == 0 {
            return None;
        }
        let mut out = vec![0u8; len];
        reader.ReadBytes(&mut out).ok()?;
        Some(out)
    }

    fn find_gatt_service(
        dev: &BluetoothLEDevice,
        uuid: GUID,
    ) -> Option<GattDeviceService> {
        for mode in [BluetoothCacheMode::Cached, BluetoothCacheMode::Uncached] {
            let Ok(op) = dev.GetGattServicesForUuidWithCacheModeAsync(uuid, mode) else {
                continue;
            };
            let Ok(res) = op.get() else { continue };
            if res.Status().ok() != Some(GattCommunicationStatus::Success) {
                continue;
            }
            if let Ok(svcs) = res.Services() {
                if svcs.Size().unwrap_or(0) > 0 {
                    if let Ok(svc) = svcs.GetAt(0) {
                        return Some(svc);
                    }
                }
            }
        }
        None
    }

    fn find_gatt_char(svc: &GattDeviceService, uuid: GUID) -> Option<GattCharacteristic> {
        for mode in [BluetoothCacheMode::Cached, BluetoothCacheMode::Uncached] {
            let Ok(op) = svc.GetCharacteristicsForUuidWithCacheModeAsync(uuid, mode) else {
                continue;
            };
            let Ok(res) = op.get() else { continue };
            if res.Status().ok() != Some(GattCommunicationStatus::Success) {
                continue;
            }
            if let Ok(chars) = res.Characteristics() {
                if chars.Size().unwrap_or(0) > 0 {
                    if let Ok(ch) = chars.GetAt(0) {
                        return Some(ch);
                    }
                }
            }
        }
        None
    }

    /// Handle-free BLE GATT battery/info reader for LE Audio buds (180F + 180A).
    /// Never holds persistent BluetoothLEDevice handles or ValueChanged/CCCD subscriptions:
    /// on Windows 11, an active ValueChanged subscription pins both buds in bthle.sys's
    /// auto-reconnect accept list and causes Windows to immediately steal XM4 back when
    /// another host (e.g. Android) switches to LC3, while consuming offload slots (BTHUSB 32).
    pub struct BleLeAudioMonitor {
        buds: Vec<(BudSide, u64)>,
        pub model_name: String,
        pub fw_version: String,
        initial: std::sync::Mutex<Vec<(BudSide, u8)>>,
    }

    impl BleLeAudioMonitor {
        pub fn open(lea_buds: &[(String, String)]) -> Self {
            init_com_mta();
            let bat_svc_uuid = parse_guid(UUID_GATT_BATTERY_SVC).unwrap();
            let bat_lvl_uuid = parse_guid(UUID_GATT_BATTERY_LEVEL).unwrap();
            let dev_info_uuid = parse_guid(UUID_GATT_DEVICE_INFO_SVC).unwrap();
            let model_uuid = parse_guid(UUID_GATT_MODEL_NUMBER).unwrap();
            let fw_uuid = parse_guid(UUID_GATT_FW_REVISION).unwrap();

            let mut buds = Vec::new();
            let mut initial = Vec::new();
            let mut model_name = String::new();
            let mut fw_version = String::new();

            for (raw_name, mac) in lea_buds {
                let Ok(addr) = parse_mac_u64(mac) else { continue };
                let side = BudSide::from_raw_name(raw_name);
                buds.push((side, addr));

                let Ok(op) = BluetoothLEDevice::FromBluetoothAddressAsync(addr) else {
                    continue;
                };
                let Ok(dev) = op.get() else { continue };
                if dev.ConnectionStatus().ok() != Some(BluetoothConnectionStatus::Connected) {
                    let _ = dev.Close();
                    continue;
                }

                if model_name.is_empty() || fw_version.is_empty() {
                    if let Some(dis) = find_gatt_service(&dev, dev_info_uuid) {
                        if model_name.is_empty() {
                            if let Some(ch) = find_gatt_char(&dis, model_uuid) {
                                if let Some(b) = read_gatt_bytes(&ch, BluetoothCacheMode::Cached) {
                                    model_name = String::from_utf8_lossy(&b).trim().to_string();
                                }
                            }
                        }
                        if fw_version.is_empty() {
                            if let Some(ch) = find_gatt_char(&dis, fw_uuid) {
                                if let Some(b) = read_gatt_bytes(&ch, BluetoothCacheMode::Cached) {
                                    fw_version = String::from_utf8_lossy(&b).trim().to_string();
                                }
                            }
                        }
                        let _ = dis.Close();
                    }
                }

                if let Some(bsvc) = find_gatt_service(&dev, bat_svc_uuid) {
                    if let Some(bch) = find_gatt_char(&bsvc, bat_lvl_uuid) {
                        if let Some(bytes) = read_gatt_bytes(&bch, BluetoothCacheMode::Uncached) {
                            if let Some(&lvl) = bytes.first() {
                                initial.push((side, lvl));
                            }
                        }
                    }
                    let _ = bsvc.Close();
                }

                let _ = dev.Close();
            }

            Self {
                buds,
                model_name,
                fw_version,
                initial: std::sync::Mutex::new(initial),
            }
        }

        pub fn refresh_battery(&self) -> Vec<(BudSide, u8)> {
            init_com_mta();
            let Some(bat_svc_uuid) = parse_guid(UUID_GATT_BATTERY_SVC).ok() else {
                return Vec::new();
            };
            let Some(bat_lvl_uuid) = parse_guid(UUID_GATT_BATTERY_LEVEL).ok() else {
                return Vec::new();
            };
            let mut readings = Vec::new();
            for &(side, addr) in &self.buds {
                let Ok(op) = BluetoothLEDevice::FromBluetoothAddressAsync(addr) else {
                    continue;
                };
                let Ok(dev) = op.get() else { continue };
                if dev.ConnectionStatus().ok() == Some(BluetoothConnectionStatus::Connected) {
                    if let Some(bsvc) = find_gatt_service(&dev, bat_svc_uuid) {
                        if let Some(bch) = find_gatt_char(&bsvc, bat_lvl_uuid) {
                            if let Some(bytes) = read_gatt_bytes(&bch, BluetoothCacheMode::Uncached) {
                                if let Some(&lvl) = bytes.first() {
                                    readings.push((side, lvl));
                                }
                            }
                        }
                        let _ = bsvc.Close();
                    }
                }
                let _ = dev.Close();
            }
            readings
        }

        pub fn poll_battery_events(&self) -> Vec<(BudSide, u8)> {
            self.initial
                .lock()
                .map(|mut v| std::mem::take(&mut *v))
                .unwrap_or_default()
        }

        pub fn any_connected(&self) -> bool {
            self.buds
                .iter()
                .any(|&(_, addr)| bud_connected_u64(addr) == Some(true))
        }
    }

    /// Programmatically reconnect Windows LE Audio buds (`_L` and `_R`) in parallel
    /// after closing a Classic RFCOMM burst, with zero Windows Settings interaction.
    pub fn xm4_le_buds() -> Vec<(String, String)> {
        list_ble_devices()
            .into_iter()
            .filter(|dev| {
                dev.name.to_ascii_lowercase().contains("(le audio)")
                    && normalize_sony_name(&dev.name).eq_ignore_ascii_case("WF-1000XM4")
            })
            .map(|dev| (dev.name, dev.mac))
            .collect()
    }

    pub fn xm4_buds_match_macs(buds: &[(String, String)], r_mac: &str, l_mac: &str) -> bool {
        let has = |target: &str| buds.iter().any(|(_, m)| m.eq_ignore_ascii_case(target));
        has(r_mac) && has(l_mac)
    }

    fn pair_single_le_bud(mac: &str, label: &str) -> bool {
        init_com_mta();
        let Ok(addr) = parse_mac_u64(mac) else {
            return false;
        };
        for attempt in 0..2 {
            if attempt > 0 {
                thread::sleep(Duration::from_millis(1200));
            }
            let dev = BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(
                addr,
                BluetoothAddressType::Random,
            )
            .and_then(|op| op.get())
            .or_else(|_| {
                BluetoothLEDevice::FromBluetoothAddressAsync(addr).and_then(|op| op.get())
            });
            let Ok(dev) = dev else {
                log::warn!("WinRT XM4 pair {label} ({mac}) attempt {attempt}: FromAddress failed");
                continue;
            };
            let result = (|| -> windows::core::Result<bool> {
                let info = dev.DeviceInformation()?;
                let pairing = info.Pairing()?;
                if pairing.IsPaired()? {
                    return Ok(true);
                }
                let custom = pairing.Custom()?;
                let handler = TypedEventHandler::<
                    DeviceInformationCustomPairing,
                    DevicePairingRequestedEventArgs,
                >::new(|_sender, args| {
                    if let Some(a) = args.as_ref() {
                        let _ = a.Accept();
                    }
                    Ok(())
                });
                let token = custom.PairingRequested(&handler)?;
                let status = custom
                    .PairAsync(DevicePairingKinds::ConfirmOnly)?
                    .get()?
                    .Status()?;
                let _ = custom.RemovePairingRequested(token);
                log::info!("WinRT XM4 pair {label} ({mac}) attempt {attempt}: status={status:?}");
                Ok(matches!(
                    status,
                    DevicePairingResultStatus::Paired | DevicePairingResultStatus::AlreadyPaired
                ))
            })();
            let _ = dev.Close();
            if matches!(result, Ok(true)) {
                return true;
            }
            if let Err(e) = result {
                log::warn!("WinRT XM4 pair {label} ({mac}) attempt {attempt}: {e}");
            }
        }
        false
    }

    /// Auto-pair both WF-1000XM4 LE Audio buds (`_R` first, then `_L`) over WinRT after `4C 00 02`.
    pub fn pair_xm4_le_buds(r_mac: &str, l_mac: &str) -> bool {
        // Give the earbuds a short moment to start AD Flag 0x06 + CSIP RSI advertising.
        thread::sleep(Duration::from_millis(1200));
        let ok_r = pair_single_le_bud(r_mac, "_R");
        if !ok_r {
            return false;
        }
        thread::sleep(Duration::from_millis(700));
        let ok_l = pair_single_le_bud(l_mac, "_L");
        log::info!("WinRT XM4 auto-pair R={r_mac}({ok_r}) L={l_mac}({ok_l})");
        ok_r && ok_l
    }

    pub fn open_bluetooth_settings() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", "ms-settings:bluetooth"])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }

    pub fn restore_le_audio_buds(lea_buds: &[(String, String)]) -> bool {
        let mut pending: Vec<String> = lea_buds.iter()
            .filter(|(_, mac)| bud_connected(mac) != Some(true))
            .map(|(_, mac)| mac.clone()).collect();
        if pending.is_empty() { return !lea_buds.is_empty(); }
        crate::route_log::record(&format!("restore links begin missing={}", pending.len()));
        for attempt in 0..2 {
            if pending.is_empty() {
                break;
            }
            let results: Vec<(String, bool)> = thread::scope(|s| {
                let handles: Vec<_> = pending
                    .iter()
                    .map(|mac| {
                        let mac = mac.clone();
                        s.spawn(move || {
                            init_com_mta();
                            let connected = parse_mac_u64(&mac)
                                .ok()
                                .and_then(|addr| {
                                    BluetoothLEDevice::FromBluetoothAddressAsync(addr).ok()
                                })
                                .and_then(|op| op.get().ok())
                                .map(|dev| {
                                    let _ = dev
                                        .GetGattServicesWithCacheModeAsync(
                                            BluetoothCacheMode::Uncached,
                                        )
                                        .and_then(|o| o.get());
                                    let ok = dev.ConnectionStatus().ok()
                                        == Some(BluetoothConnectionStatus::Connected);
                                    let _ = dev.Close();
                                    ok
                                })
                                .unwrap_or(false);
                            (mac, connected)
                        })
                    })
                    .collect();
                handles
                    .into_iter()
                    .filter_map(|h| h.join().ok())
                    .collect()
            });
            pending = results
                .into_iter()
                .filter_map(|(mac, ok)| (!ok).then_some(mac))
                .collect();
            if !pending.is_empty() && attempt == 0 {
                thread::sleep(Duration::from_millis(500));
            }
        }
        thread::sleep(Duration::from_millis(250));
        crate::route_log::record(&format!("restore links end missing={}", pending.len()));
        pending.is_empty()
    }

    fn single_fd_set(sock: SOCKET) -> FD_SET {
        let mut set = FD_SET {
            fd_count: 1,
            fd_array: [SOCKET(0); 64],
        };
        set.fd_array[0] = sock;
        set
    }
}

pub enum WorkerCmd {
    Action(DeviceAction),
    #[cfg(windows)]
    TrayKeys(sony_ui::Shortcuts, Sender<String>),
    SetNcModeOnly(NcAsmMode),
    Disconnect,
}

pub type SharedEguiCtx = Arc<Mutex<Option<egui::Context>>>;

pub struct WindowsBackend {
    devices: Vec<BluetoothDeviceEntry>,
    refreshing: bool,
    refresh_rx: Option<Receiver<(Vec<BluetoothDeviceEntry>, bool)>>,
    xm4_pair_ready: bool,
    setting_up_xm4: bool,
    show_pairing: bool,
    state: Arc<DeviceState>,
    connecting: bool,
    last_error: Option<String>,
    cmd_tx: Option<Sender<WorkerCmd>>,
    evt_rx: Option<sony_ui::DeviceReceiver>,
    shared_action_tx: Arc<Mutex<Option<Sender<WorkerCmd>>>>,
    shared_egui_ctx: SharedEguiCtx,
    window_cmd_rx: Receiver<WindowCommand>,
    prefs: DesktopPrefs,
    notice_prefs: sony_ui::NoticePrefs,
    in_tray: Arc<AtomicBool>,
    shortcut_errors: (Sender<String>, Receiver<String>),
    #[cfg(windows)]
    tray_icon: Option<tray_icon::TrayIcon>,
    #[cfg(windows)]
    tray_menu: Option<crate::TrayMenuItems>,
    last_tooltip: String,
}

impl WindowsBackend {
    pub fn new(
        shared_action_tx: Arc<Mutex<Option<Sender<WorkerCmd>>>>,
        shared_egui_ctx: SharedEguiCtx,
        window_cmd_rx: Receiver<WindowCommand>,
        start_in_tray: bool,
        in_tray: Arc<AtomicBool>,
        #[cfg(windows)] tray_icon: Option<tray_icon::TrayIcon>,
        #[cfg(windows)] tray_menu: Option<crate::TrayMenuItems>,
    ) -> Self {
        in_tray.store(start_in_tray, Ordering::SeqCst);
        let backend = Self {
            devices: Vec::new(),
            refreshing: false,
            refresh_rx: None,
            #[cfg(windows)]
            xm4_pair_ready: win_bt::xm4_le_buds().len() == 2,
            #[cfg(not(windows))]
            xm4_pair_ready: false,
            setting_up_xm4: false,
            show_pairing: false,
            state: Arc::default(),
            connecting: false,
            last_error: None,
            cmd_tx: None,
            evt_rx: None,
            shared_action_tx,
            shared_egui_ctx,
            window_cmd_rx,
            prefs: prefs::load_prefs(),
            notice_prefs: prefs::load_notice_prefs(),
            in_tray,
            shortcut_errors: mpsc::channel(),
            #[cfg(windows)]
            tray_icon,
            #[cfg(windows)]
            tray_menu,
            last_tooltip: String::new(),
        };
        backend
    }

    fn ui_context(&self) -> Option<egui::Context> {
        self.shared_egui_ctx.lock().ok()?.clone()
    }

    fn set_active_tx(&mut self, tx: Option<Sender<WorkerCmd>>) {
        self.cmd_tx = tx.clone();
        if self.in_tray.load(Ordering::Relaxed) {
            self.sync_tray_keys();
        }
        if let Ok(mut guard) = self.shared_action_tx.lock() {
            *guard = tx;
        }
    }

    fn sync_tray_keys(&self) {
        #[cfg(windows)]
        if let Some(tx) = &self.cmd_tx {
            let keys = if self.in_tray.load(Ordering::Relaxed) {
                self.prefs.shortcuts
            } else {
                Default::default()
            };
            let _ = tx.send(WorkerCmd::TrayKeys(keys, self.shortcut_errors.0.clone()));
        }
    }
}

pub type TrayActionSender = Arc<Mutex<Option<Sender<WorkerCmd>>>>;

pub fn live_self_test(mac: &str) {
    #[cfg(windows)]
    {
        println!("=== LIVE SELF-TEST ON {mac} ===");
        let (transport, label) = match win_bt::connect_smart(mac, "WF-1000XM6", true) {
            Ok(ok) => ok,
            Err(e) => {
                println!("[FAIL] Connect: {e}");
                return;
            }
        };
        println!("[OK] Connected via {label}");

        let mut session = MdrSession::new();
        let drain = |session: &mut MdrSession,
                     transport: &win_bt::WinTransport,
                     initial: Vec<Vec<u8>>,
                     max_ms: u64,
                     verbose: bool|
         -> Result<usize, String> {
            let mut rx_count = 0usize;
            for pkt in initial {
                if verbose {
                    println!("  TX: {:02X?}", pkt);
                }
                transport.send_all(&pkt)?;
            }
            let start = Instant::now();
            let mut last_activity = Instant::now();
            while start.elapsed() < Duration::from_millis(max_ms) {
                match transport.recv_bytes(80)? {
                    Some(bytes) => {
                        rx_count += 1;
                        last_activity = Instant::now();
                        if verbose {
                            println!("  RX: {:02X?}", bytes);
                        }
                        let replies = session.on_bytes_received(&bytes);
                        for pkt in replies {
                            if verbose {
                                println!("  TX: {:02X?}", pkt);
                            }
                            transport.send_all(&pkt)?;
                        }
                    }
                    None => {
                        let retries = session.poll_timeout();
                        for pkt in retries {
                            last_activity = Instant::now();
                            transport.send_all(&pkt)?;
                        }
                        if session.is_idle() && last_activity.elapsed() > Duration::from_millis(400)
                        {
                            break;
                        }
                    }
                }
            }
            Ok(rx_count)
        };

        // 0. Full Handshake & Sync
        let init = session.start_handshake(label);
        if let Err(e) = drain(&mut session, &transport, init, 8000, false) {
            println!("[FAIL] Handshake: {e}");
            return;
        }
        let orig = session.state.clone();
        println!(
            "[1/9] Handshake & Sync: model={} fw={} codec={} proto={:?}",
            orig.model_name, orig.fw_version, orig.audio_codec, orig.protocol
        );
        println!(
            "      Battery: L={:?}% R={:?}% Case={:?}%",
            orig.battery.left.map(|b| b.level),
            orig.battery.right.map(|b| b.level),
            orig.battery.case.map(|b| b.level)
        );
        println!("      BatteryCare: {:?}", orig.battery_care);
        println!("      NcAsm: {:?}", orig.nc_asm);
        println!("      SpeakToChat: {:?}", orig.speak_to_chat);
        println!("      Multipoint: {:?}", orig.multipoint);
        println!("      AutoPowerOff: {:?}", orig.auto_power_off);
        println!("      WearingPause: {}", orig.wearing_pause_enabled);
        println!("      TouchSensor: {:?}", orig.touch_sensor);
        println!("      GeneralSettings: {:?}", orig.general_settings);

        let mut pass_count = 0u32;
        let mut fail_count = 0u32;
        let mut check = |name: &str, ok: bool, detail: String| {
            if ok {
                pass_count += 1;
                println!("[PASS] {name}: {detail}");
            } else {
                fail_count += 1;
                println!("[FAIL] {name}: {detail}");
            }
        };

        // Wait-and-verify helper: sends action, clears optimistic value by re-querying if needed, checks RX
        // Test 2: ANC -> Ambient(18, voice=true, auto=true, High) -> Ambient(8, voice=false, auto=false) -> Off -> Restore
        {
            let pkts = session.apply_action(DeviceAction::SetNcAsm {
                mode: NcAsmMode::NoiseCancelling,
                ambient_level: orig.nc_asm.ambient_level,
                focus_on_voice: false,
                auto_ambient: false,
                auto_ambient_sensitivity: AutoAmbientSensitivity::Standard,
                wind_noise_reduction: false,
            });
            let rx_n = drain(&mut session, &transport, pkts, 2500, true).unwrap_or(0);
            let ok_anc = rx_n > 0 && session.state.nc_asm.mode == NcAsmMode::NoiseCancelling;
            check("2a. ANC 전환", ok_anc, format!("rx={rx_n} mode={:?}", session.state.nc_asm.mode));

            let pkts = session.apply_action(DeviceAction::SetNcAsm {
                mode: NcAsmMode::AmbientSound,
                ambient_level: 18,
                focus_on_voice: true,
                auto_ambient: true,
                auto_ambient_sensitivity: AutoAmbientSensitivity::High,
                wind_noise_reduction: false,
            });
            let _ = drain(&mut session, &transport, pkts, 2500, true);
            let ok_amb = session.state.nc_asm.mode == NcAsmMode::AmbientSound
                && session.state.nc_asm.ambient_level == 18
                && session.state.nc_asm.focus_on_voice
                && session.state.nc_asm.auto_ambient
                && session.state.nc_asm.auto_ambient_sensitivity == AutoAmbientSensitivity::High;
            check(
                "2b. 주변 사운드(강도18+음성집중+자동높음)",
                ok_amb,
                format!(
                    "mode={:?} lvl={} voice={} auto={} sens={:?}",
                    session.state.nc_asm.mode,
                    session.state.nc_asm.ambient_level,
                    session.state.nc_asm.focus_on_voice,
                    session.state.nc_asm.auto_ambient,
                    session.state.nc_asm.auto_ambient_sensitivity
                ),
            );

            let pkts = session.apply_action(DeviceAction::SetNcAsm {
                mode: NcAsmMode::AmbientSound,
                ambient_level: 8,
                focus_on_voice: false,
                auto_ambient: false,
                auto_ambient_sensitivity: AutoAmbientSensitivity::Low,
                wind_noise_reduction: false,
            });
            let _ = drain(&mut session, &transport, pkts, 2500, true);
            let ok_amb2 = session.state.nc_asm.mode == NcAsmMode::AmbientSound
                && session.state.nc_asm.ambient_level == 8
                && !session.state.nc_asm.focus_on_voice
                && !session.state.nc_asm.auto_ambient;
            check(
                "2c. 주변 사운드(강도8+음성집중OFF+자동OFF)",
                ok_amb2,
                format!(
                    "mode={:?} lvl={} voice={} auto={}",
                    session.state.nc_asm.mode,
                    session.state.nc_asm.ambient_level,
                    session.state.nc_asm.focus_on_voice,
                    session.state.nc_asm.auto_ambient
                ),
            );

            // Restore original NCASM
            let pkts = session.apply_action(DeviceAction::SetNcAsm {
                mode: orig.nc_asm.mode,
                ambient_level: orig.nc_asm.ambient_level,
                focus_on_voice: orig.nc_asm.focus_on_voice,
                auto_ambient: orig.nc_asm.auto_ambient,
                auto_ambient_sensitivity: orig.nc_asm.auto_ambient_sensitivity,
                wind_noise_reduction: orig.nc_asm.wind_noise_reduction,
            });
            let _ = drain(&mut session, &transport, pkts, 2500, false);
        }

        // Test 3: Battery Care toggle + restore
        if orig.battery_care.supported {
            let target = !orig.battery_care.enabled;
            let pkts = session.apply_action(DeviceAction::SetBatteryCare { enabled: target });
            let _ = drain(&mut session, &transport, pkts, 2500, true);
            check(
                "3. 배터리 관리(Battery Care) 토글",
                session.state.battery_care.enabled == target,
                format!(
                    "orig={} -> now={} (kind={:?})",
                    orig.battery_care.enabled,
                    session.state.battery_care.enabled,
                    session.state.battery_care.kind
                ),
            );
            // Restore
            let pkts = session.apply_action(DeviceAction::SetBatteryCare {
                enabled: orig.battery_care.enabled,
            });
            let _ = drain(&mut session, &transport, pkts, 2500, false);
        } else {
            check("3. 배터리 관리", false, "not supported".to_string());
        }

        // Test 4: Speak-to-Chat toggle + config + restore
        if orig.speak_to_chat.supported {
            let target = !orig.speak_to_chat.enabled;
            let pkts = session.apply_action(DeviceAction::SetSpeakToChatEnabled(target));
            let _ = drain(&mut session, &transport, pkts, 2500, true);
            let pkts2 = session.apply_action(DeviceAction::SetSpeakToChatConfig {
                sensitivity: SpeakToChatSensitivity::High,
                timeout: SpeakToChatTimeout::Fast,
                voice_focus: orig.speak_to_chat.voice_focus,
            });
            let _ = drain(&mut session, &transport, pkts2, 2500, true);
            check(
                "4. Speak-to-Chat 토글 및 감도/시간 변경",
                session.state.speak_to_chat.enabled == target
                    && session.state.speak_to_chat.sensitivity == SpeakToChatSensitivity::High
                    && session.state.speak_to_chat.timeout == SpeakToChatTimeout::Fast,
                format!("{:?}", session.state.speak_to_chat),
            );
            // Restore
            let pkts = session.apply_action(DeviceAction::SetSpeakToChatConfig {
                sensitivity: orig.speak_to_chat.sensitivity,
                timeout: orig.speak_to_chat.timeout,
                voice_focus: orig.speak_to_chat.voice_focus,
            });
            let _ = drain(&mut session, &transport, pkts, 2000, false);
            let pkts = session.apply_action(DeviceAction::SetSpeakToChatEnabled(
                orig.speak_to_chat.enabled,
            ));
            let _ = drain(&mut session, &transport, pkts, 2000, false);
        }

        // Test 5: Wearing Pause toggle + restore
        if orig.wearing_pause_supported {
            let target = !orig.wearing_pause_enabled;
            let pkts = session.apply_action(DeviceAction::SetWearingPause(target));
            let _ = drain(&mut session, &transport, pkts, 2500, true);
            check(
                "5. 착용 감지(벗으면 일시정지) 토글",
                session.state.wearing_pause_enabled == target,
                format!("orig={} -> now={}", orig.wearing_pause_enabled, session.state.wearing_pause_enabled),
            );
            let pkts = session.apply_action(DeviceAction::SetWearingPause(orig.wearing_pause_enabled));
            let _ = drain(&mut session, &transport, pkts, 2000, false);
        }

        // Test 6: Auto Power Off switch + restore
        if orig.auto_power_off.supported {
            let target = if orig.auto_power_off.current == AutoPowerOffOption::Disable {
                AutoPowerOffOption::WhenRemoved
            } else {
                AutoPowerOffOption::Disable
            };
            let pkts = session.apply_action(DeviceAction::SetAutoPowerOff(target));
            let _ = drain(&mut session, &transport, pkts, 2500, true);
            check(
                "6. 자동 전원 끄기 변경",
                session.state.auto_power_off.current == target,
                format!("orig={:?} -> now={:?}", orig.auto_power_off.current, session.state.auto_power_off.current),
            );
            let pkts = session.apply_action(DeviceAction::SetAutoPowerOff(orig.auto_power_off.current));
            let _ = drain(&mut session, &transport, pkts, 2000, false);
        }

        // Test 7: Touch Sensor Preset change + restore
        if orig.touch_sensor.supported && orig.touch_sensor.presets.len() == 2 {
            let target = vec![TouchPreset::AmbientSoundControl, TouchPreset::PlaybackControl];
            let pkts = session.apply_action(DeviceAction::SetTouchPresets(target.clone()));
            let _ = drain(&mut session, &transport, pkts, 2500, true);
            check(
                "7. 터치 센서 프리셋 변경",
                session.state.touch_sensor.presets == target,
                format!("orig={:?} -> now={:?}", orig.touch_sensor.presets, session.state.touch_sensor.presets),
            );
            let pkts = session.apply_action(DeviceAction::SetTouchPresets(orig.touch_sensor.presets.clone()));
            let _ = drain(&mut session, &transport, pkts, 2000, false);
        }

        // Test 8: General Setting (safe non-disconnecting setting: TWS_ONE_SIDE_USE_NCASM_SETTING)
        if let Some(gs) = orig
            .general_settings
            .iter()
            .find(|g| g.title == "TWS_ONE_SIDE_USE_NCASM_SETTING")
        {
            if let GeneralSettingValue::Bool(orig_val) = gs.value {
                let target = !orig_val;
                let pkts = session.apply_action(DeviceAction::SetGeneralSettingBool {
                    slot: gs.slot,
                    enabled: target,
                });
                let _ = drain(&mut session, &transport, pkts, 2500, true);
                let cur = session
                    .state
                    .general_settings
                    .iter()
                    .find(|g| g.slot == gs.slot)
                    .map(|g| g.value.clone());
                check(
                    "8. 일반 설정(한쪽 착용 ANC) 토글",
                    cur == Some(GeneralSettingValue::Bool(target)),
                    format!("orig={orig_val} -> now={cur:?}"),
                );
                let pkts = session.apply_action(DeviceAction::SetGeneralSettingBool {
                    slot: gs.slot,
                    enabled: orig_val,
                });
                let _ = drain(&mut session, &transport, pkts, 2000, false);
            }
        }

        // Test 9: Refresh Battery
        {
            let pkts = session.apply_action(DeviceAction::RefreshBattery);
            let _ = drain(&mut session, &transport, pkts, 2500, true);
            check(
                "9. 배터리 수동 새로고침",
                session.state.battery.left.is_some()
                    && session.state.battery.right.is_some()
                    && session.state.battery.case.is_some(),
                format!(
                    "L={:?}% R={:?}% Case={:?}%",
                    session.state.battery.left.map(|b| b.level),
                    session.state.battery.right.map(|b| b.level),
                    session.state.battery.case.map(|b| b.level)
                ),
            );
        }

        println!("=== SUMMARY: {pass_count} PASSED, {fail_count} FAILED (All settings restored) ===");
    }
}

pub fn probe_mac(mac: &str, force_ble: bool, switch_target: Option<&str>) {
    #[cfg(windows)]
    {
        println!("Paired devices:");
        for d in win_bt::list_all_devices() {
            println!("  {} | {} | conn={} | ble={}", d.name, d.mac, d.connected, d.is_ble);
        }
        println!("Probing {mac} (force_ble={force_ble})...");
        let (transport, label) = match win_bt::connect_smart(mac, "WF-1000XM6", force_ble) {
            Ok(ok) => ok,
            Err(e) => {
                println!("CONNECT ERR: {e}");
                return;
            }
        };
        println!("CONNECTED via {label}");
        let mut session = MdrSession::new();
        if matches!(transport, win_bt::WinTransport::Rfcomm(_)) {
            session.set_local_bt_mac(win_bt::local_radio_mac());
        }
        let init_pkts = session.start_handshake(label);
        for pkt in init_pkts {
            println!("TX ({}B): {:02X?}", pkt.len(), pkt);
            if let Err(e) = transport.send_all(&pkt) {
                println!("SEND ERR: {e}");
                return;
            }
        }
        let start = Instant::now();
        let mut last_activity = Instant::now();
        while start.elapsed() < Duration::from_secs(20) {
            match transport.recv_bytes(100) {
                Ok(Some(bytes)) => {
                    last_activity = Instant::now();
                    println!("RX ({}B): {:02X?}", bytes.len(), bytes);
                    let replies = session.on_bytes_received(&bytes);
                    for pkt in replies {
                        println!("TX ({}B): {:02X?}", pkt.len(), pkt);
                        if let Err(e) = transport.send_all(&pkt) {
                            println!("SEND ERR: {e}");
                            return;
                        }
                    }
                }
                Ok(None) => {
                    let retries = session.poll_timeout();
                    for pkt in retries {
                        last_activity = Instant::now();
                        println!("TX-RETRY ({}B): {:02X?}", pkt.len(), pkt);
                        let _ = transport.send_all(&pkt);
                    }
                    if session.is_idle() && last_activity.elapsed() > Duration::from_millis(500) {
                        break;
                    }
                }
                Err(e) => {
                    println!("RECV ERR: {e}");
                    return;
                }
            }
        }
        println!("=== SYNCED MULTIPOINT ===\n{:#?}", session.state.multipoint);
        if let Some(target) = switch_target {
            println!("=== TESTING MultipointSwitchPlayback({target}) ===");
            let pkts = session.apply_action(DeviceAction::MultipointSwitchPlayback(target.to_string()));
            for pkt in pkts {
                println!("TX ({}B): {:02X?}", pkt.len(), pkt);
                let _ = transport.send_all(&pkt);
            }
            let sw_start = Instant::now();
            while sw_start.elapsed() < Duration::from_secs(3) {
                match transport.recv_bytes(100) {
                    Ok(Some(bytes)) => {
                        println!("RX ({}B): {:02X?}", bytes.len(), bytes);
                        let replies = session.on_bytes_received(&bytes);
                        for pkt in replies {
                            println!("TX ({}B): {:02X?}", pkt.len(), pkt);
                            let _ = transport.send_all(&pkt);
                        }
                    }
                    Ok(None) => {
                        for pkt in session.poll_timeout() {
                            println!("TX-RETRY ({}B): {:02X?}", pkt.len(), pkt);
                            let _ = transport.send_all(&pkt);
                        }
                    }
                    Err(e) => {
                        println!("RECV ERR: {e}");
                        break;
                    }
                }
            }
            println!("=== POST-SWITCH MULTIPOINT ===\n{:#?}", session.state.multipoint);
        }
    }
}

pub fn send_tray_nc_mode(tx_holder: &TrayActionSender, mode: NcAsmMode) {
    if let Ok(guard) = tx_holder.lock() {
        if let Some(tx) = guard.as_ref() {
            let _ = tx.send(WorkerCmd::SetNcModeOnly(mode));
        }
    }
}

fn format_tray_tooltip(state: &DeviceState) -> String {
    if !state.connected {
        return tr("Sony Light (연결되지 않음)", "Sony Light (Not connected)").to_string();
    }
    let name = if state.model_name.is_empty() {
        "Sony Light"
    } else {
        state.model_name.as_str()
    };
    let mut parts = vec![name.to_string()];
    let mut bat = Vec::new();
    if let Some(s) = state.battery.single {
        if s.is_valid() {
            bat.push(format!("{}%", s.level));
        }
    }
    if let Some(l) = state.battery.left {
        if l.is_valid() {
            bat.push(format!("L {}%", l.level));
        }
    }
    if let Some(r) = state.battery.right {
        if r.is_valid() {
            bat.push(format!("R {}%", r.level));
        }
    }
    if let Some(c) = state.battery.case {
        if c.is_valid() {
            bat.push(format!("{} {}%", tr("케이스", "Case"), c.level));
        }
    }
    if !bat.is_empty() {
        parts.push(bat.join(" "));
    }
    if state.le_audio_bridge {
        parts.push(tr("LE 오디오", "LE Audio").to_string());
    }
    if state.nc_asm.supported {
        let m = match state.nc_asm.mode {
            NcAsmMode::NoiseCancelling => "ANC",
            NcAsmMode::AmbientSound => tr("주변 사운드", "Ambient"),
            NcAsmMode::Off => tr("끄기", "Off"),
        };
        parts.push(m.to_string());
    }
    let mp = &state.multipoint;
    if let Some(active) = mp
        .devices
        .iter()
        .find(|d| d.connected && d.is_playback_device)
    {
        let status = if mp.hardware_locked() {
            tr("재생 잠금", "Locked")
        } else if mp.locked_playback_mac.as_deref() == Some(active.mac.as_str()) {
            tr("잠금 확인 중", "Checking lock")
        } else {
            tr("재생 중", "Playing")
        };
        parts.push(format!("{} {status}", active.name));
    }
    parts.join(" · ")
}

#[cfg(windows)]
fn apply_ble_battery(state: &mut DeviceState, readings: &[(win_bt::BudSide, u8)]) -> bool {
    let mut changed = false;
    for &(side, level) in readings {
        if level > 100 {
            continue;
        }
        let next = Some(BatteryReading {
            level,
            charging: false,
            threshold: None,
        });
        match side {
            win_bt::BudSide::Left if state.battery.left != next => {
                state.battery.left = next;
                changed = true;
            }
            win_bt::BudSide::Right if state.battery.right != next => {
                state.battery.right = next;
                changed = true;
            }
            win_bt::BudSide::Unknown if state.battery.single != next => {
                state.battery.single = next;
                changed = true;
            }
            _ => {}
        }
    }
    changed
}

#[cfg(windows)]
fn open_live_rfcomm_session(
    classic_mac: &str,
    device_name: &str,
) -> Result<(win_bt::RfcommSocket, MdrSession), String> {
    let mut last_err = String::new();
    for attempt in 0..2 {
        let (sock, label) = if attempt == 0 {
            win_bt::RfcommSocket::connect_fast_v2(classic_mac)?
        } else {
            win_bt::RfcommSocket::connect_auto(classic_mac)?
        };
        let mut session = MdrSession::new();
        session.set_persisted_locked_mac(prefs::load_locked_playback_mac(classic_mac));

        let mut init_err = None;
        for pkt in session.start_handshake(label) {
            if let Err(e) = sock.send_all(&pkt) {
                init_err = Some(e);
                break;
            }
        }
        if let Some(e) = init_err {
            last_err = e;
            if attempt == 0 {
                thread::sleep(Duration::from_millis(250));
                continue;
            }
            return Err(last_err);
        }

        let hs_start = Instant::now();
        let mut last_rx = Instant::now();
        let mut recv_err = None;
        while hs_start.elapsed() < Duration::from_millis(5000) {
            match sock.recv_bytes(35) {
                Ok(Some(bytes)) => {
                    last_rx = Instant::now();
                    for pkt in session.on_bytes_received(&bytes) {
                        if let Err(e) = sock.send_all(&pkt) {
                            recv_err = Some(e);
                            break;
                        }
                    }
                    if recv_err.is_some() {
                        break;
                    }
                }
                Ok(None) => {
                    for pkt in session.poll_timeout() {
                        let _ = sock.send_all(&pkt);
                    }
                    if session.state.protocol != ProtocolVersion::Unknown
                        && session.is_idle()
                        && last_rx.elapsed() >= Duration::from_millis(140)
                    {
                        break;
                    }
                }
                Err(e) => {
                    recv_err = Some(e);
                    break;
                }
            }
        }
        if let Some(e) = recv_err {
            last_err = e;
            if attempt == 0 && hs_start.elapsed() < Duration::from_millis(1000) {
                thread::sleep(Duration::from_millis(250));
                continue;
            }
            return Err(last_err);
        }

        if session.state.model_name.is_empty() {
            session.state.model_name = device_name.to_string();
        }
        if session.state.protocol != ProtocolVersion::Unknown {
            prefs::save_le_bridge_cache(
                classic_mac,
                &le_bridge::encode_cached_state(&session.state),
            );
        }
        return Ok((sock, session));
    }
    Err(last_err)
}

#[cfg(windows)]
fn wait_cancelable(cmd_rx: &Receiver<WorkerCmd>, dur: Duration) -> bool {
    let deadline = Instant::now() + dur;
    while Instant::now() < deadline {
        let rem = deadline.saturating_duration_since(Instant::now());
        match cmd_rx.recv_timeout(rem.min(Duration::from_millis(100))) {
            Ok(WorkerCmd::Disconnect) | Err(mpsc::RecvTimeoutError::Disconnected) => return false,
            Ok(_) | Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
    }
    true
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PairState { Unknown, Down, Partial, Both }

#[cfg(windows)]
impl PairState {
    fn from_links(a: Option<bool>, b: Option<bool>) -> Self {
        match (a, b) {
            (Some(false), Some(false)) => Self::Down,
            (Some(true), Some(true)) => Self::Both,
            (Some(true), _) | (_, Some(true)) => Self::Partial,
            _ => Self::Unknown,
        }
    }

    fn disconnect_before_classic(self, endpoint: bool) -> bool {
        match self {
            Self::Down => false,
            Self::Unknown => endpoint,
            Self::Partial | Self::Both => true,
        }
    }

    fn try_le_first(self, endpoint: bool, classic: bool) -> bool {
        // Explicit LC3 request with evidence of an existing LE session.
        // Don't open Classic MDR over a live LE link just to repair its peer.
        !classic && match self {
            Self::Both | Self::Partial => true,
            Self::Down => endpoint,
            Self::Unknown => false,
        }
    }
}

#[cfg(windows)]
fn switch_xm4_to_classic_transport(cmd_rx: &Receiver<WorkerCmd>) -> Result<bool, String> {
    let buds = win_bt::xm4_le_buds();
    let links = win_bt::pair_state(&buds);
    let endpoint = crate::win_audio::has_le_audio_endpoint("WF-1000XM4");
    crate::route_log::record(&format!("classic prepare pair={links:?} le_endpoint={endpoint}"));
    // An orphan endpoint can cause a 20+ second driver timeout. Conversely, an
    // actual LE link must drain before paging Classic even if MMDevice vanished.
    if links.disconnect_before_classic(endpoint) || (links == PairState::Unknown && win_bt::any_bud_connected(&buds)) {
        let res = crate::win_audio::ks_bt_audio_control("WF-1000XM4", true, false);
        log::info!("XM4 Classic switch: KS disconnect LE Audio -> {res:?}");
        let mut drained = false;
        for _ in 0..16 {
            if !wait_cancelable(cmd_rx, Duration::from_millis(150)) {
                return Ok(false);
            }
            let state = win_bt::pair_state(&buds);
            if state == PairState::Down || (buds.len() != 2
                && !crate::win_audio::has_le_audio_endpoint("WF-1000XM4")
                && !win_bt::any_bud_connected(&buds)) {
                drained = true;
                break;
            }
        }
        if !drained {
            crate::route_log::record("classic stopped: LE links did not drain");
            return Err(tr(
                "Windows에서 XM4 LE 연결 해제를 확인하지 못해 일반 연결을 중단했습니다.",
                "Stopped switching to Classic because Windows did not confirm XM4 LE disconnect.",
            ).into());
        }
    }
    if !crate::win_audio::has_classic_audio_endpoint("WF-1000XM4") {
        let res = crate::win_audio::ks_bt_audio_control("WF-1000XM4", false, true);
        log::info!("XM4 Classic switch: KS reconnect Classic -> {res:?}");
        for _ in 0..24 {
            if !wait_cancelable(cmd_rx, Duration::from_millis(200)) {
                return Ok(false);
            }
            if crate::win_audio::has_classic_audio_endpoint("WF-1000XM4") {
                log::info!("XM4 Classic switch: Classic endpoint active");
                break;
            }
        }
    }
    crate::win_audio::disable_bt_headset_endpoints();
    crate::win_audio::preserve_non_bt_comm_capture();
    Ok(true)
}

#[cfg(windows)]
fn prepare_xm4_for_le_audio_win(
    sock: &win_bt::RfcommSocket,
    session: &mut MdrSession,
    cmd_rx: &Receiver<WorkerCmd>,
) -> Result<Option<bool>, String> {
    let actions = sony_mdr_core::v2::xm4_le_prep_actions(&session.state);
    if actions.is_empty() {
        return Ok(Some(false));
    }
    log::info!("XM4 Windows LE Audio prep: {} action(s)", actions.len());
    for action in actions {
        let packets = session.apply_action(action);
        for packet in packets {
            if sock.send_all(&packet).is_err() {
                return Ok(Some(true));
            }
        }
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            match cmd_rx.try_recv() {
                Ok(WorkerCmd::Disconnect) | Err(mpsc::TryRecvError::Disconnected) => {
                    return Ok(None);
                }
                _ => {}
            }
            let replies = match sock.recv_bytes(40) {
                Ok(Some(bytes)) => session.on_bytes_received(&bytes),
                Ok(None) => session.poll_timeout(),
                Err(_) => return Ok(Some(true)),
            };
            for packet in replies {
                if sock.send_all(&packet).is_err() {
                    return Ok(Some(true));
                }
            }
            if session.is_idle() && !session.has_pending_mp_prompt() {
                break;
            }
        }
    }
    Ok(Some(false))
}

#[cfg(windows)]
fn try_fast_xm4_classic_to_le_win(
    mac: &str,
    buds: &[(String, String)],
    cmd_rx: &Receiver<WorkerCmd>,
) -> Option<bool> {
    // Verified live: when both buds are already bonded and Phone holds LE Audio,
    // briefly paging Classic pulls XM4 off Phone LE Audio, then disconnecting Classic ACL
    // makes XM4 advertise LE Audio so Windows grabs both buds in ~3-5s without needing
    // a full Classic MDR handshake. Works both with Classic A2DP enabled (KS) and with
    // Classic A2DP/HFP/AVRCP disabled (direct on-demand RFCOMM ACL pull).
    let started = Instant::now();
    crate::route_log::record("lc3 fast_pull begin");
    let used_ks_classic = match crate::win_audio::ks_bt_audio_control("WF-1000XM4", false, true) {
        Ok(_) => {
            let mut classic_up = false;
            for _ in 0..16 {
                if !wait_cancelable(cmd_rx, Duration::from_millis(300)) {
                    return None;
                }
                if crate::win_audio::has_classic_audio_endpoint("WF-1000XM4") {
                    classic_up = true;
                    break;
                }
            }
            if !classic_up {
                crate::route_log::record(&format!(
                    "lc3 fast_pull classic_timeout ms={}",
                    started.elapsed().as_millis()
                ));
                return Some(false);
            }
            crate::route_log::record(&format!(
                "lc3 fast_pull classic_up ms={}",
                started.elapsed().as_millis()
            ));
            true
        }
        Err(e) => {
            // Classic A2DP endpoint is disabled or absent: page Classic directly on-demand
            // via cached RFCOMM v2 channel so no always-on Classic audio driver is needed.
            crate::route_log::record(&format!(
                "lc3 fast_pull classic_ks_skip ms={} err={e}",
                started.elapsed().as_millis()
            ));
            let pull_res = win_bt::RfcommSocket::pull_classic_acl(mac, 6);
            let acl_up = pull_res.is_ok() || win_bt::is_classic_connected(mac);
            let pull_status = if pull_res.is_ok() { "ok" } else { "err" };
            crate::route_log::record(&format!(
                "lc3 fast_pull rfcomm_acl ms={} sock={pull_status} acl_up={acl_up}",
                started.elapsed().as_millis()
            ));
            if !acl_up {
                return Some(false);
            }
            // Hold briefly (~250ms) so XM4 finishes tearing down both R & L Phone LE links.
            let ok = wait_cancelable(cmd_rx, Duration::from_millis(250));
            drop(pull_res);
            if !ok {
                return None;
            }
            false
        }
    };
    if used_ks_classic {
        if !wait_cancelable(cmd_rx, Duration::from_millis(300)) {
            return None;
        }
        if let Err(e) = crate::win_audio::ks_bt_audio_control("WF-1000XM4", false, false) {
            crate::route_log::record(&format!(
                "lc3 fast_pull classic_disc_err ms={} err={e}",
                started.elapsed().as_millis()
            ));
        }
        for _ in 0..10 {
            if !wait_cancelable(cmd_rx, Duration::from_millis(150)) {
                return None;
            }
            if !crate::win_audio::has_classic_audio_endpoint("WF-1000XM4")
                && !win_bt::is_classic_connected(mac)
            {
                break;
            }
        }
    }
    if win_bt::is_classic_connected(mac) {
        if let Err(e) = win_bt::disconnect_classic_acl(mac) {
            crate::route_log::record(&format!(
                "lc3 fast_pull classic_acl_disc_err ms={} err={e}",
                started.elapsed().as_millis()
            ));
        }
        for _ in 0..10 {
            if !wait_cancelable(cmd_rx, Duration::from_millis(150)) {
                return None;
            }
            if !win_bt::is_classic_connected(mac) {
                break;
            }
        }
    }
    if !wait_cancelable(cmd_rx, Duration::from_millis(250)) {
        return None;
    }
    if let Err(e) = crate::win_audio::ks_bt_audio_control("WF-1000XM4", true, true) {
        crate::route_log::record(&format!(
            "lc3 fast_pull le_ks_err ms={} err={e}",
            started.elapsed().as_millis()
        ));
        return Some(false);
    }
    let mut partial_ticks: u8 = 0;
    let mut restored_once = false;
    for tick in 0..28 {
        if !wait_cancelable(cmd_rx, Duration::from_millis(250)) {
            return None;
        }
        let all = win_bt::are_all_buds_connected(buds);
        if all && crate::win_audio::has_le_audio_endpoint("WF-1000XM4") {
            crate::route_log::record(&format!(
                "lc3 fast_pull ok ms={}",
                started.elapsed().as_millis()
            ));
            return Some(true);
        }
        // Split-brain during fast_pull (e.g. PC grabbed L while Phone's accept-list
        // snatched R back): actively pull the missing bud once instead of sitting idle
        // until the 7s timeout forces a slow classic_mdr fallback.
        if !all && win_bt::any_bud_connected(buds) {
            partial_ticks = partial_ticks.saturating_add(1);
            if partial_ticks >= 6 && !restored_once {
                restored_once = true;
                crate::route_log::record(&format!(
                    "lc3 fast_pull split_brain_restore tick={tick} ms={}",
                    started.elapsed().as_millis()
                ));
                let _ = win_bt::restore_le_audio_buds(buds);
            }
        } else {
            partial_ticks = 0;
        }
    }
    crate::route_log::record(&format!(
        "lc3 fast_pull le_timeout ms={}",
        started.elapsed().as_millis()
    ));
    Some(false)
}

#[cfg(windows)]
fn open_xm4_classic_session_win(
    classic_mac: &str,
    device_name: &str,
    cmd_rx: &Receiver<WorkerCmd>,
) -> Result<Option<(win_bt::RfcommSocket, MdrSession)>, String> {
    for attempt in 0..4 {
        if attempt > 0 && !wait_cancelable(cmd_rx, Duration::from_millis(1900)) {
            return Ok(None);
        }
        let attempt_started = Instant::now();
        match open_live_rfcomm_session(classic_mac, device_name) {
            Ok((sock, s))
                if s.state.protocol != ProtocolVersion::Unknown
                    && s.state.le_audio.is_some()
                    && s.state.battery.has_live_pair() =>
            {
                crate::route_log::record(&format!(
                    "lc3 classic_mdr attempt={attempt} ok ms={} le_audio={:?}",
                    attempt_started.elapsed().as_millis(),
                    s.state.le_audio
                ));
                return Ok(Some((sock, s)));
            }
            Ok((sock, s)) => {
                crate::route_log::record(&format!(
                    "lc3 classic_mdr attempt={attempt} incomplete ms={} proto={:?} le_audio={:?} stereo={}",
                    attempt_started.elapsed().as_millis(),
                    s.state.protocol,
                    s.state.le_audio,
                    s.state.battery.has_live_pair()
                ));
                log::warn!(
                    "XM4 mode handshake {attempt}: proto={:?} le={:?} stereo={}",
                    s.state.protocol,
                    s.state.le_audio,
                    s.state.battery.has_live_pair()
                );
                drop(sock);
            }
            Err(e) => {
                crate::route_log::record(&format!(
                    "lc3 classic_mdr attempt={attempt} err ms={} err={e}",
                    attempt_started.elapsed().as_millis()
                ));
                log::warn!("XM4 mode handshake {attempt} failed: {e}");
            }
        }
    }
    Err(
        tr(
            "양쪽 이어버드를 확인하지 못했습니다. 다른 기기의 연결을 잠시 끊고 다시 시도하세요.",
            "Could not verify both earbuds. Temporarily disconnect other devices and retry.",
        )
            .to_string(),
    )
}

#[cfg(windows)]
fn ensure_xm4_le_prepped_win(
    classic_mac: &str,
    device_name: &str,
    mut sock: win_bt::RfcommSocket,
    mut session: MdrSession,
    cmd_rx: &Receiver<WorkerCmd>,
) -> Result<Option<(win_bt::RfcommSocket, MdrSession)>, String> {
    match prepare_xm4_for_le_audio_win(&sock, &mut session, cmd_rx)? {
        None => Ok(None),
        Some(true) => {
            log::info!("XM4 rebooted Classic after Windows LE Audio prep; reconnecting RFCOMM");
            drop(sock);
            if !wait_cancelable(cmd_rx, Duration::from_millis(3800)) {
                return Ok(None);
            }
            let Some(reopened) =
                open_xm4_classic_session_win(classic_mac, device_name, cmd_rx)?
            else {
                return Ok(None);
            };
            sock = reopened.0;
            session = reopened.1;
            Ok(Some((sock, session)))
        }
        Some(false) => Ok(Some((sock, session))),
    }
}

#[cfg(windows)]
fn start_xm4_le_pairing_win(
    sock: &win_bt::RfcommSocket,
    mut session: MdrSession,
    cmd_rx: &Receiver<WorkerCmd>,
    reason: &str,
) -> Result<Option<()>, String> {
    let started = Instant::now();
    crate::route_log::record(&format!("lc3 pairing_mode begin reason={reason}"));
    let packets = session.apply_action(DeviceAction::StartLeAudioPairing);
    if session.state.le_audio_pending != Some(true) {
        crate::route_log::record(&format!(
            "lc3 pairing_mode end reason={reason} ms={} result=unavailable",
            started.elapsed().as_millis()
        ));
        return Err(tr(
            "이어버드에서 LE 오디오 페어링 모드를 시작할 수 없습니다.",
            "Cannot start LE Audio pairing mode on earbuds.",
        ).into());
    }
    for packet in packets {
        sock.send_all(&packet)?;
    }
    let start = Instant::now();
    let mut confirmed_at: Option<Instant> = None;
    while start.elapsed() < Duration::from_secs(12) {
        match cmd_rx.try_recv() {
            Ok(WorkerCmd::Disconnect) | Err(mpsc::TryRecvError::Disconnected) => {
                crate::route_log::record(&format!(
                    "lc3 pairing_mode end reason={reason} ms={} result=canceled",
                    started.elapsed().as_millis()
                ));
                return Ok(None);
            }
            _ => {}
        }
        let replies = match sock.recv_bytes(40) {
            Ok(Some(bytes)) => session.on_bytes_received(&bytes),
            Ok(None) => session.poll_timeout(),
            // Expected Classic RFCOMM disconnect ~1s after 4D 00 00.
            Err(_) => {
                crate::route_log::record(&format!(
                    "lc3 pairing_mode end reason={reason} ms={} result=rfcomm_drop",
                    started.elapsed().as_millis()
                ));
                return Ok(Some(()));
            }
        };
        for packet in replies {
            if sock.send_all(&packet).is_err() {
                crate::route_log::record(&format!(
                    "lc3 pairing_mode end reason={reason} ms={} result=write_closed",
                    started.elapsed().as_millis()
                ));
                return Ok(Some(()));
            }
        }
        if session.state.le_audio_pending.is_none() && !session.state.le_audio_failed {
            let done_at = *confirmed_at.get_or_insert_with(Instant::now);
            if done_at.elapsed() >= Duration::from_secs(3) {
                crate::route_log::record(&format!(
                    "lc3 pairing_mode end reason={reason} ms={} result=confirmed_wait_done",
                    started.elapsed().as_millis()
                ));
                return Ok(Some(()));
            }
        }
    }
    if confirmed_at.is_some() {
        crate::route_log::record(&format!(
            "lc3 pairing_mode end reason={reason} ms={} result=confirmed_timeout",
            started.elapsed().as_millis()
        ));
        return Ok(Some(()));
    }
    crate::route_log::record(&format!(
        "lc3 pairing_mode end reason={reason} ms={} result=failed",
        started.elapsed().as_millis()
    ));
    Err(tr(
        "이어버드가 LE 오디오 페어링 모드로 전환되지 않았습니다.",
        "Earbuds did not enter LE Audio pairing mode.",
    ).into())
}

#[cfg(windows)]
fn set_xm4_mode_on_session_win(
    sock: &win_bt::RfcommSocket,
    mut session: MdrSession,
    le: bool,
    cmd_rx: &Receiver<WorkerCmd>,
) -> Result<Option<bool>, String> {
    log::info!("XM4 Windows mode {:?} -> {le}", session.state.le_audio);
    if session.state.le_audio == Some(le) {
        return Ok(Some(false));
    }
    if !session.state.le_audio_changeable {
        return Err(tr(
            "LE 오디오 설정을 확인하지 못했습니다. 양쪽 이어버드를 착용해 주세요.",
            "Could not verify LE Audio setting. Please wear both earbuds.",
        ).into());
    }
    let packets = session.apply_action(DeviceAction::SetLeAudio(le));
    if session.state.le_audio_pending != Some(le) {
        return Err(tr(
            "이어버드에서 LE 오디오 변경을 시작할 수 없습니다.",
            "Cannot start LE Audio mode change on earbuds.",
        ).into());
    }
    for packet in packets {
        sock.send_all(&packet)?;
    }
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(12) {
        match cmd_rx.try_recv() {
            Ok(WorkerCmd::Disconnect) | Err(mpsc::TryRecvError::Disconnected) => return Ok(None),
            _ => {}
        }
        let replies = match sock.recv_bytes(40) {
            Ok(Some(bytes)) => session.on_bytes_received(&bytes),
            Ok(None) => session.poll_timeout(),
            Err(_) => {
                // Expected: XM4 closes RFCOMM while switching LE Audio mode.
                return Ok(Some(true));
            }
        };
        for packet in replies {
            if sock.send_all(&packet).is_err() {
                return Ok(Some(true));
            }
        }
        if session.state.le_audio_pending.is_none() {
            if session.state.le_audio == Some(le) && !session.state.le_audio_failed {
                return Ok(Some(false));
            }
            return Err(tr("LE 오디오 설정 변경이 거부되었습니다.", "LE Audio setting change was rejected.").into());
        }
    }
    Err(tr("LE 오디오 설정 변경 응답 시간이 초과되었습니다.", "Timed out waiting for LE Audio setting change.").into())
}

/// Toggle XM4 firmware LE Audio mode (`48 0C`) and handle confirmation alerts.
/// Returns `Ok(true)` if the headset disconnected after the write and needs reboot wait,
/// `Ok(false)` if already in the desired mode or confirmed inline, or `Err(msg)`.
#[cfg(windows)]
fn set_xm4_mode_win(
    classic_mac: &str,
    device_name: &str,
    le: bool,
    cmd_rx: &Receiver<WorkerCmd>,
) -> Result<Option<bool>, String> {
    let Some((sock, session)) =
        open_xm4_classic_session_win(classic_mac, device_name, cmd_rx)?
    else {
        return Ok(None);
    };
    let (sock, session) = if le {
        match ensure_xm4_le_prepped_win(classic_mac, device_name, sock, session, cmd_rx)? {
            Some(pair) => pair,
            None => return Ok(None),
        }
    } else {
        (sock, session)
    };
    set_xm4_mode_on_session_win(&sock, session, le, cmd_rx)
}

#[cfg(windows)]
fn sync_live_state_view(session_state: &DeviceState, display_name: &str, target: &mut DeviceState) {
    let mut next = session_state.clone();
    if next.model_name.is_empty() {
        next.model_name = display_name.to_string();
    }
    next.connected = true;
    next.le_audio_bridge = true;
    next.le_audio_live = true;
    next.le_audio_syncing = false;
    next.le_audio = Some(true);
    next.le_audio_supported = true;
    next.le_audio_changeable = true;
    next.le_audio_pending = None;
    next.le_audio_failed = false;
    next.status_message = tr("LE 오디오 실시간 제어 중", "LE Audio live control").to_string();
    *target = next;
}

#[cfg(windows)]
fn execute_le_bridge_burst(
    classic_mac: &str,
    device_name: &str,
    batch: &[DeviceAction],
    state: &mut DeviceState,
) -> Result<bool, String> {
    let (sock, mut session) = open_live_rfcomm_session(classic_mac, device_name)?;
    let transport = win_bt::WinTransport::Rfcomm(sock);

    let mut exited_le_audio = false;
    for act in batch {
        if matches!(act, DeviceAction::RefreshBattery) {
            continue;
        }
        let exits = le_bridge::action_exits_le_audio(act);
        let pkts = session.apply_action(act.clone());
        for pkt in pkts {
            transport.send_all(&pkt)?;
        }
        let act_timeout = if exits {
            Duration::from_millis(3200)
        } else {
            Duration::from_millis(2000)
        };
        let act_start = Instant::now();
        let mut act_rx = Instant::now();
        while act_start.elapsed() < act_timeout {
            match transport.recv_bytes(35) {
                Ok(Some(bytes)) => {
                    act_rx = Instant::now();
                    let replies = session.on_bytes_received(&bytes);
                    for pkt in replies {
                        if let Err(e) = transport.send_all(&pkt) {
                            if exits {
                                exited_le_audio = true;
                                break;
                            }
                            return Err(e);
                        }
                    }
                    if exited_le_audio {
                        break;
                    }
                }
                Ok(None) => {
                    for pkt in session.poll_timeout() {
                        let _ = transport.send_all(&pkt);
                    }
                    if !exits && session.is_idle() && act_rx.elapsed() >= Duration::from_millis(150)
                    {
                        break;
                    }
                }
                Err(_) if exits => {
                    // Expected: switching to Classic Audio / PowerOff reboots & drops RFCOMM.
                    exited_le_audio = true;
                    break;
                }
                Err(e) => return Err(e),
            }
        }
        if exits {
            exited_le_audio = true;
            break;
        }
    }

    // Merge confirmed device state back while keeping model/LE bridge metadata clean.
    if session.state.protocol != ProtocolVersion::Unknown {
        let mut confirmed = session.state.clone();
        if confirmed.model_name.is_empty() {
            confirmed.model_name = device_name.to_string();
        }
        prefs::save_le_bridge_cache(classic_mac, &le_bridge::encode_cached_state(&confirmed));
        *state = confirmed;
    }

    drop(transport);
    Ok(exited_le_audio)
}

#[cfg(windows)]
fn run_le_audio_bridge_session(
    target: win_bt::LeBridgeTarget,
    device_name: String,
    cmd_rx: Receiver<WorkerCmd>,
    mut evt_tx: sony_ui::DeviceSender,
) {
    log::info!(
        "Entering LE Audio Bridge mode for {} (classic={}, classic_up={}, buds={})",
        device_name,
        target.classic_mac,
        target.classic_already_connected,
        target.lea_buds.len()
    );

    if !win_bt::any_bud_connected(&target.lea_buds)
        || !crate::win_audio::has_le_audio_endpoint(&device_name) {
        evt_tx.disconnect(Some(tr(
            "LE 오디오 출력 장치를 확인하지 못했습니다.",
            "Could not find the LE Audio output device.",
        ).into()));
        return;
    }
    let mut monitor: Option<win_bt::BleLeAudioMonitor> = None;
    let mut live_conn: Option<(win_bt::RfcommSocket, MdrSession)> = None;
    let mut display_name = device_name.clone();
    let mut state = le_bridge::default_xm4_le_bridge_state(&display_name, "");
    if let Some(cached) = prefs::load_le_bridge_cache(&target.classic_mac) {
        le_bridge::decode_cached_state(&cached, &mut state);
    }
    state.connected = true;
    state.le_audio_bridge = true;
    state.le_audio_live = false;
    state.le_audio_syncing = false;
    state.le_audio = Some(true);
    state.le_audio_supported = true;
    state.le_audio_changeable = true;
    state.le_audio_pending = None;
    state.le_audio_failed = false;

    // Zero-drop auto-attach when coexistence (Classic + LE Audio) is already active.
    if target.classic_already_connected && win_bt::are_all_buds_connected(&target.lea_buds) {
        if let Ok((sock, sess)) = open_live_rfcomm_session(&target.classic_mac, &display_name) {
            if !sess.state.model_name.is_empty() {
                display_name = sess.state.model_name.clone();
            }
            // Attaching MDR control must not move audio from another output.
            sync_live_state_view(&sess.state, &display_name, &mut state);
            live_conn = Some((sock, sess));
        }
    }

    if live_conn.is_none() {
        let mon = win_bt::BleLeAudioMonitor::open(&target.lea_buds);
        if !mon.model_name.is_empty() {
            display_name = mon.model_name.clone();
            state.model_name = display_name.clone();
        }
        if !mon.fw_version.is_empty() {
            state.fw_version = mon.fw_version.clone();
        }
        state.audio_codec = "LC3 (LE Audio)".to_string();
        let initial = mon.poll_battery_events();
        apply_ble_battery(&mut state, &initial);
        monitor = Some(mon);
    }
    evt_tx.publish(&state);

    let mut hotkeys = crate::hotkeys::TrayKeys::default();
    let mut pending_batch: Vec<DeviceAction> = Vec::new();
    let mut deferred = std::collections::VecDeque::new();
    let mut run_burst_now = false;
    let mut last_liveness = Instant::now();
    let mut last_battery_poll = Instant::now();
    let mut missed_liveness: u8 = 0;

    loop {
        if last_liveness.elapsed() >= Duration::from_secs(2) {
            last_liveness = Instant::now();
            // A live RFCOMM control socket says nothing about LE playback.
            let connected = match &monitor {
                Some(mon) => mon.any_connected(),
                None => win_bt::any_bud_connected(&target.lea_buds),
            };
            let has_ep = crate::win_audio::has_le_audio_endpoint(&device_name);
            if connected && has_ep {
                missed_liveness = 0;
                if last_battery_poll.elapsed() >= Duration::from_secs(60) {
                    last_battery_poll = Instant::now();
                    if let Some(mon) = &monitor {
                        let fresh = mon.refresh_battery();
                        if apply_ble_battery(&mut state, &fresh) {
                            evt_tx.publish(&state);
                        }
                    }
                }
            } else {
                missed_liveness += 1;
                if missed_liveness >= 2 {
                    crate::route_log::record(&format!(
                        "bridge lost le_link={connected} endpoint={has_ep} mdr={}",
                        live_conn.is_some()
                    ));
                    evt_tx.disconnect(None);
                    return;
                }
            }
        }
        if let Some((sock, session)) = live_conn.as_mut() {
            let mut lost_control = false;
            let mut exit_after_send = false;
            while let Some(cmd) = cmd_rx
                .try_recv()
                .ok()
                .or_else(|| hotkeys.next(&state))
            {
                match cmd {
                    WorkerCmd::TrayKeys(keys, errors) => hotkeys.configure(keys, errors),
                    WorkerCmd::Disconnect => {
                        drop(live_conn);
                        evt_tx.disconnect(None);
                        return;
                    }
                    WorkerCmd::SetNcModeOnly(mode) => {
                        let nc = session.state.nc_asm.clone();
                        let level = if mode == NcAsmMode::AmbientSound && nc.ambient_level == 0 {
                            12
                        } else {
                            nc.ambient_level
                        };
                        let act = DeviceAction::SetNcAsm {
                            mode,
                            ambient_level: level,
                            focus_on_voice: nc.focus_on_voice,
                            auto_ambient: nc.auto_ambient,
                            auto_ambient_sensitivity: nc.auto_ambient_sensitivity,
                            wind_noise_reduction: nc.wind_noise_reduction,
                        };
                        let pkts = session.apply_action(act);
                        sync_live_state_view(&session.state, &display_name, &mut state);
                        evt_tx.publish(&state);
                        for pkt in pkts {
                            if sock.send_all(&pkt).is_err() {
                                lost_control = true;
                                break;
                            }
                        }
                    }
                    WorkerCmd::Action(act) => {
                        let exits = le_bridge::action_exits_le_audio(&act);
                        let pkts = session.apply_action(act);
                        sync_live_state_view(&session.state, &display_name, &mut state);
                        evt_tx.publish(&state);
                        for pkt in pkts {
                            if let Err(e) = sock.send_all(&pkt) {
                                if exits {
                                    exit_after_send = true;
                                } else {
                                    log::warn!("LE Audio live send error: {e}");
                                    lost_control = true;
                                }
                                break;
                            }
                        }
                        if exits {
                            exit_after_send = true;
                            break;
                        }
                    }
                }
            }

            if exit_after_send {
                let drain = Instant::now();
                while drain.elapsed() < Duration::from_millis(2500) {
                    match sock.recv_bytes(40) {
                        Ok(Some(bytes)) => {
                            for p in session.on_bytes_received(&bytes) {
                                if sock.send_all(&p).is_err() {
                                    break;
                                }
                            }
                        }
                        Ok(None) => {
                            for p in session.poll_timeout() {
                                let _ = sock.send_all(&p);
                            }
                        }
                        Err(_) => break,
                    }
                }
                drop(live_conn);
                evt_tx.disconnect(None);
                return;
            }

            if !lost_control {
                match sock.recv_bytes(25) {
                    Ok(Some(bytes)) => {
                        let replies = session.on_bytes_received(&bytes);
                        for pkt in replies {
                            if sock.send_all(&pkt).is_err() {
                                lost_control = true;
                                break;
                            }
                        }
                        if session.state.protocol != ProtocolVersion::Unknown {
                            prefs::save_le_bridge_cache(
                                &target.classic_mac,
                                &le_bridge::encode_cached_state(&session.state),
                            );
                        }
                        sync_live_state_view(&session.state, &display_name, &mut state);
                        evt_tx.publish(&state);
                    }
                    Ok(None) => {
                        for pkt in session.poll_timeout() {
                            if sock.send_all(&pkt).is_err() {
                                lost_control = true;
                                break;
                            }
                        }
                    }
                    Err(e) => {
                        log::info!("LE Audio live RFCOMM dropped: {e}");
                        lost_control = true;
                    }
                }
            }

            if lost_control {
                let cached_snapshot = live_conn
                    .take()
                    .map(|(_, s)| s.state)
                    .filter(|s| s.protocol != ProtocolVersion::Unknown);
                if let Some(snap) = cached_snapshot {
                    prefs::save_le_bridge_cache(
                        &target.classic_mac,
                        &le_bridge::encode_cached_state(&snap),
                    );
                }
                // Another host may have taken control. Leave both transports and
                // the default output alone, just as the regular MDR worker does.
                crate::route_log::record("bridge control lost: yield without reconnect");
                evt_tx.disconnect(None);
                return;
            }
            continue;
        }

        // Passive LE Audio Bridge mode (`live_conn` is `None`).
        while let Some(cmd) = deferred.pop_front()
            .or_else(|| cmd_rx.try_recv().ok())
            .or_else(|| hotkeys.next(&state))
        {
            match cmd {
                WorkerCmd::TrayKeys(keys, errors) => hotkeys.configure(keys, errors),
                WorkerCmd::Disconnect => {
                    evt_tx.disconnect(None);
                    return;
                }
                WorkerCmd::SetNcModeOnly(mode) => {
                    let nc = state.nc_asm.clone();
                    let level = if mode == NcAsmMode::AmbientSound && nc.ambient_level == 0 {
                        12
                    } else {
                        nc.ambient_level
                    };
                    let act = DeviceAction::SetNcAsm {
                        mode,
                        ambient_level: level,
                        focus_on_voice: nc.focus_on_voice,
                        auto_ambient: nc.auto_ambient,
                        auto_ambient_sensitivity: nc.auto_ambient_sensitivity,
                        wind_noise_reduction: nc.wind_noise_reduction,
                    };
                    le_bridge::apply_optimistic(&mut state, &act);
                    le_bridge::coalesce_action(&mut pending_batch, act);
                    run_burst_now = true;
                    evt_tx.publish(&state);
                }
                WorkerCmd::Action(DeviceAction::RefreshBattery) => {
                    // Zero-interruption instant BLE Battery Service (180F) read.
                    if let Some(mon) = &monitor {
                        let fresh = mon.refresh_battery();
                        if apply_ble_battery(&mut state, &fresh) {
                            evt_tx.publish(&state);
                        }
                    }
                }
                WorkerCmd::Action(act) => {
                    let immediate = le_bridge::action_is_immediate(&act);
                    le_bridge::apply_optimistic(&mut state, &act);
                    le_bridge::coalesce_action(&mut pending_batch, act);
                    if immediate {
                        run_burst_now = true;
                    }
                    evt_tx.publish(&state);
                }
            }
        }

        if let Some(mon) = &monitor {
            let updates = mon.poll_battery_events();
            if !updates.is_empty() && apply_ble_battery(&mut state, &updates) {
                evt_tx.publish(&state);
            }
        }

        if run_burst_now {
            let batch = std::mem::take(&mut pending_batch);
            run_burst_now = false;
            let intends_exit = batch.iter().any(le_bridge::action_exits_le_audio);

            state.le_audio_syncing = true;
            state.status_message = tr("설정 적용 중...", "Applying settings...").to_string();
            evt_tx.publish(&state);

            // Release passive BLE GATT sessions before opening Classic RFCOMM.
            drop(monitor.take());

            let burst_res =
                execute_le_bridge_burst(&target.classic_mac, &display_name, &batch, &mut state);

            if intends_exit && burst_res.is_ok() {
                log::info!("LE Audio Bridge: exited LE Audio as requested");
                evt_tx.disconnect(None);
                return;
            }

            // Restore only after completing our own settings transaction.
            // A failed burst may be a handoff; it is not authority to page the buds.
            if let Err(error) = burst_res {
                crate::route_log::record("bridge transaction failed: yield without reconnect");
                evt_tx.disconnect(Some(if is_ko() {
                    format!("LE 오디오 설정 적용 실패: {error}")
                } else {
                    format!("Failed to apply LE Audio settings: {error}")
                }));
                return;
            }
            // A disconnect may have arrived while RFCOMM was blocking. Keep
            // intervening settings commands in order rather than consuming them.
            loop {
                match cmd_rx.try_recv() {
                    Ok(WorkerCmd::Disconnect) | Err(mpsc::TryRecvError::Disconnected) => {
                        evt_tx.disconnect(None);
                        return;
                    }
                    Err(mpsc::TryRecvError::Empty) => break,
                    Ok(cmd) => deferred.push_back(cmd),
                }
            }
            if !win_bt::are_all_buds_connected(&target.lea_buds) {
                crate::route_log::record("bridge restore after settings");
                win_bt::restore_le_audio_buds(&target.lea_buds);
            }
            let new_mon = win_bt::BleLeAudioMonitor::open(&target.lea_buds);
            if !new_mon.any_connected() || !crate::win_audio::has_le_audio_endpoint(&device_name) {
                evt_tx.disconnect(Some(tr(
                    "설정을 적용했지만 Windows LE 오디오 출력을 확인하지 못했습니다.",
                    "Settings applied, but Windows LE Audio output was not confirmed.",
                ).into()));
                return;
            }
            let fresh_bat = new_mon.poll_battery_events();
            monitor = Some(new_mon);

            state.connected = true;
            state.le_audio_bridge = true;
            state.le_audio_live = false;
            state.le_audio_syncing = false;
            state.audio_codec = "LC3 (LE Audio)".to_string();
            state.le_audio = Some(true);
            state.le_audio_supported = true;
            state.le_audio_changeable = true;
            state.le_audio_pending = None;
            state.le_audio_failed = false;
            state.status_message = tr("LE 오디오 제어 모드", "LE Audio control mode").to_string();
            apply_ble_battery(&mut state, &fresh_bat);
            evt_tx.publish(&state);

            last_liveness = Instant::now();
            missed_liveness = 0;
            continue;
        }

        thread::sleep(Duration::from_millis(25));
    }
}

// When the phone owns MDR, A2DP on Windows can remain fully usable.
// Do not keep claiming the control socket or display stale earbud settings.
#[cfg(windows)]
fn audio_standby(
    monitor: Option<crate::win_codec::Monitor>,
    name: &str,
    commands: Receiver<WorkerCmd>,
    mut events: sony_ui::DeviceSender,
    error: Option<String>,
) {
    let Some(mut monitor) = monitor else {
        events.disconnect(error);
        return;
    };
    let mut state = DeviceState {
        connected: true,
        model_name: name.to_string(),
        audio_only: true,
        ..Default::default()
    };
    monitor.resync();
    monitor.refresh(&mut state);
    if state.audio_codec.is_empty() {
        events.disconnect(error);
        return;
    }
    events.publish(&state);
    loop {
        match commands.recv_timeout(Duration::from_millis(750)) {
            Ok(WorkerCmd::Disconnect) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            _ => {}
        }
        if monitor.refresh(&mut state) {
            if state.audio_codec.is_empty() { break; }
            events.publish(&state);
        }
    }
    events.disconnect(None);
}

impl WindowsBackend {
    // The Windows driver can report and switch codecs without touching Sony MDR.
    #[cfg(windows)]
    fn observe_music(&mut self) {
        if self.evt_rx.is_some() || self.connecting || self.state.connected {
            return;
        }
        let mut candidates: Vec<_> = self.devices.iter().filter(|d| d.connected).cloned().collect();
        if candidates.is_empty() {return;}
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (events, receiver) = sony_ui::DeviceSender::channel(self.ui_context());
        let events = events.with_suppressed(self.in_tray.clone());
        self.cmd_tx = Some(cmd_tx);
        self.evt_rx = Some(receiver);
        thread::spawn(move || {
            win_bt::init_com_mta();
            // An active render endpoint need not be the user's chosen output.
            if let Some((model, _)) = crate::win_codec::default_render() {
                let default = win_bt::normalize_sony_name(&model);
                candidates.sort_by_key(|d| !win_bt::normalize_sony_name(&d.name).eq_ignore_ascii_case(&default));
            }
            for dev in candidates {
                if let Some(monitor) = crate::win_codec::Monitor::new(&dev.mac, &dev.name) {
                    if monitor.available() {
                        audio_standby(Some(monitor), &dev.name, cmd_rx, events, None);
                        return;
                    }
                }
            }
            events.disconnect(None);
        });
    }

    fn start_connection(&mut self, device: BluetoothDeviceEntry, route: sony_ui::AudioRoute) {
        log::info!(
            "Windows start_connection: name={:?} mac={} is_ble={} route={:?} xm4_pair_ready={}",
            device.name,
            device.mac,
            device.is_ble,
            route,
            self.xm4_pair_ready
        );
        self.disconnect();
        let is_xm4 = win_bt::normalize_sony_name(&device.name).eq_ignore_ascii_case("WF-1000XM4");
        self.setting_up_xm4 = is_xm4
            && (route == sony_ui::AudioRoute::LePairing
                || (route == sony_ui::AudioRoute::Lc3 && self.xm4_needs_pairing()));
        self.connecting = true;
        self.last_error = None;

        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCmd>();
        let (evt_tx, evt_rx) = sony_ui::DeviceSender::channel(self.ui_context());
        let mut evt_tx = evt_tx.with_suppressed(self.in_tray.clone());
        self.set_active_tx(Some(cmd_tx));
        self.evt_rx = Some(evt_rx);

        thread::spawn(move || {
            #[cfg(windows)]
            {
                win_bt::init_com_mta();
                let mac = device.mac;
                let name = device.name;
                let prefer_ble = device.is_ble && route == sony_ui::AudioRoute::Auto;
                crate::route_log::record(&format!("requested route={route:?} xm4={}",
                    win_bt::normalize_sony_name(&name).eq_ignore_ascii_case("WF-1000XM4")));
                let mut route = route;
                if route == sony_ui::AudioRoute::DisableLe
                    && win_bt::normalize_sony_name(&name).eq_ignore_ascii_case("WF-1000XM4")
                {
                    if let outcome @ (Ok(false) | Err(_)) = switch_xm4_to_classic_transport(&cmd_rx) {
                        evt_tx.disconnect(outcome.err());
                        return;
                    }
                    let needs_wait = match set_xm4_mode_win(&mac, &name, false, &cmd_rx) {
                        Ok(Some(v)) => v,
                        Ok(None) => {
                            evt_tx.disconnect(None);
                            return;
                        }
                        Err(e) => {
                            evt_tx.disconnect(Some(e));
                            return;
                        }
                    };
                    if needs_wait && !wait_cancelable(&cmd_rx, Duration::from_millis(9000)) {
                        evt_tx.disconnect(None);
                        return;
                    }
                    let mut verified = false;
                    for attempt in 0..3 {
                        if attempt > 0 && !wait_cancelable(&cmd_rx, Duration::from_secs(2)) {
                            evt_tx.disconnect(None);
                            return;
                        }
                        if let Ok((sock, s)) = open_live_rfcomm_session(&mac, &name) {
                            let ok = s.state.le_audio == Some(false)
                                && s.state.battery.has_live_pair();
                            drop(sock);
                            if ok {
                                verified = true;
                                break;
                            }
                        }
                    }
                    if !verified {
                        evt_tx.disconnect(Some(
                            tr(
                                "양쪽의 일반 연결을 확인하지 못했습니다. 다른 기기의 XM4 연결을 잠시 끊어 주세요.",
                                "Could not verify Classic connection on both earbuds. Temporarily disconnect XM4 from other devices.",
                            )
                                .into(),
                        ));
                        return;
                    }
                    route = sony_ui::AudioRoute::Classic;
                }
                if route == sony_ui::AudioRoute::LePairing
                    && win_bt::normalize_sony_name(&name).eq_ignore_ascii_case("WF-1000XM4")
                {
                    if let outcome @ (Ok(false) | Err(_)) = switch_xm4_to_classic_transport(&cmd_rx) {
                        evt_tx.disconnect(outcome.err());
                        return;
                    }
                    let (sock, session) =
                        match open_xm4_classic_session_win(&mac, &name, &cmd_rx) {
                            Ok(Some(v)) => v,
                            Ok(None) => {
                                evt_tx.disconnect(None);
                                return;
                            }
                            Err(e) => {
                                evt_tx.disconnect(Some(e));
                                return;
                            }
                        };
                    let (sock, session) =
                        match ensure_xm4_le_prepped_win(&mac, &name, sock, session, &cmd_rx) {
                            Ok(Some(v)) => v,
                            Ok(None) => {
                                evt_tx.disconnect(None);
                                return;
                            }
                            Err(e) => {
                                evt_tx.disconnect(Some(e));
                                return;
                            }
                        };
                    let res = start_xm4_le_pairing_win(&sock, session, &cmd_rx, "explicit_le_pairing");
                    drop(sock);
                    match res {
                        Ok(Some(())) | Ok(None) => evt_tx.disconnect(None),
                        Err(e) => evt_tx.disconnect(Some(e)),
                    }
                    return;
                }
                if route == sony_ui::AudioRoute::Lc3 {
                    let mut buds = win_bt::xm4_le_buds();
                    let links = win_bt::pair_state(&buds);
                    let has_ep = crate::win_audio::has_le_audio_endpoint("WF-1000XM4");
                    let classic_audio = crate::win_audio::has_classic_audio_endpoint("WF-1000XM4");
                    let le_first = links.try_le_first(has_ep, classic_audio);
                    crate::route_log::record(&format!(
                        "lc3 pair={links:?} endpoint={has_ep} classic_audio={classic_audio} direct={le_first}"
                    ));
                    if !(links == PairState::Both && has_ep) && !le_first {
                        if links == PairState::Down && !has_ep && !classic_audio && buds.len() == 2 {
                            match try_fast_xm4_classic_to_le_win(&mac, &buds, &cmd_rx) {
                                None => {
                                    evt_tx.disconnect(None);
                                    return;
                                }
                                Some(true) => {
                                    if let Err(e) = crate::win_audio::restore_le_audio_default_endpoint("WF-1000XM4") {
                                        crate::route_log::record("lc3 fast_pull select default failed");
                                        evt_tx.disconnect(Some(e));
                                        return;
                                    }
                                    crate::route_log::record("lc3 selected both links and active endpoint");
                                    let target = win_bt::LeBridgeTarget {
                                        classic_mac: mac,
                                        classic_already_connected: false,
                                        lea_buds: buds,
                                    };
                                    run_le_audio_bridge_session(target, name, cmd_rx, evt_tx);
                                    return;
                                }
                                Some(false) => {}
                            }
                        }
                        // Open Classic MDR to verify live R/L LE MACs, disable DSEE/Multipoint,
                        // and either enable LE Audio or enter LE Audio pairing + auto-pair.
                        let mdr_started = Instant::now();
                        crate::route_log::record("lc3 classic_mdr begin");
                        let (sock, session) =
                            match open_xm4_classic_session_win(&mac, &name, &cmd_rx) {
                                Ok(Some(v)) => v,
                                Ok(None) => {
                                    crate::route_log::record(&format!(
                                        "lc3 classic_mdr canceled ms={}",
                                        mdr_started.elapsed().as_millis()
                                    ));
                                    evt_tx.disconnect(None);
                                    return;
                                }
                                Err(e) => {
                                    crate::route_log::record(&format!(
                                        "lc3 classic_mdr failed ms={} err={e}",
                                        mdr_started.elapsed().as_millis()
                                    ));
                                    evt_tx.disconnect(Some(e));
                                    return;
                                }
                            };
                        let live_macs = session.state.xm4_le_macs.clone();
                        let needs_pair = match &live_macs {
                            Some((r_mac, l_mac)) => !win_bt::xm4_buds_match_macs(&buds, r_mac, l_mac),
                            None => buds.len() != 2,
                        };
                        crate::route_log::record(&format!(
                            "lc3 classic_mdr end ms={} le_audio={:?} needs_pair={needs_pair}",
                            mdr_started.elapsed().as_millis(),
                            session.state.le_audio
                        ));
                        log::info!(
                            "XM4 Lc3 handshake: le_audio={:?} live_macs={:?} needs_pair={needs_pair}",
                            session.state.le_audio,
                            live_macs
                        );
                        let (sock, session) =
                            match ensure_xm4_le_prepped_win(&mac, &name, sock, session, &cmd_rx) {
                                Ok(Some(v)) => v,
                                Ok(None) => {
                                    evt_tx.disconnect(None);
                                    return;
                                }
                                Err(e) => {
                                    evt_tx.disconnect(Some(e));
                                    return;
                                }
                            };
                        if needs_pair {
                            let pair_res = start_xm4_le_pairing_win(&sock, session, &cmd_rx, "setup_missing_bond");
                            drop(sock);
                            match pair_res {
                                Ok(Some(())) => {}
                                Ok(None) => {
                                    evt_tx.disconnect(None);
                                    return;
                                }
                                Err(e) => {
                                    evt_tx.disconnect(Some(e));
                                    return;
                                }
                            }
                            let auto_paired = live_macs
                                .as_ref()
                                .is_some_and(|(r_mac, l_mac)| win_bt::pair_xm4_le_buds(r_mac, l_mac));
                            if !auto_paired {
                                // Leave XM4 in LE pairing mode and let UI show the Bluetooth settings guide.
                                evt_tx.disconnect(None);
                                return;
                            }
                            buds = win_bt::xm4_le_buds();
                            if let Some((r_mac, l_mac)) = &live_macs {
                                buds.retain(|(_, m)| {
                                    m.eq_ignore_ascii_case(r_mac) || m.eq_ignore_ascii_case(l_mac)
                                });
                            }
                            if buds.len() != 2 {
                                evt_tx.disconnect(None);
                                return;
                            }
                        } else {
                            if let Some((r_mac, l_mac)) = &live_macs {
                                buds.retain(|(_, m)| {
                                    m.eq_ignore_ascii_case(r_mac) || m.eq_ignore_ascii_case(l_mac)
                                });
                            }
                            let needs_wait =
                                match set_xm4_mode_on_session_win(&sock, session, true, &cmd_rx) {
                                    Ok(Some(v)) => v,
                                    Ok(None) => {
                                        evt_tx.disconnect(None);
                                        return;
                                    }
                                    Err(e) => {
                                        evt_tx.disconnect(Some(e));
                                        return;
                                    }
                                };
                            drop(sock);
                            if needs_wait && !wait_cancelable(&cmd_rx, Duration::from_millis(3300)) {
                                evt_tx.disconnect(None);
                                return;
                            }
                        }
                    }
                    if crate::win_audio::has_classic_audio_endpoint("WF-1000XM4") {
                        let ks_res =
                            crate::win_audio::ks_bt_audio_control("WF-1000XM4", false, false);
                        log::info!("XM4 Lc3 KS disconnect Classic -> {ks_res:?}");
                        // Classic A2DP can flip active right after KS returns ok while paging settles;
                        // wait briefly (300ms) then force ACL disconnect if the link is still up.
                        for _ in 0..2 {
                            if !wait_cancelable(&cmd_rx, Duration::from_millis(150)) {
                                evt_tx.disconnect(None);
                                return;
                            }
                            if !crate::win_audio::has_classic_audio_endpoint("WF-1000XM4")
                                && !win_bt::is_classic_connected(&mac)
                            {
                                break;
                            }
                        }
                    }
                    if win_bt::is_classic_connected(&mac) {
                        let res = win_bt::disconnect_classic_acl(&mac);
                        log::info!("XM4 Lc3 disconnect_classic_acl({mac}) -> {res:?}");
                        for _ in 0..10 {
                            if !wait_cancelable(&cmd_rx, Duration::from_millis(150)) {
                                evt_tx.disconnect(None);
                                return;
                            }
                            if !win_bt::is_classic_connected(&mac) {
                                break;
                            }
                        }
                        if !wait_cancelable(&cmd_rx, Duration::from_millis(250)) {
                            evt_tx.disconnect(None);
                            return;
                        }
                    }
                    // KS controls the render endpoint. If it already appears
                    // active, repair missing radios directly, never page it again.
                    let mut retry_ks = false;
                    if crate::win_audio::has_le_audio_endpoint("WF-1000XM4") {
                        if !win_bt::are_all_buds_connected(&buds) {
                            win_bt::restore_le_audio_buds(&buds);
                        }
                    } else {
                        let ks_le =
                            crate::win_audio::ks_bt_audio_control("WF-1000XM4", true, true);
                        log::info!("XM4 Lc3 KS reconnect LE Audio -> {ks_le:?}");
                        retry_ks = ks_le.is_ok();
                        if ks_le.is_err() {
                            if !wait_cancelable(&cmd_rx, Duration::from_millis(25)) {
                                evt_tx.disconnect(None);
                                return;
                            }
                            let restored = win_bt::restore_le_audio_buds(&buds);
                            log::info!("XM4 Lc3 restore_le_audio_buds fallback -> {restored}");
                        }
                    }
                    for tick in 0..48 {
                        if !wait_cancelable(&cmd_rx, Duration::from_millis(250)) {
                            evt_tx.disconnect(None);
                            return;
                        }
                        if tick == 12 {
                            if win_bt::is_classic_connected(&mac) {
                                let _ = win_bt::disconnect_classic_acl(&mac);
                                thread::sleep(Duration::from_millis(250));
                            }
                            if !win_bt::are_all_buds_connected(&buds) {
                                if retry_ks && !crate::win_audio::has_le_audio_endpoint("WF-1000XM4") {
                                    let _ = crate::win_audio::ks_bt_audio_control("WF-1000XM4", true, true);
                                }
                                let restored = win_bt::restore_le_audio_buds(&buds);
                                log::info!("XM4 Lc3 tick 12 restore_le_audio_buds -> {restored}");
                            }
                        }
                        if buds.len() == 2 && win_bt::are_all_buds_connected(&buds)
                            && crate::win_audio::has_le_audio_endpoint("WF-1000XM4")
                        {
                            if let Err(e) = crate::win_audio::restore_le_audio_default_endpoint("WF-1000XM4") {
                                crate::route_log::record("lc3 select default failed");
                                evt_tx.disconnect(Some(e));
                                return;
                            }
                            crate::route_log::record("lc3 selected both links and active endpoint");
                            let target = win_bt::LeBridgeTarget {
                                classic_mac: mac, classic_already_connected: false, lea_buds: buds,
                            };
                            run_le_audio_bridge_session(target, name, cmd_rx, evt_tx);
                            return;
                        }
                    }
                    let links = win_bt::pair_state(&buds);
                    let endpoint = crate::win_audio::has_le_audio_endpoint("WF-1000XM4");
                    crate::route_log::record(&format!("lc3 failed pair={links:?} endpoint={endpoint}"));
                    let message = match (links, endpoint) {
                        (PairState::Both, false) => tr(
                            "양쪽 이어버드는 연결됐지만 Windows가 LE 오디오 출력을 만들지 못했습니다.",
                            "Both earbuds connected, but Windows did not create an LE Audio output.",
                        ),
                        (PairState::Down, true) => tr(
                            "Windows에 XM4 출력만 남아 있고 양쪽 이어버드가 연결되지 않았습니다.",
                            "Only the Windows XM4 output remains; both earbuds are disconnected.",
                        ),
                        (PairState::Partial, _) => tr(
                            "한쪽 이어버드만 연결됐습니다. 양쪽 착용 상태를 확인해 주세요.",
                            "Only one earbud is connected. Check that both earbuds are worn.",
                        ),
                        _ => tr(
                            "양쪽 LE 오디오 연결을 확인하지 못했습니다. 블루투스 설정에서 연결해 주세요.",
                            "Could not confirm both LE Audio links. Please connect in Bluetooth settings.",
                        ),
                    };
                    evt_tx.disconnect(Some(message.into()));
                    return;
                }
                if route == sony_ui::AudioRoute::Classic
                    && win_bt::normalize_sony_name(&name).eq_ignore_ascii_case("WF-1000XM4")
                {
                    if let outcome @ (Ok(false) | Err(_)) = switch_xm4_to_classic_transport(&cmd_rx) {
                        evt_tx.disconnect(outcome.err());
                        return;
                    }
                }
                let mut codec = crate::win_codec::Monitor::new(&mac, &name);
                let control_error = 'control: {
                    let (mut transport, mut label) = {
                        let bridge = if route == sony_ui::AudioRoute::Classic {
                            None
                        } else {
                            win_bt::find_le_audio_bridge_target(&mac, &name)
                        };
                        if let Some(bridge_target) = bridge {
                            // Check once whether a native Sony BLE MDR service (5B833E20) exists;
                            // if absent (e.g. WF-1000XM4 v2.1.0), enter LE Audio Bridge / live dual-link mode.
                            let native_ble = bridge_target
                                .lea_buds
                                .iter()
                                .find_map(|(_, bmac)| win_bt::BleTransport::connect(bmac).ok());
                            if let Some(ble) = native_ble {
                                (win_bt::WinTransport::Ble(ble), "Windows BLE GATT")
                            } else {
                                run_le_audio_bridge_session(bridge_target, name, cmd_rx, evt_tx);
                                return;
                            }
                        } else {
                            match win_bt::connect_smart(&mac, &name, prefer_ble) {
                                Ok(ok) => ok,
                                Err(e) => {
                                    break 'control Some(e);
                                }
                            }
                        }
                    };

                    let mut session = MdrSession::new();
                    log::info!("Connected to {name} via {label}");
                    session.set_persisted_locked_mac(prefs::load_locked_playback_mac(&mac));
                    if matches!(transport, win_bt::WinTransport::Rfcomm(_)) {
                        session.set_local_bt_mac(win_bt::local_radio_mac());
                    }
                    let mut tried_ble_fallback = matches!(transport, win_bt::WinTransport::Ble(_));
                    let mut last_failover: Option<Instant> = None;
                    let init_pkts = session.start_handshake(label);
                    session.set_secondary_ble(transport.is_secondary(&mac));
                    if session.state.model_name.is_empty() {
                        session.state.model_name = name.clone();
                    }
                    evt_tx.publish(&session.state);

                    for pkt in init_pkts {
                        if let Err(e) = transport.send_all(&pkt) {
                            break 'control Some(e);
                        }
                    }

                    let mut hotkeys = crate::hotkeys::TrayKeys::default();
                    let mut cached_snapshot = false;
                    let mut recovery_count = 0;
                    let mut retried_rfcomm_handshake = false;
                    let mut classic_output = (route == sony_ui::AudioRoute::Classic).then(Instant::now);
                    let mut attempts = 0;
                    loop {
                        if codec.as_mut().is_some_and(|c| c.refresh(&mut session.state)) {
                            evt_tx.publish(&session.state);
                        }
                        if classic_output.is_some_and(|due| Instant::now() >= due) {
                            attempts += 1;
                            match crate::win_audio::select_endpoint("WF-1000XM4", false) {
                                Ok(ep) => {
                                    log::info!("XM4 Classic select_endpoint ok: {ep} (attempts={attempts})");
                                    classic_output = None;
                                }
                                Err(e) if attempts >= 30 => {
                                    log::warn!("XM4 Classic select_endpoint gave up: {e}");
                                    break 'control Some(e);
                                }
                                Err(_) => classic_output = Some(Instant::now() + Duration::from_millis(400)),
                            }
                        }
                        while let Some(cmd) = cmd_rx.try_recv().ok().or_else(|| hotkeys.next(&session.state)) {
                            match cmd {
                                WorkerCmd::TrayKeys(keys, errors) => hotkeys.configure(keys, errors),
                                WorkerCmd::Disconnect => {
                                    evt_tx.disconnect(None);
                                    return;
                                }
                                WorkerCmd::Action(act) => {
                                    let should_persist_lock = matches!(
                                        act,
                                        DeviceAction::SetLockedPlaybackDevice(_)
                                            | DeviceAction::MultipointSwitchPlayback(_)
                                    );
                                    let pkts = session.apply_action(act);
                                    if should_persist_lock {
                                        prefs::save_locked_playback_mac(
                                            &mac,
                                            session.state.multipoint.locked_playback_mac.as_deref(),
                                        );
                                    }
                                    evt_tx.publish(&session.state);
                                    for pkt in pkts {
                                        if let Err(e) = transport.send_all(&pkt) {
                                            break 'control Some(e);
                                        }
                                    }
                                }
                                WorkerCmd::SetNcModeOnly(mode) => {
                                    let nc = session.state.nc_asm.clone();
                                    let level = if mode == NcAsmMode::AmbientSound && nc.ambient_level == 0 {
                                        12
                                    } else {
                                        nc.ambient_level
                                    };
                                    let pkts = session.apply_action(DeviceAction::SetNcAsm {
                                        mode,
                                        ambient_level: level,
                                        focus_on_voice: nc.focus_on_voice,
                                        auto_ambient: nc.auto_ambient,
                                        auto_ambient_sensitivity: nc.auto_ambient_sensitivity,
                                        wind_noise_reduction: nc.wind_noise_reduction,
                                    });
                                    evt_tx.publish(&session.state);
                                    for pkt in pkts {
                                        if let Err(e) = transport.send_all(&pkt) {
                                            break 'control Some(e);
                                        }
                                    }
                                }
                            }
                        }

                        if session.needs_primary_control()
                            && matches!(transport, win_bt::WinTransport::Ble(_))
                        {
                            match win_bt::BleTransport::connect(&mac) {
                                Ok(primary) => {
                                    log::info!("XM6: renewed primary GATT for device control");
                                    transport = win_bt::WinTransport::Ble(primary);
                                    let packets = session.rebind_xm6(false);
                                    evt_tx.publish(&session.state);
                                    for packet in packets {
                                        if let Err(e) = transport.send_all(&packet) {
                                            break 'control Some(e);
                                        }
                                    }
                                }
                                Err(e)
                                    if session.state.multipoint.route_control
                                        == RouteControl::Checking =>
                                {
                                    log::warn!("XM6: primary control unavailable: {e}");
                                    session.reject_pending_route();
                                    evt_tx.publish(&session.state);
                                }
                                Err(e) => {
                                    break 'control Some(e);
                                }
                            }
                        }

                        // Bound the idle wait before checking user commands again.
                        // BLE write pacing and protocol ACK deadlines stay independent.
                        let received = transport.recv_bytes(25);
                        let prev_le = session.state.le_audio_pending;
                        let prev_control = session.state.multipoint.route_control;
                        let retries = if matches!(received, Ok(None)) {
                            session.poll_timeout()
                        } else {
                            Vec::new()
                        };
                        let received = if matches!(received, Ok(None))
                            && !tried_ble_fallback
                            && session.state.protocol == ProtocolVersion::Unknown
                            && session.link_unresponsive()
                        {
                            Err(tr("블루투스 초기 응답 시간 초과", "Bluetooth initial handshake timed out").to_string())
                        } else {
                            received
                        };
                        match received {
                            Ok(Some(bytes)) => {
                                let prev_lock = session.state.multipoint.locked_playback_mac.clone();
                                let replies = session.on_bytes_received(&bytes);
                                if name.eq_ignore_ascii_case("WF-1000XM4") && label.contains("RFCOMM")
                                    && session.state.audio_codec.starts_with("LC3") {
                                    session.state.audio_codec.clear();
                                }
                                if let Some(codec) = &mut codec {
                                    codec.refresh(&mut session.state);
                                }
                                if session.state.multipoint.locked_playback_mac != prev_lock {
                                    prefs::save_locked_playback_mac(
                                        &mac,
                                        session.state.multipoint.locked_playback_mac.as_deref(),
                                    );
                                }
                                if !cached_snapshot
                                    && session.state.protocol == ProtocolVersion::V2
                                    && session.state.nc_asm.supported
                                    && session.is_idle()
                                {
                                    prefs::save_le_bridge_cache(
                                        &mac,
                                        &le_bridge::encode_cached_state(&session.state),
                                    );
                                    cached_snapshot = true;
                                }
                                evt_tx.publish(&session.state);
                                for pkt in replies {
                                    if let Err(e) = transport.send_all(&pkt) {
                                        break 'control Some(e);
                                    }
                                }
                            }
                            Ok(None) => {
                                if session.link_unresponsive() {
                                    if session.yield_on_control_loss() {
                                        break 'control None;
                                    }
                                    // Only try a sibling during the initial handshake.
                                    let starting_xm6 = session.state.protocol == ProtocolVersion::Unknown
                                        && name.eq_ignore_ascii_case("WF-1000XM6")
                                        && matches!(transport, win_bt::WinTransport::Ble(_));
                                    if starting_xm6
                                        && last_failover
                                            .is_none_or(|t| t.elapsed() >= Duration::from_secs(25))
                                    {
                                        let was_secondary = transport.is_secondary(&mac);
                                        let mut peers =
                                            win_bt::list_ble_devices().into_iter().filter(|d| {
                                                d.connected
                                                    && d.name == name
                                                    && d.mac.eq_ignore_ascii_case(&mac) == was_secondary
                                            });
                                        if let (Some(peer), None) = (peers.next(), peers.next()) {
                                            if let Ok(next) = win_bt::BleTransport::connect(&peer.mac) {
                                                log::info!(
                                                    "XM6: restored GATT, secondary={}",
                                                    !was_secondary
                                                );
                                                last_failover = Some(Instant::now());
                                                transport = win_bt::WinTransport::Ble(next);
                                                for packet in session.rebind_xm6(!was_secondary) {
                                                    if let Err(e) = transport.send_all(&packet) {
                                                        break 'control Some(e);
                                                    }
                                                }
                                                continue;
                                            }
                                        }
                                    }
                                    if !retried_rfcomm_handshake
                                        && session.state.protocol == ProtocolVersion::Unknown
                                        && matches!(transport, win_bt::WinTransport::Rfcomm(_))
                                    {
                                        retried_rfcomm_handshake = true;
                                        drop(transport);
                                        thread::sleep(Duration::from_millis(450));
                                        if let Ok((socket, next_label)) =
                                            win_bt::RfcommSocket::connect_auto(&mac)
                                        {
                                            transport = win_bt::WinTransport::Rfcomm(socket);
                                            label = next_label;
                                            session = MdrSession::new();
                                            session.set_persisted_locked_mac(
                                                prefs::load_locked_playback_mac(&mac),
                                            );
                                            session.set_local_bt_mac(win_bt::local_radio_mac());
                                            let pkts = session.start_handshake(label);
                                            if session.state.model_name.is_empty() {
                                                session.state.model_name = name.clone();
                                            }
                                            evt_tx.publish(&session.state);
                                            for pkt in pkts {
                                                if let Err(e2) = transport.send_all(&pkt) {
                                                    break 'control Some(e2);
                                                }
                                            }
                                            continue;
                                        }
                                    }
                                    break 'control Some(
                                        tr(
                                            "블루투스 응답이 끊어졌습니다. 다시 연결해 주세요.",
                                            "Bluetooth connection timed out. Please reconnect.",
                                        )
                                        .to_string(),
                                    );
                                }
                                if !retries.is_empty()
                                    || session.state.le_audio_pending != prev_le
                                    || session.state.multipoint.route_control != prev_control
                                {
                                    evt_tx.publish(&session.state);
                                }
                                for pkt in retries {
                                    if let Err(e) = transport.send_all(&pkt) {
                                        break 'control Some(e);
                                    }
                                }
                            }
                            Err(e) => {
                                if route == sony_ui::AudioRoute::Classic && classic_output.is_some() && recovery_count < 2 {
                                    recovery_count += 1;
                                    thread::sleep(Duration::from_millis(750));
                                    if let Ok((socket, next_label)) = win_bt::RfcommSocket::connect_fast_v2(&mac) {
                                        transport = win_bt::WinTransport::Rfcomm(socket);
                                        for packet in session.start_handshake(next_label) {
                                            let _ = transport.send_all(&packet);
                                        }
                                        continue;
                                    }
                                }
                                if session.yield_on_control_loss() {
                                    log::info!("MDR closed, waiting for manual takeover: {e}");
                                    break 'control None;
                                }
                                // Taking over RFCOMM from another multipoint host (e.g. phone) or hitting a
                                // wedged idle Classic ACL can let the first socket connect while the headset
                                // never answers PROTO; reset an idle local ACL if needed and reopen once cleanly.
                                if !retried_rfcomm_handshake
                                    && session.state.protocol == ProtocolVersion::Unknown
                                    && matches!(transport, win_bt::WinTransport::Rfcomm(_))
                                {
                                    retried_rfcomm_handshake = true;
                                    drop(transport);
                                    if win_bt::is_classic_connected(&mac)
                                        && !win_bt::is_classic_audio_busy(&mac)
                                        && win_bt::disconnect_classic_acl(&mac).is_ok()
                                    {
                                        log::info!("RFCOMM handshake timed out on idle Classic ACL; resetting local ACL once");
                                        thread::sleep(Duration::from_millis(1000));
                                    } else {
                                        thread::sleep(Duration::from_millis(400));
                                    }
                                    match win_bt::RfcommSocket::connect_auto(&mac) {
                                        Ok((socket, next_label)) => {
                                            transport = win_bt::WinTransport::Rfcomm(socket);
                                            label = next_label;
                                            session = MdrSession::new();
                                            session.set_persisted_locked_mac(
                                                prefs::load_locked_playback_mac(&mac),
                                            );
                                            session.set_local_bt_mac(win_bt::local_radio_mac());
                                            let pkts = session.start_handshake(label);
                                            if session.state.model_name.is_empty() {
                                                session.state.model_name = name.clone();
                                            }
                                            evt_tx.publish(&session.state);
                                            for pkt in pkts {
                                                if let Err(e2) = transport.send_all(&pkt) {
                                                    break 'control Some(e2);
                                                }
                                            }
                                            continue;
                                        }
                                        Err(e2) => {
                                            log::warn!("RFCOMM handshake retry failed: {e2}");
                                            // Keep existing transport slot invalid; fall through to BLE fallback / error.
                                            if !tried_ble_fallback {
                                                tried_ble_fallback = true;
                                                if let Ok(ble_t) = win_bt::try_ble_fallback(&mac, &name) {
                                                    transport = ble_t;
                                                    label = "Windows BLE GATT";
                                                    session = MdrSession::new();
                                                    session.set_persisted_locked_mac(
                                                        prefs::load_locked_playback_mac(&mac),
                                                    );
                                                    let pkts = session.start_handshake(label);
                                                    session.set_secondary_ble(transport.is_secondary(&mac));
                                                    if session.state.model_name.is_empty() {
                                                        session.state.model_name = name.clone();
                                                    }
                                                    evt_tx.publish(&session.state);
                                                    for pkt in pkts {
                                                        if let Err(e3) = transport.send_all(&pkt) {
                                                            break 'control Some(e3);
                                                        }
                                                    }
                                                    continue;
                                                }
                                            }
                                            break 'control Some(e2);
                                        }
                                    }
                                }
                                // If Classic RFCOMM dropped before handshake completed (e.g. WSA 10053 on XM5/XM6 LE Audio),
                                // automatically switch over to WinRT BLE GATT!
                                if !tried_ble_fallback
                                    && session.state.protocol == ProtocolVersion::Unknown
                                {
                                    tried_ble_fallback = true;
                                    if let Ok(ble_t) = win_bt::try_ble_fallback(&mac, &name) {
                                        transport = ble_t;
                                        label = "Windows BLE GATT";
                                        session = MdrSession::new();
                                        session.set_persisted_locked_mac(prefs::load_locked_playback_mac(&mac));
                                        let pkts = session.start_handshake(label);
                                        session.set_secondary_ble(transport.is_secondary(&mac));
                                        if session.state.model_name.is_empty() {
                                            session.state.model_name = name.clone();
                                        }
                                        evt_tx.publish(&session.state);
                                        for pkt in pkts {
                                            if let Err(e2) = transport.send_all(&pkt) {
                                                break 'control Some(e2);
                                            }
                                        }
                                        continue;
                                    }
                                }
                                break 'control Some(e);
                            }
                        }
                    }
                };
                audio_standby(codec, &name, cmd_rx, evt_tx, control_error);
            }
            #[cfg(not(windows))]
            {
                let _ = (device, cmd_rx);
                evt_tx.disconnect(Some(
                    tr("Windows 전용 빌드입니다.", "This build is for Windows only.").to_string(),
                ));
            }
        });
    }
}

impl SonyBackend for WindowsBackend {
    fn refresh_devices(&mut self) {
        if self.refreshing {
            return;
        }
        #[cfg(windows)]
        {
            self.refreshing = true;
            let (tx, rx) = sony_ui::UiSender::channel(self.ui_context());
            let tx = tx.with_suppressed(self.in_tray.clone());
            self.refresh_rx = Some(rx);
            thread::spawn(move || {
                let list = win_bt::list_all_devices();
                let xm4_ready = win_bt::xm4_le_buds().len() == 2;
                let _ = tx.send((list, xm4_ready));
            });
        }
        #[cfg(not(windows))]
        {
            self.devices = Vec::new();
        }
    }

    fn is_refreshing(&self) -> bool {
        self.refreshing
    }

    fn devices(&self) -> &[BluetoothDeviceEntry] {
        &self.devices
    }

    fn connect(&mut self, device: &BluetoothDeviceEntry) {
        self.connect_route(device, sony_ui::AudioRoute::Auto);
    }

    fn connect_route(&mut self, device: &BluetoothDeviceEntry, route: sony_ui::AudioRoute) {
        if route != sony_ui::AudioRoute::Auto
            && sony_ui::normalize_sony_name(&device.name).eq_ignore_ascii_case("WF-1000XM6")
        {
            return;
        }
        self.start_connection(device.clone(), route);
    }

    fn disconnect(&mut self) {
        self.setting_up_xm4 = false;
        self.show_pairing = false;
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(WorkerCmd::Disconnect);
        }
        self.set_active_tx(None);
        self.evt_rx = None;
        self.connecting = false;
        self.state = Arc::default();
    }

    fn send_action(&mut self, action: DeviceAction) {
        if let DeviceAction::SetLeAudio(le) = action {
            if self.state.model_name.eq_ignore_ascii_case("WF-1000XM4") {
                if let Some(device) = self
                    .devices
                    .iter()
                    .find(|d| win_bt::normalize_sony_name(&d.name).eq_ignore_ascii_case("WF-1000XM4"))
                    .cloned()
                {
                    let route = if le {
                        sony_ui::AudioRoute::Lc3
                    } else {
                        sony_ui::AudioRoute::DisableLe
                    };
                    self.connect_route(&device, route);
                    return;
                }
            }
        }
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(WorkerCmd::Action(action));
        }
    }

    fn poll(&mut self) -> bool {
        let mut changed = false;
        while let Ok(msg) = self.shortcut_errors.1.try_recv() {
            self.last_error = Some(msg);
            changed = true;
        }
        if let Some(rx) = &self.refresh_rx {
            if let Ok((list, xm4_ready)) = rx.try_recv() {
                self.devices = list;
                self.xm4_pair_ready = xm4_ready;
                #[cfg(windows)]
                self.observe_music();
                self.refreshing = false;
                self.refresh_rx = None;
                changed = true;
            }
        }
        let event = self.evt_rx.as_ref().and_then(sony_ui::DeviceReceiver::take);
        if let Some(sony_ui::DeviceEvent::Updated(snapshot)) = event {
            if snapshot.le_audio_bridge && snapshot.le_audio == Some(true) {
                self.xm4_pair_ready = true;
                self.setting_up_xm4 = false;
                self.show_pairing = false;
            }
            self.connecting = false;
            self.state = snapshot;
            changed = true;
        } else if let Some(sony_ui::DeviceEvent::Disconnected(err)) = event {
            self.show_pairing = std::mem::take(&mut self.setting_up_xm4) && err.is_none();
            changed = true;
            self.connecting = false;
            self.set_active_tx(None);
            self.evt_rx = None;
            self.state = Arc::default();
            if let Some(msg) = err {
                self.last_error = Some(msg);
            }
        }

        if changed {
            #[cfg(windows)]
            {
                let tip = format_tray_tooltip(&self.state);
                if tip != self.last_tooltip {
                    if let Some(tray) = &self.tray_icon {
                        let _ = tray.set_tooltip(Some(&tip));
                    }
                    self.last_tooltip = tip;
                }
            }
        }

        changed
    }

    fn state(&self) -> &DeviceState {
        &self.state
    }

    fn is_connecting(&self) -> bool {
        self.connecting
    }

    fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    fn clear_error(&mut self) {
        self.last_error = None;
    }

    fn set_egui_ctx(&mut self, ctx: egui::Context) {
        if let Ok(mut guard) = self.shared_egui_ctx.lock() {
            *guard = Some(ctx);
        }
    }

    fn desktop_prefs(&self) -> Option<DesktopPrefs> {
        Some(self.prefs)
    }

    fn notice_prefs(&self) -> sony_ui::NoticePrefs {
        self.notice_prefs
    }

    fn update_notice_prefs(&mut self, next: sony_ui::NoticePrefs) {
        self.notice_prefs = next;
        prefs::save_notice_prefs(next);
    }

    fn update_language_pref(&mut self, pref: LanguagePref) {
        sony_mdr_core::i18n::set_language_pref(pref);
        prefs::save_language_pref(pref);
        #[cfg(windows)]
        {
            if let Some(menu) = &self.tray_menu {
                menu.refresh_labels();
            }
            let tip = format_tray_tooltip(&self.state);
            if let Some(icon) = &self.tray_icon {
                let _ = icon.set_tooltip(Some(&tip));
            }
            self.last_tooltip = tip;
        }
    }

    fn update_desktop_prefs(&mut self, next: DesktopPrefs) {
        match prefs::save_prefs(next) {
            Ok(()) => {
                self.prefs = next;
                if self.in_tray.load(Ordering::Relaxed) {
                    self.sync_tray_keys();
                }
            }
            Err(e) => {
                self.last_error = Some(e);
            }
        }
    }

    fn set_in_tray(&mut self, hidden: bool) {
        if self.in_tray.swap(hidden, Ordering::SeqCst) != hidden {
            self.sync_tray_keys();
        }
    }

    fn is_backgrounded(&self) -> bool {
        self.in_tray.load(Ordering::Relaxed)
    }

    fn hide_window(&self) {
        #[cfg(windows)]
        {
            let in_tray = self.in_tray.clone();
            thread::spawn(move || {
                // Wait briefly so eframe finishes returning EventResult::Wait and enters
                // ControlFlow::Wait before Win32 hides the window.
                thread::sleep(Duration::from_millis(35));
                if !in_tray.load(Ordering::Relaxed) {
                    return;
                }
                use windows::core::PCWSTR;
                use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, ShowWindow, SW_HIDE};
                let title: Vec<u16> = "Sony Light".encode_utf16().chain(std::iter::once(0)).collect();
                unsafe {
                    if let Ok(hwnd) = FindWindowW(PCWSTR::null(), PCWSTR(title.as_ptr())) {
                        if !hwnd.is_invalid() {
                            let _ = ShowWindow(hwnd, SW_HIDE);
                        }
                    }
                }
            });
        }
    }

    fn xm4_needs_pairing(&self) -> bool {
        !self.xm4_pair_ready
    }

    #[cfg(windows)]
    fn xm4_route_issue(&self) -> Option<&'static str> {
        crate::route_log::xm4_issue()
    }

    fn take_xm4_pairing_notice(&mut self) -> bool {
        std::mem::take(&mut self.show_pairing)
    }

    fn open_bluetooth_settings(&self) {
        #[cfg(windows)]
        win_bt::open_bluetooth_settings();
    }

    fn take_window_command(&mut self) -> Option<WindowCommand> {
        self.window_cmd_rx.try_recv().ok()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::win_bt::merge_device_lists;
    use sony_mdr_core::BluetoothDeviceEntry;

    fn dev(name: &str, mac: &str, connected: bool, is_ble: bool) -> BluetoothDeviceEntry {
        BluetoothDeviceEntry {
            name: name.to_string(),
            mac: mac.to_string(),
            connected,
            is_ble,
        }
    }

    #[test]
    fn le_audio_only_buds_collapse_deterministically() {
        let a = merge_device_lists(
            vec![],
            vec![
                dev("WF-1000XM4(LE Audio)_R", "02:00:00:00:01:02", true, true),
                dev("WF-1000XM4(LE Audio)_L", "02:00:00:00:01:01", true, true),
            ],
        );
        let b = merge_device_lists(
            vec![],
            vec![
                dev("WF-1000XM4(LE Audio)_L", "02:00:00:00:01:01", true, true),
                dev("WF-1000XM4(LE Audio)_R", "02:00:00:00:01:02", true, true),
            ],
        );
        assert_eq!(a, b);
        assert_eq!(a.len(), 1);
        assert_eq!(a[0].name, "WF-1000XM4");
        assert_eq!(a[0].mac, "02:00:00:00:01:01");
        assert!(a[0].connected);
        assert!(a[0].is_ble);
    }

    #[test]
    fn xm4_le_audio_connected_selects_classic_mac_with_ble_bridge_flag() {
        let list = merge_device_lists(
            vec![dev("WF-1000XM4", "02:00:00:00:01:00", false, false)],
            vec![
                dev("WF-1000XM4(LE Audio)_L", "02:00:00:00:01:01", true, true),
                dev("WF-1000XM4(LE Audio)_R", "02:00:00:00:01:02", true, true),
            ],
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].mac, "02:00:00:00:01:00");
        assert!(list[0].connected);
        assert!(list[0].is_ble);
    }

    #[test]
    fn xm6_ble_connected_marks_primary_entry_connected_ble() {
        let list = merge_device_lists(
            vec![dev("WF-1000XM6", "02:00:00:00:02:00", false, false)],
            vec![dev("WF-1000XM6", "02:00:00:00:02:01", true, true)],
        );
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].mac, "02:00:00:00:02:00");
        assert!(list[0].connected);
        assert!(list[0].is_ble);
    }
}

#[cfg(all(test, windows))]
mod route_tests {
    use super::PairState::*;

    #[test]
    fn stale_endpoint_does_not_request_another_disconnect() {
        assert!(!Down.disconnect_before_classic(true));
        assert!(Both.disconnect_before_classic(false));
        assert!(Partial.disconnect_before_classic(true));
        assert!(Unknown.disconnect_before_classic(true));
    }

    #[test]
    fn known_pair_prefers_direct_le_repair_when_classic_is_idle() {
        assert!(Down.try_le_first(true,false));
        assert!(Partial.try_le_first(false,false));
        assert!(Both.try_le_first(false,false));
        assert!(!Down.try_le_first(false,false));
        assert!(!Unknown.try_le_first(true,false));
        assert!(!Down.try_le_first(true,true));
    }

    #[test]
    fn unknown_link_is_not_a_confirmed_disconnect() {
        use super::PairState;
        assert_eq!(PairState::from_links(None, Some(false)), Unknown);
        assert_eq!(PairState::from_links(Some(false), Some(false)), Down);
        assert_eq!(PairState::from_links(Some(true), Some(false)), Partial);
        assert_eq!(PairState::from_links(Some(true), Some(true)), Both);
    }
}
