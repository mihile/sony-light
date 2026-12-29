# Sony Light — 소니 WF-1000XM4 LE 오디오(LC3) 활성화

[![Rust](https://img.shields.io/badge/Rust-2021-orange?logo=rust)](https://www.rust-lang.org/)
[![UI](https://img.shields.io/badge/UI-egui%200.31-blue)](https://github.com/emilk/egui)
[![Platforms](https://img.shields.io/badge/Platforms-Windows%20%7C%20Android-2ea44f)](#빌드-및-실행)
[![License](https://img.shields.io/badge/License-MIT-lightgrey)](LICENSE)

[English](README.md) | **한국어**

Sony Light는 Windows와 Android에서 **소니 WF-1000XM4의 LE Audio(LC3)** 를 활성화하는 비공식 오픈 소스 앱입니다. 순정 펌웨어 2.3.1에서 펌웨어 개조 없이 양쪽 이어버드로 48 kHz LC3 재생을 확인했습니다. 폰이나 PC도 LE 오디오를 지원해야 합니다.

[한국어 설정 가이드](https://mihile.github.io/sony-light/ko/) · [다운로드 (Releases)](https://github.com/mihile/sony-light/releases/latest) · [빌드 및 실행](#빌드-및-실행) · [실기 검증 기록](#about-wf-1000xm4-le-audio-lc3)

## WF-1000XM4에서 LE 오디오 켜기

1. 양쪽 이어버드를 착용하고 일반 블루투스로 연결한 뒤 Sony Light에서 **제어하기**를 누릅니다.
2. **연결 → LE 오디오 (LC3)** 를 켜고 페어링 요청을 승인합니다. 자동 연결이 안 되면 [수동 페어링 안내](https://mihile.github.io/sony-light/ko/#setup)를 확인하세요.
3. 음악을 재생하면서 **LC3 표시**와 **좌우 소리**를 모두 확인하세요. 기본 페어링에는 Shizuku가 필요 없습니다.

## 주요 기능

- **사운드**: ANC / 주변 사운드(1~20) / 끄기, 음성 집중, 자동 주변 사운드(XM5/XM6), 바람 소리 감소(V1), EQ, DSEE Extreme, Speak-to-Chat
- **배터리**: 단일 / L·R / 케이스 잔량, 충전 상태, 배터리 관리(Battery Care)
- **연결**: 페어링 모드, 멀티포인트 토글, 재생 기기 전환·잠금, WF-1000XM4 LE Audio (LC3) 전환 및 자동 페어링
- **시스템**: 착용 감지, 자동 전원 끄기, 좌/우 터치 프리셋·주변 사운드 전환 모드, 전원 끄기
- **언어**: OS 언어·지역(한국 `ko`/`KR`)에 따라 한국어/영어 자동 선택 (**앱 설정 → 언어**에서 수동 전환 가능)
- **플랫폼**: Windows 트레이·전역 단축키·Alternative A2DP Driver 코덱 전환 / Android LE Audio 좌우 자동 복구

## 선택 사항 · Android에서 7.5 ms LC3 사용하기

재생을 다시 시작할 때 목소리가 겹쳐 들리거나 소리가 깨진다면 **저지연과 7.5 ms LC3를 함께** 사용해 보세요. 갤럭시 S25 Edge(Android 17)와 WF-1000XM4(펌웨어 2.3.1)로 비교 청취했을 때, **끄면 약 3번 중 1번 왜곡이 들렸고 켰을 때는 한 번도 들리지 않았습니다.** 전체 시도 횟수는 기록하지 않았습니다.

1. XM4를 LE 오디오로 연결하고 휴대폰에서 Shizuku 서비스를 시작합니다.
2. Sony Light의 **앱 설정 → Shizuku 사용**을 켜고 권한을 승인합니다.
3. **연결 → 7.5ms 왜곡 방지 코덱**을 켭니다. 앱이 **48 kHz, 한쪽당 프레임당 90바이트, 스테레오 합산 192 kbps**를 요청합니다.

Android 13 이상에서 Shizuku 서비스가 실행 중이고 권한을 승인해야 스위치를 사용할 수 있습니다. 기본 코덱으로 돌아가려면 **Shizuku 사용을 끄기 전에 7.5ms 스위치부터 끄세요.** Shizuku만 끄면 휴대폰에 저장된 코덱 설정은 유지됩니다.

XM4에서는 Shizuku 없이도 전용 도우미 APK(`com.sonylight.xm4keep`)를 통해 **저지연 모드가 자동으로 동작합니다**(메인 앱은 `audio` 카테고리를 유지해 WF-1000XM6 멀티포인트에 영향을 주지 않습니다). 메인 앱과 `xm4keep` APK를 함께 설치하고 `xm4keep`에 ‘근처 기기’(`BLUETOOTH_CONNECT`) 권한을 허용해 주세요. 시작을 요청하는 알림이 뜨면 눌러 주세요. 앞선 실험에서 고신뢰도와 7.5 ms를 함께 사용하자 양쪽 모두 심하게 깨졌습니다. 이제 7.5 ms를 켜면 저지연 서비스를 유지하고, 좌우 연결 순서를 맞추려고 이미 연결된 이어버드를 끊지 않습니다.

[비교 청취 결과와 이전 측정값, 검증 방법](docs/wf1000xm4-lc3-75ms-20261225.ko.md)

## 구조

```text
crates/
  sony-mdr-core/   # MDR v1/v2 코덱, ARQ 세션, 상태 엔진
  sony-ui/         # Windows/Android 공유 egui UI
  sony-desktop/    # Win32 RFCOMM, WinRT LE 감시, 트레이, 단축키
  sony-android/    # Android cdylib (eframe + JNI)
  android/app/     # 최소 Kotlin RFCOMM / LE 복구 브릿지
  android/xm4keep/ # XM4 저지연 전용 CATEGORY_GAME 도우미 APK
firmware/          # 오프라인 ARM/Unicorn 실험 모듈 (순정 펌웨어 미포함)
docs/              # LE 오디오 실험, 측정값과 테스트 보고서
```

## 다운로드 또는 빌드

미리 빌드된 파일(`sony-light.exe`, `sony-light-android-arm64.apk`, `sony-light-xm4keep.apk`)은 [GitHub Releases](https://github.com/mihile/sony-light/releases/latest)에서 바로 내려받을 수 있습니다.

## 빌드 및 실행

```powershell
# Windows
cargo test --workspace --lib --bins
cargo run -p sony-desktop
cargo build -p sony-desktop --release   # -> target\release\sony-light.exe

# Android (NDK + JDK 필요)
.\build-android.ps1
adb install -r android\app\build\outputs\apk\debug\app-debug.apk
# WF-1000XM4 자동 저지연용 도우미 APK (선택):
adb install -r android\xm4keep\build\outputs\apk\debug\xm4keep-debug.apk
adb shell pm grant com.sonylight.xm4keep android.permission.BLUETOOTH_CONNECT
```

### WF-1000XM6 참고

- **멀티포인트 재생 잠금(Windows 및 Android)** — 잠가 둔 기기에 ‘잠금 대기’가 뜨고 다른 기기가 재생 기기로 표시되면 Sony Light가 재생 기기와 잠금 설정 두 가지를 다시 읽습니다. 자동 넘김 차단이 유지된 채 재생 기기 고정만 풀렸다면 양쪽 연결을 유지하면서 저장된 기기로 한 번만 전환을 요청합니다. 이어폰이 전환을 확인하면 다시 잠급니다. 다른 기기에서 잠금을 완전히 해제한 경우에는 그대로 둡니다.
- **백그라운드 잠금 확인(Android)** — Sony Light가 XM6를 제어하고 재생 기기가 잠겨 있으면 포그라운드 서비스가 재생 상태가 바뀌거나 화면이 꺼질 때 재생 기기를 확인합니다. 영상 사이에 다른 기기가 잠시 표시되면 350ms 뒤에 다시 확인합니다. 잠금이나 기기 제어를 해제하면 서비스가 종료됩니다.
- **검증 결과** — Galaxy S25 Edge와 Windows PC를 함께 연결한 상태에서 제어를 해제한 뒤 다시 연결해도 폰 잠금이 유지됐습니다. 오른쪽 LE 연결이 끊겼는데도 Android가 양쪽을 연결됨으로 표시한 상황에서는 왼쪽 재생을 유지하면서 오른쪽만 복구했습니다. 화면을 두 번 끈 기록에서 연결 끊김은 재발하지 않았습니다. 영상 사이에 PC 소리가 잠깐 들렸는지는 로그만으로 확인할 수 없었습니다. Windows에서는 Classic RFCOMM과 BLE 모의 테스트로 저장된 잠금이 없는 경우와 다른 기기에서 잠금을 해제한 경우도 확인했습니다.
- **앱 종료(Android)** — 최근 앱에서 Sony Light를 제거할 때 화면 처리가 멈춰 30초 뒤 ‘앱이 응답하지 않음’ 경고가 뜨던 문제를 수정했습니다. 잠금 서비스가 실행 중인 상태에서 두 번 테스트한 결과 화면 종료 처리에 각각 25ms와 17ms가 걸렸습니다.
- **코덱 전환**: 실제 출력 경로와 코덱을 표시합니다. Windows Alternative A2DP Driver 1.8.x(AAC/LDAC) 환경에서는 상단 버튼으로 전환할 수 있습니다.
- **한쪽이 연결 중에 멈춘 경우(Android 17 이상)** — **앱 설정 → 연결 오류 복구**에서 양쪽 기기 연동을 승인하고 문제가 있는 쪽의 재연결을 누르세요. 진단 정보로 좌우를 식별하면 한쪽만 연결돼 있어도 수동 복구가 가능합니다. 이 과정에서 GATT 캐시를 갱신하고 양쪽 연결을 잠시 끊을 수 있습니다.
- **좌우 LE 복구 (Android 13+)**: 재생 중 한쪽 연결이 끊기면 4초 후 1회 자동 재연결합니다. Android 17+ 스트림 누락 진단(원문 저장/전송 없음)은 선택적으로 권한을 부여합니다:
  `adb shell pm grant com.sonylight.app android.permission.DUMP`

---

## About WF-1000XM4 LE Audio (LC3)

순정 **WF-1000XM4 (FW 2.3.1)** 는 UI에 LE Audio 옵션이 없지만, 숨겨진 **Table 1 `LEA_*` 패킷**으로 양쪽 48 kHz LC3 스트리밍과 수동 터치 없는 LE 페어링 진입이 가능합니다. 단, **활성 LC3와 Classic RFCOMM은 동시 유지가 불가**하며 순수 BLE GATT 제어 서비스도 없습니다.

| 기능 (FW 2.3.1) | 가능 | 비고 |
| --- | :---: | --- |
| LE Audio ON / OFF (LC3 48 kHz) | 가능 | `48 0C 00 01` (직접 ON) 또는 `48 0C` + 알림 확인 |
| 터치(5초) 없는 LE 페어링 진입 | 가능 | `94 00 00` -> `4C 00 02` -> `98 00 2F 01` (3/3 검증) |
| LC3 유지 중 앱 ANC / EQ / DSEE 제어 | 불가 | `5B833E20` 부재; RFCOMM 개방 121 ms 후 LC3 해제 |
| LC3 유지 중 터치 ANC / 주변 사운드 | 가능 | 이어버드 자체 제어 |
| `PC LE Audio` + `폰 Classic` | 가능 | `D6 D2` ON 유지; 폰 NC 토글 중 PC 48 kHz 유지 |
| `PC Classic` + `폰 Classic` (`47 0C 00`) | 제한 | `T2 36 00`이 1슬롯을 숨김 (`sony-mdr-core`에서 보호) |

<details>
<summary><b>패킷 명세 — LE Audio ON / OFF (<code>48 0C</code>)</b></summary>

<br>

바이트 형식: `LEA_SET_PARAM (0x48)` | `param` | `value` | `action`

- `param = 0x0C` (`CLASSIC_ONLY_LE_CLASSIC_SETTING`)
- `value = 0` (LE Audio ON) | `value = 1` (LE Audio OFF / Classic 전용)
- `action = 0` (`SETTING_AND_CONNECTION_METHOD_CHANGE`) | `action = 1` (`SETTING_CHANGE`)

알림 형식:
- `ALERT_SET_STATUS (0x94)` | `0x00` (`FIXED_MESSAGE`) | `status = 0` (ENABLE) / `1` (DISABLE)
- `ALERT_NTFY_PARAM (0x99)` / `ALERT_SET_PARAM (0x98)` | `0x00` (`FIXED_MESSAGE`) | `msg` | `type/action = 1` (`POSITIVE_NEGATIVE` / `POSITIVE`)

| 목적 | TX | RX 확인 요청 | TX 승인 | 결과 |
| --- | --- | --- | --- | --- |
| **LE ON (직접)** | `48 0C 00 01` (`value=0, action=1`) | - | - | 즉시 ON (Sony Light XM4 실제 사용) |
| **LE ON (확인)** | `94 00 00` -> `48 0C 00 00` (`value=0, action=0`) | `99 00 2D 01` | `98 00 2D 01` | `49 0C 00` (ON), 광고 `flag=0x04` (RSI 없음) |
| `0x00` 단독 | `48 0C 00 00` (`value=0, action=0`) | - | - | ACK만 수신, `47 0C 01` 유지 |
| **LE OFF** | `94 00 00` -> `48 0C 01 00` (`value=1, action=0`) | `99 00 2C 01` | `98 00 2C 01` | `49 0C 01` (OFF), Classic 복귀 |
| OFF 실패 | `94 00 00` -> `48 0C 01 01` (`value=1, action=1`) | - | - | `47 0C 00` (ON) 유지 |

조회(`LEA_GET_PARAM`): `46 0C` -> `47 0C 00` (`ON`) / `47 0C 01` (`OFF`).

</details>

<details>
<summary><b>패킷 명세 — LE 페어링 모드 자동 진입 (<code>4C 00 02</code>)</b></summary>

<br>

바이트 형식: `LEA_SET_EXTENDED_PARAM (0x4C)` | `param = 0x00` (`TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD`) | `action = 2` (`DISCONNECT_CLASSIC_BY_PAIRING_LE`)

| 순서 | 방향 | Hex | 의미 |
| :---: | :---: | --- | --- |
| 1 | TX | `94 00 00` | `ALERT_SET_STATUS`: `FIXED_MESSAGE=0x00`, `status=0` (ENABLE) |
| 2 | TX | `4C 00 02` | `LEA_SET_EXTENDED_PARAM`: `param=0x00`, `action=2` |
| 3 | RX | `99 00 2F 01` | `ALERT_NTFY_PARAM`: `msg=0x2F`, `type=1` (`POSITIVE_NEGATIVE`) |
| 4 | TX | `98 00 2F 01` | `ALERT_SET_PARAM`: `msg=0x2F`, `action=1` (`POSITIVE`) |
| 5 | RX | `4D 00 00` | `LEA_NTFY_EXTENDED_PARAM`: `WILL_DISCONNECT` -> RFCOMM 종료 |

- LE OFF(`47 0C 01`)에서도 동작하며, 동시에 `46 0C`를 ON(`47 0C 00`)으로 변경합니다.
- 1~5초 후 L·R 양쪽이 `AD Flags=0x06` + 6바이트 임시 `CSIP RSI`(`AD 0x2E`)를 광고합니다.
- Classic 페어링(`T2 32 00`)은 `33 00 00 00`(꺼짐)을 유지하며, Classic 재연결 시 LE 페어링 광고(`0x06`)가 취소됩니다.
- 참고: `V2T1.hpp` 코드젠은 `0x48`로 잘못 표기돼 있으나 실제 동작 바이트는 `0x4C`입니다.
- 일반 페어링(`34 00 01 00`, `34 03 01 00`, `34 02 01 00`, `34 00 02 00`)은 `0x06` + RSI를 만들지 못합니다.

</details>

<details>
<summary><b>읽기 전용 명령 &amp; 기능표 확인 (<code>T1</code> / <code>T2</code>)</b></summary>

<br>

| 테이블 | TX | 의미 | 응답 |
| :---: | --- | --- | --- |
| T1 | `40 00` / `40 01` | `LEA_GET_CAPABILITY` | Classic 및 L/R LE 주소 |
| T1 | `42 00` / `42 01` / `42 0C` | `LEA_GET_STATUS` | `43 00 00 02 02`, `43 01 00 02`, `43 0C 00` |
| T1 | `46 00` / `46 01` / `46 0C` | `LEA_GET_PARAM` | 기기/LE 이름, `47 0C 00/01` |
| T1 | `4A 00` / `4A 01` | `LEA_GET_EXTENDED_PARAM` | `4B 00` / `4B 01` |
| T2 | `60 00` / `60 01` | `LEA_GET_CAPABILITY` | T1 `40`과 동일한 L/R LE 주소 |
| T1 | `92 05` | `ALERT_GET_STATUS` (`LE_AUDIO_ALERT_NOTIFICATION`) | `93 05 00` |
| T1 | `12 00` | `COMMON_GET_STATUS` | `BT01` JSON |
| T1 | `E0 01`, `E2 00..02`, `E6 00..02` | `AUDIO_*` | `E7 00 01`, `E7 02 01` |
| T1 | `F0 06/0C/0E`, `F6 06/0C/0D/0E` | `SYS_*` | 시스템 정보 |
| T2 | `40 01/03`, `46 01/03` | 주변기기 확장 정보 | 응답 확인 |

기능표(`T1 0x06 0x00`: 30개, `T2 0x06 0x00`: `0x41`, `0x30`, `0x31`)상 `T1 0xE7`, `T2 0x33`, `T2 0x60..0x69`는 미지원이며, `POWER 06/07/0B..0F`, `AUDIO 03..0B`, `T1 42 02/0D/0E/0F`, `T2 66 00..05`는 무응답입니다.

</details>

<details>
<summary><b>GATT 서비스, 공존 &amp; 멀티포인트 한계</b></summary>

<br>

- **GATT (`LE_L`/`LE_R`, 15개)**: `1800`, `1801`, `180A`, `180F`, `1844`, `1846`, `184E`, `184F`, `1850`, `1853`, `1855`, `0000FE2C`(Fast Pair), `DC405470`(Airoha RACE), `5B833E06`/`5B833E0A`(Sony IAP: `5B833C10 [WRITE]`, `5B833C12 [NOTIFY]`만 노출). **부재**: `5B833E20`(`TANDEM_OVER_BLE_HPC_SERVICE`), `55359092`.
- **LC3 vs RFCOMM ch.9**:
  - Windows WASAPI 48 kHz LC3는 RFCOMM 개방 **+121 ms** 후 해제(`LE_L=0, LE_R=0`, `43 00 00 01 01` -> `45 00 00 02 02`).
  - RFCOMM 중 `LE_L`/`LE_R` 재연결 시 RFCOMM 소켓이 `WinError 10053`으로 종료.
  - Android `LE_AUDIO_1` 활성 중 PC가 RFCOMM ch.9 접속 시 양쪽 LE ACL 해제(`ACL LE:N`).
- **멀티포인트 (`D6 D2`)**: `47 0C 00` 상태에서도 `D7 D2 00 00`(ON) 유지. PC LE Audio + 폰 Classic 동시 유지 가능; `47 0C 00` 상태에서 양쪽 Classic 연결 시 `T2 36 00`이 1슬롯을 `00`으로 숨기고 PC LE가 해제됩니다.

</details>

<details>
<summary><b>로그, 차단 목록 &amp; 오프라인 펌웨어 모듈</b></summary>

<br>

- **프로브 로그 (Round 1~3, 마스킹)**: [`docs/wf1000xm4-le-audio-research.md`](docs/wf1000xm4-le-audio-research.md)
- **Android LC3 48 kHz CIS 로그 (익명화)**: [`WF-1000XM4-LC3-20261219-231620.txt`](WF-1000XM4-LC3-20261219-231620.txt)
- **미전송(차단)**: `T1 0x30..0x3F`(`UPDT_*`), `T1 0x24`(`POWER_SET_STATUS`), `T1 0xF4/0xF8 0x09`(`RESET_SETTINGS`), `T2 0x3C xx 0x02`(`UNPAIR`)
- **오프라인 모듈 (순정 바이너리 없음 / 설치 불가)**: [`firmware/xm4-ncasm/`](firmware/xm4-ncasm/README.md), [`firmware/xm4-multipoint/`](firmware/xm4-multipoint/README.md), [`zephyr/`](firmware/xm4-multipoint/zephyr/README.md)

</details>

---

## 보안 및 라이선스

- 모든 MAC 주소, 호스트명, 기기명, 임시 RSI, 로컬 경로는 마스킹하거나 `.gitignore`로 제외했습니다.
- Sony Corporation과 무관한 비공식 연구 프로젝트이며, 비공식 명령 사용 책임은 사용자에게 있습니다.
- [MIT License](LICENSE)
