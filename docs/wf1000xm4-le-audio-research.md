# WF-1000XM4 (FW 2.3.1) LE Audio 페어링 명령 프로브 기록

> **참고**: 이 문서의 모든 Bluetooth MAC 주소, 호스트명, 기기명, 임시 RSI 값은 공개 보안을 위해 마스킹(<...>) 처리되었습니다.

## 핵심 발견: LE 오디오 페어링 모드 자동 진입 명령

터치 센서 5초 수동 조작 없이, **LE 오디오 OFF(`47 0C 01`) 상태에서도** 아래 최소 시퀀스만으로 양쪽(L·R) 모두 실제 LE Audio 페어링 모드(`AD Flags = 0x06`, `AD 0x2E CSIP RSI` 포함)로 진입하는 것을 **3회 연속 실기 검증**했습니다.

1. **TX (T1 `0x0C`)**: `94 00 00` — `ALERT_SET_STATUS(FIXED_MESSAGE, ENABLE)`
2. **TX (T1 `0x0C`)**: `4C 00 02` — `LEA_SET_EXTENDED_PARAM(TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD, DISCONNECT_CLASSIC_BY_PAIRING_LE)`
3. **RX (T1 `0x0C`)**: `99 00 2F 01` — `ALERT_NTFY_PARAM(FIXED_MESSAGE, DISCONNECT_CAUSED_BY_ENTER_PAIRING_MODE_WITH_FOLLOWING_FOR_LE_AUDIO_LIMITATION_VAS_CONNECTION_MODE, POSITIVE_NEGATIVE)`
4. **TX (T1 `0x0C`)**: `98 00 2F 01` — `ALERT_SET_PARAM(FIXED_MESSAGE, 0x2F, POSITIVE)`
5. **RX (T1 `0x0C`)**: `4D 00 00` — `LEA_NTFY_EXTENDED_PARAM(..., WILL_DISCONNECT)` (이후 클래식 RFCOMM 연결 해제)
6. **BLE 결과 (~1~5초 후)**:
   - `WF-1000XM4(LE Audio)_R` (`<XM4_LE_R_MAC>`): `flag=0x06`, `AD 0x2E (46)` CSIP RSI 광고 확인
     - `lea_ext` (`01:23:03`): `rsi=<EPHEMERAL_RSI_1>`
     - `verify_4c0002` (`01:23:53`): `rsi=<EPHEMERAL_RSI_2>` (L: `<EPHEMERAL_RSI_2_L>`)
     - `verify_from_off` (`01:25:40`): `rsi=<EPHEMERAL_RSI_3>` (L: `<EPHEMERAL_RSI_3_L>`)
   - `WF-1000XM4(LE Audio)_L` (`<XM4_LE_L_MAC>`): `flag=0x06`, `AD 0x2E (46)` CSIP RSI 광고 확인

### 추가 확인된 동작
- `4C 00 02`는 동시에 이어버드의 `CLASSIC_ONLY_LE_CLASSIC_SETTING`(`46 0C`)을 **ON(`47 0C 00`)으로 변경**합니다.
- 클래식 페어링 상태(`T2 32 00`)는 `33 00 00 00`(꺼짐)을 유지합니다.
- 클래식 RFCOMM으로 재연결하면 즉시 LE 페어링 광고(`flag=0x06` + RSI)가 취소되고 `flag=0x04`로 복귀합니다. 따라서 앱 구현 시 `4C 00 02` 전송 후에는 페어링 완료 전까지 자동 클래식 재연결을 보류해야 합니다.
- LE 오디오 설정을 다시 OFF(`47 0C 01`)로 되돌릴 때 `48 0C 01 01`(`SETTING_CHANGE`)로는 꺼지지 않았고, **`48 0C 01 00`(`SETTING_AND_CONNECTION_METHOD_CHANGE`) → `99 00 2C 01` → `98 00 2C 01`** 경로로 정상 복구되었습니다.
- `V2T1.hpp`의 `struct LEASetExtParamSupportsA2dpLeaUniLeaBroad` 코드젠은 `Command::LEA_SET_PARAM(0x48)`으로 잘못 표기되어 있으나, 실제 실기에서 동작한 명령 바이트는 **`Command::LEA_SET_EXTENDED_PARAM(0x4C)`** 입니다.

### 읽기 전용 프로브에서 새로 확인된 지원 명령
- T1 `40 00` / `40 01` (`LEA_GET_CAPABILITY`): Classic 및 L/R LE 주소 응답 (`<XM4_CLASSIC_MAC>`, `<XM4_LE_L_MAC>`, `<XM4_LE_R_MAC>`)
- T1 `42 00` / `42 01` (`LEA_GET_STATUS`): `43 00 00 02 02`, `43 01 00 02` 응답
- T1 `46 00` / `46 01` (`LEA_GET_PARAM`): `WF-1000XM4`, `WF-1000XM4(LE Audio)_L`, `WF-1000XM4(LE Audio)_R` 응답
- T1 `4A 00` / `4A 01` (`LEA_GET_EXTENDED_PARAM`): `4B 00`/`4B 01` 응답
- T2 `60 00` / `60 01` (`LEA_GET_CAPABILITY`): T1 `40 00`/`40 01`과 동일한 L/R LE 주소 응답
- T1 `92 05` (`ALERT_GET_STATUS`, `LE_AUDIO_ALERT_NOTIFICATION`): `93 05 00` 응답

