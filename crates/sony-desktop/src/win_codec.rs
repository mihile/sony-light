//! Read the negotiated codec without writing to the driver's preferences.
use sony_mdr_core::DeviceState;
use std::time::{Duration, Instant};
use windows::core::Result as WinResult;
use windows::Win32::{
    Media::Audio::{
        eMultimedia, eRender, IDeviceTopology, IMMDevice, IMMDeviceEnumerator, MMDeviceEnumerator,
        DEVICE_STATE, DEVICE_STATE_ACTIVE, DEVICE_STATE_UNPLUGGED,
    },
    System::Com::{CoCreateInstance, CoTaskMemFree, CLSCTX_ALL},
};
use winreg::{enums::HKEY_LOCAL_MACHINE, RegKey};

fn adapter(mac: &str) -> WinResult<Option<IMMDevice>> {
    // Resolve the adapter through the topology instead of relying on the
    // friendly name, which can be identical across multiple paired sets.
    unsafe {
        let mm: IMMDeviceEnumerator = CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let endpoints = mm.EnumAudioEndpoints(
            eRender,
            DEVICE_STATE(DEVICE_STATE_ACTIVE.0 | DEVICE_STATE_UNPLUGGED.0),
        )?;
        for n in 0..endpoints.GetCount()? {
            let Ok(endpoint) = endpoints.Item(n) else {
                continue;
            };
            let Ok(topology) = endpoint.Activate::<IDeviceTopology>(CLSCTX_ALL, None) else {
                continue;
            };
            let Ok(raw) = topology
                .GetConnector(0)
                .and_then(|c| c.GetDeviceIdConnectedTo())
            else {
                continue;
            };
            let path = raw.to_string().unwrap_or_default().to_ascii_uppercase();
            CoTaskMemFree(Some(raw.0.cast()));
            if !path.contains("BTHENUM#{0000110B-") || !path.contains(&format!("&{mac}_")) {
                continue;
            }
            // A remembered profile alone does not mean the driver is still installed.
            let Some(instance) = instance_key(&path) else {
                continue;
            };
            let Ok(device) = RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(instance) else {
                continue;
            };
            if !device
                .get_value::<String, _>("Service")
                .is_ok_and(|s| s.eq_ignore_ascii_case("AltA2DP"))
            {
                continue;
            }
            return Ok(Some(endpoint));
        }
        Ok(None)
    }
}

const ROOT: &str = r"SYSTEM\CurrentControlSet\Services\AltA2DP\Parameters\Devices";
const AAC: u32 = 2;
const LDAC: u32 = 4;

fn instance_key(path: &str) -> Option<String> {
    let start = path.find("BTHENUM#")?;
    let id = path[start..].rsplit_once("#{")?.0;
    Some(format!(
        r"SYSTEM\CurrentControlSet\Enum\{}",
        id.replace('#', r"\")
    ))
}

fn address(mac: &str) -> Option<String> {
    let compact = mac.replace(':', "").to_ascii_uppercase();
    (compact.len() == 12 && compact.bytes().all(|b| b.is_ascii_hexdigit())).then_some(compact)
}

fn codec_name(value: u32) -> Option<&'static str> {
    match value {
        1 => Some("SBC"),
        AAC => Some("AAC"),
        LDAC => Some("LDAC"),
        _ => None,
    }
}

struct Profile {
    current: RegKey,
    endpoint: IMMDevice,
}

impl Profile {
    fn open(mac: &str) -> Option<Self> {
        let path = |group: &str| format!(r"{ROOT}\{group}\0000{mac}");
        let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
        let current = hklm.open_subkey(path("Current")).ok()?;
        let endpoint = adapter(mac).ok()??;
        Some(Self { current, endpoint })
    }

    fn active(&self) -> bool {
        unsafe { self.endpoint.GetState().ok() == Some(DEVICE_STATE_ACTIVE) }
    }

    fn negotiated(&self) -> Option<u32> {
        if !self.active() || self.current.get_value::<u32, _>("Error").ok()? != 0 {
            return None;
        }
        let codec = self.current.get_value("Codec").ok()?;
        codec_name(codec).map(|_| codec)
    }
}

