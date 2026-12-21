use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::time::{Duration, Instant};

use sony_mdr_core::*;
use windows::core::GUID;
use windows::Devices::Bluetooth::GenericAttributeProfile::{
    GattCharacteristic, GattCharacteristicProperties,
    GattClientCharacteristicConfigurationDescriptorValue, GattCommunicationStatus,
    GattDeviceService, GattSession, GattValueChangedEventArgs, GattWriteOption,
};
use windows::Devices::Bluetooth::{
    BluetoothAdapter, BluetoothCacheMode, BluetoothConnectionStatus, BluetoothDevice,
    BluetoothLEDevice,
};
use windows::Foundation::TypedEventHandler;
use windows::Storage::Streams::DataWriter;
use windows::Win32::Devices::Bluetooth::{
    BluetoothFindFirstRadio, BluetoothFindRadioClose, BLUETOOTH_FIND_RADIO_PARAMS,
};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Networking::WinSock::{
    closesocket, connect, ioctlsocket, recv, select, send, setsockopt, shutdown, socket,
    WSAStartup, FD_SET, FIONBIO, INVALID_SOCKET, SD_BOTH, SOCKET, SOCKET_ERROR, SOCK_STREAM,
    TIMEVAL, WSADATA,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};

const ADDR_CLASSIC: u64 = 0x88C9E8E78F92;
const ADDR_L: u64 = 0xC4DE7AFABC66;
const ADDR_R: u64 = 0xCF13323C8CFA;
const UUID_SONY_IAP: &str = "5B833E06-6BC7-4802-8E9A-723CECA4BD8F";
const IOCTL_BTH_DISCONNECT_DEVICE: u32 = 0x0041000C;

const AF_BTH: i32 = 32;
const BTHPROTO_RFCOMM: i32 = 3;
const SOL_RFCOMM: i32 = 0x03;
const SO_BTH_AUTHENTICATE: i32 = 0x80000001u32 as i32;
const SO_BTH_ENCRYPT: i32 = 0x00000002;
const WSAEWOULDBLOCK: i32 = 10035;
const WSAEINPROGRESS: i32 = 10036;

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

#[repr(C, packed)]
struct SockAddrBth {
    address_family: u16,
    bt_addr: u64,
    service_class_id: GUID,
    port: u32,
}

fn parse_guid(uuid: &str) -> GUID {
    let clean: String = uuid.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    let d1 = u32::from_str_radix(&clean[0..8], 16).unwrap();
    let d2 = u16::from_str_radix(&clean[8..12], 16).unwrap();
    let d3 = u16::from_str_radix(&clean[12..16], 16).unwrap();
    let mut d4 = [0u8; 8];
    for i in 0..8 {
        d4[i] = u8::from_str_radix(&clean[16 + i * 2..18 + i * 2], 16).unwrap();
    }
    GUID::from_values(d1, d2, d3, d4)
}

fn fd_set(sock: SOCKET) -> FD_SET {
    let mut s = FD_SET {
        fd_count: 1,
        fd_array: [SOCKET(0); 64],
    };
    s.fd_array[0] = sock;
    s
}

struct Sock(SOCKET);
impl Sock {
    fn connect(addr_u64: u64, uuid: Option<&str>, port: u32) -> Result<Self, String> {
        unsafe {
            let mut data: WSADATA = zeroed();
            WSAStartup(0x0202, &mut data);
            let sock = socket(AF_BTH, SOCK_STREAM, BTHPROTO_RFCOMM).map_err(|e| e.to_string())?;
            if sock == INVALID_SOCKET {
                return Err("invalid sock".into());
            }
            let mut nb: u32 = 1;
            ioctlsocket(sock, FIONBIO, &mut nb);
            let en: u32 = 1;
            let _ = setsockopt(
                sock,
                SOL_RFCOMM,
                SO_BTH_AUTHENTICATE,
                Some(std::slice::from_raw_parts(&en as *const u32 as *const u8, 4)),
            );
            let _ = setsockopt(
                sock,
                SOL_RFCOMM,
                SO_BTH_ENCRYPT,
                Some(std::slice::from_raw_parts(&en as *const u32 as *const u8, 4)),
            );
            let sa = SockAddrBth {
                address_family: AF_BTH as u16,
                bt_addr: addr_u64,
                service_class_id: uuid.map(parse_guid).unwrap_or_else(GUID::zeroed),
                port,
            };
            let ret = connect(
                sock,
                &sa as *const SockAddrBth as *const _,
                size_of::<SockAddrBth>() as i32,
            );
            if ret == SOCKET_ERROR {
                let err = windows::Win32::Networking::WinSock::WSAGetLastError().0;
                if err != WSAEWOULDBLOCK && err != WSAEINPROGRESS {
                    let _ = closesocket(sock);
                    return Err(format!("WSA {err}"));
                }
                let mut wf = fd_set(sock);
                let mut ef = fd_set(sock);
                let tv = TIMEVAL {
                    tv_sec: 5,
                    tv_usec: 0,
                };
                if select(0, None, Some(&mut wf), Some(&mut ef), Some(&tv)) <= 0 || ef.fd_count > 0 {
                    let _ = closesocket(sock);
                    return Err("timeout/refused".into());
                }
            }
            Ok(Self(sock))
        }
    }