### 안전상 전송하지 않은 명령 (차단 목록)
- `T1 0x30..0x3F` (`UPDT_*`: 펌웨어 업데이트)
- `T1 0x24` (`POWER_SET_STATUS`: 전원 종료)
- `T1 0xF4 0x09` / `0xF8 0x09` (`RESET_SETTINGS`: 공장 초기화)
- `T2 0x3C xx 0x02` (`UNPAIR`: 페어링 삭제)

---

## Round 1 참고 기록 (`trials.log`, 이전 세션)

| TX | 테이블 | 의미 | 결과 |
|---|---|---|---|
| `48 0C 00 00` 단독 | T1 | `LEA_SET_PARAM(CLASSIC_ONLY_LE_CLASSIC_SETTING, ON, SETTING_AND_CONNECTION_METHOD_CHANGE)` | ACK만 수신, 설정 유지(`47 0C 01`) |
| `94 00 00` → `48 0C 00 00` → `98 00 2D 01` | T1 | 알림 활성화 후 LE 오디오 활성화 승인 | `49 0C 00`(LE ON), 광고 `flag=04`, RSI 없음 |
| `94 00 00` → `48 0C 01 00` → `98 00 2C 01` | T1 | 알림 활성화 후 LE 오디오 비활성화 승인 | `49 0C 01`(LE OFF) |
| `34 03 01 00` | T2 | `PERI_SET_STATUS(MUSIC_HAND_OVER_SETTING, INQUIRY_SCAN_MODE, ENABLE)` | ACK만 수신, 변화 없음 |
| `34 02 01 00` | T2 | `PERI_SET_STATUS(PAIRING_DEVICE_MANAGEMENT_WITH_COD, INQUIRY_SCAN_MODE, ENABLE)` | ACK만 수신, 변화 없음 |
| `34 00 02 00` | T2 | `PERI_SET_STATUS(CLASSIC_BT, btMode=0x02, ENABLE)` | 변화 없음 |
| `34 00 01 00` + `48 0C 00 00` (양방향 순서) | T2+T1 | 일반 페어링 + LE 활성화 조합 | 광고 `flag=04`, RSI 없음 |

---

## Round 2 전체 프로브 기록 (`trials_round2.jsonl`, 총 141건)

