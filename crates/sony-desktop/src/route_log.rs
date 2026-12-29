//! Local, transition-only Bluetooth route history. No GATT reads, device
//! identifiers, audio content, or control requests. Callbacks only signal.
use crate::{bt_windows::win_bt, win_codec};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    sync::{mpsc, Mutex},
    thread,
    time::{Duration, Instant},
};
use windows::{
    core::Result,
    Devices::{
        Bluetooth::{BluetoothConnectionStatus, BluetoothLEDevice},
        Enumeration::{DeviceClass, DeviceInformation, DeviceWatcher},
    },
    Foundation::TypedEventHandler,
    Media::Devices::MediaDevice,
    Win32::{
        Media::Audio::{eRender, IMMDeviceEnumerator, MMDeviceEnumerator, DEVICE_STATE_ACTIVE},
        System::{
            Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL},
            SystemInformation::GetLocalTime,
        },
    },
};

const MAX_BYTES: u64 = 512 * 1024;
const CONFIRM_AFTER: Duration = Duration::from_secs(4);
static FILE_LOCK: Mutex<()> = Mutex::new(());
static ISSUE: Mutex<Option<&'static str>> = Mutex::new(None);

pub(crate) fn xm4_issue() -> Option<&'static str> {
    match *ISSUE.lock().ok()? {
        Some("xm4_endpoint_without_links") => Some(sony_mdr_core::tr(
            "Windows에 LE 출력만 남아 있습니다. 양쪽 이어버드는 PC와 연결이 끊겼습니다.",
            "Only the LE audio output remains in Windows; both earbuds are disconnected from this PC.",
        )),
        Some("xm4_links_without_endpoint") => Some(sony_mdr_core::tr(
            "양쪽 이어버드는 연결됐지만 Windows에 LE 오디오 출력이 없습니다.",
            "Both earbuds are connected, but Windows has no LE Audio output.",
        )),
        _ => None,
    }
}

fn append(dir: &Path, line: &str) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let path = dir.join("routes.log");
    if fs::metadata(&path).is_ok_and(|m| m.len() >= MAX_BYTES) {
        fs::rename(&path, dir.join("routes.previous.log"))?;
    }
    let mut file = OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{line}")
}

pub(crate) fn record(message: &str) {
    let Some(root) = std::env::var_os("APPDATA") else {
        return;
    };
    let Ok(_lock) = FILE_LOCK.lock() else { return };
    let t = unsafe { GetLocalTime() };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03} pid={} {}",
        t.wYear,
        t.wMonth,
        t.wDay,
        t.wHour,
        t.wMinute,
        t.wSecond,
        t.wMilliseconds,
        std::process::id(),
        message
    );
    if let Err(e) = append(&Path::new(&root).join("SonyLight"), &line) {
        log::warn!("route log: {e}");
    }
}

