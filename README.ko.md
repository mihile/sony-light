# Sony Light

[![Rust](https://img.shields.io/badge/Rust-2021-orange?logo=rust)](https://www.rust-lang.org/)
[![UI](https://img.shields.io/badge/UI-egui%200.31-blue)](https://github.com/emilk/egui)
[![Platforms](https://img.shields.io/badge/Platforms-Windows%20%7C%20Android-2ea44f)](#빌드-및-실행)
[![License](https://img.shields.io/badge/License-MIT-lightgrey)](LICENSE)

[English](README.md) | **한국어**

가볍고 빠른 **Sony | Sound Connect** 대체 앱이자, **WF-1000XM4 (FW 2.3.1)의 숨겨진 LE Audio (LC3) 동작을 실기 검증한 연구 기록**입니다.  
**Sony MDR v1/v2 프로토콜 코어와 `egui` 다크 테마 UI 전체를 100% Rust로 공유**하며, Windows와 Android를 모두 지원합니다.

---

## 목차

- [주요 기능](#주요-기능)
- [프로젝트 구조](#프로젝트-구조)
- [빌드 및 실행](#빌드-및-실행)
- [WF-1000XM6 지원 사항](#wf-1000xm6-지원-사항)
- [About WF-1000XM4 LE Audio (LC3)](#about-wf-1000xm4-le-audio-lc3)
- [보안 및 면책 사항](#보안-및-면책-사항)
- [라이선스](#라이선스)

---

## 주요 기능

| 영역 | 기능 |
| --- | --- |
| **사운드** | 노이즈 캔슬링 / 주변 사운드 / 끄기 전환, 주변 사운드 강도(1~20), 음성 집중(Focus on Voice), 자동 주변 사운드(XM5/XM6), 바람 소리 감소(V1), 이퀄라이저, DSEE Extreme |
| **Speak-to-Chat** | 켜기/끄기, 감도(자동/높음/낮음), 자동 종료 시간(5초/15초/30초/끄기) |
| **배터리** | 단일 헤드폰 / 좌·우 이어버드 / 충전 케이스 잔량 및 충전 상태, 배터리 관리(Battery Care) 토글 |
| **연결 · 멀티포인트** | 페어링 모드, 연결된 기기 목록, 재생 기기 전환 및 잠금, 2대 동시 연결 설정, **WF-1000XM4 LE Audio (LC3) 전환 · 자동 페어링 가이드** |
| **시스템 · 터치 센서** | 착용 감지(벗으면 일시정지), 자동 전원 끄기, 좌/우 터치 센서 프리셋 및 주변 사운드 전환 모드 설정, 기기 전원 끄기 |
| **플랫폼 통합** | Windows 시스템 트레이·단축키·Alternative A2DP Driver 코덱 제어 / Android LE Audio 좌우 스트림 자동 복구 |

---

## 프로젝트 구조

```text
.
├── crates/
│   ├── sony-mdr-core/   # OS 독립 순수 Rust MDR v1/v2 프레임 코덱, ARQ 세션, 상태 엔진 + 단위 테스트
│   ├── sony-ui/         # Windows/Android 100% 공유 egui 다크 테마 UI + 단위 테스트
│   ├── sony-desktop/    # Windows 네이티브 앱 (Win32 AF_BTH RFCOMM, WinRT LE 감시, 트레이, 단축키)
│   └── sony-android/    # Android Rust cdylib (eframe + android-activity + JNI 브릿지)
├── android/             # Bluetooth Classic RFCOMM / LE Audio 권한·복구용 최소 Kotlin 브릿지 (Gradle)
├── firmware/            # 오프라인 ARM/Unicorn 실험 모듈 (순정 펌웨어 바이너리 미포함)
│   ├── xm4-ncasm/       # LE Audio 유지 중 ANC/ASM 제어 인터페이스 오프라인 시험
│   └── xm4-multipoint/  # LE Audio 멀티포인트 정책 및 Zephyr 호스트 오프라인 시험
├── docs/
│   └── wf1000xm4-le-audio-research.md   # 마스킹된 Round 1~3 전체 프로브 로그 (141건+)
└── WF-1000XM4-LC3-20261219-231620.txt   # 익명화된 Android LC3 48kHz CIS 스트리밍 로그
```

---

## 빌드 및 실행

### Windows (PowerShell)

```powershell
# 전체 단위 테스트
cargo test --workspace --lib --bins

# 코어 / UI 개별 테스트
cargo test -p sony-mdr-core
cargo test -p sony-ui

# 디버그 실행
cargo run -p sony-desktop

# 릴리즈 단일 바이너리 빌드 -> target\release\sony-light.exe
cargo build -p sony-desktop --release
```

### Android (PowerShell)

Android NDK 및 JDK가 설치된 환경에서 실행합니다.

```powershell
# Rust .so 컴파일 + Debug APK 생성
.\build-android.ps1

# USB / 무선 디버깅으로 연결된 기기에 설치
adb install -r android\app\build\outputs\apk\debug\app-debug.apk
```

---

## WF-1000XM6 지원 사항

- **오디오 연결 방식 전환 (Classic ↔ LE Audio / LC3)**: 상단과 연결 탭에 실제 미디어 출력 경로 및 코덱을 표시합니다. Windows에서 Alternative A2DP Driver 1.8.x(AAC/LDAC 지원) 사용 시 상단 코덱 버튼으로 전환할 수 있습니다.
- **좌우 LE 오디오 복구 (Android 13+)**: 재생 중 한쪽 유닛 연결만 끊기면 4초 후 해당 유닛의 LE 연결을 1회 자동 요청합니다.
- **스트림 누락 진단 (선택 사항)**: Android 17 등에서 양쪽 연결은 유지되지만 한쪽 오디오 전송만 빠질 때, 로컬 디버그 빌드에 한해 `DUMP` 권한으로 진단 상태를 읽을 수 있습니다. 원문은 저장하거나 외부로 전송하지 않습니다.

```powershell
adb shell pm grant com.sonylight.app android.permission.DUMP
# 권한 회수
# adb shell pm revoke com.sonylight.app android.permission.DUMP
```

---

# About WF-1000XM4 LE Audio (LC3)

> **요약**: 공식적으로 LE Audio를 지원하지 않는 **WF-1000XM4 (FW 2.3.1)** 는 일반 MDR 설정 화면에는 옵션이 없지만, **숨겨진 Table 1 `LEA_*` 명령 시퀀스**를 통해 실제로 양쪽 48 kHz LC3 스트리밍과 **수동 터치 없는 LE Audio 페어링 모드 진입**이 가능합니다.  
> 다만 **순정 2.3.1 펌웨어 수준에서 LE Audio 재생과 Classic RFCOMM 제어 채널은 동시에 유지할 수 없으며**, 순수 BLE GATT 기반의 ANC/EQ 제어 서비스도 존재하지 않습니다.

### 한눈에 보는 실기 검증 결과 (FW 2.3.1)

| 항목 | 가능 여부 | 비고 |
| --- | :---: | --- |
| LE Audio (LC3 48 kHz) 활성화 / 비활성화 | 가능 | `94 00 00` 알림 활성화 후 `48 0C 00 00` / `48 0C 01 00` 승인 시퀀스 |
| 수동 터치(5초) 없는 LE 페어링 모드 자동 진입 | 가능 | `94 00 00` -> `4C 00 02` -> `99 00 2F 01` -> `98 00 2F 01` (3회 연속 검증) |
| LE Audio 유지 중 앱에서 ANC / EQ / DSEE 제어 | 불가 | `5B833E20` 서비스 부재, RFCOMM 개방 시 LC3 스트림 121 ms 내 종료 |
| LE Audio 유지 중 터치 센서로 ANC/주변 사운드 전환 | 가능 | 이어버드 자체 제어는 정상 동작 |
| `PC LE Audio` + `폰 Classic` 교차 동시 연결 | 가능 | `D6 D2` 멀티포인트 ON 유지, 폰 NC 토글 중 PC 48 kHz 스트림 유지 확인 |
| `PC Classic` + `폰 Classic` (`47 0C 00` ON 상태) | 제한 | 양쪽 ACL은 붙지만 `T2 36 00`이 1슬롯만 보고 (`sony-mdr-core`에서 감지·보호) |

---

<details>
<summary><b>숨겨진 패킷 1 — LE Audio 페어링 모드 자동 진입 시퀀스 (<code>4C 00 02</code>)</b></summary>

<br>

터치 센서 5초 수동 조작 없이, **LE 오디오 OFF(`47 0C 01`) 상태에서도** 아래 최소 시퀀스로 L·R 양쪽 모두 실제 LE Audio 페어링 광고(`AD Flags = 0x06`, `AD 0x2E CSIP RSI` 포함)에 진입합니다. (3회 연속 실기 검증)

| 순서 | 방향 | 테이블 | 패킷 (hex) | 의미 |
| :---: | :---: | :---: | --- | --- |
| 1 | TX | T1 (`0x0C`) | `94 00 00` | `ALERT_SET_STATUS(FIXED_MESSAGE, ENABLE)` |
| 2 | TX | T1 (`0x0C`) | `4C 00 02` | `LEA_SET_EXTENDED_PARAM(TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD, DISCONNECT_CLASSIC_BY_PAIRING_LE)` |
| 3 | RX | T1 (`0x0C`) | `99 00 2F 01` | `ALERT_NTFY_PARAM(FIXED_MESSAGE, 0x2F, POSITIVE_NEGATIVE)` |
| 4 | TX | T1 (`0x0C`) | `98 00 2F 01` | `ALERT_SET_PARAM(FIXED_MESSAGE, 0x2F, POSITIVE)` |
| 5 | RX | T1 (`0x0C`) | `4D 00 00` | `LEA_NTFY_EXTENDED_PARAM(..., WILL_DISCONNECT)` -> Classic RFCOMM 종료 |

**실기 관측된 세부 동작:**
- 약 1~5초 후 `WF-1000XM4(LE Audio)_L` / `_R` 모두 `AD Flags = 0x06` + 6바이트 ephemeral `CSIP RSI`(`AD 0x2E`) 광고를 송출합니다.
- `4C 00 02` 실행 시 `CLASSIC_ONLY_LE_CLASSIC_SETTING`(`46 0C`)도 동시에 **ON(`47 0C 00`)** 으로 바뀝니다.
- 클래식 페어링 상태(`T2 32 00`)는 `33 00 00 00`(꺼짐)으로 유지됩니다.
- 페어링 완료 전에 Classic RFCOMM으로 재연결하면 즉시 LE 페어링 광고(`0x06` + RSI)가 취소되고 `0x04`로 복귀합니다.
- 공개 코드젠(`V2T1.hpp`)의 `LEASetExtParamSupportsA2dpLeaUniLeaBroad`는 명령 ID가 `0x48`로 잘못 표기되어 있으나, 실제 실기에서 동작한 바이트는 **`0x4C` (`LEA_SET_EXTENDED_PARAM`)** 입니다.

</details>

<details>
<summary><b>숨겨진 패킷 2 — LE Audio ON / OFF 전환 명령 (<code>48 0C</code>)</b></summary>

<br>

일반 `SETTING_CHANGE`(`0x01`) 바이트만 보내면 FW 2.3.1에서는 LE 오디오가 꺼지지 않으며, `SETTING_AND_CONNECTION_METHOD_CHANGE`(`0x00`) + 알림 확인 응답 조합이 필요합니다.

| 동작 | TX 시퀀스 | 이어버드 확인 요청 (RX) | 승인 응답 (TX) | 결과 |
| --- | --- | --- | --- | --- |
| **LE 오디오 ON (직접)** | `48 0C 00 01` | (없음) | (없음) | 확인 절차 없이 즉시 ON (`SETTING_CHANGE=0x01`, Sony Light XM4 실제 사용) |
| **LE 오디오 ON (확인)** | `94 00 00` -> `48 0C 00 00` | `99 00 2D 01` | `98 00 2D 01` | `49 0C 00` (ON), 광고 `flag=0x04` (RSI 없음) |
| `0x00` 단독 전송 | `48 0C 00 00` | (없음) | (없음) | ACK만 수신, 설정 유지(`47 0C 01`) |
| **LE 오디오 OFF** | `94 00 00` -> `48 0C 01 00` | `99 00 2C 01` | `98 00 2C 01` | `49 0C 01` (OFF), Classic 복귀 |
| OFF 실패 케이스 | `94 00 00` -> `48 0C 01 01` | (없음) | (없음) | 설정이 꺼지지 않음 (`47 0C 00` 유지) |

> 일반 페어링 명령(`34 00 01 00`, `34 03 01 00`, `34 02 01 00`, `34 00 02 00`)은 `48 0C 00 00`과 어떤 순서로 조합해도 `AD Flags = 0x04`만 유지되며 `0x06` + RSI 페어링 광고를 발생시키지 않습니다.

</details>

<details>
<summary><b>숨겨진 패킷 3 — 읽기 전용 프로브에서 확인된 지원 / 미지원 명령</b></summary>

<br>

#### 새로 확인된 응답 명령
| 테이블 | TX | 의미 | 응답 요약 |
| :---: | --- | --- | --- |
| T1 | `40 00` / `40 01` | `LEA_GET_CAPABILITY` | Classic 및 L/R LE 주소 응답 (`41 00` / `41 01`) |
| T1 | `42 00` / `42 01` / `42 0C` | `LEA_GET_STATUS` | `43 00 00 02 02`, `43 01 00 02`, `43 0C 00` |
| T1 | `46 00` / `46 01` / `46 0C` | `LEA_GET_PARAM` | `WF-1000XM4`, `(LE Audio)_L`, `(LE Audio)_R` 이름 및 ON/OFF(`47 0C 00/01`) |
| T1 | `4A 00` / `4A 01` | `LEA_GET_EXTENDED_PARAM` | `4B 00` / `4B 01` |
| T2 | `60 00` / `60 01` | `LEA_GET_CAPABILITY` | T1 `40 00`/`40 01`과 동일한 L/R LE 주소 응답 |
| T1 | `92 05` | `ALERT_GET_STATUS (LE_AUDIO_ALERT_NOTIFICATION)` | `93 05 00` |
| T1 | `12 00` | `COMMON_GET_STATUS` | `BT01` JSON 응답 |
| T1 | `E0 01` / `E2 00..02` / `E6 00..02` | `AUDIO_*` | `E7 00 01`, `E7 02 01` 등 |
| T1 | `F0 06/0C/0E` / `F6 06/0C/0D/0E` | `SYS_*` | 시스템 설정/지원 정보 응답 |
| T2 | `40 01/03` / `46 01/03` | 주변기기 확장 정보 | 응답 확인 |

#### 기능표 및 무응답 확인 (미지원)
- `T1 0x06 0x00` (30개 기능) / `T2 0x06 0x00` (3개 기능: `0x41`, `0x30`, `0x31`) 확인 결과 `T1 0xE7`, `T2 0x33`, `T2 0x60..0x69` 미지원
- `POWER 06/07/0B..0F`, `AUDIO 03..0B`, `T1 42 02/0D/0E/0F`, `T2 66 00..05` 무응답 -> 숨겨진 공존/Tandem-over-GATT 활성화 플래그 없음

</details>

<details>
<summary><b>순수 BLE GATT 제어 & <code>LC3</code> vs <code>Classic RFCOMM</code> 공존 한계</b></summary>

<br>

#### 1. 본딩된 `LE_L` / `LE_R` GATT 서비스 전수 조사 (15개)
- 표준 / LE Audio: `1800`, `1801`, `180A`, `180F`, `1844`, `1846`, `184E`, `184F`, `1850`, `1853`, `1855`
- Google Fast Pair: `0000FE2C`
- Airoha RACE BLE: `DC405470` (`CHAR-0AirohaBLE` = `0x20` / `0x40`)
- Sony Vendor: `5B833E06` (`BLUETOOTH_IAP_CONNECTION_SERVICE`), `5B833E0A` (`BLUETOOTH_IAP_CONNECTION_MC_SERVICE`) — 둘 다 `5B833C10 [WRITE]`, `5B833C12 [NOTIFY]`만 노출
- **부재**: `5B833E20` (`TANDEM_OVER_BLE_HPC_SERVICE`), `55359092` (비공개 NC 확장)
- 결과: 순정 FW 2.3.1에서는 **순수 BLE GATT만으로 NC / EQ / 멀티포인트 제어 불가**

#### 2. `Classic RFCOMM ch.9` + 활성 `LC3` 동시 유지 실기 검증
- **Windows 연속 스트림 중 RFCOMM 개방**: 48 kHz WASAPI LC3 스트림 정상 재생 중 `RFCOMM ch.9` 연결 후 **+121 ms** 시점에 `LE_L=0, LE_R=0`으로 즉시 해제 (`T1 42 00`: `43 00 00 01 01` -> `45 00 00 02 02`).
- **RFCOMM 유지 중 `LE_L` / `LE_R` 재연결 시도**: LE 오디오 엔드포인트는 복구되나 기존 RFCOMM 소켓이 `WinError 10053`으로 즉시 종료.
- **역방향 (Android `LC3` + PC `RFCOMM`)**: Android `LE_AUDIO_1` 활성 상태에서 PC가 `RFCOMM ch.9`에 접속하면 양쪽 LE ACL이 즉시 `ACL LE:N`으로 해제.
- 결과: Sony Light의 **"LE 오디오 연결 중 설정 잠금"** UI는 실제 펌웨어 제약을 그대로 반영한 동작입니다.

</details>

<details>
<summary><b>멀티포인트 (<code>D6 D2</code>) & 교차 모드 동작</b></summary>

<br>

- `D6 D2` (`MULTIPOINT_SETTING`)는 `47 0C 00` (LE ON) 상태에서도 `D7 D2 00 00` (ON)을 유지합니다.
- **PC `LE Audio` + 폰 `Classic` 교차 연결**: 폰에서 Classic NC 토글 중에도 PC의 `LE_L`/`LE_R` 연결과 48 kHz LC3 무음 스트림 소비가 끊기지 않고 유지되었습니다.
- **PC `Classic` + 폰 `Classic` (`47 0C 00` ON 상태)**: `T2 3C 00 01`이 `CONNECTION_SUCCESS` (`3D 00 01 10`)를 반환하고 양쪽 ACL은 연결되지만, `T2 36 00` 응답에서는 1대만 연결(`01`)로 보고되고 나머지 슬롯이 `00`으로 숨겨지며 PC `LE_L`/`LE_R`이 해제됩니다.
  - `crates/sony-mdr-core`는 이 숨김 슬롯 패턴을 감지해 로컬 기기 페어링 해제를 방지합니다.

</details>

<details>
<summary><b>전체 프로브 로그 & 스트리밍 기록 (Round 1~3)</b></summary>

<br>

- **전체 141건 Round 2 프로브 테이블 + Round 1/3 요약 (마스킹 완료)**:  
  [`docs/wf1000xm4-le-audio-research.md`](docs/wf1000xm4-le-audio-research.md)
- **Android LC3 48 kHz / CIS 양쪽 스트리밍 실기 로그 (익명화 완료)**:  
  [`WF-1000XM4-LC3-20261219-231620.txt`](WF-1000XM4-LC3-20261219-231620.txt)

</details>

<details>
<summary><b>안전상 전송하지 않은 명령 (차단 목록)</b></summary>

<br>

실기 벽돌·초기화·페어링 손실을 방지하기 위해 아래 명령은 프로브에서 명시적으로 차단했습니다.

- `T1 0x30..0x3F` (`UPDT_*`: 펌웨어 업데이트)
- `T1 0x24` (`POWER_SET_STATUS`: 전원 종료)
- `T1 0xF4 0x09` / `0xF8 0x09` (`RESET_SETTINGS`: 공장 초기화)
- `T2 0x3C xx 0x02` (`UNPAIR`: 페어링 삭제)

</details>

<details>
<summary><b>오프라인 펌웨어 연구 모듈 (<code>firmware/</code>)</b></summary>

<br>

> **주의**: 이 저장소에는 **Sony 순정 펌웨어 바이너리, 배포용 업데이트 이미지, 플래시 도구가 포함되어 있지 않습니다.** 모든 모듈은 오프라인 ARM/Unicorn 에뮬레이터 검증용입니다.

- [`firmware/xm4-ncasm/`](firmware/xm4-ncasm/README.md): Cortex-M4용 NC/ASM 요청 처리 및 확장 GATT 서비스 테이블 오프라인 시험 (`test_thumb.py`, `test_gatt.py`).
- [`firmware/xm4-multipoint/`](firmware/xm4-multipoint/README.md): LE Audio 멀티포인트 연결 정책 모듈 및 [`zephyr/`](firmware/xm4-multipoint/zephyr/README.md) 기반 LC3 호스트 오프라인 시험.

</details>

---

## 보안 및 면책 사항

- 공개된 모든 문서, 로그, 단위 테스트에서는 실제 Bluetooth MAC 주소, 호스트명, 기기명, 임시 CSIP RSI, 로컬 절대 경로를 제거하거나 마스킹했습니다.
- Sony 순정 펌웨어 바이너리, 빌드 산출물(`.so`, `.apk`, `.exe`), 개인 설정·키스토어 파일은 `.gitignore`로 제외됩니다.
- 이 프로젝트는 비공식 연구 및 개인용 대체 클라이언트이며 Sony Corporation과 무관합니다. 비공식 MDR 명령 사용에 따른 기기 오동작이나 보증 문제는 사용자 본인 책임입니다.

## 라이선스

[MIT License](LICENSE)