| 시각 | 단계 | 테이블 | TX | 의미 | ACK | 주요 RX (A5/A9 제외) | BLE Flags / RSI | 비고 |
|---|---|---|---|---|---|---|---|---|
| 01:20:45.989 | `readonly` | T1 | `0000` | T1 CONNECT_GET_PROTOCOL_INFO | 1 | `0x0c:0100030000040000` | - / 0 |  |
| 01:20:47.209 | `readonly` | T1 | `0200` | T1 CONNECT_GET_CAPABILITY_INFO | 0 | `0x0c:03002611<XM4_CLASSIC_MAC_HEX>` | - / 0 |  |
| 01:20:48.720 | `readonly` | T1 | `0600` | T1 CONNECT_GET_SUPPORT_FUNCTION (Table 1) | 1 | `0x0c:07001e10ff12ff13ff14ff17ff23ff251e11ff27ff29ff2aff92ff322350096803700190ffa10ac1ffc2ffe10ce20ef120f207f315f41393fff61df924d211` | - / 0 |  |
| 01:20:50.236 | `readonly` | T2 | `0600` | T2 CONNECT_GET_SUPPORT_FUNCTION (Table 2) | 0 | `0x0e:0700034122300231ff` | - / 0 |  |
| 01:20:51.246 | `readonly` | T1 | `0f00` | T1 GET_TEST | 1 | - | - / 0 |  |
| 01:20:52.261 | `readonly` | T1 | `1004` | T1 COMMON_GET_CAPABILITY BLE_SETUP | 0 | `0x0c:1104<PC_MAC_HEX><BLE_SETUP_ID_HEX>` | - / 0 |  |
| 01:20:53.302 | `readonly` | T1 | `1006` | T1 COMMON_GET_CAPABILITY DEVICE_SPECIAL_MODE | 1 | - | - / 0 |  |
| 01:20:54.316 | `readonly` | T1 | `1206` | T1 COMMON_GET_STATUS DEVICE_SPECIAL_MODE | 0 | - | - / 0 |  |
| 01:20:55.328 | `readonly` | T1 | `1208` | T1 COMMON_GET_STATUS TANDEM_RECONNECTION_REQUEST | 1 | - | - / 0 |  |
| 01:20:56.243 | `readonly` | T1 | `4000` | T1 LEA_GET_CAPABILITY TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD | 0 | `0x0c:4100<XM4_CLASSIC_MAC_HEX><XM4_LE_L_MAC_HEX><XM4_LE_R_MAC_HEX>` | - / 0 |  |
| 01:20:57.158 | `readonly` | T1 | `4001` | T1 LEA_GET_CAPABILITY HBS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD | 1 | `0x0c:4101<XM4_CLASSIC_MAC_HEX><XM4_LE_R_MAC_HEX>` | - / 0 |  |
| 01:20:58.063 | `readonly` | T1 | `4002` | T1 LEA_GET_CAPABILITY TWS_SUPPORTS_LEA_UNI_LEA_BROAD | 0 | - | - / 0 |  |
| 01:20:58.971 | `readonly` | T1 | `4003` | T1 LEA_GET_CAPABILITY UNDOC_0x03 | 1 | - | - / 0 |  |
| 01:20:59.889 | `readonly` | T1 | `4004` | T1 LEA_GET_CAPABILITY UNDOC_0x04 | None | - | - / 0 |  |
| 01:21:00.808 | `readonly` | T1 | `400c` | T1 LEA_GET_CAPABILITY CLASSIC_ONLY_LE_CLASSIC_SETTING | None | - | - / 0 |  |
| 01:21:01.724 | `readonly` | T1 | `400d` | T1 LEA_GET_CAPABILITY EXECUTE_TANDEM_TARGET_CHANGE | 0 | - | - / 0 |  |
| 01:21:02.657 | `readonly` | T1 | `400e` | T1 LEA_GET_CAPABILITY CHANGE_TANDEM_CONNECTION_PROFILE_FOR_ANDROID | 1 | - | - / 0 |  |
| 01:21:03.576 | `readonly` | T1 | `400f` | T1 LEA_GET_CAPABILITY NOTIFY_DISCONNECTING_TANDEM | 0 | - | - / 0 |  |
| 01:21:04.496 | `readonly` | T1 | `4200` | T1 LEA_GET_STATUS TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD | 1 | `0x0c:4300000202` | - / 0 |  |
| 01:21:05.404 | `readonly` | T1 | `4201` | T1 LEA_GET_STATUS HBS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD | 0 | `0x0c:43010002` | - / 0 |  |
| 01:21:06.369 | `readonly` | T1 | `4202` | T1 LEA_GET_STATUS TWS_SUPPORTS_LEA_UNI_LEA_BROAD | 1 | - | - / 0 |  |
| 01:21:07.334 | `readonly` | T1 | `4203` | T1 LEA_GET_STATUS UNDOC_0x03 | 0 | - | - / 0 |  |
| 01:21:08.240 | `readonly` | T1 | `4204` | T1 LEA_GET_STATUS UNDOC_0x04 | 1 | - | - / 0 |  |
| 01:21:09.158 | `readonly` | T1 | `420c` | T1 LEA_GET_STATUS CLASSIC_ONLY_LE_CLASSIC_SETTING | 0 | `0x0c:430c00` | - / 0 |  |
| 01:21:10.066 | `readonly` | T1 | `420d` | T1 LEA_GET_STATUS EXECUTE_TANDEM_TARGET_CHANGE | 1 | - | - / 0 |  |
| 01:21:10.986 | `readonly` | T1 | `420e` | T1 LEA_GET_STATUS CHANGE_TANDEM_CONNECTION_PROFILE_FOR_ANDROID | 0 | - | - / 0 |  |
| 01:21:11.906 | `readonly` | T1 | `420f` | T1 LEA_GET_STATUS NOTIFY_DISCONNECTING_TANDEM | 1 | - | - / 0 |  |
| 01:21:12.826 | `readonly` | T1 | `4600` | T1 LEA_GET_PARAM TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD | None | - | - / 0 |  |
| 01:21:13.746 | `readonly` | T1 | `4601` | T1 LEA_GET_PARAM HBS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD | 1 | `0x0c:47000a57462d31303030584d341657462d31303030584d34284c4520417564696f295f4c1657462d31303030584d34284c4520417564696f295f52`<br>`0x0c:47010a57462d31303030584d341457462d31303030584d34284c4520417564696f29` | - / 0 |  |
| 01:21:14.653 | `readonly` | T1 | `4602` | T1 LEA_GET_PARAM TWS_SUPPORTS_LEA_UNI_LEA_BROAD | 0 | - | - / 0 |  |
| 01:21:15.588 | `readonly` | T1 | `4603` | T1 LEA_GET_PARAM UNDOC_0x03 | 1 | - | - / 0 |  |
| 01:21:16.505 | `readonly` | T1 | `4604` | T1 LEA_GET_PARAM UNDOC_0x04 | 0 | - | - / 0 |  |
| 01:21:17.426 | `readonly` | T1 | `460c` | T1 LEA_GET_PARAM CLASSIC_ONLY_LE_CLASSIC_SETTING | None | - | - / 0 |  |
| 01:21:18.352 | `readonly` | T1 | `460d` | T1 LEA_GET_PARAM EXECUTE_TANDEM_TARGET_CHANGE | 0 | `0x0c:470c01` | - / 0 |  |
| 01:21:19.262 | `readonly` | T1 | `460e` | T1 LEA_GET_PARAM CHANGE_TANDEM_CONNECTION_PROFILE_FOR_ANDROID | 1 | - | - / 0 |  |
| 01:21:20.171 | `readonly` | T1 | `460f` | T1 LEA_GET_PARAM NOTIFY_DISCONNECTING_TANDEM | 0 | `0x0c:6915010101020014` | - / 0 |  |
| 01:21:21.078 | `readonly` | T1 | `4a00` | T1 LEA_GET_EXTENDED_PARAM TWS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD | 1 | `0x0c:4b000a57462d31303030584d34` | - / 0 |  |
| 01:21:21.988 | `readonly` | T1 | `4a01` | T1 LEA_GET_EXTENDED_PARAM HBS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD | 0 | `0x0c:6915010100020014`<br>`0x0c:4b010a57462d31303030584d34` | - / 0 |  |
| 01:21:22.898 | `readonly` | T1 | `4a02` | T1 LEA_GET_EXTENDED_PARAM TWS_SUPPORTS_LEA_UNI_LEA_BROAD | 1 | - | - / 0 |  |
| 01:21:23.811 | `readonly` | T1 | `4a03` | T1 LEA_GET_EXTENDED_PARAM UNDOC_0x03 | 0 | `0x0c:6915010101020014` | - / 0 |  |
| 01:21:24.764 | `readonly` | T1 | `4a04` | T1 LEA_GET_EXTENDED_PARAM UNDOC_0x04 | 1 | - | - / 0 |  |
| 01:21:25.680 | `readonly` | T1 | `4a0c` | T1 LEA_GET_EXTENDED_PARAM CLASSIC_ONLY_LE_CLASSIC_SETTING | None | - | - / 0 |  |
| 01:21:26.597 | `readonly` | T1 | `4a0d` | T1 LEA_GET_EXTENDED_PARAM EXECUTE_TANDEM_TARGET_CHANGE | 1 | - | - / 0 |  |
| 01:21:27.514 | `readonly` | T1 | `4a0e` | T1 LEA_GET_EXTENDED_PARAM CHANGE_TANDEM_CONNECTION_PROFILE_FOR_ANDROID | 0 | `0x0c:6915010100020014` | - / 0 |  |
| 01:21:28.433 | `readonly` | T1 | `4a0f` | T1 LEA_GET_EXTENDED_PARAM NOTIFY_DISCONNECTING_TANDEM | 1 | - | - / 0 |  |
| 01:21:29.388 | `readonly` | T2 | `3000` | T2 PERI_GET_CAPABILITY PAIRING_DEVICE_MANAGEMENT_CLASSIC_BT | 0 | `0x0e:3100080201` | - / 0 |  |
| 01:21:30.311 | `readonly` | T2 | `3001` | T2 PERI_GET_CAPABILITY SOURCE_SWITCH_CONTROL | 1 | `0x0c:6915010101020014` | - / 0 |  |
| 01:21:31.226 | `readonly` | T2 | `3002` | T2 PERI_GET_CAPABILITY PAIRING_DEVICE_MANAGEMENT_WITH_COD | 0 | - | - / 0 |  |
| 01:21:32.142 | `readonly` | T2 | `3003` | T2 PERI_GET_CAPABILITY MUSIC_HAND_OVER_SETTING | 1 | - | - / 0 |  |
| 01:21:33.061 | `readonly` | T2 | `3004` | T2 PERI_GET_CAPABILITY UNDOC_0x04 | 0 | `0x0c:6915010100020014` | - / 0 |  |
| 01:21:33.980 | `readonly` | T2 | `3005` | T2 PERI_GET_CAPABILITY UNDOC_0x05 | 1 | - | - / 0 |  |
| 01:21:34.898 | `readonly` | T2 | `3200` | T2 PERI_GET_STATUS PAIRING_DEVICE_MANAGEMENT_CLASSIC_BT | 0 | `0x0e:33000000` | - / 0 |  |
| 01:21:35.808 | `readonly` | T2 | `3201` | T2 PERI_GET_STATUS SOURCE_SWITCH_CONTROL | 1 | - | - / 0 |  |
| 01:21:36.714 | `readonly` | T2 | `3202` | T2 PERI_GET_STATUS PAIRING_DEVICE_MANAGEMENT_WITH_COD | 0 | - | - / 0 |  |
| 01:21:37.621 | `readonly` | T2 | `3203` | T2 PERI_GET_STATUS MUSIC_HAND_OVER_SETTING | 1 | - | - / 0 |  |
| 01:21:38.538 | `readonly` | T2 | `3204` | T2 PERI_GET_STATUS UNDOC_0x04 | 0 | - | - / 0 |  |
| 01:21:39.503 | `readonly` | T2 | `3205` | T2 PERI_GET_STATUS UNDOC_0x05 | 1 | - | - / 0 |  |
| 01:21:40.410 | `readonly` | T2 | `3600` | T2 PERI_GET_PARAM PAIRING_DEVICE_MANAGEMENT_CLASSIC_BT | 0 | `0x0e:370002<PC_MAC_HEX>020f<PC_NAME_HEX><PHONE_MAC_HEX>0112<PHONE_NAME_HEX>01` | - / 0 |  |
| 01:21:41.329 | `readonly` | T2 | `3601` | T2 PERI_GET_PARAM SOURCE_SWITCH_CONTROL | 1 | `0x0e:370101` | - / 0 |  |
| 01:21:42.238 | `readonly` | T2 | `3602` | T2 PERI_GET_PARAM PAIRING_DEVICE_MANAGEMENT_WITH_COD | 0 | - | - / 0 |  |
| 01:21:43.156 | `readonly` | T2 | `3603` | T2 PERI_GET_PARAM MUSIC_HAND_OVER_SETTING | 1 | - | - / 0 |  |
| 01:21:44.077 | `readonly` | T2 | `3604` | T2 PERI_GET_PARAM UNDOC_0x04 | 0 | - | - / 0 |  |
| 01:21:44.999 | `readonly` | T2 | `3605` | T2 PERI_GET_PARAM UNDOC_0x05 | 1 | - | - / 0 |  |
| 01:21:45.916 | `readonly` | T2 | `6000` | T2 LEA_GET_CAPABILITY LE_AUDIO_CONNECTION_STATE_NOTIFICATION | 0 | `0x0e:6100<XM4_CLASSIC_MAC_HEX><XM4_LE_L_MAC_HEX><XM4_LE_R_MAC_HEX>` | - / 0 |  |
| 01:21:46.837 | `readonly` | T2 | `6001` | T2 LEA_GET_CAPABILITY LE_AUDIO_SWITCH_SUPPORTED_COMPATIBILITY | 1 | `0x0e:6101<XM4_CLASSIC_MAC_HEX><XM4_LE_R_MAC_HEX>` | - / 0 |  |
| 01:21:47.748 | `readonly` | T2 | `6002` | T2 LEA_GET_CAPABILITY LE_AUDIO_CONNECTION_MODE_WITH_BT_RECONNECTION | 0 | - | - / 0 |  |
| 01:21:48.696 | `readonly` | T2 | `6003` | T2 LEA_GET_CAPABILITY GET_IDENTITY_RESOLVING_KEY | 1 | - | - / 0 |  |
| 01:21:49.664 | `readonly` | T2 | `6004` | T2 LEA_GET_CAPABILITY PAS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD | 0 | - | - / 0 |  |
| 01:21:50.582 | `readonly` | T2 | `6005` | T2 LEA_GET_CAPABILITY UNDOC_0x05 | 1 | - | - / 0 |  |
| 01:21:51.490 | `readonly` | T2 | `6200` | T2 LEA_GET_STATUS LE_AUDIO_CONNECTION_STATE_NOTIFICATION | 0 | - | - / 0 |  |
| 01:21:52.408 | `readonly` | T2 | `6201` | T2 LEA_GET_STATUS LE_AUDIO_SWITCH_SUPPORTED_COMPATIBILITY | 1 | - | - / 0 |  |
| 01:21:53.340 | `readonly` | T2 | `6202` | T2 LEA_GET_STATUS LE_AUDIO_CONNECTION_MODE_WITH_BT_RECONNECTION | 0 | - | - / 0 |  |
| 01:21:54.262 | `readonly` | T2 | `6203` | T2 LEA_GET_STATUS GET_IDENTITY_RESOLVING_KEY | 1 | - | - / 0 |  |
| 01:21:55.178 | `readonly` | T2 | `6204` | T2 LEA_GET_STATUS PAS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD | 0 | - | - / 0 |  |
| 01:21:56.090 | `readonly` | T2 | `6205` | T2 LEA_GET_STATUS UNDOC_0x05 | 1 | - | - / 0 |  |
| 01:21:57.025 | `readonly` | T2 | `6600` | T2 LEA_GET_PARAM LE_AUDIO_CONNECTION_STATE_NOTIFICATION | 0 | - | - / 0 |  |
| 01:21:57.938 | `readonly` | T2 | `6601` | T2 LEA_GET_PARAM LE_AUDIO_SWITCH_SUPPORTED_COMPATIBILITY | 1 | - | - / 0 |  |
| 01:21:58.857 | `readonly` | T2 | `6602` | T2 LEA_GET_PARAM LE_AUDIO_CONNECTION_MODE_WITH_BT_RECONNECTION | 0 | - | - / 0 |  |
| 01:21:59.777 | `readonly` | T2 | `6603` | T2 LEA_GET_PARAM GET_IDENTITY_RESOLVING_KEY | None | - | - / 0 |  |
| 01:22:00.699 | `readonly` | T2 | `6604` | T2 LEA_GET_PARAM PAS_SUPPORTS_A2DP_LEA_UNI_LEA_BROAD_WITH_CTKD | 0 | - | - / 0 |  |
| 01:22:01.612 | `readonly` | T2 | `6605` | T2 LEA_GET_PARAM UNDOC_0x05 | 1 | - | - / 0 |  |
| 01:22:02.530 | `readonly` | T1 | `9000` | T1 ALERT_GET_CAPABILITY type=0x00 | 0 | - | - / 0 |  |
| 01:22:03.464 | `readonly` | T1 | `9200` | T1 ALERT_GET_STATUS type=0x00 | 1 | - | - / 0 |  |
| 01:22:04.385 | `readonly` | T1 | `9001` | T1 ALERT_GET_CAPABILITY type=0x01 | 0 | - | - / 0 |  |
| 01:22:05.336 | `readonly` | T1 | `9201` | T1 ALERT_GET_STATUS type=0x01 | 1 | - | - / 0 |  |
| 01:22:06.254 | `readonly` | T1 | `9002` | T1 ALERT_GET_CAPABILITY type=0x02 | 0 | - | - / 0 |  |
| 01:22:07.220 | `readonly` | T1 | `9202` | T1 ALERT_GET_STATUS type=0x02 | 1 | - | - / 0 |  |
| 01:22:08.130 | `readonly` | T1 | `9003` | T1 ALERT_GET_CAPABILITY type=0x03 | 0 | - | - / 0 |  |
| 01:22:09.051 | `readonly` | T1 | `9203` | T1 ALERT_GET_STATUS type=0x03 | 1 | `0x0c:9303020001` | - / 0 |  |
| 01:22:09.969 | `readonly` | T1 | `9004` | T1 ALERT_GET_CAPABILITY type=0x04 | 0 | - | - / 0 |  |
| 01:22:10.878 | `readonly` | T1 | `9204` | T1 ALERT_GET_STATUS type=0x04 | 1 | - | - / 0 |  |
| 01:22:11.823 | `readonly` | T1 | `9005` | T1 ALERT_GET_CAPABILITY type=0x05 | 0 | - | - / 0 |  |
| 01:22:12.777 | `readonly` | T1 | `9205` | T1 ALERT_GET_STATUS type=0x05 | 1 | `0x0c:930500` | - / 0 |  |
| 01:22:13.695 | `readonly` | T1 | `9006` | T1 ALERT_GET_CAPABILITY type=0x06 | 0 | - | - / 0 |  |
| 01:22:14.620 | `readonly` | T1 | `9206` | T1 ALERT_GET_STATUS type=0x06 | 1 | - | - / 0 |  |
| 01:22:15.529 | `readonly` | T1 | `e000` | T1 AUDIO_GET_CAPABILITY CONNECTION_MODE | 0 | - | - / 0 |  |
| 01:22:16.463 | `readonly` | T1 | `e600` | T1 AUDIO_GET_PARAM CONNECTION_MODE | 1 | `0x0c:e70001` | - / 0 |  |
| 01:22:17.387 | `readonly` | T1 | `e002` | T1 AUDIO_GET_CAPABILITY CONNECTION_MODE_WITH_LDAC_STATUS | 0 | - | - / 0 |  |
| 01:22:18.306 | `readonly` | T1 | `e602` | T1 AUDIO_GET_PARAM CONNECTION_MODE_WITH_LDAC_STATUS | 1 | `0x0c:e70201` | - / 0 |  |
| 01:22:19.223 | `readonly` | T1 | `e005` | T1 AUDIO_GET_CAPABILITY CONNECTION_MODE_CLASSIC_AUDIO_LE_AUDIO | 0 | - | - / 0 |  |
| 01:22:20.143 | `readonly` | T1 | `e605` | T1 AUDIO_GET_PARAM CONNECTION_MODE_CLASSIC_AUDIO_LE_AUDIO | None | - | - / 0 |  |
| 01:22:50.896 | `lea_ext` | T1 | `0000` | T1 CONNECT_GET_PROTOCOL_INFO (init) | 1 | `0x0c:0100030000040000` | - / 0 |  |
| 01:22:51.908 | `lea_ext` | T1 | `460c` | T1 LEA_GET_PARAM CLASSIC_ONLY_LE_CLASSIC_SETTING (before) | 0 | `0x0c:470c01` | - / 0 |  |
| 01:22:52.847 | `lea_ext` | T1 | `940000` | T1 ALERT_SET_STATUS FIXED_MESSAGE ENABLE | 1 | - | - / 0 |  |
| 01:22:53.766 | `lea_ext` | T1 | `940600` | T1 ALERT_SET_STATUS FLEXIBLE_MESSAGE ENABLE | 0 | - | - / 0 |  |
| 01:22:54.677 | `lea_ext` | T1 | `940500` | T1 ALERT_SET_STATUS LE_AUDIO_ALERT_NOTIFICATION CONFIRMED | 1 | - | - / 0 |  |
| 01:23:00.737 | `lea_ext` | T1 | `4c0002` | T1 LEA_SET_EXTENDED_PARAM TWS_A2DP_LEA_CTKD action=DISCONNECT_CLASSIC_BY_PAIRING_LE(02) | 0 | `0x0c:99002f01`<br>`0x0c:4d0000` | - / 0 |  |
| 01:23:09.926 | `lea_ext` | T1 | `4c0202` | T1 LEA_SET_EXTENDED_PARAM TWS_LEA action=DISCONNECT_CLASSIC_BY_PAIRING_LE(02) | 0 | `0x0c:4500000202` | 04 / 0 |  |
| 01:23:46.743 | `verify_4c0002` | T1 | `0000` | T1 CONNECT_GET_PROTOCOL_INFO (init) | 1 | `0x0c:0100030000040000` | 04 / 0 |  |
| 01:23:47.962 | `verify_4c0002` | T1 | `460c` | T1 LEA_GET_PARAM 0x0C (before) | 0 | `0x0c:470c00` | - / 0 |  |
| 01:23:48.975 | `verify_4c0002` | T1 | `940000` | T1 ALERT_SET_STATUS FIXED_MESSAGE ENABLE | 1 | - | 04 / 0 |  |
| 01:23:52.031 | `verify_4c0002` | T1 | `4c0002` | T1 LEA_SET_EXTENDED_PARAM TWS_A2DP_LEA_CTKD action=DISCONNECT_CLASSIC_BY_PAIRING_LE(02) [minimal, no 9406/9405] | 0 | `0x0c:99002f01` | 04 / 0 | RFCOMM closed by peer |
| 01:24:14.114 | `verify_4c0002` | T1 | `0000` | T1 CONNECT_GET_PROTOCOL_INFO (after) | 1 | `0x0c:0100030000040000`<br>`0x0e:390002<PC_MAC_HEX>000f<PC_NAME_HEX><PHONE_MAC_HEX>0012<PHONE_NAME_HEX>02`<br>`0x0e:390002<PC_MAC_HEX>020f<PC_NAME_HEX><PHONE_MAC_HEX>0012<PHONE_NAME_HEX>02`<br>`0x0c:150202` | 06 / 1 |  |
| 01:24:15.339 | `verify_4c0002` | T1 | `460c` | T1 LEA_GET_PARAM 0x0C (after 4C0002) | 0 | `0x0c:470c00`<br>`0x0c:4500000202` | 04 / 0 |  |
| 01:24:16.555 | `verify_4c0002` | T2 | `3200` | T2 PERI_GET_STATUS classic pairing (after 4C0002) | 1 | `0x0e:33000000` | 04 / 0 |  |
| 01:24:17.765 | `verify_4c0002` | T1 | `2201` | T1 POWER_GET_STATUS LR battery (after) | 0 | `0x0c:230113001100` | 04 / 0 |  |
| 01:24:18.777 | `verify_4c0002` | T1 | `940000` | T1 ALERT_SET_STATUS FIXED_MESSAGE ENABLE (restore) | 1 | - | 04 / 0 |  |
| 01:24:23.102 | `verify_4c0002` | T1 | `480c0101` | T1 LEA_SET_PARAM 0x0C OFF(01) SETTING_CHANGE(01) [restore] | 0 | - | 04 / 0 |  |
| 01:24:45.187 | `verify_from_off` | T1 | `0000` | T1 CONNECT_GET_PROTOCOL_INFO (init) | 1 | `0x0c:0100030000040000` | 04 / 0 |  |
| 01:24:46.410 | `verify_from_off` | T1 | `460c` | T1 LEA_GET_PARAM 0x0C (check initial) | 0 | `0x0c:470c00` | - / 0 |  |
| 01:24:47.422 | `verify_from_off` | T1 | `940000` | T1 ALERT_SET_STATUS FIXED_MESSAGE ENABLE | 1 | - | 04 / 0 |  |
| 01:24:51.752 | `verify_from_off` | T1 | `480c0101` | T1 LEA_SET_PARAM 0x0C OFF(01) SETTING_CHANGE(01) | 0 | - | 04 / 0 |  |
| 01:24:59.354 | `verify_from_off` | T1 | `0000` | T1 CONNECT_GET_PROTOCOL_INFO (after OFF) | 1 | `0x0c:0100030000040000` | - / 0 |  |
| 01:25:00.563 | `verify_from_off` | T1 | `460c` | T1 LEA_GET_PARAM 0x0C (verify OFF before test) | 0 | `0x0c:470c00` | 04 / 0 |  |
| 01:25:15.800 | `verify_from_off` | T1 | `0000` | T1 CONNECT_GET_PROTOCOL_INFO (init) | 1 | `0x0c:0100030000040000` | - / 0 |  |
| 01:25:17.019 | `verify_from_off` | T1 | `460c` | T1 LEA_GET_PARAM 0x0C (check initial) | 0 | `0x0c:470c00` | - / 0 |  |
| 01:25:18.040 | `verify_from_off` | T1 | `940000` | T1 ALERT_SET_STATUS FIXED_MESSAGE ENABLE | 1 | - | 04 / 0 |  |
| 01:25:22.131 | `verify_from_off` | T1 | `480c0100` | T1 LEA_SET_PARAM 0x0C OFF(01) SETTING_AND_CONN_CHANGE(00) | 0 | `0x0c:99002c01` | 04 / 0 | RFCOMM closed by peer |
| 01:25:29.703 | `verify_from_off` | T1 | `0000` | T1 CONNECT_GET_PROTOCOL_INFO (after OFF) | 1 | `0x0c:0100030000040000` | - / 0 |  |
| 01:25:30.915 | `verify_from_off` | T1 | `460c` | T1 LEA_GET_PARAM 0x0C (verify OFF before test) | 0 | `0x0c:470c01` | - / 0 |  |
| 01:25:31.940 | `verify_from_off` | T1 | `940000` | T1 ALERT_SET_STATUS FIXED_MESSAGE ENABLE | 1 | - | - / 0 |  |
| 01:25:35.593 | `verify_from_off` | T1 | `4c0002` | T1 LEA_SET_EXTENDED_PARAM TWS_A2DP_LEA_CTKD action=DISCONNECT_CLASSIC_BY_PAIRING_LE(02) [FROM LE OFF] | 0 | `0x0c:99002f01` | - / 0 | RFCOMM closed by peer |
| 01:25:51.805 | `verify_from_off` | T1 | `0000` | T1 CONNECT_GET_PROTOCOL_INFO (restore) | 1 | `0x0e:390002<PC_MAC_HEX>000f<PC_NAME_HEX><PHONE_MAC_HEX>0012<PHONE_NAME_HEX>02`<br>`0x0c:0100030000040000`<br>`0x0e:390002<PC_MAC_HEX>020f<PC_NAME_HEX><PHONE_MAC_HEX>0012<PHONE_NAME_HEX>02`<br>`0x0c:150202`<br>`0x0c:15030200` | 04,06 / 1 |  |
| 01:25:53.028 | `verify_from_off` | T1 | `460c` | T1 LEA_GET_PARAM 0x0C (after 4C0002 from OFF) | 0 | `0x0c:15030200`<br>`0x0c:470c00`<br>`0x0c:4500000202` | 04 / 0 |  |
| 01:25:54.295 | `verify_from_off` | T2 | `3200` | T2 PERI_GET_STATUS classic pairing (after) | 1 | `0x0e:33000000`<br>`0x0c:6915000100020014` | - / 0 |  |
| 01:25:55.319 | `verify_from_off` | T1 | `940000` | T1 ALERT_SET_STATUS FIXED_MESSAGE ENABLE (restore) | 0 | - | 04 / 0 |  |
| 01:25:59.405 | `verify_from_off` | T1 | `480c0100` | T1 LEA_SET_PARAM 0x0C OFF(01) SETTING_AND_CONN_CHANGE(00) [restore] | 1 | `0x0c:99002c01` | 04 / 0 | RFCOMM closed by peer |
| 01:26:06.981 | `verify_from_off` | T1 | `0000` | T1 CONNECT_GET_PROTOCOL_INFO (final) | 1 | `0x0c:0100030000040000` | - / 0 |  |
| 01:26:08.194 | `verify_from_off` | T1 | `460c` | T1 LEA_GET_PARAM 0x0C (verify final OFF) | 0 | `0x0c:470c01` | - / 0 |  |
| 01:26:09.409 | `verify_from_off` | T1 | `2201` | T1 POWER_GET_STATUS LR battery (final) | 1 | `0x0c:230112001100` | - / 0 |  |
| 01:26:10.932 | `verify_from_off` | T2 | `3600` | T2 PERI_GET_PARAM paired devices (final) | 0 | `0x0e:370002<PHONE_MAC_HEX>0012<PHONE_NAME_HEX><PC_MAC_HEX>020f<PC_NAME_HEX>02`<br>`0x0e:390002<PHONE_MAC_HEX>0112<PHONE_NAME_HEX><PC_MAC_HEX>020f<PC_NAME_HEX>02`<br>`0x0c:150202` | - / 0 |  |

