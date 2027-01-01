# 개발과 검증

[Mactivity 소개와 빠른 시작](../README.md)에서 이어지는 개발자용 안내다. 아래 명령은 저장소 루트에서 실행한다.

## 준비

Apple Silicon Mac의 네이티브 arm64 환경과 [rustup](https://rustup.rs/), 전체 Xcode, Metal Toolchain이 필요하다. Intel 및 Rosetta용 빌드는 지원하지 않는다. [툴체인 파일](../rust-toolchain.toml)과 [Cargo 매니페스트](../Cargo.toml)에 빌드 버전이 고정되어 있다. 최초 실행에는 툴체인이나 의존성을 내려받을 네트워크 연결이 필요할 수 있다.

```sh
uname -m
rustc -Vv
cargo --version
xcodebuild -version
xcrun --sdk macosx --show-sdk-version
xcrun --sdk macosx metal --version
xcrun --sdk macosx --find metallib
```

`uname -m`은 `arm64`, `rustc -Vv`의 host는 `aarch64-apple-darwin`이어야 한다. `xcodebuild`가 Command Line Tools만 선택되어 있다고 하면 Xcode의 Settings → Locations에서 설치한 Xcode를 선택한다. `metal`을 찾을 수 없다면 Xcode의 Settings → Components에서 Metal Toolchain을 설치한다. 기존 실기기 검증 환경은 Mac17,8, macOS 26.7.1, Xcode와 macOS SDK 27.2다. 이는 최소 지원 버전을 뜻하지 않는다.

## 기본 테스트

```sh
cargo test --locked
```

기본 테스트는 고정 입력과 가상 창을 사용한다. 실기기 프로브와 조립된 번들 검사는 별도로 실행한다. 관리자 권한이나 별도 센서 도구는 필요하지 않다.

### 화면을 띄우지 않는 QA

GPUI Headless는 가상 창에 키 입력과 클릭을 전달한다. 사용 중인 앱의 포커스나 시스템 포인터를 조작하지 않는다.

| 확인할 내용 | 명령 |
| --- | --- |
| 키보드·클릭·화면 전환 | `sh scripts/qa-ui.sh` |
| 고정 글자 폭을 사용한 픽셀 회귀 | `sh scripts/qa-visual.sh` |
| macOS 글꼴로 그린 한글·줄바꿈·잘림 | `cargo test --locked --test headless` |

마지막 명령은 실제 앱을 실행하지 않고 같은 42개 장면을 Metal로 렌더링한다. `minimum/`에는 720×600에서 대시보드, 여섯 자원 탭, 설정의 첫 화면을 밝은·어두운 테마로 각각 저장한다. AppKit의 글꼴 초기화에는 메인 스레드가 필요해 별도 테스트로 실행한다. 출력 경로는 실행마다 `target/headless-qa/` 아래에 새로 만들며 `CARGO_TARGET_DIR`을 지정하면 그 위치를 따른다. 화면 전환, 최소 창 크기에서 주요 측정값의 표시 여부와 PNG 파일 목록은 자동으로 검사한다. 글자 잘림은 출력된 경로에서 해당 화면을 열어 검토한다.

실제 macOS 창 동작이 필요한 에이전트 QA에는 [Cua Driver](https://cua.ai/docs/cua-driver/quickstart)를 설치해 대상 창만 백그라운드로 조작한다. 앱이 직접 전면으로 올라오는 실행 경로와 단축키를 피한다. 입력이 실패하면 전면 모드로 재시도하지 않고 확인하지 못한 항목을 기록한다.

`sh scripts/qa-ui.sh`는 CI와 같은 필수 UI 시나리오 18개를 실행한다. 목록 개수와 중복을 확인한 뒤 각 이름에 대응하는 테스트가 실제로 통과했는지 검사한다. 이름 변경, 무시된 테스트, 0건 실행도 실패다. 시나리오를 추가할 때는 목록과 필수 개수를 함께 검토한다.

### 릴리스 사전 검사

```sh
rustup component add clippy
sh scripts/qa-release.sh
```

PR과 수동 공증 워크플로 모두 같은 명령을 사용한다. 포맷·전체 테스트·필수 UI 검사·시각 비교·비용 판정기·Clippy 중 하나라도 실패하면 다음 단계로 진행하지 않는다.

`sh scripts/qa-visual.sh`는 대시보드와 6개 자원 화면, 과거 기록, 설정, 미니 창의 [2배율 기준 이미지](../src/dashboard/visual_regression) 42장을 각각 한 번씩 비교한다. 같은 고정 입력으로 밝은 테마와 어두운 테마를 렌더링한다. 대시보드는 1100×720과 720×600, 18코어는 1100×900에서 확인한다. 세부 화면은 아래쪽 프로세스 목록까지 보이도록 높이를 늘린다. Metal 장치가 필요하다.

이미지 크기가 다르거나 RGBA 중 한 채널이라도 6을 초과해 달라진 픽셀이 이미지당 48개를 넘으면 실패한다. 누락·중복도 실패다. 검사 중에는 기준 파일을 읽기만 한다. 의도한 변경은 해당 화면의 이전·이후 결과를 검토한 뒤에만 기준에 반영한다.

새 기준 후보는 `cargo test --locked --test headless -- --fixed-metrics`로 생성한다. 이 명령도 `target/headless-qa/` 아래에 별도 폴더를 만들므로 검토한 PNG만 기준 디렉터리로 복사한다.

`cargo test --locked diagnosis_`로 앱 선택과 기록 이동·만료, 설정, 상주 동작을 따로 검사한다. `cargo test --locked diagnosis_retention_bound`는 앱이 교체되는 10Hz 입력에서 15분 보존 한도를 검사한다. 저장소 충돌과 표본 지연을 함께 재현하려면 `cargo test --locked --bin mactivity -- live::freshness_tests:: preferences::diagnosis::tests::instance::`를 사용한다. 병렬 워크트리마다 `CARGO_TARGET_DIR`을 분리하고 실제로 실행된 테스트 이름을 확인한다.

`qa-visual.sh`의 기준 이미지에는 글리프가 없다. 한글은 위의 `headless` 테스트 출력으로 확인한다. 실제 로그인 항목 등록과 알림 권한 변경은 가상 권한 검사에 포함되지 않는다.

`sh scripts/qa-performance.sh`는 다른 테스트와 분리해 65개 앱, 195개 프로세스의 0.1초 표본을 45분 분량으로 생성한다. 15분마다 최근 9,001개 시점과 측정값을 대조한다. 표본 변환 시간의 95백분위는 3ms, 개별 앱의 60초 추이 조회 중앙값은 4ms, 보존 데이터는 128MiB가 상한이다. 30분과 45분을 비교해 지연이 두 배를 넘거나 보존 용량이 1MiB 넘게 늘어도 실패한다. 이 용량은 기록 데이터 버퍼 기준이며 실행 중인 앱 전체의 RSS와 다르다.

## 선택: 실기기 어댑터 검사

각 명령은 해당 검사를 명시적으로 실행한다. 테스트 결과에서 각각 `1 passed`를 확인한다. 별도 바이너리 테스트에서 0개가 일치하는 것은 정상이다. 이 검사는 실제 기기 상태를 읽으므로 기본 테스트와 구분한다.

```sh
cargo test --locked system::live_probe -- --ignored --nocapture
cargo test --locked apps::live_probe -- --ignored --nocapture
cargo test --locked power::live_probe -- --ignored --nocapture
cargo test --locked --bin mactivity -- --ignored --exact live::health_tests::live_health_probe --nocapture
pmset -g batt
```

- 시스템 검사는 CPU, 메모리, GPU, 저장 공간, 네트워크와 선택 센서 상태를 출력한다. 다섯 표본에서 선택 센서를 꺼짐, 꺼짐, 켜짐, 켜짐, 꺼짐 순서로 확인하고 수집 워커를 종료한다. 저장 공간은 `df`와 비교한다.
- 앱 검사는 실행 중인 프로세스를 열거하고 이름이나 경로 대신 고유 인스턴스와 소속별 개수를 출력한다. 접근할 수 없거나 확인되지 않은 항목을 임의의 앱에 귀속하지 않는다.
- 전력 검사는 선택 센서를 꺼짐, 켜짐, 꺼짐 순서로 확인한다. `pmset -g batt`는 공급원, 잔량, 충전 상태를 대조할 뿐 전력계가 아니다. 어댑터 정격, Mac 쪽 DC 입력, 배터리 충방전은 서로 다른 값이며 정격이나 입력을 전체 Mac 소비 전력으로 취급하지 않는다.
- `live_health_probe`는 고급 센서를 끈 실제 수집 경로에서 첫 표본과 다음 표본을 비교한다. 수집 세션에 복귀 신호를 보내 계산 기준이 초기화되는지와 종료 후 전달이 멈추는지를 검사한다. Mac 자체를 잠자기 상태로 바꾸지는 않는다.

두 선택 센서 검사는 실행 중 비공개 센서 접근을 시도한다. 기기와 OS에 따라 값이 꺼짐, 미지원, 미확인 또는 접근 거부로 나올 수 있으며 이를 0으로 바꾸면 안 된다. 온도, 현재 클럭과 전체 Mac 소비 전력이 읽힌다고 보장하지 않는다. 출력에는 기기 모델과 시스템 정보가 포함될 수 있으므로 공유 전에 확인한다. 권한 변경이나 `sudo` 없이 실행하고 실패하면 결과를 그대로 확인한다. 기기별 전력 측정 범위는 [전력 지원표](power-support.md)에 있다.

## 창과 키보드 수동 확인

아래 명령은 실제 앱 창을 활성화한다. 직접 실행해 볼 때만 사용한다. 에이전트는 [화면을 띄우지 않는 QA](#화면을-띄우지-않는-qa)를 따른다.

일반 실행:

```sh
cargo run --locked
```

대시보드가 열리고 첫 표본을 기다린다. 표본이 도착하면 측정 가능한 값이 표시된다. CPU·RAM 카드를 선택해 앱과 프로세스를 살펴본다. GPU는 Mac 전체 사용률을, 네트워크는 연결별 전송량을 보여 주며 실제 수집 경로에서는 앱별 GPU·네트워크 사용량을 지원하지 않는다. `Command-1`부터 `Command-7`까지로 화면을 전환한다. 표본이 있을 때 CPU·RAM 화면에서 `Command-F`로 앱, 프로세스 또는 PID를 검색할 수 있다.

`Command-,` 또는 Mactivity 메뉴의 `설정…`에서 갱신 간격을 0.1·0.3·0.5·1·2·5·10초 중 선택한다. 처음 실행하거나 저장값을 읽을 수 없으면 1초를 사용한다. 마지막 선택은 `~/Library/Application Support/Mactivity/interval-ms`에 밀리초로 저장된다. 포커스나 최소화 상태는 선택한 목표 간격을 바꾸지 않는다. 설정의 목표값은 실제 수집 시작·완료 간격을 보장하지 않으며, 속도 계산에는 각 원천의 실제 관측 구간을 사용한다.

**온도·전력 추가 측정**은 기본적으로 꺼져 있고 앱을 종료하면 꺼진다. CPU·GPU 화면의 **온도·전력 측정 켜기**로 바로 켤 수 있다. 배터리 화면의 **설정에서 추가 측정 켜기…**로 설정을 열 수도 있다. 켜더라도 기기와 OS에 따라 온도, 현재 클럭, 배터리 충·방전 또는 DC 입력 값을 읽지 못할 수 있다. 공급원과 배터리 잔량 등 기본 전원 상태는 추가 측정과 별도로 수집한다.

기본 상태에서는 대시보드를 닫으면 종료한다. **메뉴 막대에 표시**를 켜고 메뉴 항목이 정상 설치되면 모든 창을 닫아도 수집이 이어진다. 메뉴에서 대시보드를 다시 열거나 `⌘⇧M`으로 미니 창을 전환한다. `⌘Q` 또는 **Mactivity 종료**는 상주 상태에서도 수집을 끝낸다.

CPU·RAM의 실시간 그래프는 최근 60초를 보여 준다. **15분 기록 보기**나 **60초 기록 보기**로 과거 사용량을 연 뒤 **60초**·**15분**으로 범위를 바꾸고, **최고점**으로 그 범위의 최고 사용량 시점을 고른다. **마지막 시점**은 선택한 범위의 끝으로, **실시간으로 돌아가기**나 `Esc`는 실시간 화면으로 돌아간다. 상세 기록은 현재 수집 세션의 최근 15분만 메모리에 남는다.

설정의 **높은 사용량 기록 저장**은 이후 CPU 사용률이나 메모리 압력이 30초 이상 높게 유지된 사건의 요약을 이 Mac에만 최대 24시간 저장한다. CPU·RAM 화면의 **높은 사용량 기록**에서 확인하며, 상세 기록이 남아 있을 때만 **당시 사용량 보기**로 이동할 수 있다. 저장을 끄면 저장된 기록이 삭제된다. **저장된 기록 삭제…**는 확인창을 열고 **삭제**를 눌러야 지운다. **취소**나 `Esc`로 닫으면 유지되며, 어느 삭제 경로도 실시간 그래프는 지우지 않는다. **사용량이 계속 높을 때 알림**, **로그인 시 열기**와 기록 저장은 서로 독립적이다.

디버그 전용 Kit fixture:

```sh
cargo run --locked -- --qa-fixture kit-shell
```

예시 앱 `노트`와 `캔버스`가 있는 창이 열린다. 아래 화살표로 `캔버스`를 선택하면 오른쪽 상세도 바뀐다. `Return`은 상세에 포커스를 옮기고, `Escape`는 목록으로 돌려준다. 위 화살표로 `노트`를 다시 선택한 뒤 일반 실행과 같은 방법으로 종료한다. 이 데이터는 실측값이 아니다.

다음은 디버그 전용 Dashboard fixture다. `cpu40`은 예시 앱과 자원 표본, `missing-power`는 전력 결측, `power-transitions`는 표본마다 자동으로 바뀌는 전력 상태를 보여 준다. 셋 중 하나를 실행한다.

```sh
cargo run --locked -- --qa-fixture cpu40
cargo run --locked -- --qa-fixture missing-power
cargo run --locked -- --qa-fixture power-transitions
```

이 세 fixture에서는 `Command-Option-N` 또는 QA 메뉴의 `다음 표본 제어`로 다음 시나리오를 선택한다. `Command-Option-0` 또는 `기본 표본으로`는 기본 시나리오를 선택한다. 값은 실측이 아니다. 위에서 설명한 `kit-shell`에는 이 표본 제어가 없다.

Network의 기본 물리 경로 전환은 `cpu40`의 마지막 시나리오 `NetworkRouteChanged`에서 확인한다. `fixture-en0`에서 `fixture-en1`로 바뀌며, 기본 표본으로 돌아가면 반대 방향 전환을 확인할 수 있다.

직접 창의 입력 동작을 확인할 때는 다음 순서를 따른다. `cpu40`에서 **QA → 지속 부하 예시**를 실행하고 `⌘2`로 이동한다. **최고점 90%**를 누르면 그때의 `Editor`가 32%로 표시된다. `Esc`로 돌아온 뒤 **15분 기록 보기 → 최고점 90%**에서도 같은 시점을 연다. 과거 사용량의 시작·끝 시각과 선택 시각이 보이고, **실시간으로 돌아가기**가 동작하는지 확인한다. `⌘4`로 RAM의 압력·사용량을 확인하고, `⌘⇧M`으로 미니 창을 연다. 저장된 기록이 있으면 설정의 **저장된 기록 삭제…**에서 **취소**·`Esc`로 기록을 유지하는지, 다시 열어 **삭제**를 눌렀을 때 기록만 지워지고 실시간 그래프는 남는지 확인한다. `cpu40`의 알림과 로그인 항목은 모의 동작이다. 실제 OS 권한과 업데이트 설치는 별도 배포 검증 대상이다.

## 릴리스 빌드 확인

```sh
cargo build --release --locked --target aarch64-apple-darwin
sh packaging/macos/build-app.sh
lipo -archs "${CARGO_TARGET_DIR:-target}/aarch64-apple-darwin/release/Mactivity.app/Contents/MacOS/mactivity"
cargo test --locked --offline --test bundle -- --ignored
```

`lipo` 결과는 `arm64`다. `CARGO_TARGET_DIR`을 지정했다면 그 위치의 산출물을 확인한다. 릴리스 실행 파일은 디버그 전용 `--qa-fixture` 인자를 받지 않는다.

### 로컬 앱 번들과 실기기 검증

조립한 앱은 `${CARGO_TARGET_DIR:-target}/aarch64-apple-darwin/release/Mactivity.app`에 있다. [배포 안내](distribution.md)는 로컬 조립과 외부 배포 준비를 구분한다. 번들 실행 파일을 격리된 `HOME`으로 직접 실행하는 검사는 내려받은 설치판의 Finder 첫 실행 검사와 별개다.

### 실제 앱 비용 검사

```sh
sh scripts/test-cost.sh
bash scripts/qa-cost.sh default
bash scripts/qa-cost.sh soak
```

첫 명령은 가상 측정열로 판정기를 검사한다. 나머지 두 명령은 위에서 빌드한 **실제 릴리스 창을 연다**. 각각 임시 `HOME`을 사용하고 측정이 끝나면 실행한 프로세스만 종료한다. 창을 그대로 두고 같은 Mac, 비슷한 작업 부하에서 변경 전후를 비교한다. 정상 종료 동작은 이 측정과 별개로 검사한다.

시작 후 10초를 제외하고 5초마다 `ps`로 단일 논리 코어 기준 CPU와 RSS를 읽는다. 순간 CPU 평균과 누적 CPU 시간에서 계산한 평균을 모두 검사한다. `MACTIVITY_QA_APP_SAMPLES=1`은 현재 세션이 받아들인 앱 표본의 누적 횟수와 전달 간격만 출력한다. 앱 이름이나 PID는 기록하지 않는다. 측정 중 표본 사이에 5초를 넘는 공백이 있거나 5초마다 횟수가 증가하지 않으면 실패한다. 종료 직전의 공백도 판정하기 위해 측정 종료 후 첫 표본까지 확인하되 이 표본은 집계에서 뺀다. 전체 표본 수는 설정한 주기로 기대하는 횟수의 80~110% 범위에 들어야 한다.

| 검사 | 갱신 설정 | 측정 구간 | 평균 CPU 상한 | 최대 RSS 상한 |
| --- | --- | --- | --- | --- |
| `default` | 1초 | 1분 | 20% | 320 MiB |
| `soak` | 0.1초 | 20분 | 55% | 512 MiB |

`soak`에서는 15~16분과 19~20분의 각 1분 평균 RSS를 비교한다. 32 MiB보다 더 늘면 실패한다. 누락된 표본, 시간 간격 오류와 중도 종료도 실패다.

제품의 앱별 GPU 실행 시간과 네트워크 수신·송신은 고정 입력의 계산과 미지원 처리를 검증했다. 별도 실기기 조사에서 Instruments로 Mactivity 프로세스의 GPU 실행 시간을 관측했고, 소유한 로컬 루프백 테스트 프로세스의 송수신 누적 바이트를 독립적으로 대조했다. 이 결과는 임의 앱을 대상으로 지속적으로 값을 읽는 제품 경로를 입증하지 않는다. 제품에서는 두 지표 모두 미지원이며, 장치 GPU %나 인터페이스 바이트로 대체하지 않는다.

로컬 테스트와 실기기 검사는 호스팅 CI 통과나 다른 Mac의 센서 지원을 뜻하지 않는다. 저장소에서 작업할 때는 [AGENTS.md](../AGENTS.md)에서 시작한다.