    fn connect_fast() -> Result<(Self, &'static str), String> {
        match Self::connect(ADDR_CLASSIC, None, 9) {
            Ok(s) => Ok((s, "ch9")),
            Err(e9) => Self::connect(ADDR_CLASSIC, Some(SERVICE_UUID_V2), 0)
                .map(|s| (s, "uuid"))
                .map_err(|eu| format!("ch9={e9} / uuid={eu}")),
        }
    }

    fn send_all(&self, data: &[u8]) -> Result<(), String> {
        let mut off = 0;
        while off < data.len() {
            let n = unsafe { send(self.0, &data[off..], Default::default()) };
            if n > 0 {
                off += n as usize;
            } else {
                return Err("send err".into());
            }
        }
        Ok(())
    }

    fn recv_ms(&self, ms: i32) -> Result<Option<Vec<u8>>, String> {
        unsafe {
            let mut rf = fd_set(self.0);
            let tv = TIMEVAL {
                tv_sec: ms / 1000,
                tv_usec: (ms % 1000) * 1000,
            };
            let sel = select(0, Some(&mut rf), None, None, Some(&tv));
            if sel == 0 {
                return Ok(None);
            }
            if sel < 0 {
                return Err("select err".into());
            }
            let mut buf = [0u8; 2048];
            let n = recv(self.0, &mut buf, Default::default());
            if n > 0 {
                Ok(Some(buf[..n as usize].to_vec()))
            } else {
                Err("eof".into())
            }
        }
    }
}

impl Drop for Sock {
    fn drop(&mut self) {
        unsafe {
            let _ = shutdown(self.0, SD_BOTH);
            let _ = closesocket(self.0);
        }
    }
}

fn conn_state() -> (bool, bool, bool) {
    let c = BluetoothDevice::FromBluetoothAddressAsync(ADDR_CLASSIC)
        .and_then(|o| o.get())
        .map(|d| {
            let ok = d.ConnectionStatus().ok() == Some(BluetoothConnectionStatus::Connected);
            let _ = d.Close();
            ok
        })
        .unwrap_or(false);
    let l = BluetoothLEDevice::FromBluetoothAddressAsync(ADDR_L)
        .and_then(|o| o.get())
        .map(|d| {
            let ok = d.ConnectionStatus().ok() == Some(BluetoothConnectionStatus::Connected);
            let _ = d.Close();
            ok
        })
        .unwrap_or(false);
    let r = BluetoothLEDevice::FromBluetoothAddressAsync(ADDR_R)
        .and_then(|o| o.get())
        .map(|d| {
            let ok = d.ConnectionStatus().ok() == Some(BluetoothConnectionStatus::Connected);
            let _ = d.Close();
            ok
        })
        .unwrap_or(false);
    (c, l, r)
}

fn local_bt_addr() -> u64 {
    BluetoothAdapter::GetDefaultAsync()
        .ok()
        .and_then(|o| o.get().ok())
        .and_then(|a| a.BluetoothAddress().ok())
        .unwrap_or(0x440FB4F82472)
}

fn host_be_bytes() -> [u8; 6] {
    let host = local_bt_addr();
    [
        ((host >> 40) & 0xFF) as u8,
        ((host >> 32) & 0xFF) as u8,
        ((host >> 24) & 0xFF) as u8,
        ((host >> 16) & 0xFF) as u8,
        ((host >> 8) & 0xFF) as u8,
        (host & 0xFF) as u8,
    ]
}