---

## Round 3: LE 오디오 상태 설정 제어 및 멀티포인트 한계 검증 (FW 2.3.1)

### 1. 순수 BLE GATT 제어 채널 확인 (Windows `LE_L` / `LE_R`)
- 본딩된 `WF-1000XM4(LE Audio)_L` (`<XM4_LE_L_MAC>`) 및 `_R` (`<XM4_LE_R_MAC>`) 15개 서비스 전수 확인:
  - 표준/LE Audio: `1800`, `1801`, `180A`, `180F`, `1844`, `1846`, `184E`, `184F`, `1850`, `1853`, `1855`
  - Fast Pair: `0000FE2C`
  - Airoha RACE BLE: `DC405470` (`CHAR-0AirohaBLE` = `0x20` / `0x40`)
  - Sony Vendor: `5B833E06` (`BLUETOOTH_IAP_CONNECTION_SERVICE`), `5B833E0A` (`BLUETOOTH_IAP_CONNECTION_MC_SERVICE`) — 둘 다 `5B833C10 [WRITE]`, `5B833C12 [NOTIFY]`만 노출
  - **부재**: `5B833E20` (`TANDEM_OVER_BLE_HPC_SERVICE`), `55359092` (비공개 NC 확장)
- 결론: FW 2.3.1에서는 **순수 BLE GATT만으로 NC/EQ/멀티포인트 제어 불가**.

