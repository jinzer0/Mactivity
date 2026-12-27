<div align="center">
  <a href="https://github.com/jinzer0/Mactivity/releases/latest">
    <img src="packaging/macos/Mactivity.iconset/icon_128x128.png" alt="Mactivity 아이콘" width="112" height="112">
  </a>
  <h1>Mactivity</h1>
  <p><strong>Mac이 느려졌을 때, 어떤 앱이 자원을 쓰는지 한눈에.</strong></p>
  <p>Apple Silicon Mac을 위한 앱 중심 시스템 모니터.<br>
  CPU와 메모리를 많이 쓰는 앱을 찾고, 그 앱에 속한 프로세스까지 살펴보세요.</p>
  <p>
    <a href="https://github.com/jinzer0/Mactivity/releases/latest"><strong>다운로드</strong></a> ·
    <a href="#설치">설치</a> ·
    <a href="#주요-기능">주요 기능</a> ·
    <a href="#키보드-단축키">키보드 단축키</a> ·
    <a href="#개발">개발</a>
  </p>
</div>

![Mactivity 대시보드: CPU·GPU·메모리 추이, 코어별 사용률, 배터리 전력 흐름](docs/media/dashboard.png)

<p align="center"><sub>대시보드 예시 화면 · 테스트 데이터</sub></p>

## 설치

**Apple Silicon Mac 전용입니다.** Intel Mac과 Rosetta는 지원하지 않습니다. 설치판을 사용하는 데 Rust나 Xcode가 필요하지 않습니다.

1. [최신 릴리스](https://github.com/jinzer0/Mactivity/releases/latest)의 **Assets**에서 `Mactivity-<버전>-mac-arm64.dmg`를 받습니다.
2. DMG를 열고 **Mactivity**를 **Applications** 폴더로 드래그합니다.
3. 응용 프로그램 폴더에서 **Mactivity**를 엽니다.

공개 설치판은 Developer ID로 서명하고 Apple 공증을 받았습니다. 설치 후 **Mactivity → 업데이트 확인…**에서 새 버전을 확인할 수 있습니다.

## 주요 기능

- **앱별 CPU·메모리.** 대시보드에서 상위 앱을 선택하면 소속 프로세스가 열립니다. 사용량이나 이름순으로 정렬하고, 자주 보는 앱은 고정하세요.
- **과거 사용량.** CPU·RAM 그래프에서 **15분**을 선택하고 **최고점**을 누르면 사용률이 가장 높았을 때의 상위 앱을 볼 수 있습니다. RAM에서는 당시 메모리 압력도 보입니다. **현재로**를 누르면 실시간 화면으로 돌아옵니다.
- **미니 창과 메뉴 막대.** `⌘⇧M`으로 미니 창을 열 수 있습니다. 설정에서 **메뉴 막대에 표시**를 켜면 대시보드를 닫아도 측정이 계속됩니다.
- **지속 부하 알림과 급등 요약.** CPU 사용률 85% 이상 또는 메모리 압력 위험 상태가 30초 이상 이어질 때 알림을 받을 수 있습니다. 요약 저장은 별도 설정입니다. 켜면 이후의 시각·사용량·상위 앱을 이 Mac에 최대 24시간 보관하고, 끄면 저장된 요약을 삭제합니다.
- **시스템 대시보드.** CPU·GPU·메모리의 최근 60초 추이와 코어별 CPU 사용률을 한 화면에서 봅니다. 메모리 압력과 스왑은 RAM 화면에서 확인할 수 있습니다.
- **배터리와 전력.** 전원 공급 상태, 배터리 잔량, 기기가 제공하는 충전·방전 정보를 보여줍니다.
- **네트워크와 저장 공간.** 물리 네트워크와 VPN의 송수신을 구분합니다. 볼륨 여유 공간, 장치 전송량, 앱별 논리 읽기·쓰기를 따로 확인할 수 있습니다.
- **갱신 간격.** 기본 1초이며 설정에서 0.1초부터 10초까지 선택할 수 있습니다. 마지막 선택은 앱을 다시 열어도 유지됩니다.

### 측정 범위

GPU는 장치 전체, 네트워크는 인터페이스 단위로 집계합니다. 앱별 GPU 실행 시간과 네트워크 사용량은 제공하지 않습니다. 앱별 논리 디스크 I/O와 저장 장치의 물리 전송량도 별개이며, 읽지 못한 값은 `0`으로 표시하지 않습니다. 고급 센서는 기본적으로 꺼져 있습니다. 기기별 차이는 [전력 측정 지원표](docs/power-support.md)를 참고하세요.

## 키보드 단축키

| 키 | 동작 |
| --- | --- |
| `⌘1`–`⌘7` | Dashboard, CPU, GPU, RAM, Battery, Network, Storage로 이동 |
| `⌘F` | CPU·GPU·RAM 화면에서 앱, 프로세스 또는 PID 검색 |
| `←` · `→` | 과거 그래프에서 이전·다음 시점으로 이동 |
| `Esc` | 과거 그래프에서 실시간 화면으로 복귀 |
| `⌘⇧M` | 미니 창 열기·닫기 |
| `⌘,` | 갱신 간격, 메뉴 막대, 로그인 시 열기, 알림과 기록 설정 |
| `⌘Q` | 종료 |

## 개발

Mactivity는 Rust와 GPUI Kit로 만든 네이티브 macOS 앱입니다. 소스에서 빌드하려면 Apple Silicon Mac, [rustup](https://rustup.rs/), Xcode와 Metal Toolchain이 필요합니다.

**UI 자동 검사**는 앱을 열지 않고 실행합니다.

```sh
sh scripts/qa-ui.sh
```

GPUI 테스트 창에 고정된 데이터를 넣어 대시보드, 앱 선택·정렬, 과거 조회와 현재 복귀, 전력·네트워크·저장 공간, 설정과 미니 창을 검사합니다. 실제 마우스나 키보드는 사용하지 않습니다. [검사 목록](scripts/qa-ui.sh)의 테스트가 하나라도 누락되거나 실패하면 명령도 실패합니다.

PR과 공증 전에는 `sh scripts/qa-release.sh`로 전체 테스트와 필수 UI 검사, 화면 비교, 45분 분량의 성능·메모리 검사, 포맷과 Clippy를 함께 확인합니다. [실기기 비용 검사](docs/development.md#실제-앱-비용-검사)는 실제 창을 열기 때문에 별도로 실행합니다.

화면 변경 전에는 재현할 동작과 기대 결과를 테스트에 먼저 작성합니다. 구현과 리뷰에서 같은 명령을 실행하고, 실창에서는 자동 검사로 판단할 수 없는 부분만 별도로 확인합니다.

**앱 직접 실행**

```sh
cargo run --locked --release
```

- [제품 소개](docs/product.md) — 앱을 기준으로 자원 사용을 보는 이유
- [개발과 검증](docs/development.md) — 환경 준비, 테스트, 로컬 번들 빌드
- [macOS 배포](docs/distribution.md) — Developer ID 서명, Apple 공증, Sparkle 업데이트
