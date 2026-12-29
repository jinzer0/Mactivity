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

![M5 MacBook Pro 구성의 대시보드 예시: CPU와 메모리를 가장 많이 쓰는 앱, 10개 코어의 사용률, 전력 흐름](docs/media/dashboard.png)

## 설치

[최신 릴리스](https://github.com/jinzer0/Mactivity/releases/latest)에서 `.dmg` 다운로드

## 주요 기능

- **앱별 사용량** — 여러 프로세스를 앱별로 묶어 보여줍니다. 앱을 선택하면 각 프로세스의 사용량도 볼 수 있습니다.
- **지난 15분** — CPU나 RAM 그래프에서 **15분 → 최고점**을 누르면 당시 사용량이 높았던 앱이 보입니다.
- **미니 창과 메뉴 막대** — 작업 중에는 미니 창으로 사용량을 확인하세요. **메뉴 막대에 표시**를 켜면 창을 닫아도 측정이 이어집니다.
- **알림과 기록** — CPU 사용률이나 메모리 압력이 계속 높으면 알림을 받을 수 있습니다. **급등 요약 저장**을 켜면 이 Mac에 요약을 최대 24시간 보관합니다.
- **시스템 상태** — 코어별 CPU 사용률, GPU 사용률, 배터리와 전력, 네트워크 전송량, 디스크 사용량을 확인할 수 있습니다.

## 단축키

| 키 | 동작 |
| --- | --- |
| `⌘1`–`⌘7` | 사이드바 순서대로 화면 전환 |
| `⌘F` | CPU·GPU·RAM 화면에서 앱, 프로세스, PID 검색 |
| `←` · `→` | 그래프에서 이전·다음 시점으로 이동 |
| `Esc` | 실시간 화면으로 돌아가기 |
| `⌘⇧M` | 미니 창 열기·닫기 |
| `⌘,` | 설정 열기 |