fn disconnect_classic_ioctl() -> Result<(), String> {
    unsafe {
        let params = BLUETOOTH_FIND_RADIO_PARAMS {
            dwSize: size_of::<BLUETOOTH_FIND_RADIO_PARAMS>() as u32,
        };
        let mut h_radio = HANDLE::default();
        let h_find = BluetoothFindFirstRadio(&params, &mut h_radio)
            .map_err(|e| format!("BluetoothFindFirstRadio: {e}"))?;
        let mut bytes_ret: u32 = 0;
        let ok = DeviceIoControl(
            h_radio,
            IOCTL_BTH_DISCONNECT_DEVICE,
            &ADDR_CLASSIC as *const u64 as *const _,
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
            Err(format!("win32={err}"))
        } else {
            Ok(())
        }
    }
}

fn poke_ble(addr: u64) -> bool {
    let Ok(op) = BluetoothLEDevice::FromBluetoothAddressAsync(addr) else {
        return false;
    };
    let Ok(dev) = op.get() else {
        return false;
    };
    let _ = dev
        .GetGattServicesWithCacheModeAsync(BluetoothCacheMode::Uncached)
        .and_then(|o| o.get());
    let ok = dev.ConnectionStatus().ok() == Some(BluetoothConnectionStatus::Connected);
    let _ = dev.Close();
    ok
}

