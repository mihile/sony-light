# WF-1000XM6 멀티포인트 일시정지 조사

2026-12-27 KST · WF-1000XM6 2.0.5 · Galaxy S25 Edge · Windows PC. 두 호스트를 연결한 상태에서 YouTube 일시정지와 재생을 비교했다. Google 알림 설정은 변경하지 않았다.

## 재생 기기와 전환 이벤트

Sony MDR Table 2의 페어링 목록(37/02 응답, 39/02 통지)에서 각 기기의 슬롯과 재생 기기 ID를 대조했다. 이 연결에서는 1이 폰, 2가 PC였다. 슬롯은 재연결 시 달라질 수 있다. 01은 SOURCE_SWITCH_CONTROL, 03은 MUSIC_HAND_OVER_SETTING이다. 표의 두 값은 화면 문구와 무관한 실제 바이트다.

| 폰의 일시정지 | 01 | 03 | Sony 재생 기기 | Fast Pair 전환까지 | Google 알림까지 |
|---|---|---|---|---:|---:|
| 04:16:13.257 | 00 | 01 | 폰 유지 | 166 ms | 195 ms |
| 04:17:32.050 | 00 | 00 | 폰 유지 | 156 ms | 179 ms |
| 04:17:47.026 | 01 | 01 | PC로 전환 후 재생 시 폰 복귀 | 145 ms | 167 ms |
| 04:19:13.337 | 01 | 00 | PC로 전환 후 재생 시 폰 복귀 | 142 ms | 168 ms |
| 04:19:27.463 | 00 | 01 | 폰 유지 | 117 ms | 141 ms |

