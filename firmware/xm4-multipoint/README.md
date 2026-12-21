# WF-1000XM4 LE 오디오 멀티포인트 모듈

Cortex-M4 Thumb용 연결 정책과 Bluetooth HCI 광고 명령 생성 코드를 포함한다. 빌드 결과는 libxm4_mp_board.a이다. 이 파일은 이어버드에 전송할 수 없다. 실제 Sony 블루투스 작업에 이 모듈을 등록하는 부분과 업데이트 이미지 생성은 완료되지 않았다.

## ARM GCC와 CMake로 빌드

이 폴더에서 PowerShell로 실행한다. 로컬에 준비된 xPack GCC와 Unicorn을 사용한다.

    $tool = (Get-ChildItem ..\..\target\xm4-tools\*\bin\arm-none-eabi-gcc.exe | Select-Object -First 1).DirectoryName
    $env:PYTHONPATH = (Resolve-Path ..\..\target\anc-lab-py).Path
    $dir = '..\..\target\xm4-mp-lab\cmake-arm'
    cmake -S . -B $dir -G Ninja "-DCMAKE_TOOLCHAIN_FILE=$PWD\arm-gcc.cmake" "-DXM4_GCC_BIN=$tool" -DCMAKE_BUILD_TYPE=MinSizeRel
    cmake --build $dir
    ctest --test-dir $dir --output-on-failure

기본 설정은 모듈만 빌드한다. 이미 보드용 CMake 프로젝트가 있으면 이 디렉터리를 add_subdirectory로 추가한 뒤 애플리케이션에서 xm4_mp_board를 링크할 수 있다.

독립 빌드에서 보드 애플리케이션을 링크하려면 별도 빌드 디렉터리에 다음 CMake 변수를 지정한다. 목록은 세미콜론으로 구분하며 소스와 스크립트는 절대 경로를 사용한다.

- XM4_APP_SOURCES에는 보드 시작 코드, 애플리케이션, Xm4Host 구현을 포함한다.
- XM4_LINKER_SCRIPT에는 해당 보드의 메모리 배치와 진입점이 정의된 링커 스크립트를 지정한다.
- XM4_APP_INCLUDES와 XM4_APP_LIBRARIES에는 보드 및 블루투스 스택의 헤더 디렉터리와 라이브러리를 지정한다.

main_app.elf와 main_app.map은 링크 결과다. 링크 후 xm4_service_start가 사라졌으면 빌드가 실패한다. 이 검사는 실제 부팅 시의 호출 여부를 확인하지 않는다. 현재 작업 공간에는 해당 보드 입력과 배포 패키지 생성기가 없다. 시험용 주소를 사용한 ELF와 정적 라이브러리는 이어버드 업데이트에 사용할 수 없다.

## 기존 Python 빌드와 테스트

이 폴더에서 PowerShell로 실행한다.

    $tool = (Get-ChildItem ..\..\target\xm4-tools\*\bin\arm-none-eabi-gcc.exe | Select-Object -First 1).DirectoryName
    $env:PYTHONPATH = (Resolve-Path ..\..\target\anc-lab-py).Path
    $out = '..\..\target\xm4-mp-lab\build'
    python build.py --tools $tool --out $out
    python test_board.py $tool "$out\libxm4_mp_board.a"
    python test_arm.py $tool
    python test_service.py $tool "$out\libxm4_mp_board.a"

기본 빌드는 xm4_board.c를 포함하고 미해결 심벌 및 독립 빌드 간 차이를 검사한다. test_board.py는 보드 포함 라이브러리를 임시 ELF에 링크한 다음 ARM 명령을 실행한다. 시험용 등록 정보, 연결 이벤트, 명령 완료 상태를 입력해 명령 바이트와 승인 결과를 검사한다. test_arm.py는 별도로 시험용 콜백을 사용해 공통 모듈을 검사한다.

## 모듈 호출 코드