### 2. `Classic RFCOMM ch.9` + `LC3` 동시 유지 실기 검증
- **Windows 연속 스트림 중 RFCOMM 개방 (`task-1224`)**:
  - `04:49:30.994 ~ 04:49:33.042`: `헤드폰 (2- WF-1000XM4(LE Audio)_L)` WASAPI 48kHz 스트림 정상 소비 (`delta=9600 / 0.5s`)
  - `04:49:33.473`: `RFCOMM ch.9` 연결 완료
  - `04:49:33.594` (`+121ms`): `LE_L=0, LE_R=0` 드롭, WASAPI `COMException` 발생, `T1 42 00` 응답 `43 00 00 01 01` → `45 00 00 02 02`
- **RFCOMM 유지 중 `LE_L`/`LE_R` 재연결 시도**:
  - `LE_L=1, LE_R=1` 연결 및 LE 오디오 엔드포인트 `OK` 복구되나, 기존 RFCOMM 소켓은 즉시 `WinError 10053`으로 종료됨.
- **역방향 (`Galaxy LC3` + `PC Classic RFCOMM`, `task-1241`)**:
  - 갤럭시 `LE_AUDIO_1` (`_L`/`_R` `ACL LE:Y <- ACTIVE`) 상태에서 PC가 `RFCOMM ch.9` 접속 시 갤럭시 양쪽 LE ACL이 즉시 `ACL LE:N`으로 해제되고 `43 00 00 02 02` 반환.
