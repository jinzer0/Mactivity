<div align="center">
  <img src="packaging/macos/Mactivity.iconset/icon_128x128.png" alt="Mactivity 아이콘" width="96" height="96">
  <h1>Mactivity</h1>
  <p><strong>Mac이 느려졌을 때, 어떤 앱이 자원을 쓰는지 한눈에.</strong></p>
  <p>Apple Silicon Mac을 위한 네이티브 시스템 모니터. Rust와 GPUI Kit로 만들었습니다.</p>
  <p>
    <a href="#빠른-시작">빠른 시작</a> ·
    <a href="#주요-기능">주요 기능</a> ·
    <a href="#키보드-단축키">키보드 단축키</a> ·
    <a href="docs/development.md">개발과 검증</a>
  </p>
</div>

![Mactivity Dashboard의 CPU, GPU, RAM 추이, 코어별 막대, 배터리 전력 흐름](docs/media/dashboard.png)

<p align="center"><sub>Dashboard 예시 화면 · 테스트 데이터이며 현재 버전의 설정 표시와 다를 수 있습니다.</sub></p>

## 빠른 시작

Apple Silicon Mac의 네이티브 `arm64` 환경, [rustup](https://rustup.rs/), Xcode 전체 설치와 Metal Toolchain이 필요합니다. Intel과 Rosetta는 지원하지 않습니다. 설치 확인과 문제 해결은 [개발 문서](docs/development.md#준비)를 참고하세요.

### 소스에서 실행

저장소 루트에서 실행하면 Dashboard가 열립니다.

```sh
cargo run --locked --release
```

### `.app`으로 실행

```sh
cargo build --release --locked --target aarch64-apple-darwin
sh packaging/macos/build-app.sh
open "${CARGO_TARGET_DIR:-target}/aarch64-apple-darwin/release/Mactivity.app"
```

이 명령으로 만드는 번들은 이 Mac에서 확인하기 위한 로컬 빌드입니다. 외부 배포용 서명·공증과의 차이는 [배포 안내](docs/distribution.md)에 정리했습니다.

## 주요 기능

| 화면 | 확인할 수 있는 내용 |
| --- | --- |
| **Dashboard** | CPU·GPU·RAM의 최근 60초 추이, 코어별 CPU 사용률, 배터리 전력 흐름 |
| **CPU · RAM** | 앱별 사용량과 소속 프로세스, 검색, 메모리 압력과 스왑 |
| **GPU** | 장치 전체 GPU 사용률과 추이 |
| **Battery** | 전원 공급 상태와 배터리 잔량, 기기에서 확인 가능한 입력·충방전 값 |
| **Network** | 인터페이스별 수신·송신과 누적 바이트. 물리 인터페이스와 VPN을 따로 표시 |
| **Storage** | 볼륨 여유 공간, 장치 전송량, 앱별 논리 읽기·쓰기 비교 |

**갱신 간격**은 기본 1초입니다. 설정에서 `0.1 / 0.3 / 0.5 / 1 / 2 / 5 / 10초` 중 선택할 수 있습니다. 마지막 선택은 다시 실행해도 유지되며, 창의 포커스나 최소화 여부가 목표 간격을 바꾸지 않습니다.

### 측정 범위

- **앱별 GPU 실행 시간과 네트워크 사용량**은 아직 제공하지 않습니다. 장치나 인터페이스 전체 수치를 개별 앱의 수치로 표시하지 않습니다.
- 앱별 **논리 디스크 I/O**는 장치의 **물리 전송량**과 별개입니다. 일부만 확인된 합계와 미측정값은 실제 `0`과 구분합니다.
- **고급 센서**는 기본적으로 꺼져 있고 이 실행에만 적용됩니다. 지원 범위는 기기와 macOS 버전에 따라 달라집니다. [전력 측정 지원표](docs/power-support.md)를 참고하세요.

## 키보드 단축키

| 키 | 동작 |
| --- | --- |
| `⌘1`–`⌘7` | Dashboard, CPU, GPU, RAM, Battery, Network, Storage로 이동 |
| `⌘F` | CPU·GPU·RAM 화면에서 앱, 프로세스 또는 PID 검색 |
| `⌘,` | 갱신 간격 설정 열기 |
| `⌘Q` | 종료 |

## 더 읽기

- [제품 의도](docs/product.md) — 기존 모니터와 달리 앱을 기준으로 보는 이유
- [개발과 검증](docs/development.md) — 환경 준비, 테스트, 예시 데이터, 실기기 검증 범위
- [macOS 배포 안내](docs/distribution.md) — 번들 구조와 외부 배포 준비
