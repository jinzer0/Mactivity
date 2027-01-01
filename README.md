<div align="center">
  <a href="https://github.com/jinzer0/Mactivity/releases/latest">
    <img src="packaging/macos/Mactivity.iconset/icon_128x128.png" alt="Mactivity 아이콘" width="112" height="112">
  </a>
  <h1>Mactivity</h1>
  <p><strong>앱별로 보는 Mac 시스템 모니터</strong></p>
  <p>지금 어떤 앱이 CPU와 메모리를 많이 쓰는지, Mac이 느려졌을 때 빠르게 확인하세요.</p>
  <p>
    <a href="https://github.com/jinzer0/Mactivity/releases/latest"><strong>Apple Silicon Mac용 다운로드</strong></a> ·
    <a href="#주요-기능">주요 기능</a> ·
    <a href="#단축키">단축키</a>
  </p>
</div>

![예시 데이터를 표시한 Mactivity 대시보드. 상위 앱, CPU·GPU·RAM 사용량, 코어별 사용률과 전력 흐름이 보입니다.](docs/media/dashboard.png)

예시 데이터와 macOS 글꼴로 렌더링한 화면입니다.

## 설치

Apple Silicon Mac만 지원합니다.

1. [최신 릴리스](https://github.com/jinzer0/Mactivity/releases/latest)에서 `.dmg` 파일을 내려받아 엽니다.
2. 열린 창에서 **Mactivity**를 **Applications(응용 프로그램)** 폴더로 드래그합니다.
3. 응용 프로그램 폴더에서 **Mactivity**를 엽니다.

## 주요 기능

- **앱별 CPU·RAM** — 대시보드 맨 위에서 지금 사용량이 큰 앱을 확인하세요. 앱을 선택하면 CPU 또는 RAM 상세에서 소속 프로세스의 사용량을 볼 수 있습니다.
- **지난 15분** — CPU나 RAM 화면에서 **15분 기록 보기 → 최고점**을 누르면 당시 사용량이 높았던 앱이 보입니다. **이전 시점**과 **다음 시점**으로 기록을 살펴보고, **실시간으로 돌아가기**로 현재 사용량을 봅니다. 상세 기록은 현재 측정 세션의 최근 15분 동안 남습니다.
- **미니 창과 메뉴 막대** — 작업 중에는 `⌘⇧M`으로 미니 창을 여세요. 설정에서 **메뉴 막대에 표시**를 켜면 창을 닫아도 측정이 이어집니다.
- **알림과 기록** — 설정에서 **사용량이 계속 높을 때 알림**을 켤 수 있습니다. **높은 사용량 기록 저장**을 켜면 이후 CPU 사용률이나 메모리 압력이 30초 이상 높게 유지된 사건의 요약을 이 Mac에만 최대 24시간 저장합니다. CPU·RAM 화면의 **높은 사용량 기록**에서 확인하세요. 15분 상세 기록과는 별개이며, 저장을 끄면 저장된 기록이 삭제됩니다.
- **Mac 전체 상태** — 코어별 CPU 사용률, Mac 전체 GPU 사용률, 배터리와 전력, 연결별 네트워크 전송량, 저장 공간을 확인할 수 있습니다. 앱별 GPU·네트워크 사용량은 지원하지 않습니다. 설정의 **온도·전력 추가 측정**은 앱을 종료하면 꺼지며, 기기와 macOS에 따라 표시할 수 있는 값이 다릅니다.

## 단축키

| 키 | 동작 |
| --- | --- |
| `⌘1`–`⌘7` | 사이드바 순서대로 화면 전환 |
| `⌘F` | CPU·RAM 화면에서 앱, 프로세스, PID 검색 |
| `←` · `→` | CPU·RAM 과거 기록 그래프에서 이전·다음 시점으로 이동 |
| `Esc` | 과거 기록에서 실시간 화면으로 돌아가기 |
| `⌘⇧M` | 미니 창 열기·닫기 |
| `⌘,` | 설정 열기 |

개발과 테스트 방법은 [개발자 안내](docs/development.md)와 [화면을 띄우지 않는 QA](docs/development.md#화면을-띄우지-않는-qa)를 참고하세요.