- 결론: FW 2.3.1에서는 **활성 LC3 재생 중 Classic RFCOMM 제어 공존 불가**. 따라서 LE 오디오 중 설정 잠금 UI가 하드웨어 동작과 일치.

### 3. LE 오디오 ON (`47 0C 00`) 상태에서 멀티포인트 검증
- `D6 D2` (`MULTIPOINT_SETTING`): `47 0C 00` 상태에서도 `D7 D2 00 00` (ON) 유지.
- **PC `LE Audio` + 갤럭시 `Classic` 교차 연결 (`task-1145`)**:
  - 갤럭시 `ACL BR/EDR:Y <- ACTIVE` + NC 토글 중에도 PC `LE_L=1, LE_R=1` 및 `헤드폰 (2- WF-1000XM4(LE Audio)_L)` 48kHz 무음 스트림(`total_frames=88320`) 소비가 동시에 유지됨.
- **PC `Classic` + 갤럭시 `Classic` (`47 0C 00` ON, `task-1169`)**:
  - `T2 3C 00 01`이 `CONNECTION_SUCCESS` (`3D 00 01 10`)를 반환하고 양쪽 ACL은 붙지만(`AltA2DP Opened=1`, 갤럭시 `ACL BR/EDR:Y`), `T2 36 00`은 1대만 연결(`01`)로 표시하고 나머지(`00`)를 숨기며 PC `LE_L`/`LE_R`은 해제됨.

### 4. 추가 읽기 전용 스캔 (`T1`/`T2`, `task-1248`)
- `T1 0x06 0x00` (30개) / `T2 0x06 0x00` (3개: `0x41`, `0x30`, `0x31`) 확인: `T1 0xE7`, `T2 0x33`, `T2 0x60..0x69` 미지원.
- 신규 응답 확인: `COMMON 12 00` (`BT01` JSON), `AUDIO E0 01`/`E2 00..02`/`E6 00..02`, `SYS F0 06/0C/0E`/`F6 06/0C/0D/0E`, `T1 42 00/01/0C`, `T2 40 01/03`/`46 01/03`.
- `POWER 06/07/0B..0F`, `AUDIO 03..0B`, `T1 42 02/0D/0E/0F`, `T2 66 00..05` 무응답 → 숨겨진 공존/Tandem-over-GATT 활성화 플래그 없음.