fn reset_pure_lea() -> bool {
    let t0 = Instant::now();
    let (c0, _, _) = conn_state();
    if c0 {
        let _ = disconnect_classic_ioctl();
    }
    for _ in 0..16 {
        let (c, l, r) = conn_state();
        if !c && l && r {
            println!("RESET_OK C=false L=true R=true elapsed={:?}", t0.elapsed());
            return true;
        }
        if !c {
            break;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    let (_, l, r) = conn_state();
    if !l || !r {
        std::thread::scope(|s| {
            let hr = if !r { Some(s.spawn(|| poke_ble(ADDR_R))) } else { None };
            let hl = if !l { Some(s.spawn(|| poke_ble(ADDR_L))) } else { None };
            let _ = hr.map(|h| h.join());
            let _ = hl.map(|h| h.join());
        });
        for _ in 0..16 {
            let (c, l, r) = conn_state();
            if !c && l && r {
                println!("RESET_OK C=false L=true R=true elapsed={:?}", t0.elapsed());
                return true;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }
    let (c, l, r) = conn_state();
    println!("RESET_DONE C={c} L={l} R={r} elapsed={:?}", t0.elapsed());
    !c && l && r
}

struct IapGuard {
    dev: BluetoothLEDevice,
    svc: GattDeviceService,
    n: GattCharacteristic,
    tok: i64,
}
impl Drop for IapGuard {
    fn drop(&mut self) {
        let _ = self
            .n
            .WriteClientCharacteristicConfigurationDescriptorAsync(
                GattClientCharacteristicConfigurationDescriptorValue::None,
            )
            .and_then(|o| o.get());
        let _ = self.n.RemoveValueChanged(self.tok);
        let _ = self.svc.Close();
        let _ = self.dev.Close();
    }
}

fn send_iap_be(addr: u64, host_be: &[u8; 6]) -> Result<IapGuard, String> {
    let target = parse_guid(UUID_SONY_IAP);
    let dev = BluetoothLEDevice::FromBluetoothAddressAsync(addr)
        .map_err(|e| format!("FromAddr: {e}"))?
        .get()
        .map_err(|e| format!("FromAddr.get: {e}"))?;
    let sres = dev
        .GetGattServicesWithCacheModeAsync(BluetoothCacheMode::Uncached)
        .map_err(|e| format!("GetSvcs: {e}"))?
        .get()
        .map_err(|e| format!("GetSvcs.get: {e}"))?;
    if sres.Status().ok() != Some(GattCommunicationStatus::Success) {
        let _ = dev.Close();
        return Err("GetSvcs status".into());
    }
    let svcs = sres.Services().map_err(|e| format!("Services: {e}"))?;
    let mut svc = None;
    for i in 0..svcs.Size().unwrap_or(0) {
        if let Ok(s) = svcs.GetAt(i) {
            if s.Uuid().ok() == Some(target) {
                svc = Some(s);
                break;
            }
        }
    }
    let Some(svc) = svc else {
        let _ = dev.Close();
        return Err("5B833E06 not found".into());
    };
    let cres = svc
        .GetCharacteristicsWithCacheModeAsync(BluetoothCacheMode::Uncached)
        .map_err(|e| format!("GetChars: {e}"))?
        .get()
        .map_err(|e| format!("GetChars.get: {e}"))?;
    if cres.Status().ok() != Some(GattCommunicationStatus::Success) {
        let _ = svc.Close();
        let _ = dev.Close();
        return Err("GetChars status".into());
    }
    let chars = cres.Characteristics().map_err(|e| format!("Chars: {e}"))?;
    let mut w = None;
    let mut n = None;
    for i in 0..chars.Size().unwrap_or(0) {
        if let Ok(c) = chars.GetAt(i) {
            if let Ok(p) = c.CharacteristicProperties() {
                if (p & (GattCharacteristicProperties::Write | GattCharacteristicProperties::WriteWithoutResponse)).0 != 0 {
                    w = Some(c.clone());
                }
                if (p & (GattCharacteristicProperties::Notify | GattCharacteristicProperties::Indicate)).0 != 0 {
                    n = Some(c);
                }
            }
        }
    }
    let (Some(w), Some(n)) = (w, n) else {
        let _ = svc.Close();
        let _ = dev.Close();
        return Err("missing chars".into());
    };
    let h = TypedEventHandler::<GattCharacteristic, GattValueChangedEventArgs>::new(|_, _| Ok(()));
    let tok = n.ValueChanged(&h).map_err(|e| format!("ValueChanged: {e}"))?;
    let cccd = n
        .WriteClientCharacteristicConfigurationDescriptorAsync(
            GattClientCharacteristicConfigurationDescriptorValue::Notify,
        )
        .map_err(|e| format!("CCCD: {e}"))?
        .get()
        .map_err(|e| format!("CCCD.get: {e}"))?;
    if cccd != GattCommunicationStatus::Success {
        let _ = n.RemoveValueChanged(tok);
        let _ = svc.Close();
        let _ = dev.Close();
        return Err(format!("CCCD={cccd:?}"));
    }
    let dw = DataWriter::new().map_err(|e| e.to_string())?;
    dw.WriteBytes(host_be).map_err(|e| e.to_string())?;
    let buf = dw.DetachBuffer().map_err(|e| e.to_string())?;
    let wr = w
        .WriteValueWithOptionAsync(&buf, GattWriteOption::WriteWithResponse)
        .map_err(|e| format!("Write: {e}"))?
        .get()
        .map_err(|e| format!("Write.get: {e}"))?;
    if wr != GattCommunicationStatus::Success {
        let _ = n.RemoveValueChanged(tok);
        let _ = svc.Close();
        let _ = dev.Close();
        return Err(format!("Write={wr:?}"));
    }
    Ok(IapGuard { dev, svc, n, tok })
}

fn handshake(sock: &Sock, label: &str) -> Result<(Duration, MdrSession), String> {
    let t0 = Instant::now();
    let mut sess = MdrSession::new();
    for pkt in sess.start_handshake(label) {
        sock.send_all(&pkt)?;
    }
    let mut last_rx = Instant::now();
    while t0.elapsed() < Duration::from_millis(3800) {
        match sock.recv_ms(35)? {
            Some(bytes) => {
                last_rx = Instant::now();
                for p in sess.on_bytes_received(&bytes) {
                    sock.send_all(&p)?;
                }
            }
            None => {
                for p in sess.poll_timeout() {
                    let _ = sock.send_all(&p);
                }
                if sess.state.protocol != ProtocolVersion::Unknown
                    && sess.is_idle()
                    && last_rx.elapsed() >= Duration::from_millis(120)
                {
                    break;
                }
            }
        }
    }
    Ok((t0.elapsed(), sess))
}

fn check_battery_ok(sess: &MdrSession) -> bool {
    let l = sess.state.battery.left.map(|b| b.level);
    let r = sess.state.battery.right.map(|b| b.level);
    let low_l = sess.state.battery.left.map(|b| b.is_valid() && b.level < 20).unwrap_or(false);
    let low_r = sess.state.battery.right.map(|b| b.is_valid() && b.level < 20).unwrap_or(false);
    if low_l || low_r {
        println!("ABORT: battery < 20% L={l:?} R={r:?}");
        false
    } else {
        true
    }
}

fn wait_cmd(sock: &Sock, sess: &mut MdrSession, label: &str, pkts: Vec<Vec<u8>>, check: impl Fn(&DeviceState) -> bool) -> bool {
    let t0 = Instant::now();
    for p in pkts {
        if let Err(e) = sock.send_all(&p) {
            println!("  [{label}] SEND ERR: {e}");
            return false;
        }
    }
    let mut ok = false;
    while t0.elapsed() < Duration::from_millis(1800) {
        match sock.recv_ms(40) {
            Ok(Some(b)) => {
                for r in sess.on_bytes_received(&b) {
                    let _ = sock.send_all(&r);
                }
                if check(&sess.state) && sess.is_idle() {
                    ok = true;
                    break;
                }
            }
            Ok(None) => {
                for r in sess.poll_timeout() {
                    let _ = sock.send_all(&r);
                }
                if check(&sess.state) && sess.is_idle() {
                    ok = true;
                    break;
                }
            }
            Err(e) => {
                println!("  [{label}] RECV ERR: {e}");
                return false;
            }
        }
    }
    let (c, l, r) = conn_state();
    println!("  [{label}] ok={ok} rtt={:?} | C={c} L={l} R={r}", t0.elapsed());
    ok
}

fn toggle_anc_off(sock: &Sock, sess: &mut MdrSession, tag: &str) -> bool {
    let p1 = sess.apply_action(DeviceAction::SetNcAsm {
        mode: NcAsmMode::NoiseCancelling,
        ambient_level: 15,
        focus_on_voice: false,
        auto_ambient: false,
        auto_ambient_sensitivity: AutoAmbientSensitivity::Standard,
        wind_noise_reduction: false,
    });
    let a = wait_cmd(sock, sess, &format!("{tag}:ANC"), p1, |s| s.nc_asm.mode == NcAsmMode::NoiseCancelling);
    let p2 = sess.apply_action(DeviceAction::SetNcAsm {
        mode: NcAsmMode::Off,
        ambient_level: 15,
        focus_on_voice: false,
        auto_ambient: false,
        auto_ambient_sensitivity: AutoAmbientSensitivity::Standard,
        wind_noise_reduction: false,
    });
    let b = wait_cmd(sock, sess, &format!("{tag}:Off"), p2, |s| s.nc_asm.mode == NcAsmMode::Off);
    a && b
}

fn pump_sleep(sock: &Sock, sess: &mut MdrSession, ms: u64) -> bool {
    let t0 = Instant::now();
    while t0.elapsed() < Duration::from_millis(ms) {
        match sock.recv_ms(80) {
            Ok(Some(b)) => {
                for r in sess.on_bytes_received(&b) {
                    if sock.send_all(&r).is_err() {
                        return false;
                    }
                }
            }
            Ok(None) => {}
            Err(_) => return false,
        }
    }
    true
}

fn main() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let args: Vec<String> = std::env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("status");

    match cmd {
        "status" => {
            let (c, l, r) = conn_state();
            println!("Classic={c} L={l} R={r}");
        }
        "reset-pure-lea" => {
            reset_pure_lea();
        }
        "test-1a" => {
            println!("=== TEST 1A: Direct host-initiated RFCOMM ===");
            let (c0, l0, r0) = conn_state();
            println!("  [PRE] C={c0} L={l0} R={r0}");
            let t0 = Instant::now();
            let (sock, lbl) = match Sock::connect_fast() {
                Ok(x) => x,
                Err(e) => {
                    println!("TEST_1A_RESULT ok=false err={e}");
                    return;
                }
            };
            println!("  RFCOMM UP via {lbl} in {:?}", t0.elapsed());
            let (dur, mut sess) = match handshake(&sock, lbl) {
                Ok(x) => x,
                Err(e) => {
                    println!("TEST_1A_RESULT ok=false hs_err={e}");
                    return;
                }
            };
            println!("  HS DONE in {dur:?} bat={:?}/{:?} codec={:?}",
                sess.state.battery.left.map(|b| b.level),
                sess.state.battery.right.map(|b| b.level),
                sess.state.audio_codec);
            if !check_battery_ok(&sess) {
                return;
            }
            let _ = toggle_anc_off(&sock, &mut sess, "1A");
            let mut alive = true;
            for i in 1..=5 {
                if !pump_sleep(&sock, &mut sess, 1000) {
                    println!("  [+{i}s] RFCOMM DIED");
                    alive = false;
                    break;
                }
                let (c, l, r) = conn_state();
                println!("  [+{i}s] C={c} L={l} R={r}");
            }
            let (c, l, r) = conn_state();
            println!("TEST_1A_RESULT ok={} rfcomm_alive={alive} c={c} l={l} r={r} total={:?}", alive && c && l && r, t0.elapsed());
        }
        "test-1b" => {
            println!("=== TEST 1B: Host RFCOMM + poke_ble(R+L) while open ===");
            let (c0, l0, r0) = conn_state();
            println!("  [PRE] C={c0} L={l0} R={r0}");
            let t0 = Instant::now();
            let (sock, lbl) = match Sock::connect_fast() {
                Ok(x) => x,
                Err(e) => {
                    println!("TEST_1B_RESULT ok=false rfcomm_alive=false err={e}");
                    return;
                }
            };
            let (dur, mut sess) = match handshake(&sock, lbl) {
                Ok(x) => x,
                Err(e) => {
                    println!("TEST_1B_RESULT ok=false rfcomm_alive=false hs_err={e}");
                    return;
                }
            };
            println!("  HS DONE ({lbl}) in {dur:?} bat={:?}/{:?}",
                sess.state.battery.left.map(|b| b.level),
                sess.state.battery.right.map(|b| b.level));
            if !check_battery_ok(&sess) {
                return;
            }
            let (_, l, r) = conn_state();
            if !l || !r {
                println!("  Poking missing buds while RFCOMM open: need_l={} need_r={}", !l, !r);
                let (pr, pl) = std::thread::scope(|s| {
                    let hr = if !r { Some(s.spawn(|| poke_ble(ADDR_R))) } else { None };
                    let hl = if !l { Some(s.spawn(|| poke_ble(ADDR_L))) } else { None };
                    (hr.map(|h| h.join().unwrap_or(false)), hl.map(|h| h.join().unwrap_or(false)))
                });
                println!("  poke_ble R={pr:?} L={pl:?}");
            }
            let mut alive = true;
            for i in 1..=12 {
                if !pump_sleep(&sock, &mut sess, 500) {
                    println!("  [+{}ms] RFCOMM DIED", i * 500);
                    alive = false;
                    break;
                }
                let (c, l, r) = conn_state();
                println!("  [+{}ms] C={c} L={l} R={r}", i * 500);
            }
            let mut toggled = false;
            let (c, l, r) = conn_state();
            if alive && c && l && r {
                toggled = toggle_anc_off(&sock, &mut sess, "1B");
            }
            let (cf, lf, rf) = conn_state();
            println!("TEST_1B_RESULT ok={} rfcomm_alive={alive} toggled={toggled} c={cf} l={lf} r={rf} total={:?}",
                alive && cf && lf && rf && toggled, t0.elapsed());
        }
        "test-2" => {
            let trials: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(5);
            let host_be = host_be_bytes();
            println!("=== TEST 2: {trials} cold cycles of 5B833E06 BE (A2DP/HFP OFF) host={host_be:02X?} ===");
            let mut first_ok = 0usize;
            let mut overall_ok = 0usize;
            for tr in 1..=trials {
                reset_pure_lea();
                std::thread::sleep(Duration::from_millis(1200));
                println!("  --- TRIAL {tr}/{trials} ---");
                let mut tr_ok = false;
                let mut used = 0usize;
                for attempt in 1..=2 {
                    used = attempt;
                    let t0 = Instant::now();
                    let mut maintained = Vec::new();
                    for addr in [ADDR_R, ADDR_L] {
                        if let Ok(dev) = BluetoothLEDevice::FromBluetoothAddressAsync(addr).and_then(|o| o.get()) {
                            if let Ok(gs) = dev.BluetoothDeviceId().and_then(|id| GattSession::FromDeviceIdAsync(&id).and_then(|o| o.get())) {
                                let _ = gs.SetMaintainConnection(true);
                                maintained.push((dev, gs));
                            } else {
                                let _ = dev.Close();
                            }
                        }
                    }
                    let mut guard = None;
                    for (lbl, addr) in [("R", ADDR_R), ("L", ADDR_L)] {
                        match send_iap_be(addr, &host_be) {
                            Ok(g) => {
                                println!("    attempt {attempt}: TX BE via {lbl} (+{}ms)", t0.elapsed().as_millis());
                                guard = Some(g);
                                break;
                            }
                            Err(e) => println!("    attempt {attempt}: {lbl} skip ({e})"),
                        }
                    }
                    let mut settled = false;
                    let mut first_coex = None;
                    if guard.is_some() {
                        let tp = Instant::now();
                        let mut saw_c = false;
                        let mut coex_since: Option<Instant> = None;
                        let mut lea_back: Option<Instant> = None;
                        while tp.elapsed() < Duration::from_millis(7500) {
                            let (c, l, r) = conn_state();
                            if c {
                                saw_c = true;
                                lea_back = None;
                                if l && r {
                                    if coex_since.is_none() {
                                        coex_since = Some(Instant::now());
                                        first_coex = Some(t0.elapsed().as_millis());
                                    } else if coex_since.unwrap().elapsed() >= Duration::from_millis(1500) {
                                        settled = true;
                                        break;
                                    }
                                } else {
                                    coex_since = None;
                                }
                            } else {
                                coex_since = None;
                                if saw_c && l && r {
                                    if lea_back.is_none() {
                                        lea_back = Some(Instant::now());
                                    } else if lea_back.unwrap().elapsed() >= Duration::from_millis(1000) {
                                        println!("    attempt {attempt}: dropped back to pure LEA (+{}ms)", t0.elapsed().as_millis());
                                        break;
                                    }
                                }
                            }
                            std::thread::sleep(Duration::from_millis(200));
                        }
                    }
                    drop(guard);
                    for (d, gs) in maintained {
                        let _ = gs.SetMaintainConnection(false);
                        let _ = gs.Close();
                        let _ = d.Close();
                    }
                    if settled {
                        std::thread::sleep(Duration::from_millis(400));
                        let (c, l, r) = conn_state();
                        println!("    attempt {attempt}: SETTLED first_coex={first_coex:?}ms post_close=C:{c}/L:{l}/R:{r}");
                        if c && l && r {
                            if let Ok((sock, lbl)) = Sock::connect_fast() {
                                if let Ok((_, mut sess)) = handshake(&sock, lbl) {
                                    if !check_battery_ok(&sess) {
                                        return;
                                    }
                                    let tok = toggle_anc_off(&sock, &mut sess, &format!("T{tr}"));
                                    let (cf, lf, rf) = conn_state();
                                    if tok && cf && lf && rf {
                                        tr_ok = true;
                                        break;
                                    }
                                }
                            }
                        }
                    } else {
                        println!("    attempt {attempt}: NOT settled (+{}ms)", t0.elapsed().as_millis());
                    }
                    reset_pure_lea();
                    std::thread::sleep(Duration::from_millis(600));
                }
                if tr_ok {
                    overall_ok += 1;
                    if used == 1 {
                        first_ok += 1;
                    }
                }
                println!("  TRIAL {tr} RESULT: ok={tr_ok} attempts={used}");
            }
            println!("TEST_2_SUMMARY first={first_ok}/{trials} overall={overall_ok}/{trials}");
        }
        "test-3" => {
            let host_be = host_be_bytes();
            println!("=== TEST 3: 5B833E06 (close GATT) + 600ms RFCOMM anchor ===");
            reset_pure_lea();
            std::thread::sleep(Duration::from_millis(1000));
            let t0 = Instant::now();
            let mut guard = None;
            for (lbl, addr) in [("R", ADDR_R), ("L", ADDR_L)] {
                match send_iap_be(addr, &host_be) {
                    Ok(g) => {
                        println!("  [+{}ms] TX BE via {lbl}", t0.elapsed().as_millis());
                        guard = Some(g);
                        break;
                    }
                    Err(e) => println!("  {lbl} skip ({e})"),
                }
            }
            if guard.is_none() {
                println!("TEST_3_RESULT ok=false reason=no_gatt");
                return;
            }
            drop(guard);
            println!("  [+{}ms] GATT closed", t0.elapsed().as_millis());
            let mut saw_c = false;
            while t0.elapsed() < Duration::from_millis(4500) {
                let (c, l, r) = conn_state();
                if c {
                    saw_c = true;
                    println!("  [+{}ms] C=true (L={l} R={r})", t0.elapsed().as_millis());
                    break;
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            if !saw_c {
                println!("TEST_3_RESULT ok=false reason=no_classic");
                return;
            }
            std::thread::sleep(Duration::from_millis(600));
            let (sock, lbl) = match Sock::connect_fast() {
                Ok(x) => x,
                Err(e) => {
                    println!("TEST_3_RESULT ok=false reason=rfcomm_{e}");
                    return;
                }
            };
            let (dur, mut sess) = match handshake(&sock, lbl) {
                Ok(x) => x,
                Err(e) => {
                    println!("TEST_3_RESULT ok=false reason=hs_{e}");
                    return;
                }
            };
            println!("  [+{}ms] HS DONE ({lbl}, {dur:?}) bat={:?}/{:?}",
                t0.elapsed().as_millis(),
                sess.state.battery.left.map(|b| b.level),
                sess.state.battery.right.map(|b| b.level));
            if !check_battery_ok(&sess) {
                return;
            }
            let mut alive = true;
            let mut poked = false;
            for i in 1..=14 {
                if !pump_sleep(&sock, &mut sess, 500) {
                    println!("  [+{}ms] RFCOMM DIED", i * 500);
                    alive = false;
                    break;
                }
                let (c, l, r) = conn_state();
                println!("  [hold +{}ms] C={c} L={l} R={r}", i * 500);
                if i == 8 && !poked && c && (!l || !r) {
                    poked = true;
                    println!("  Poking missing buds at +4s...");
                    std::thread::scope(|s| {
                        let hr = if !r { Some(s.spawn(|| poke_ble(ADDR_R))) } else { None };
                        let hl = if !l { Some(s.spawn(|| poke_ble(ADDR_L))) } else { None };
                        let _ = hr.map(|h| h.join());
                        let _ = hl.map(|h| h.join());
                    });
                }
            }
            let (c, l, r) = conn_state();
            println!("TEST_3_RESULT ok={} rfcomm_alive={alive} poked={poked} c={c} l={l} r={r}", alive && c && l && r);
        }
        "live-stress" => {
            let secs: u64 = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(20);
            println!("=== LIVE STRESS {secs}s ===");
            let (c0, l0, r0) = conn_state();
            println!("  [PRE] C={c0} L={l0} R={r0}");
            let (sock, lbl) = match Sock::connect_fast() {
                Ok(x) => x,
                Err(e) => {
                    println!("STRESS_ERR connect={e}");
                    return;
                }
            };
            let (dur, mut sess) = match handshake(&sock, lbl) {
                Ok(x) => x,
                Err(e) => {
                    println!("STRESS_ERR hs={e}");
                    return;
                }
            };
            println!("  HS DONE ({lbl}, {dur:?}) bat={:?}/{:?} codec={:?}",
                sess.state.battery.left.map(|b| b.level),
                sess.state.battery.right.map(|b| b.level),
                sess.state.audio_codec);
            if !check_battery_ok(&sess) {
                return;
            }
            let steps: [(&str, DeviceAction, fn(&DeviceState) -> bool); 7] = [
                ("1:ANC", DeviceAction::SetNcAsm {
                    mode: NcAsmMode::NoiseCancelling, ambient_level: 16, focus_on_voice: false,
                    auto_ambient: false, auto_ambient_sensitivity: AutoAmbientSensitivity::Standard,
                    wind_noise_reduction: false,
                }, |s| s.nc_asm.mode == NcAsmMode::NoiseCancelling),
                ("2:ASM16", DeviceAction::SetNcAsm {
                    mode: NcAsmMode::AmbientSound, ambient_level: 16, focus_on_voice: false,
                    auto_ambient: false, auto_ambient_sensitivity: AutoAmbientSensitivity::Standard,
                    wind_noise_reduction: false,
                }, |s| s.nc_asm.mode == NcAsmMode::AmbientSound),
                ("3:DSEE_ON", DeviceAction::SetDsee(true), |s| s.dsee_enabled),
                ("4:EQ_10", DeviceAction::SetEqPreset(0x10), |s| s.equalizer.preset_id == 0x10),
                ("5:EQ_A2", DeviceAction::SetEqPreset(0xA2), |s| s.equalizer.preset_id == 0xA2),
                ("6:DSEE_OFF", DeviceAction::SetDsee(false), |s| !s.dsee_enabled),
                ("7:OFF", DeviceAction::SetNcAsm {
                    mode: NcAsmMode::Off, ambient_level: 16, focus_on_voice: false,
                    auto_ambient: false, auto_ambient_sensitivity: AutoAmbientSensitivity::Standard,
                    wind_noise_reduction: false,
                }, |s| s.nc_asm.mode == NcAsmMode::Off),
            ];
            let mut ok_count = 0usize;
            for (tag, act, chk) in steps {
                let pkts = sess.apply_action(act);
                if wait_cmd(&sock, &mut sess, tag, pkts, chk) {
                    ok_count += 1;
                }
                if !pump_sleep(&sock, &mut sess, 2500) {
                    println!("  RFCOMM died after {tag}");
                    break;
                }
            }
            let (c, l, r) = conn_state();
            println!("LIVE_STRESS_RESULT cmds={ok_count}/7 C={c} L={l} R={r}");
        }
        other => println!("Unknown cmd: {other}"),
    }
}