#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Output {
    Xm4Le,
    Xm4Classic,
    Xm6Le,
    Xm6Classic,
    Other,
}
fn classify(model: &str, instance: &str) -> Output {
    let path = instance.to_ascii_uppercase();
    let le = path.starts_with(r"{1}.APXENUM\") && path.ends_with("&SPEAKER");
    let classic = path.contains(r"BTHENUM\{0000110B-");
    match (
        sony_ui::normalize_sony_name(model)
            .to_ascii_uppercase()
            .as_str(),
        le,
        classic,
    ) {
        ("WF-1000XM4", true, _) => Output::Xm4Le,
        ("WF-1000XM4", _, true) => Output::Xm4Classic,
        ("WF-1000XM6", true, _) => Output::Xm6Le,
        ("WF-1000XM6", _, true) => Output::Xm6Classic,
        _ => Output::Other,
    }
}

fn outputs() -> Result<Vec<Output>> {
    unsafe {
        let mm: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let devices = mm.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut out = Vec::new();
        for i in 0..devices.GetCount()? {
            let raw = devices.Item(i)?.GetId()?;
            let id = raw.to_string();
            CoTaskMemFree(Some(raw.0.cast()));
            if let Some((model, path)) = win_codec::render_properties(&id?) {
                let output = classify(&model, &path);
                if output != Output::Other {
                    out.push(output)
                }
            }
        }
        Ok(out)
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    left: Option<bool>,
    right: Option<bool>,
    xm6_ble: usize,
    active: Option<Vec<Output>>,
    default: Option<Output>,
    bt_headset_cap: usize,
}

impl Snapshot {
    fn read() -> Self {
        let devices = win_bt::paired_devices(true);
        let side = |suffix: &str| {
            let mut matched = devices.iter().filter(|d| {
                sony_ui::normalize_sony_name(&d.name).eq_ignore_ascii_case("WF-1000XM4")
                    && d.name.to_ascii_uppercase().ends_with(suffix)
            });
            let first = matched.next()?;
            matched.next().is_none().then_some(first.connected)
        };
        Self {
            left: side("(LE AUDIO)_L"),
            right: side("(LE AUDIO)_R"),
            xm6_ble: devices
                .iter()
                .filter(|d| {
                    d.connected
                        && sony_ui::normalize_sony_name(&d.name).eq_ignore_ascii_case("WF-1000XM6")
                })
                .count(),
            active: outputs().ok(),
            default: win_codec::default_render().map(|(m, p)| classify(&m, &p)),
            bt_headset_cap: crate::win_audio::active_bt_headset_capture_count(),
        }
    }

    fn mismatch(&self) -> Option<&'static str> {
        let active = self.active.as_ref()?.contains(&Output::Xm4Le);
        match (self.left?, self.right?, active) {
            (false, false, true) => Some("xm4_endpoint_without_links"),
            (true, true, false) => Some("xm4_links_without_endpoint"),
            _ => None,
        }
    }
}

fn watch(w: DeviceWatcher, sender: &mpsc::SyncSender<()>) -> Result<DeviceWatcher> {
    let tx = sender.clone();
    w.Added(&TypedEventHandler::new(move |_, _| {
        let _ = tx.try_send(());
        Ok(())
    }))?;
    let tx = sender.clone();
    w.Updated(&TypedEventHandler::new(move |_, _| {
        let _ = tx.try_send(());
        Ok(())
    }))?;
    let tx = sender.clone();
    w.Removed(&TypedEventHandler::new(move |_, _| {
        let _ = tx.try_send(());
        Ok(())
    }))?;
    w.Start()?;
    Ok(w)
}

// A single sample during a handoff is not a fault. Clear obsolete warnings
// immediately, and confirm a mismatch after a quiet sample or 4s of continuous
// mismatch so noisy device updates cannot starve detection.
#[derive(Default)]
struct History {
    previous: Option<Snapshot>,
    confirmed: Option<&'static str>,
    mismatch_since: Option<Instant>,
}

impl History {
    fn observe_at(&mut self, sample: Snapshot, settled: bool, now: Instant) -> bool {
        let next = sample.mismatch();
        let same = self.previous.as_ref().and_then(Snapshot::mismatch) == next;
        let persisted = if same && next.is_some() {
            let since = *self.mismatch_since.get_or_insert(now);
            now.duration_since(since) >= CONFIRM_AFTER
        } else {
            self.mismatch_since = next.map(|_| now);
            false
        };
        if self.confirmed != next {
            self.confirmed = if same && (settled || persisted) { next } else { None };
        }
        self.previous = Some(sample);
        next.is_some() && self.confirmed.is_none()
    }
}

fn observe(history: &mut History, settled: bool) -> bool {
    let sample = Snapshot::read();
    if history.previous.as_ref() != Some(&sample) {
        record(&format!("{sample:?}"));
    }
    let old = history.confirmed;
    let pending = history.observe_at(sample, settled, Instant::now());
    if history.confirmed != old {
        if let Ok(mut issue) = ISSUE.lock() {
            *issue = history.confirmed;
        }
        record(history.confirmed.unwrap_or("xm4_mismatch_cleared"));
    }
    pending
}

pub(crate) fn start() {
    thread::spawn(|| {
        win_bt::init_com_mta();
        crate::win_audio::disable_bt_headset_endpoints();
        crate::win_audio::preserve_non_bt_comm_capture();
        let (tx, rx) = mpsc::sync_channel(1);
        let _links = BluetoothLEDevice::GetDeviceSelectorFromConnectionStatus(
            BluetoothConnectionStatus::Connected,
        )
        .and_then(|selector| DeviceInformation::CreateWatcherAqsFilter(&selector))
        .and_then(|w| watch(w, &tx));
        let _outputs = DeviceInformation::CreateWatcherDeviceClass(DeviceClass::AudioRender)
            .and_then(|w| watch(w, &tx));
        let _default =
            MediaDevice::DefaultAudioRenderDeviceChanged(&TypedEventHandler::new(move |_, _| {
                let _ = tx.try_send(());
                Ok(())
            }));
        record(&format!(
            "start links={} outputs={} default={}",
            _links.is_ok(),
            _outputs.is_ok(),
            _default.is_ok()
        ));
        let mut history = History::default();
        loop {
            observe(&mut history, false);
            if rx.recv_timeout(Duration::from_secs(4)).is_ok() {
                thread::sleep(Duration::from_millis(200));
                continue;
            }
            if !observe(&mut history, true) && rx.recv().is_err() {
                return;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_xm6_playback_from_orphaned_xm4() {
        let mut s = Snapshot {
            left: Some(false),
            right: Some(false),
            xm6_ble: 2,
            active: Some(vec![Output::Xm4Le, Output::Xm6Le]),
            default: Some(Output::Xm6Le),
            bt_headset_cap: 0,
        };
        assert_eq!(s.mismatch(), Some("xm4_endpoint_without_links"));
        s.left = None;
        assert_eq!(s.mismatch(), None);
        s.left = Some(true);
        assert_eq!(s.mismatch(), None);
        s.right = Some(true);
        assert_eq!(s.mismatch(), None);
        s.active = Some(vec![Output::Xm6Le]);
        assert_eq!(s.mismatch(), Some("xm4_links_without_endpoint"));
        s.active = None;
        assert_eq!(s.mismatch(), None);
    }

    #[test]
    fn classifies_device_topology_without_guessing_from_display_suffix() {
        let le = r"{1}.APXENUM\{2D68507B-1813-40EF-A1D6-DB4A25EF1408}&AUDIO\D&1&2&SPEAKER";
        assert_eq!(classify("WF-1000XM6", le), Output::Xm6Le);
        assert_eq!(classify("WF-1000XM4(LE Audio)_R", le), Output::Xm4Le);
        assert_eq!(
            classify("WF-1000XM4", &le.replace("SPEAKER", "MICROPHONE")),
            Output::Other
        );
        assert_eq!(
            classify("WF-1000XM4", r"{1}.BTHENUM\{0000110B-0000}"),
            Output::Xm4Classic
        );
        assert_eq!(classify("WF-1000XM4", r"{1}.BTHHFENUM\HFP"), Output::Other);
    }

    #[test]
    fn a_short_handoff_is_not_a_persistent_fault() {
        let pair = |connected| Snapshot {
            left: Some(connected),
            right: Some(connected),
            xm6_ble: 0,
            active: Some(vec![Output::Xm4Le]),
            default: Some(Output::Xm4Le),
            bt_headset_cap: 0,
        };
        let mut history = History::default();
        let t0 = Instant::now();
        assert!(history.observe_at(pair(false), false, t0));
        assert!(history.observe_at(pair(false), false, t0 + Duration::from_secs(1)));
        assert_eq!(history.confirmed, None);
        assert!(!history.observe_at(pair(true), true, t0 + Duration::from_secs(2)));
        assert_eq!(history.confirmed, None);
        assert!(history.observe_at(pair(false), false, t0 + Duration::from_secs(3)));
        assert!(!history.observe_at(pair(false), true, t0 + Duration::from_secs(3)));
        assert_eq!(history.confirmed, Some("xm4_endpoint_without_links"));
        history.observe_at(pair(true), false, t0 + Duration::from_secs(4));
        assert_eq!(history.confirmed, None);
        // Noisy unsettled events persisting >= CONFIRM_AFTER still confirm.
        assert!(history.observe_at(pair(false), false, t0 + Duration::from_secs(5)));
        assert!(history.observe_at(pair(false), false, t0 + Duration::from_secs(8)));
        assert_eq!(history.confirmed, None);
        assert!(!history.observe_at(pair(false), false, t0 + Duration::from_secs(9)));
        assert_eq!(history.confirmed, Some("xm4_endpoint_without_links"));
    }

    #[test]
    fn retains_one_previous_log() {
        let dir = std::env::temp_dir().join(format!("sony-route-test-{}", std::process::id()));
        let big = "X".repeat(MAX_BYTES as usize);
        append(&dir, &big).unwrap();
        append(&dir, &big).unwrap();
        append(&dir, "latest").unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("routes.log")).unwrap(),
            "latest\n"
        );
        assert_eq!(
            fs::read_to_string(dir.join("routes.previous.log"))
                .unwrap()
                .trim(),
            big
        );
        for name in ["routes.log", "routes.previous.log"] {
            fs::remove_file(dir.join(name)).unwrap();
        }
        fs::remove_dir(dir).unwrap();
    }

    #[test]
    #[ignore = "requires a live Windows XM4 LE render route"]
    fn live_xm4_snapshot() {
        win_bt::init_com_mta();
        let s = Snapshot::read();
        println!("{s:?}");
        assert_eq!(s.default, Some(Output::Xm4Le));
        assert_eq!((s.left, s.right), (Some(true), Some(true)));
        assert!(s.active.unwrap().contains(&Output::Xm4Le));
        assert_eq!(s.bt_headset_cap, 0);
    }
}
