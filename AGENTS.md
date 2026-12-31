# Mactivity에서 작업하기

Mactivity는 시스템 자원 사용을 앱 단위로 이해하기 쉽게 만들려는 macOS 데스크톱 프로젝트다. Rust와 GPUI를 사용하고, 기본 개발 환경은 OMO Native다.

**어디에서 시작할까?** [제품 의도](docs/product.md)는 사용자 문제와 열린 질문을 설명한다. [README](README.md)는 환경 준비와 실행 방법을 담는다. 현재 구현은 `src/main.rs`, 의존성은 `Cargo.toml`을 본다. 저장소 루트에서 `cargo run --locked`로 네이티브 진입점을 실행하고 `cargo fmt --check`로 포맷을 확인할 수 있다.

## Intent-Driven Development

- 해결하려는 문제와 기대하는 결과를 먼저 이해한다. 제품 의도나 탐색 중 나온 예시는 계약이 아니다. 배경·선호·가설을 제약이나 확정된 결정과 혼동하기 쉬울 때만 구분해서 적는다.
- 되돌리기 쉬운 구현 결정은 직접 내린다. 제품 방향, 보안, 데이터 손실, 중요한 비용이나 외부 호환성이 걸려 있을 때는 사용자와 논의한다.
- 상세 명세나 미래 모듈을 먼저 채우기보다 현재 가치를 확인할 수 있는 작은 구현을 선호한다. 검증은 바뀐 사용자 동작과 실패 비용에 맞춘다. 문서와 코드가 다르면 코드에 문서를 억지로 맞추거나 그 반대로 하지 말고 제품 의도와 실제 제약을 확인한다.

## TEST

- Mactivity UI·시각 QA는 GPUI Headless로 진행한다. 동작은 `sh scripts/qa-ui.sh`, 픽셀 회귀는 `sh scripts/qa-visual.sh`, 한글이 포함된 화면 검토는 `cargo test --locked --test headless`를 사용한다. [검증 방법](docs/development.md#화면을-띄우지-않는-qa)을 참고한다.
- 실제 macOS 창이 꼭 필요할 때만 Cua Driver를 설치해 대상 창에 백그라운드 입력을 보낸다. 사용자의 마우스와 키보드 포커스를 유지한다. 앱을 전면으로 가져오는 실행·단축키, 데스크톱 입력, foreground 재시도를 사용하지 않는다. 백그라운드에서 확인할 수 없는 동작은 미검증으로 보고한다.
- Encode repeatable scenarios as automated tests at the lowest layer that proves the behavior. For UI flows, drive the production view with deterministic fixtures and assert observable outcomes.
- When using TDD, verify before implementing that the intended test ran and failed at the expected assertion. Zero matching tests and build failures do not count as RED. Rerun the same test after the change. In a DAG, make verified RED a prerequisite for implementation.
- Reuse the same repository tests, fixtures, and commands across implementation, integration, and independent review. Reviewers rerun them and check that the assertions prove the requirement rather than rewriting the scenario from scratch.
- Reserve manual QA for behavior the automated tests do not prove. Script repeatable on-device checks when practical, and report automated, manual, and unverified results separately.

## 무엇을 남길까?

다음 사람이 다시 알아내기 어려운 결정과 이유, 기술적 제약은 관련 코드나 문서 가까이에 남긴다. 제품에 대한 생각이 바뀌면 [제품 의도](docs/product.md)를, 개발 방법이 바뀌면 [README](README.md)를 고친다.

진행 중인 계획·상태·실행 기록은 OMO Native의 기존 기능을 활용한다. 세션을 넘어 재개하는 데 꼭 필요한 미해결 사항만 저장소에 남기고, 대화 전문이나 Git으로 알 수 있는 변경 내역은 옮기지 않는다.
