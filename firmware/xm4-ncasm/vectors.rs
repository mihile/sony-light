//! Emit production Sony Light SET payloads to the Thumb test over stdout.
use sony_mdr_core::{le_bridge, v2, AutoAmbientSensitivity, DeviceAction, NcAsmMode};
use std::io::{self, Write};

fn main() -> io::Result<()> {
    let version = std::env::args().nth(1).expect("firmware version");
    let state = le_bridge::default_xm4_le_bridge_state("WF-1000XM4", &version);
    let mut out = io::stdout().lock();
    for mode in [NcAsmMode::NoiseCancelling, NcAsmMode::AmbientSound, NcAsmMode::Off] {
        for focus_on_voice in [false, true] {
            for ambient_level in 1..=20 {
                let action = DeviceAction::SetNcAsm {
                    mode,
                    ambient_level,
                    focus_on_voice,
                    auto_ambient: false,
                    auto_ambient_sensitivity: AutoAmbientSensitivity::Low,
                    wind_noise_reduction: false,
                };
                let packets = v2::encode_v2_action(&action, &state);
                assert_eq!(packets.len(), 1);
                assert_eq!(packets[0].payload.len(), 8);
                out.write_all(&packets[0].payload)?;
            }
        }
    }
    Ok(())
}
