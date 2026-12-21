# Sony Light

[![Rust](https://img.shields.io/badge/Rust-2021-orange?logo=rust)](https://www.rust-lang.org/)
[![UI](https://img.shields.io/badge/UI-egui%200.31-blue)](https://github.com/emilk/egui)
[![Platforms](https://img.shields.io/badge/Platforms-Windows%20%7C%20Android-2ea44f)](#build-and-run)
[![License](https://img.shields.io/badge/License-MIT-lightgrey)](LICENSE)

**English** | [한국어](README.ko.md)

A fast, lightweight **Sony | Sound Connect** alternative and a live-verified hardware study of undocumented **WF-1000XM4 (FW 2.3.1) LE Audio (LC3)** behavior.  
The entire **Sony MDR v1/v2 protocol engine and `egui` dark-theme UI are shared 100% in Rust** across Windows and Android.

---

## Contents

- [Features](#features)
- [Project Structure](#project-structure)
- [Build and Run](#build-and-run)
- [WF-1000XM6 Notes](#wf-1000xm6-notes)
- [About WF-1000XM4 LE Audio (LC3)](#about-wf-1000xm4-le-audio-lc3)
- [Security and Disclaimer](#security-and-disclaimer)
- [License](#license)

---

## Features

| Area | Capabilities |
| --- | --- |
| **Sound** | Noise Canceling / Ambient Sound / Off switching, Ambient Sound level (1-20), Focus on Voice, Auto Ambient Sound (XM5/XM6), Wind Noise Reduction (V1), Equalizer, DSEE Extreme |
| **Speak-to-Chat** | On/off toggle, sensitivity (Auto / High / Low), auto-close timer (5s / 15s / 30s / Off) |
| **Battery** | Single-headphone / L & R earbud / charging case levels and charging state, Battery Care toggle |
| **Connection & Multipoint** | Pairing mode, connected device list, playback source switching and lock, multipoint toggle, **WF-1000XM4 LE Audio (LC3) switching and automated pairing flow** |
| **System & Touch Sensor** | Wear detection (pause when removed), auto power-off, L/R touch sensor preset assignment, ambient cycle customization, power off |
| **Platform Integration** | Windows system tray, global hotkeys, Alternative A2DP Driver codec switching / Android LE Audio stereo stream auto-recovery |

---

## Project Structure

```text
.
├── crates/
│   ├── sony-mdr-core/   # Pure Rust MDR v1/v2 frame codec, ARQ session, state engine + unit tests
│   ├── sony-ui/         # Shared Windows/Android egui dark-theme UI + unit tests
│   ├── sony-desktop/    # Windows native app (Win32 AF_BTH RFCOMM, WinRT LE monitor, tray, hotkeys)
│   └── sony-android/    # Android Rust cdylib (eframe + android-activity + JNI bridge)
├── android/             # Minimal Kotlin bridge for Classic RFCOMM, permissions, and LE recovery (Gradle)
├── firmware/            # Offline ARM/Unicorn research modules (no proprietary Sony firmware included)
│   ├── xm4-ncasm/       # Offline ANC/ASM control interface tests while keeping LE Audio active
│   └── xm4-multipoint/  # Offline LE Audio multipoint policy and Zephyr host tests
├── docs/
│   └── wf1000xm4-le-audio-research.md   # Sanitized Round 1-3 probe log (141+ entries)
└── WF-1000XM4-LC3-20261219-231620.txt   # Anonymized Android LC3 48 kHz CIS streaming log
```

---

## Build and Run

### Windows (PowerShell)

```powershell
# Run all unit tests
cargo test --workspace --lib --bins

# Run core or UI tests individually
cargo test -p sony-mdr-core
cargo test -p sony-ui

# Run debug build
cargo run -p sony-desktop

# Build single release binary -> target\release\sony-light.exe
cargo build -p sony-desktop --release
```

### Android (PowerShell)

Requires Android NDK and a JDK.

```powershell
# Compile Rust .so + build Debug APK
.\build-android.ps1

# Install to a USB / wireless debugging device
adb install -r android\app\build\outputs\apk\debug\app-debug.apk
```

---

## WF-1000XM6 Notes

- **Audio route switching (Classic vs. LE Audio / LC3)**: Displays the active media route and codec in the header and Connection tab. On Windows with Alternative A2DP Driver 1.8.x (AAC and LDAC supported), the header codec control switches between supported codecs.
- **Stereo LE Audio recovery (Android 13+)**: If only one bud disconnects during phone playback, Sony Light requests a single LE reconnect for the missing bud after 4 seconds.
- **Dropped-stream diagnostics (optional)**: On Android 17+ where both buds remain connected while one audio stream is silent/missing, granting `DUMP` to a local debug build allows diagnostic checks. Raw diagnostic output is never saved or transmitted externally.

```powershell
adb shell pm grant com.sonylight.app android.permission.DUMP
# Revoke permission
# adb shell pm revoke com.sonylight.app android.permission.DUMP
```

---

# About WF-1000XM4 LE Audio (LC3)

> **Summary**: Although **WF-1000XM4 (FW 2.3.1)** does not officially expose LE Audio, undocumented **Table 1 `LEA_*` command sequences** enable both dual-bud 48 kHz LC3 streaming and **touch-free LE Audio pairing mode entry**.  
> However, on stock FW 2.3.1, **active LC3 playback and the Classic RFCOMM control channel cannot coexist**, and there is no pure BLE GATT service for ANC/EQ control.

### Verified Capabilities on Stock FW 2.3.1

| Capability | Status | Notes |
| --- | :---: | --- |
| Enable / disable LE Audio (LC3 48 kHz) | Yes | `94 00 00` alert enable followed by `48 0C 00 00` / `48 0C 01 00` confirmation |
| Automatic LE pairing mode without 5s touch hold | Yes | `94 00 00` -> `4C 00 02` -> `99 00 2F 01` -> `98 00 2F 01` (verified 3 consecutive times) |
| App-side ANC / EQ / DSEE control while LE Audio is active | No | `5B833E20` service absent; opening RFCOMM drops LC3 stream within 121 ms |
| Touch-sensor ANC / Ambient switching during LE Audio | Yes | Handled internally by the earbuds |
| `PC LE Audio` + `Phone Classic` cross-mode multipoint | Yes | `D6 D2` stays ON; PC 48 kHz stream stays alive during Phone Classic NC toggle |
| `PC Classic` + `Phone Classic` while `47 0C 00` is ON | Limited | Both ACLs attach, but `T2 36 00` reports only 1 slot (detected and guarded in `sony-mdr-core`) |

---

<details>
<summary><b>Hidden Packet 1 — Automatic LE Audio Pairing Mode Entry (<code>4C 00 02</code>)</b></summary>

<br>

Without holding both touch sensors for 5 seconds, the following minimal sequence puts both L and R earbuds into real LE Audio pairing mode (`AD Flags = 0x06`, `AD 0x2E CSIP RSI` present) **even starting from LE Audio OFF (`47 0C 01`)**. Verified 3 consecutive times on real hardware.

| Step | Dir | Table | Packet (hex) | Meaning |
| :---: | :---: | :---: | --- | --- |
| 1 | TX | T1 (`0x0C`) | `94 00 00` | `ALERT_SET_STATUS(FIXED_MESSAGE, ENABLE)` |
| 2 | TX | T1 (`0x0C`) | `4C 00 02` | `LEA_SET_EXTENDED_PARAM(TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD, DISCONNECT_CLASSIC_BY_PAIRING_LE)` |
| 3 | RX | T1 (`0x0C`) | `99 00 2F 01` | `ALERT_NTFY_PARAM(FIXED_MESSAGE, 0x2F, POSITIVE_NEGATIVE)` |
| 4 | TX | T1 (`0x0C`) | `98 00 2F 01` | `ALERT_SET_PARAM(FIXED_MESSAGE, 0x2F, POSITIVE)` |
| 5 | RX | T1 (`0x0C`) | `4D 00 00` | `LEA_NTFY_EXTENDED_PARAM(..., WILL_DISCONNECT)` -> Classic RFCOMM closes |

**Observed behavior:**
- After ~1-5 seconds, both `WF-1000XM4(LE Audio)_L` and `_R` advertise `AD Flags = 0x06` along with a 6-byte ephemeral `CSIP RSI` (`AD 0x2E`).
- `4C 00 02` also flips `CLASSIC_ONLY_LE_CLASSIC_SETTING` (`46 0C`) to **ON (`47 0C 00`)**.
- Classic pairing status (`T2 32 00`) remains `33 00 00 00` (off).
- Reconnecting over Classic RFCOMM immediately cancels the LE pairing advertisement (`0x06` + RSI) and reverts to `0x04`. Clients must hold off automatic Classic reconnection until LE pairing completes.
- Note on public codegen (`V2T1.hpp`): `LEASetExtParamSupportsA2dpLeaUniLeaBroad` mistakenly lists command ID `0x48`; the actual byte accepted by hardware is **`0x4C` (`LEA_SET_EXTENDED_PARAM`)**.

</details>

<details>
<summary><b>Hidden Packet 2 — LE Audio ON / OFF Switching Sequence (<code>48 0C</code>)</b></summary>

<br>

Sending `SETTING_CHANGE` (`0x01`) alone does not disable LE Audio on FW 2.3.1. `SETTING_AND_CONNECTION_METHOD_CHANGE` (`0x00`) with alert confirmation is required.

| Action | TX Sequence | Earbud Prompt (RX) | Confirm (TX) | Result |
| --- | --- | --- | --- | --- |
| **LE Audio ON (direct)** | `48 0C 00 01` | (none) | (none) | Direct enable (`SETTING_CHANGE=0x01`) used by Sony Light for XM4 |
| **LE Audio ON (confirmed)** | `94 00 00` -> `48 0C 00 00` | `99 00 2D 01` | `98 00 2D 01` | `49 0C 00` (ON), advertising `flag=0x04` (no RSI) |
| Standalone `0x00` write | `48 0C 00 00` | (none) | (none) | ACK only; setting stays `47 0C 01` |
| **LE Audio OFF** | `94 00 00` -> `48 0C 01 00` | `99 00 2C 01` | `98 00 2C 01` | `49 0C 01` (OFF), Classic restored |
| Failing OFF write | `94 00 00` -> `48 0C 01 01` | (none) | (none) | Setting stays `47 0C 00` (ON) |

> Combining standard pairing commands (`34 00 01 00`, `34 03 01 00`, `34 02 01 00`, `34 00 02 00`) with `48 0C 00 00` in either order leaves `AD Flags = 0x04` with no RSI.

</details>

<details>
<summary><b>Hidden Packet 3 — Newly Observed Read-Only Commands (<code>T1</code> / <code>T2</code>)</b></summary>

<br>

#### Responding commands
| Table | TX | Meaning | Summary |
| :---: | --- | --- | --- |
| T1 | `40 00` / `40 01` | `LEA_GET_CAPABILITY` | Returns Classic and L/R LE addresses (`41 00` / `41 01`) |
| T1 | `42 00` / `42 01` / `42 0C` | `LEA_GET_STATUS` | `43 00 00 02 02`, `43 01 00 02`, `43 0C 00` |
| T1 | `46 00` / `46 01` / `46 0C` | `LEA_GET_PARAM` | `WF-1000XM4`, `(LE Audio)_L`, `(LE Audio)_R` names and ON/OFF (`47 0C 00/01`) |
| T1 | `4A 00` / `4A 01` | `LEA_GET_EXTENDED_PARAM` | `4B 00` / `4B 01` |
| T2 | `60 00` / `60 01` | `LEA_GET_CAPABILITY` | Same L/R LE addresses as T1 `40 00` / `40 01` |
| T1 | `92 05` | `ALERT_GET_STATUS (LE_AUDIO_ALERT_NOTIFICATION)` | `93 05 00` |
| T1 | `12 00` | `COMMON_GET_STATUS` | `BT01` JSON payload |
| T1 | `E0 01` / `E2 00..02` / `E6 00..02` | `AUDIO_*` | `E7 00 01`, `E7 02 01`, etc. |
| T1 | `F0 06/0C/0E` / `F6 06/0C/0D/0E` | `SYS_*` | System capability/status replies |
| T2 | `40 01/03` / `46 01/03` | Peripheral extended info | Replies observed |

#### Support tables and non-responding probes
- `T1 0x06 0x00` (30 functions) and `T2 0x06 0x00` (3 functions: `0x41`, `0x30`, `0x31`) confirm `T1 0xE7`, `T2 0x33`, and `T2 0x60..0x69` are absent.
- `POWER 06/07/0B..0F`, `AUDIO 03..0B`, `T1 42 02/0D/0E/0F`, and `T2 66 00..05` returned no response; no hidden coexistence or Tandem-over-GATT flag was found.

</details>

<details>
<summary><b>Pure BLE GATT Control and <code>LC3</code> vs. <code>Classic RFCOMM</code> Coexistence Limits</b></summary>

<br>

#### 1. Full GATT service dump of bonded `LE_L` / `LE_R` (15 services)
- Standard / LE Audio: `1800`, `1801`, `180A`, `180F`, `1844`, `1846`, `184E`, `184F`, `1850`, `1853`, `1855`
- Google Fast Pair: `0000FE2C`
- Airoha RACE BLE: `DC405470` (`CHAR-0AirohaBLE` = `0x20` / `0x40`)
- Sony Vendor: `5B833E06` (`BLUETOOTH_IAP_CONNECTION_SERVICE`), `5B833E0A` (`BLUETOOTH_IAP_CONNECTION_MC_SERVICE`) — exposing only `5B833C10 [WRITE]` and `5B833C12 [NOTIFY]`
- **Absent**: `5B833E20` (`TANDEM_OVER_BLE_HPC_SERVICE`), `55359092` (private NC extension)
- Result: **Pure BLE GATT control of NC / EQ / multipoint is not possible on stock FW 2.3.1.**

#### 2. `Classic RFCOMM ch.9` + active `LC3` hardware tests
- **Opening RFCOMM during an active Windows LC3 stream**: While WASAPI consumed 48 kHz LC3 audio, opening `RFCOMM ch.9` dropped `LE_L` and `LE_R` **+121 ms** later (`T1 42 00`: `43 00 00 01 01` -> `45 00 00 02 02`).
- **Reconnecting `LE_L` / `LE_R` while RFCOMM is open**: Restores LE Audio endpoints, but immediately aborts the RFCOMM socket with `WinError 10053`.
- **Reverse direction (Android `LC3` + PC `RFCOMM`)**: Connecting PC `RFCOMM ch.9` while Android holds `LE_AUDIO_1` immediately drops both Android LE ACLs (`ACL LE:N`).
- Result: Locking earbud settings while LE Audio is connected directly matches the underlying firmware constraint.

</details>

<details>
<summary><b>Multipoint (<code>D6 D2</code>) and Cross-Mode Behavior</b></summary>

<br>

- `D6 D2` (`MULTIPOINT_SETTING`) remains `D7 D2 00 00` (ON) even while `47 0C 00` (LE ON) is enabled.
- **PC `LE Audio` + Phone `Classic` cross-mode**: While toggling NC over Classic on the phone, the PC maintained `LE_L`/`LE_R` and continued consuming a 48 kHz LC3 stream without interruption.
- **PC `Classic` + Phone `Classic` while `47 0C 00` is ON**: `T2 3C 00 01` returns `CONNECTION_SUCCESS` (`3D 00 01 10`) and both ACLs attach, but `T2 36 00` reports only one connected slot (`01`), hides the other (`00`), and drops PC `LE_L`/`LE_R`.
  - `crates/sony-mdr-core` detects this hidden-slot state and guards the local host from accidental unpairing.

</details>

<details>
<summary><b>Full Probe Logs and Streaming Capture (Rounds 1-3)</b></summary>

<br>

- **Full Round 2 table (141 probes) + Round 1 and 3 notes (sanitized)**:  
  [`docs/wf1000xm4-le-audio-research.md`](docs/wf1000xm4-le-audio-research.md)
- **Android LC3 48 kHz / dual-bud CIS streaming log (anonymized)**:  
  [`WF-1000XM4-LC3-20261219-231620.txt`](WF-1000XM4-LC3-20261219-231620.txt)

</details>

<details>
<summary><b>Safety Blocklist (Commands Never Sent)</b></summary>

<br>

To prevent bricks, factory resets, or lost pairings, the following command ranges were explicitly blocked during probing:

- `T1 0x30..0x3F` (`UPDT_*`: firmware update)
- `T1 0x24` (`POWER_SET_STATUS`: power off)
- `T1 0xF4 0x09` / `0xF8 0x09` (`RESET_SETTINGS`: factory reset)
- `T2 0x3C xx 0x02` (`UNPAIR`: remove pairing)

</details>

<details>
<summary><b>Offline Firmware Research Modules (<code>firmware/</code>)</b></summary>

<br>

> **Note**: This repository contains **no proprietary Sony firmware binaries, no installable update images, and no flashing tools**. All modules are strictly for offline ARM/Unicorn emulation tests.

- [`firmware/xm4-ncasm/`](firmware/xm4-ncasm/README.md): Offline Cortex-M4 NC/ASM handler and extended GATT table experiments (`test_thumb.py`, `test_gatt.py`).
- [`firmware/xm4-multipoint/`](firmware/xm4-multipoint/README.md): Offline LE Audio multipoint policy module and [`zephyr/`](firmware/xm4-multipoint/zephyr/README.md) LC3 host experiments.

</details>

---

## Security and Disclaimer

- All published documentation, logs, and unit tests have real Bluetooth MAC addresses, hostnames, device names, ephemeral CSIP RSIs, and local absolute paths removed or masked.
- Proprietary firmware binaries, build artifacts (`.so`, `.apk`, `.exe`), local configs, and keystores are excluded via `.gitignore`.
- This is an unofficial research project and alternative client, not affiliated with Sony Corporation. Use undocumented MDR commands at your own risk.

## License

[MIT License](LICENSE)