기본 빌드와 module.mk는 xm4_service.c를 포함한다. 플랫폼의 블루투스 작업 초기화 중 xm4_service_start에 xm4_service.h의 Xm4Host를 전달하면 상태 변경, 명령 완료, 광고 종료, 인증된 추가 연결, 컨트롤러 초기화 이벤트를 등록한다. 함수 이름과 인터페이스는 이 프로젝트가 정의했다. Sony 기기에서 발견한 API가 아니다.

- subscribe는 전용 광고 세트에 해당하는 이벤트만 연결한다. 기본 페어링과 일반 재접속 경로는 그대로 둔다. 이벤트는 한 작업 큐에서 호출하고 재진입하지 않는다.
- snapshot은 기존 연결만 포함한 최신 상태를 제공한다. 승인 대기 중인 연결은 제외한다.
- submit은 명령을 즉시 복사하고 완료 시 같은 요청 번호와 명령 코드를 돌려준다. 실제 전송 실패 시 성공을 반환하면 안 된다.
- add_secondary는 원래 인증 절차를 통과한 기기의 연결을 기존 기기와 함께 등록한다. 등록 직전에 세대 번호와 기기 신원을 재확인하고 결과를 반환한다. 사용 권한이나 인증 확인은 생략할 수 없다.

test_service.py는 실제 빌드된 라이브러리를 임시 ARM ELF에 링크한다. 테스트가 호출하는 시작점은 xm4_service_start다. 이후에는 등록된 이벤트로만 실행한다. 위 네 가지 호스트 기능과 등록 정보, 컨트롤러 응답은 시험용이다. 이 ELF는 시험 종료 후 제거되며 업데이트 파일이 아니다.

## 내부 호출 순서

module.mk는 C_FILES를 사용하는 소스 빌드에 추가할 파일 목록이다. xm4_board.h의 API는 이 프로젝트가 정의했다. XM4의 실제 컨트롤러가 이 명령 조합을 수락하고 양쪽 이어버드가 연결을 유지하는지 검증해야 한다.

1. 한 이어버드당 하나의 직렬화된 블루투스 작업에서 호출한다. 컨트롤러가 재설정된 경우에만 xm4_board_reset으로 초기화한다. 스택이 별도 광고 세트와 필요한 LE Audio 데이터, 주소 및 프라이버시 설정을 준비해야 한다.
2. 원래 인증 절차로 확인한 두 기기의 영구 식별자, HCI 순서의 주소, 현재 양쪽 연결 상태를 xm4_board_update에 전달한다. 주소와 peer ID는 동일한 순서로 전달한다. 유효한 연결 상태를 읽지 못하면 NULL로 무효화한다. 상태가 변경될 때마다 generation을 갱신한다.
3. 동기화가 끝나면 xm4_mp_refresh를 호출한다. xm4_board_next에서 반환한 명령을 스택의 HCI 전송 큐로 보내고 해당 요청의 완료를 xm4_board_complete로 전달한다. 다른 광고 세트의 완료와 섞으면 안 된다. 중간 상태 변화로 생성되는 중단 명령도 처리한다. 중단이 실패하면 상태를 초기화하기 전에 컨트롤러를 확인한다.
4. 광고 종료 이벤트는 xm4_board_ended로 전달한다. 스택에서 새 연결의 핸들, 암호화 및 등록 기기 신원을 검증한 뒤에만 xm4_board_authorized를 호출한다. MP_HANDLED일 때 기존 연결을 보존하고 새 연결을 등록하는 동작은 스택 소유자에게 있다. 승인 실패나 연결 취소 시 상태를 무효화한다. 원래의 사용자 설정과 보안 검사는 유지한다.
5. 이 모듈에는 좌우 간 실제 통신, HCI 전송 드라이버, 오디오 스트림 중재 기능이 없다. 모듈 자체의 링크 성공은 해당 기능이나 실기에서의 멀티포인트 동작을 증명하지 않는다.

명령 형식은 [Bluetooth Core 5.4, Vol 4 Part E](https://www.bluetooth.com/wp-content/uploads/Files/Specification/HTML/Core-54/out/en/host-controller-interface/host-controller-interface-functional-specification.html) 7.8.53과 7.8.56을 따랐다.
