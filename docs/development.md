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

실기기 센서를 읽지 않는 결정론 테스트와 화면을 띄우지 않는 Kit 테스트를 실행한다. P1–P3 로컬 검증에서는 기본 테스트 182개가 통과했다. 실기기 프로브 4개와 번들 검사 7개는 기본 실행에 포함되지 않는다. 현재 체크아웃의 테스트 수는 달라질 수 있다. 관리자 권한이나 별도 센서 도구는 필요하지 않다.

포맷 확인은 `cargo fmt --check`로 할 수 있다.

## 선택: 실기기 어댑터 검사

각 명령은 해당 검사를 명시적으로 실행한다. 테스트 결과에서 각각 `1 passed`를 확인한다. 별도 바이너리 테스트에서 0개가 일치하는 것은 정상이다. 이 검사는 실제 기기 상태를 읽으므로 기본 테스트와 구분한다.

```sh
cargo test --locked system::live_probe -- --ignored --nocapture
cargo test --locked apps::live_probe -- --ignored --nocapture
cargo test --locked power::live_probe -- --ignored --nocapture
pmset -g batt
```

- 시스템 검사는 CPU, 메모리, GPU, 저장 공간, 네트워크와 선택 센서 상태를 출력한다. 네 번의 표본에서 선택 센서를 꺼짐, 꺼짐, 켜짐, 켜짐 순서로 확인하고 수집 워커를 종료한다. 저장 공간은 `df`와 비교한다.
- 앱 검사는 실행 중인 프로세스를 열거하고 이름이나 경로 대신 고유 인스턴스와 소속별 개수를 출력한다. 접근할 수 없거나 확인되지 않은 항목을 임의의 앱에 귀속하지 않는다.
- 전력 검사는 선택 센서를 꺼짐, 켜짐, 꺼짐 순서로 확인한다. `pmset -g batt`는 공급원, 잔량, 충전 상태를 대조할 뿐 전력계가 아니다. 어댑터 정격, Mac 쪽 DC 입력, 배터리 충방전은 서로 다른 값이며 정격이나 입력을 전체 Mac 소비 전력으로 취급하지 않는다.

두 선택 센서 검사는 실행 중 비공개 센서 접근을 시도한다. 기기와 OS에 따라 값이 꺼짐, 미지원, 미확인 또는 접근 거부로 나올 수 있으며 이를 0으로 바꾸면 안 된다. 온도, 현재 클럭과 전체 Mac 소비 전력이 읽힌다고 보장하지 않는다. 출력에는 기기 모델과 시스템 정보가 포함될 수 있으므로 공유 전에 확인한다. 권한 변경이나 `sudo` 없이 실행하고 실패하면 결과를 그대로 확인한다. 기기별 전력 측정 범위는 [전력 지원표](power-support.md)에 있다.

## 창과 키보드 확인

일반 실행:

```sh
cargo run --locked
```

Dashboard가 열리고 첫 표본을 기다린다. 표본이 도착하면 측정 가능한 값이 표시된다. CPU, GPU, RAM 카드를 선택해 앱과 프로세스를 살펴볼 수 있다. `Command-1`부터 `Command-7`까지로 화면을 전환한다. 표본이 있을 때 CPU, GPU, RAM 화면에서 `Command-F`로 앱, 프로세스 또는 PID를 검색할 수 있다.

`Command-,` 또는 Mactivity 메뉴의 `설정…`에서 갱신 간격을 0.1·0.3·0.5·1·2·5·10초 중 선택한다. 처음 실행하거나 저장값을 읽을 수 없으면 1초를 사용한다. 마지막 선택은 `~/Library/Application Support/Mactivity/interval-ms`에 밀리초로 저장된다. 포커스나 최소화 상태는 선택한 목표 간격을 바꾸지 않는다. 설정의 목표값은 실제 수집 시작·완료 간격을 보장하지 않으며, 속도 계산에는 각 원천의 실제 관측 구간을 사용한다.

`고급 센서`는 기본적으로 꺼져 있고 현재 실행에서만 적용된다. 켜더라도 기기와 OS에 따라 온도, 현재 클럭, 배터리 충·방전 또는 DC 입력 값을 읽지 못할 수 있다. 공급원과 배터리 잔량 등 기본 전원 상태는 고급 센서와 별도로 수집한다. 창을 닫거나 `Command-Q`, 앱 메뉴의 종료를 선택하면 프로그램이 끝난다. 창을 열지 않고 바로 종료하는 것이 정상 동작은 아니다.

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

## 릴리스 빌드 확인

```sh
cargo build --release --locked --target aarch64-apple-darwin
sh packaging/macos/build-app.sh
lipo -archs "${CARGO_TARGET_DIR:-target}/aarch64-apple-darwin/release/Mactivity.app/Contents/MacOS/mactivity"
cargo test --locked --offline --test bundle -- --ignored
```

`lipo` 결과는 `arm64`다. `CARGO_TARGET_DIR`을 지정했다면 그 위치의 산출물을 확인한다. 릴리스 실행 파일은 디버그 전용 `--qa-fixture` 인자를 받지 않는다.

### 로컬 앱 번들과 실기기 검증

조립한 앱은 `${CARGO_TARGET_DIR:-target}/aarch64-apple-darwin/release/Mactivity.app`에 있다. [배포 안내](distribution.md)는 로컬 조립과 외부 배포 준비를 구분한다. 2026-12-17 검증에서 로컬 arm64 앱의 메타데이터·아이콘·실행 경로 등 고정 검사 7개가 통과했고, 릴리스는 디버그 인자를 종료 코드 2로 거부했다. Finder에서 시작된 프로세스의 설정을 격리할 수 없어 Finder 열기와 재실행은 확인하지 않았다. 같은 번들의 실행 파일을 격리된 `HOME`으로 직접 실행한 결과와는 별개다.

자원 비용은 `LC_ALL=C ps -p "$PID" -o %cpu=,rss=` 기준이다. CPU는 단일 코어 기준 %, RSS는 KiB다. 0.1초 설정에서 첫 표본부터 마지막 표본까지 18분 55초를 기록했다. 시작·15분·마지막 RSS는 각각 149,920·879,840·862,976 KiB였다. 30분 시나리오는 사용자 요청으로 취소하고, 이미 수집한 약 20분 구간으로 관찰을 종료했다. 1초 전경·최소화 비용과 10초 대기 중 종료는 미검증이다. 이 기록으로 실제 수집 주기나 메모리 누수 여부를 판단할 수 없다.

제품의 앱별 GPU 실행 시간과 네트워크 수신·송신은 고정 입력의 계산과 미지원 처리를 검증했다. 별도 실기기 조사에서 Instruments로 Mactivity 프로세스의 GPU 실행 시간을 관측했고, 소유한 로컬 루프백 테스트 프로세스의 송수신 누적 바이트를 독립적으로 대조했다. 이 결과는 임의 앱을 대상으로 지속적으로 값을 읽는 제품 경로를 입증하지 않는다. 제품에서는 두 지표 모두 미지원이며, 장치 GPU %나 인터페이스 바이트로 대체하지 않는다.

로컬 테스트와 실기기 검사는 호스팅 CI 통과나 다른 Mac의 센서 지원을 뜻하지 않는다. 저장소에서 작업할 때는 [AGENTS.md](../AGENTS.md)에서 시작한다.