// Windows may leave the classic endpoint open after moving playback to
// a coordinated LE set. Only the default render endpoint determines precedence.
fn xm6_le_properties(model: &str, instance: &str) -> bool {
    model.eq_ignore_ascii_case("WF-1000XM6")
        && instance
            .to_ascii_uppercase()
            .starts_with(r"{1}.APXENUM\{2D68507B-1813-40EF-A1D6-DB4A25EF1408}&AUDIO\")
        && instance.to_ascii_uppercase().ends_with("&SPEAKER")
}

pub(crate) fn default_render() -> Option<(String, String)> {
    let id = unsafe {
        let mm: IMMDeviceEnumerator =
            CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL).ok()?;
        let raw = mm
            .GetDefaultAudioEndpoint(eRender, eMultimedia)
            .ok()?
            .GetId()
            .ok()?;
        let id = raw.to_string();
        CoTaskMemFree(Some(raw.0.cast()));
        id.ok()?
    };
    render_properties(&id)
}

pub(crate) fn render_properties(id: &str) -> Option<(String, String)> {
    let guid = id.rsplit_once('.')?.1;
    let props = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey(format!(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Render\{guid}\Properties"
        ))
        .ok()?;
    let prop = |key| props.get_value::<String, _>(key).ok();
    Some((
        prop("{b3f8fa53-0004-438e-9003-51a46e139bfc},6")?,
        prop("{b3f8fa53-0004-438e-9003-51a46e139bfc},2")?,
    ))
}

fn default_xm6_le() -> Option<bool> {
    let (model, instance) = default_render()?;
    Some(xm6_le_properties(&model, &instance))
}

pub struct Monitor {
    profile: Option<Profile>,
    xm6: bool,
    last: Option<Instant>,
    reported: Option<&'static str>,
}

impl Monitor {
    pub fn new(mac: &str, name: &str) -> Option<Self> {
        if !matches!(
            sony_ui::normalize_sony_name(name)
                .to_ascii_uppercase()
                .as_str(),
            "WF-1000XM4" | "WF-1000XM6"
        ) {
            return None;
        }
        let mac = address(mac)?;
        let xm6 = sony_ui::normalize_sony_name(name).eq_ignore_ascii_case("WF-1000XM6");
        let profile = Profile::open(&mac);
        if profile.is_none() && !(xm6 && default_xm6_le() == Some(true)) {
            return None;
        }
        Some(Self {
            profile,
            xm6,
            last: None,
            reported: None,
        })
    }

    pub fn available(&self) -> bool {
        self.le_output()
            || self
                .profile
                .as_ref()
                .and_then(Profile::negotiated)
                .is_some()
    }

    fn le_output(&self) -> bool {
        self.xm6 && default_xm6_le() == Some(true)
    }

    pub fn resync(&mut self) {
        self.last = None;
    }

    pub fn refresh(&mut self, state: &mut DeviceState) -> bool {
        if !state.connected {
            return false;
        }
        let mut changed = false;
        if self
            .last
            .is_none_or(|time| time.elapsed() >= Duration::from_secs(1))
        {
            self.last = Some(Instant::now());
            let profile = self.profile.as_ref();
            let le = self.le_output();
            let current = if le {
                Some("LC3 (LE Audio)")
            } else {
                profile.and_then(Profile::negotiated).and_then(codec_name)
            };
            if current.is_none() && self.reported.is_some_and(|old| old == state.audio_codec) {
                state.audio_codec.clear();
                changed = true;
            }
            self.reported = current;
        }
        if let Some(name) = self.reported {
            if state.audio_codec != name {
                state.audio_codec = name.into();
                changed = true;
            }
        }
        changed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topology_resolves_the_exact_a2dp_adapter() {
        let path =
            r"{2}.\\?\BTHENUM#{0000110B-AAAA}_VID#B&0&112233445566_C00000000#{AAAA}\TOPOLOGY";
        assert_eq!(
            instance_key(path).unwrap(),
            r"SYSTEM\CurrentControlSet\Enum\BTHENUM\{0000110B-AAAA}_VID\B&0&112233445566_C00000000"
        );
        assert_eq!(address("ab:cd:ef:01:23:45").unwrap(), "ABCDEF012345");
        assert!(address(r"..\123456789").is_none());
        assert_eq!(codec_name(7), None); // Capability mask, not a negotiated codec.
    }

    #[test]
    fn xm6_le_requires_the_le_speaker_and_exact_model() {
        let speaker = r"{1}.APXENUM\{2D68507B-1813-40EF-A1D6-DB4A25EF1408}&AUDIO\D&1&1&Speaker";
        assert!(xm6_le_properties("WF-1000XM6", speaker));
        assert!(!xm6_le_properties("WF-1000XM4", speaker));
        assert!(!xm6_le_properties("WF-1000XM6", r"{1}.BTHENUM\A2DP"));
        assert!(!xm6_le_properties(
            "WF-1000XM6",
            &speaker.replace("Speaker", "Microphone")
        ));
    }
}
