# Sony Light — Enable LE Audio (LC3) on Sony WF-1000XM4

[![Rust](https://img.shields.io/badge/Rust-2021-orange?logo=rust)](https://www.rust-lang.org/)
[![UI](https://img.shields.io/badge/UI-egui%200.31-blue)](https://github.com/emilk/egui)
[![Platforms](https://img.shields.io/badge/Platforms-Windows%20%7C%20Android-2ea44f)](#build-and-run)
[![License](https://img.shields.io/badge/License-MIT-lightgrey)](LICENSE)

**English** | [한국어](README.ko.md)

Sony Light is an unofficial open-source app for Windows and Android that enables **Bluetooth LE Audio (LC3) on Sony WF-1000XM4**. We verified 48 kHz LC3 playback on both earbuds with stock firmware 2.3.1. No firmware modification is needed. Your phone or PC must support LE Audio.

[Setup guide](https://mihile.github.io/sony-light/) · [Download (Releases)](https://github.com/mihile/sony-light/releases/latest) · [Build and run](#build-and-run) · [Hardware test results](#about-wf-1000xm4-le-audio-lc3)

## How to enable LE Audio on WF-1000XM4

1. Wear both earbuds, connect over Classic Bluetooth and select **Control** in Sony Light.
2. Open **Connect → LE Audio (LC3)** and accept the pairing prompts. If pairing stalls, follow the [manual pairing steps](https://mihile.github.io/sony-light/#setup).
3. Play music, check for **LC3** in Sony Light and listen for sound in **both earbuds**. Basic pairing works without Shizuku.

## Features

- **Sound**: ANC / Ambient Sound (1-20) / Off, Focus on Voice, Auto Ambient (XM5/XM6), Wind Noise Reduction (V1), EQ, DSEE Extreme, Speak-to-Chat
- **Battery**: Single / L & R / Case levels, charging state, Battery Care
- **Connect**: Pairing mode, multipoint toggle, playback switch & lock, WF-1000XM4 LE Audio (LC3) switching and pairing
- **System**: Wear detection, auto power-off, L/R touch presets & ambient cycle, power off
- **Language**: Automatic English / Korean based on OS language or region (manual override in **App Settings → Language**)
- **Platform**: Windows tray, global hotkeys, Alternative A2DP Driver codec switch / Android stereo LE Audio recovery

## Optional 7.5 ms LC3 on Android

If voices sound doubled or distorted after playback resumes, try **7.5 ms LC3 with Low Latency**. On a Galaxy S25 Edge (Android 17) with WF-1000XM4 firmware 2.3.1, the listener heard distortion **roughly once in three tries with the option off** and **none with it on**. The total number of trials was not recorded.

1. Connect the XM4 over LE Audio and start Shizuku on the phone.
2. In Sony Light, open **App Settings → Use Shizuku** and grant access.
3. Open **Connect → 7.5ms Anti-Distortion Codec**. Turn it on to request **48 kHz, 90 bytes per ear per frame, 192 kbps stereo**.

The switch requires Android 13+, a running Shizuku service and permission. To restore the default codec, **turn off the 7.5 ms switch before disabling Shizuku**. Disabling Shizuku alone leaves the phone’s codec preference in place.

**Low Latency runs automatically** for the XM4 via the companion `xm4keep` helper APK (`com.sonylight.xm4keep`), even without Shizuku — while keeping `com.sonylight.app` in `audio` category so WF-1000XM6 multipoint is unaffected. Install both APKs and grant Nearby devices (`BLUETOOTH_CONNECT`) permission to `xm4keep`. If Android prompts you to start it, tap the notification. High Reliability caused severe distortion in both ears in an earlier 7.5 ms test. Sony Light keeps the low-latency service active while the option is on and no longer disconnects a working earbud to force a particular connection order.

[Listening comparison, earlier measurements and verification steps](docs/wf1000xm4-lc3-75ms-20261225.md)

## Structure

```text
crates/
  sony-mdr-core/   # MDR v1/v2 codec, ARQ session, state engine
  sony-ui/         # Shared egui UI (Windows & Android)
  sony-desktop/    # Win32 RFCOMM, WinRT LE monitor, tray, hotkeys
  sony-android/    # Android cdylib (eframe + JNI)
  android/app/     # Minimal Kotlin RFCOMM / LE recovery bridge
  android/xm4keep/ # Dedicated CATEGORY_GAME helper APK for XM4 Low Latency
firmware/          # Offline ARM/Unicorn lab (no Sony firmware binaries)
docs/              # LE Audio experiments, measurements and test reports
```

## Download or Build

Pre-built binaries (`sony-light.exe`, `sony-light-android-arm64.apk`, and `sony-light-xm4keep.apk`) are available on [GitHub Releases](https://github.com/mihile/sony-light/releases/latest).

## Build and Run

```powershell
# Windows
cargo test --workspace --lib --bins
cargo run -p sony-desktop
cargo build -p sony-desktop --release   # -> target\release\sony-light.exe

# Android (requires NDK + JDK)
.\build-android.ps1
adb install -r android\app\build\outputs\apk\debug\app-debug.apk
# Optional helper APK for automatic WF-1000XM4 Low Latency mode:
adb install -r android\xm4keep\build\outputs\apk\debug\xm4keep-debug.apk
adb shell pm grant com.sonylight.xm4keep android.permission.BLUETOOTH_CONNECT
```

### WF-1000XM6 Notes

- **Multipoint playback lock (Windows and Android)** — If the saved device shows **Lock pending** while the other device is selected, Sony Light checks the playback source and both lock settings again. If only source keeping has reset, it requests the saved source once, keeps both devices connected and waits for the earbuds to confirm the source before locking it. A full unlock on the other device is respected.
- **Background monitoring (Android)** — While Sony Light controls the XM6 and a playback device is locked, a foreground service checks the source when playback changes or the screen turns off. Brief changes between videos are checked again after 350 ms. Unlock playback or release control to stop monitoring.
- **Verification** — With a Galaxy S25 Edge and Windows PC connected, the phone lock survived releasing and reacquiring control. When Android still reported both earbuds connected after the right LE link timed out, Sony Light restored the right link while the left kept streaming. Two screen-off tests showed no repeat link loss. The logs could not rule out brief PC audio between videos. Windows protocol tests cover Classic RFCOMM and BLE, including a missing saved lock and an unlock from the other device.
- **Closing the app (Android)** — Removing Sony Light from Recents now stops the native event loop. In two tests with the lock monitor active, the activity closed in 25 ms and 17 ms. The previous hang triggered an Android “App isn't responding” warning after 30 seconds.
- **Codec switching**: Displays live media route/codec. On Windows with Alternative A2DP Driver 1.8.x (AAC + LDAC), switches from the header codec control.
- **One earbud stuck connecting (Android 17+)** — In **App Settings → Connection Recovery**, approve both earbuds and select the affected side. When diagnostics identify the pair, manual recovery is available even with one side offline. It may refresh the GATT cache and briefly disconnect both earbuds.
- **Stereo LE recovery (Android 13+)**: Reconnects a dropped single bud after 4s during playback. Optional `DUMP` permission enables dropped-stream detection on Android 17+ (no raw output saved/sent):
  `adb shell pm grant com.sonylight.app android.permission.DUMP`

---

## About WF-1000XM4 LE Audio (LC3)

Stock **WF-1000XM4 (FW 2.3.1)** hides LE Audio in the UI, but undocumented **Table 1 `LEA_*` packets** enable dual-bud 48 kHz LC3 streaming and touch-free LE pairing. However, **active LC3 and Classic RFCOMM cannot coexist**, and there is no pure BLE GATT control service.

| Capability (FW 2.3.1) | Status | Notes |
| --- | :---: | --- |
| LE Audio ON / OFF (LC3 48 kHz) | Yes | `48 0C 00 01` (direct ON) or `48 0C` + alert confirm |
| LE pairing mode without 5s touch | Yes | `94 00 00` -> `4C 00 02` -> `98 00 2F 01` (3/3 verified) |
| App ANC / EQ / DSEE during LC3 | No | No `5B833E20` service; RFCOMM kills LC3 in 121 ms |
| Touch-sensor ANC / Ambient in LC3 | Yes | Handled on-device |
| `PC LE Audio` + `Phone Classic` | Yes | `D6 D2` stays ON; PC 48 kHz stream survives Classic NC toggle |
| `PC Classic` + `Phone Classic` (`47 0C 00`) | Limited | `T2 36 00` hides 1 slot (guarded in `sony-mdr-core`) |

<details>
<summary><b>Packet Reference — LE Audio ON / OFF (<code>48 0C</code>)</b></summary>

<br>

Byte format: `LEA_SET_PARAM (0x48)` | `param` | `value` | `action`

- `param = 0x0C` (`CLASSIC_ONLY_LE_CLASSIC_SETTING`)
- `value = 0` (LE Audio ON) | `value = 1` (LE Audio OFF / Classic only)
- `action = 0` (`SETTING_AND_CONNECTION_METHOD_CHANGE`) | `action = 1` (`SETTING_CHANGE`)

Alert format:
- `ALERT_SET_STATUS (0x94)` | `0x00` (`FIXED_MESSAGE`) | `status = 0` (ENABLE) / `1` (DISABLE)
- `ALERT_NTFY_PARAM (0x99)` / `ALERT_SET_PARAM (0x98)` | `0x00` (`FIXED_MESSAGE`) | `msg` | `type/action = 1` (`POSITIVE_NEGATIVE` / `POSITIVE`)

| Goal | TX | RX Prompt | TX Confirm | Result |
| --- | --- | --- | --- | --- |
| **LE ON (direct)** | `48 0C 00 01` (`value=0, action=1`) | - | - | Immediate ON (used by Sony Light on XM4) |
| **LE ON (confirm)** | `94 00 00` -> `48 0C 00 00` (`value=0, action=0`) | `99 00 2D 01` | `98 00 2D 01` | `49 0C 00` (ON), ad `flag=0x04` (no RSI) |
| `0x00` alone | `48 0C 00 00` (`value=0, action=0`) | - | - | ACK only; stays `47 0C 01` |
| **LE OFF** | `94 00 00` -> `48 0C 01 00` (`value=1, action=0`) | `99 00 2C 01` | `98 00 2C 01` | `49 0C 01` (OFF), Classic restored |
| OFF fail | `94 00 00` -> `48 0C 01 01` (`value=1, action=1`) | - | - | Stays `47 0C 00` (ON) |

Readback (`LEA_GET_PARAM`): `46 0C` -> `47 0C 00` (`ON`) / `47 0C 01` (`OFF`).

</details>

<details>
<summary><b>Packet Reference — Auto LE Pairing Mode (<code>4C 00 02</code>)</b></summary>

<br>

Byte format: `LEA_SET_EXTENDED_PARAM (0x4C)` | `param = 0x00` (`TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD`) | `action = 2` (`DISCONNECT_CLASSIC_BY_PAIRING_LE`)

| Step | Dir | Hex | Meaning |
| :---: | :---: | --- | --- |
| 1 | TX | `94 00 00` | `ALERT_SET_STATUS`: `FIXED_MESSAGE=0x00`, `status=0` (ENABLE) |
| 2 | TX | `4C 00 02` | `LEA_SET_EXTENDED_PARAM`: `param=0x00`, `action=2` |
| 3 | RX | `99 00 2F 01` | `ALERT_NTFY_PARAM`: `msg=0x2F`, `type=1` (`POSITIVE_NEGATIVE`) |
| 4 | TX | `98 00 2F 01` | `ALERT_SET_PARAM`: `msg=0x2F`, `action=1` (`POSITIVE`) |
| 5 | RX | `4D 00 00` | `LEA_NTFY_EXTENDED_PARAM`: `WILL_DISCONNECT` -> RFCOMM closes |

- Works even from LE OFF (`47 0C 01`) and also flips `46 0C` to ON (`47 0C 00`).
- After ~1-5s, both L & R advertise `AD Flags=0x06` + ephemeral 6B `CSIP RSI` (`AD 0x2E`).
- Classic pairing (`T2 32 00`) stays `33 00 00 00` (off). Reconnecting Classic RFCOMM cancels LE pairing (`0x06` -> `0x04`).
- Note: `V2T1.hpp` codegen mislabels this command as `0x48`; hardware requires `0x4C`.
- Standard pairing (`34 00 01 00`, `34 03 01 00`, `34 02 01 00`, `34 00 02 00`) never triggers `0x06` + RSI.

</details>

<details>
<summary><b>Read-Only Commands &amp; Support Table Findings (<code>T1</code> / <code>T2</code>)</b></summary>

<br>

| Table | TX | Meaning | Reply |
| :---: | --- | --- | --- |
| T1 | `40 00` / `40 01` | `LEA_GET_CAPABILITY` | Classic + L/R LE addresses |
| T1 | `42 00` / `42 01` / `42 0C` | `LEA_GET_STATUS` | `43 00 00 02 02`, `43 01 00 02`, `43 0C 00` |
| T1 | `46 00` / `46 01` / `46 0C` | `LEA_GET_PARAM` | Device/LE names, `47 0C 00/01` |
| T1 | `4A 00` / `4A 01` | `LEA_GET_EXTENDED_PARAM` | `4B 00` / `4B 01` |
| T2 | `60 00` / `60 01` | `LEA_GET_CAPABILITY` | Same L/R LE addresses as T1 `40` |
| T1 | `92 05` | `ALERT_GET_STATUS` (`LE_AUDIO_ALERT_NOTIFICATION`) | `93 05 00` |
| T1 | `12 00` | `COMMON_GET_STATUS` | `BT01` JSON |
| T1 | `E0 01`, `E2 00..02`, `E6 00..02` | `AUDIO_*` | `E7 00 01`, `E7 02 01` |
| T1 | `F0 06/0C/0E`, `F6 06/0C/0D/0E` | `SYS_*` | System info |
| T2 | `40 01/03`, `46 01/03` | Peripheral extended | Replies observed |

Support tables (`T1 0x06 0x00`: 30 funcs, `T2 0x06 0x00`: `0x41`, `0x30`, `0x31`) confirm `T1 0xE7`, `T2 0x33`, `T2 0x60..0x69` are absent. `POWER 06/07/0B..0F`, `AUDIO 03..0B`, `T1 42 02/0D/0E/0F`, and `T2 66 00..05` gave no reply.

</details>

<details>
<summary><b>GATT Services, Coexistence &amp; Multipoint Limits</b></summary>

<br>

- **GATT (bonded `LE_L`/`LE_R`, 15 services)**: `1800`, `1801`, `180A`, `180F`, `1844`, `1846`, `184E`, `184F`, `1850`, `1853`, `1855`, `0000FE2C` (Fast Pair), `DC405470` (Airoha RACE), `5B833E06`/`5B833E0A` (Sony IAP: `5B833C10 [WRITE]`, `5B833C12 [NOTIFY]` only). **Missing**: `5B833E20` (`TANDEM_OVER_BLE_HPC_SERVICE`), `55359092`.
- **LC3 vs. RFCOMM ch.9**:
  - Windows WASAPI 48 kHz LC3 drops **+121 ms** after RFCOMM opens (`LE_L=0, LE_R=0`, `43 00 00 01 01` -> `45 00 00 02 02`).
  - Reconnecting `LE_L`/`LE_R` while RFCOMM is open aborts RFCOMM with `WinError 10053`.
  - Android `LE_AUDIO_1` drops both LE ACLs (`ACL LE:N`) when PC opens RFCOMM ch.9.
- **Multipoint (`D6 D2`)**: Stays `D7 D2 00 00` (ON) with `47 0C 00`. PC LE Audio + Phone Classic stays alive concurrently; PC Classic + Phone Classic under `47 0C 00` hides 1 slot in `T2 36 00` (`00` instead of `01`) and drops PC LE.

</details>

<details>
<summary><b>Logs, Safety Blocklist &amp; Offline Firmware Lab</b></summary>

<br>

- **Probe log (Round 1-3, sanitized)**: [`docs/wf1000xm4-le-audio-research.md`](docs/wf1000xm4-le-audio-research.md)
- **Android LC3 48 kHz CIS log (anonymized)**: [`WF-1000XM4-LC3-20261219-231620.txt`](WF-1000XM4-LC3-20261219-231620.txt)
- **Never sent (blocked)**: `T1 0x30..0x3F` (`UPDT_*`), `T1 0x24` (`POWER_SET_STATUS`), `T1 0xF4/0xF8 0x09` (`RESET_SETTINGS`), `T2 0x3C xx 0x02` (`UNPAIR`)
- **Offline modules (no Sony firmware binaries / non-flashable)**: [`firmware/xm4-ncasm/`](firmware/xm4-ncasm/README.md), [`firmware/xm4-multipoint/`](firmware/xm4-multipoint/README.md), [`zephyr/`](firmware/xm4-multipoint/zephyr/README.md)

</details>

---

## Security &amp; License

- All MAC addresses, hostnames, device names, ephemeral RSIs, and local paths are masked or excluded via `.gitignore`.
- Unofficial research project, not affiliated with Sony Corporation. Use undocumented commands at your own risk.
- Licensed under [MIT](LICENSE).