Google 기기 설정의 오디오 전환을 끈 상태에서도 위 다섯 번 모두 DiscoveryService의 StateHistory가 fromEventStream으로 Active on non-SASS seeker를 보고했고 SwitchHistory는 SWITCH_ACTIVE_TO_OTHER를 기록했다. 재생하면 Active seeker로 복귀했다. Google의 [Fast Pair 전환 이벤트 규격](https://developers.google.com/nearby/fast-pair/specifications/extensions/sass)에서 미디어 전환 사유는 LE와 A2DP를 모두 포함한다. 로그의 A2DP 문구만으로 PC 코덱을 판정할 수 없다.

마지막 시험에서 04:19:28.096의 39/02와 04:19:28.494의 37/02는 모두 1을 보고했다. 이어 37/01은 00, 37/03은 01이었다. 재생 재개는 04:19:29.310이었다. 즉 재생을 다시 시작하기 전에 수신한 새 응답이다. 잠금 해제 대조군에서는 04:19:14.045의 39/02가 2, 04:19:15.892에는 1이었다.

## 전환 조건 대조

- 04:07:54.450에 기존 플레이어가 정지하고 04:07:55.761에 다음 플레이어가 시작됐다. 04:07:54.610에 전환이 기록됐다. 이 구간에 폰의 LE 그룹 해제는 없었다.
- 04:10:17.787 일시정지 후 04:10:17.924에 전환이 기록됐다. PC의 XM6 출력 피크는 전후 모두 0이었다. Android의 LE 스트림 해제 요청은 04:10:19.828이었다.
- 사용자 승인 아래 Windows 기본 출력을 약 17초간 다른 음소거된 출력으로 임시 변경했다. XM6의 활성 렌더 세션이 3개에서 0개가 된 동안 04:12:29.370, 04:12:35.411 두 번의 일시정지에서 전환 이벤트와 알림이 없었다. 기본 출력 세 역할과 임시 출력 음소거를 원복하고 활성 세션 3개를 확인했다. 04:12:45.548 일시정지 후 122 ms 만에 다시 전환 이벤트가 기록됐다. PC 출력 변경 기능은 구현하지 않았다.

## 재검증 방법과 한계

진단 빌드에서만 SONY_XM6_TRACE 환경 변수를 지정해 네이티브 라이브러리를 빌드한다. logcat의 SonyLight 태그에서 XM6 PERI를 확인한다. 02의 value는 패킷 마지막 바이트이고 active는 파싱된 목록 인덱스다. 01과 03의 value는 세 번째 바이트다. 비교할 때는 폰 시각을 기준으로 dumpsys audio의 플레이어 이벤트, dumpsys bluetooth_manager의 그룹 상태, Google Play 서비스 DiscoveryService의 StateHistory와 SwitchHistory, events 버퍼의 알림 123002를 맞춘다. 전체 덤프에는 사적인 정보가 있으므로 공유하지 않는다.

MDR 잠금 상태와 Fast Pair 전환 보고가 일치하지 않는다. 두 상태 중 어떤 것이 실제 이어버드 출력에 반영됐는지는 로그만으로 판정할 수 없다. PC의 세션 수는 전송 패킷 수가 아니다. 03만 뒤집는 실험은 효과가 없어 되돌렸다. 동일 조건을 다시 조사할 때는 두 호스트에 구분 가능한 신호를 재생하고 이어버드의 실제 출력을 외부에서 동기 녹음해야 한다.

## 04:30 이후 비교와 복귀

- 04:30:48.506 일시정지 → 48.679 Fast Pair 전환 → 48.706 알림. 49.242 통지와 49.642 조회 모두 폰 슬롯 1, 49.744/49.843 잠금 00/01. 재생은 50.548에 재개됐다.
- 50.568 Android 그룹 스트림 정지 후 두 CIS가 50.643, 50.843에 로컬 요청으로 종료됐다. 이어 51.762, 51.925에 양쪽 CIS 재설립 성공, 52.019에 그룹 스트리밍 재개. 이때부터 Google 기록이 MEDIA_WITHOUT_CONTROL 및 Active on non-SASS seeker에서 WITHOUT_STREAMING, MEDIA_WITH_CONTROL로 바뀌었다. Sony Light 강제 종료나 게임 모드 변경 **전**의 변화다. 이 순서만으로 2초 대기가 해결책이라고 볼 수 없다.
- 직후 앱을 중지해 GAME을 해제하고 미디어 고신뢰도 프로파일로 전환했다. 앱 중지 중 04:31:01, 04:31:10 두 번과 앱 재실행 후 04:32:04, 15, 30, 46 및 04:33:09, 42 여섯 번의 정지/재생에서 전환과 알림이 없었다. 간격 356~4056 ms. 04:33:09에는 잠금을 해제해도 같은 결과였다. PC에서 XM6를 쓰는 활성 앱 세 개는 계속 관측됐다. 실제 PC CIS 송신 여부는 미확인이다.
- 04:34:06 수동 PC 전환 요청 후 06.245 폰 플레이어 정지, 06.742 슬롯 2 통지. 13.742 폰 슬롯 1로 복귀했지만 유튜브는 일시정지 상태였다. 21.645 및 21.742 잠금 재확인 후 재생 명령으로 22.860 재개했다. 수동 전환만으로 Google 전환 이벤트는 재현되지 않았다. 자동 재생을 앱에 추가하지 않았다.
- 후속 기록은 저장소 루트에서 `python docs/xm6_timeline.py --since 04:30:47 --watch`로 수집한다. ADB 한 대가 필요하며 기기 현지 시각을 사용한다. 가운데 시각은 실제 시험 시작 시각으로 바꾼다. 한 번만 읽을 때는 --watch를 생략한다. MDR은 추적 빌드에서만 나온다. 시스템 기록은 보존 기간이 짧고 다른 기기나 플레이어도 포함할 수 있다. Fast Pair 이력에는 날짜가 없으며 초 단위 상태를 밀리초 단위 이벤트와 같은 정밀도로 해석하지 않는다. 항목 누락은 정상의 증거가 아니다.

## 05:07~05:26 최종 원인 확정 (무음 고착 및 134 ms PC 전환)

- **45분간 LE Audio 무음 고착 (`04:30:52~05:25`)**: `04:30:50.548` 재생 재개(`GMCS PLAYING` `50.559`) 직후 9 ms 만에 2초 대기 타이머의 `ASCS Release` + CIS 해제(`50.568~50.843`)와 즉시 재연결(`51.762~51.925`)이 겹친 뒤, XM6는 Fast Pair SASS `Notify Connection Status(0x34)`에서 `State: CONNECTED_LE_AUDIO_MEDIA_WITH_CONTROL(0x08)` + `Active Device Flag = 0x00 (PASSIVE)`만 보고하며 48 kHz 단방향 LE Audio(`48_4_High_Reliability`, `48_2_Low_Latency`, `VOICEA`)를 전부 무음 처리했다. 폰 블루투스 재시작(`04:40:31`)과 A2DP 전환 후 복귀(`04:43:53`)로도 풀리지 않았고, Classic A2DP(`04:42:20`)와 LE Audio `CONV`(32 kHz 양방향 통화 경로, `05:07:26~30`)만 `Active seeker(0x01)`로 전환되며 소리가 나왔다.
- **5초 케이스 리셋 대조 (`05:26:12`)**: XM6 양쪽을 케이스에 약 5초 넣었다 빼자, 무음 때와 완전히 동일한 폰 설정(`Two-OneChan-SnkAse-Lc3_48_2_Low_Latency`, `ENABLE meta: 03020C00020502`)으로 즉시 `CONNECTED_LE_AUDIO_MEDIA_WITHOUT_CONTROL(0x07)` + `Active seeker(0x01)` + 정상 음성이 복구됐다. 즉 무음 고착은 폰 코덱이나 게임 모드 문제가 아니라 XM6 2.0.5 펌웨어 내부 LE Audio 미디어 중재기 고착이었다.
- **일시정지 시 134 ms PC 전환 확정 (`05:26:44`)**: 정상 복구 직후에도 `05:26:44.508`에 안드로이드 `McpService(GMCS)`가 `MEDIA_STATE = PAUSED(0x02)`를 보내자, 폰 CIS 해제(`05:26:46.343`)보다 1.7초 앞선 `05:26:44.642`(134 ms 뒤)에 XM6가 즉시 PC(`Active on non-SASS seeker`, `SWITCH_ACTIVE_TO_OTHER`)로 넘겼고 `44.906`에 Google 알림 `123002`가 발생했다. PC의 Windows 11 LE Audio(`MTKBTACX`)가 무음 WASAPI 세션(`soundmirror_sender_rust`, `Discord`, `MapleStory`)이 열려 있는 동안 PC 측 LE Audio CIS를 유지하기 때문이다.
- **PC 오디오 보관 기능 철회 (`05:44~05:49`)**: 수동 **폰 우선 모드 (PC 오디오 보관)** 토글을 시험 구현했으나, 켜 둔 상태에서 사용자가 멀티포인트로 PC(`DESKTOP-JBG1D21`)를 선택해도 Windows 기본 출력이 음소거된 `CABLE Input`에 묶여 PC 소리가 전혀 나지 않아 멀티포인트 자체의 효용을 해치는 문제가 확인됐다. 해당 기능은 `sony-desktop` / `sony-ui`에서 전면 제거하고 Windows 기본 출력을 `헤드폰 (2- WF-1000XM6)`으로 원복했다.
- **진짜 원인 확정 — Android `Sony Light`의 `appCategory="game"` + `Xm6LockService` 간섭 (`05:55~06:17`)**:
  - `AndroidManifest.xml`의 `<application android:appCategory="game">`(XM4 저지연용) 때문에 `MainActivity` 실행 및 `Xm6LockService`(포그라운드 서비스 `importance=125 <= 200`)가 유지되는 동안 Samsung `LeAudioService`가 **WF-1000XM6까지 `Game mode: Enabled` (`context_type 8`, `48_2_Low_Latency`, `CONNECTED_LE_AUDIO_MEDIA_WITHOUT_CONTROL`)에 묶어 두고 있었다.**
  - `05:55:06`에 `Game mode: Disabled` (`Current scenario: MEDIA (0x0004)`, `48_4_High_Reliability`, 120 B / 192 kbps, `CONNECTED_LE_AUDIO_MEDIA_WITH_CONTROL`)로 복귀한 뒤 대조 시험 결과:
    - **MEDIA + 폰 잠금 ON (`Focus`)**: PC `헤드폰 (2- WF-1000XM6)` 정상 유지(`MapleStory`, `soundmirror_sender_rust` 활성) 상태에서 `05:55~06:01`(11회 연속 영상 전환 + 102초 정지), `06:10:05`(3.4초 정지 및 양쪽 CIS 완전 해제·재연결), `06:16:53`(5.2초 영상 전환 및 CIS 해제·재연결) 모두 **`SWITCH_ACTIVE_TO_OTHER` 0건, Google 알림 `123002` 0건**.
    - **MEDIA + 잠금 OFF**: `06:07:41` 정지 시 정상 멀티포인트 전환(`SWITCH_ACTIVE_TO_OTHER`), `06:06:25`/`06:07:53` 폰 재생 시 자동 복귀(`SWITCH_ACTIVE_TO_SELF`).
    - **PC 수동 전환 (`06:06:03`)**: `DESKTOP-JBG1D21 → 재생 전환` 클릭 시 `XM6 source reply code=0`, 폰 일시정지, `Active on non-SASS seeker`(PC) 전환 확인.
  - **근본 수정**: `AndroidManifest.xml`의 메인 앱(`com.sonylight.app`)을 `appCategory="audio"`로 변경해 XM6가 `Game mode`로 넘어가지 않게 하고, XM4 저지연 전용 보조 APK(`com.sonylight.xm4keep`, `appCategory="game"`, 런처 아이콘 없음, `signature` 권한 보호)로 UID를 분리했다. 초기에 시험했던 무음 `AudioTrack(USAGE_GAME)` 방식은 Galaxy S25 Edge의 Samsung `LeAudioService`에서 `IsInGame: false`로 무시되고 1.5초 스래싱을 일으켜 제거했다.
  - **실기 검증 (`12:12~12:13`)**: `com.sonylight.app`(`category=manifest: 1`)과 `com.sonylight.xm4keep`(`category=manifest: 0`) 설치 후, XM4 LE Audio 버드(`name=null`)를 `EXTRA_XM4_MACS`로 정확히 식별해 `xm4keep`이 15초 유예 경과 후에도 유지되며 `Game mode: Enabled`, `IsInGame: true`, `Current scenario: GAME (0x0008)`, **`Two-OneChan-SnkAse-Lc3_48_3_Low_Latency`** (`7500 us`, `90 B`, `bn=1`, `ft=2`, `lt_ctp=12150 us`)로 전환되고 XM6(gID 2)는 `MEDIA` 고신뢰도를 유지함을 확인했다. 청취자도 정상 음질을 확인했다.
