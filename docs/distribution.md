# macOS 앱 번들 준비

로컬 조립, Developer ID 서명, Sparkle 업데이트 준비를 설명한다. 앱 번들을 만드는 것과 배포 파일을 게시하는 것은 별개다.

## 로컬 확인용 번들

조립 단계에서 arm64 릴리스 실행 파일과 다음 자산으로 `Mactivity.app`을 구성한다.

| 번들 경로 | 조립 입력 |
| --- | --- |
| `Contents/MacOS/mactivity` | Cargo가 빌드한 `aarch64-apple-darwin` 릴리스 실행 파일 |
| `Contents/Info.plist` | `packaging/macos/Info.plist`의 조립용 사본 |
| `Contents/Resources/Mactivity.icns` | `packaging/macos/Mactivity.iconset`에서 변환한 아이콘 |

`Info.plist`의 `CFBundleShortVersionString`에는 같은 빌드의 Cargo 패키지 버전을, `CFBundleVersion`에는 조립에 사용한 빌드 번호를 넣는다. 사본의 `@CARGO_PKG_VERSION@`과 `@BUILD_NUMBER@`를 둘 다 치환한 후 검증하고, 원본은 그대로 둔다. 생성된 ICNS만 번들에 넣으며 디버그 fixture나 저장소의 리소스 경로에 의존하지 않는다.

기본값은 `local.mactivity.Mactivity` 식별자와 로컬 확인용 ad hoc 서명이다. `MACTIVITY_CODESIGN_IDENTITY`에 키체인의 Developer ID Application 서명 식별자를 제공하면 번들 및 내장 업데이트 구성요소를 같은 인증서로 안쪽부터 서명하고 Hardened Runtime과 타임스탬프를 적용한다. 공증과 게시까지 자동으로 수행하지는 않는다.

### 배포 전 검사

`sh scripts/qa-release.sh`로 [공통 사전 검사](development.md#릴리스-사전-검사)를 실행한다. 이어서 `cargo build --release --locked --target aarch64-apple-darwin`으로 빌드한다. 다음 검사는 로컬 서명으로 실행하며, 두 번째 조립은 첫 번째 조립과 같은 출력 경로를 사용한다.

```sh
sh packaging/macos/build-app.sh
MACTIVITY_EXPECT_SPARKLE=0 cargo test --locked --offline --test bundle -- --ignored

SPARKLE_ARCHIVE=/path/to/Sparkle-2.11.0.tar.xz BUILD_NUMBER=2 sh packaging/macos/build-app.sh
MACTIVITY_EXPECT_SPARKLE=1 cargo test --locked --offline --test bundle -- --ignored
```

`2`는 예시다. 실제 배포 전에는 공개 피드의 모든 빌드 번호보다 큰 값을 사용하고, `Cargo.toml` 버전이 직전 공개 태그보다 높은지 확인한다. 일반 번들에는 업데이트 구성 요소가 없어야 한다. 업데이트 번들은 피드와 키, 서명 검증 정책, 내장 실행 파일과 브리지 함수를 확인한다. 공증 워크플로는 인증서를 사용하기 전에 업데이트 포함 번들을 먼저 검사한다.

## Sparkle 2 업데이트

기본 조립과 `cargo run`에서는 Sparkle을 사용하지 않는다. Sparkle을 넣은 릴리스 번들만 Mactivity 메뉴에 **업데이트 확인…**을 표시한다. 자동 확인은 기본 켜짐이며 확인 간격은 24시간이다. 기본값으로 업데이트를 자동 설치하지 않는다.

1. [Sparkle 공식 2.11.0 릴리스](https://github.com/sparkle-project/Sparkle/releases/tag/2.11.0)의 `Sparkle-2.11.0.tar.xz`를 준비한다. 조립기가 공식 SHA-256과 일치할 때만 압축을 푼다.
2. [번들 템플릿](../packaging/macos/Info.plist)에 들어 있는 공개키와 짝이 되는 EdDSA 개인키를 배포 Mac의 키체인에 준비한다. 키가 맞는지 Sparkle 배포 도구의 `bin/generate_keys`가 출력하는 공개키와 대조한다. **개인키는 저장소·앱 번들·CI 로그에 넣지 않는다.**
3. 기존 arm64 릴리스 빌드를 조립한다. 첫 공개판부터 `BUILD_NUMBER`는 이전에 배포한 값보다 커야 한다.

   ```sh
   SPARKLE_ARCHIVE=/path/to/Sparkle-2.11.0.tar.xz \
   MACTIVITY_CODESIGN_IDENTITY='<Developer ID Application 서명 식별자>' \
   BUILD_NUMBER='<이전보다 큰 정수>' \
   sh packaging/macos/build-app.sh
   ```

   기본 앱캐스트는 `https://github.com/jinzer0/Mactivity/releases/latest/download/appcast.xml`이다. `MACTIVITY_SPARKLE_FEED_URL`과 `MACTIVITY_SPARKLE_PUBLIC_KEY`는 별도 검증용 HTTPS 피드와 키를 사용할 때만 지정한다. 주소만으로 업데이트가 제공되지는 않는다. 공개 전에는 피드를 게시하지 않는다.
4. 서명한 번들을 공증하고 티켓을 붙인 뒤 최종 ZIP을 만든다. 이미 공개한 릴리스가 있다면 Latest의 서명된 `appcast.xml`을 최종 ZIP과 같은 디렉터리에 먼저 넣는다. [피드가 없으면 생성을 멈춘다](#latest의-appcastxml이-없을-때). 이 디렉터리에 Sparkle의 `bin/generate_appcast`를 실행해 아카이브와 피드에 서명한다. 업데이트 ZIP의 URL은 `latest`가 아니라 해당 버전의 태그를 가리키도록 `--download-url-prefix "https://github.com/jinzer0/Mactivity/releases/download/<태그>/"`를 지정한다. 기존 항목과 태그별 URL을 보존한다. 생성한 `appcast.xml`을 GitHub에서 Latest로 표시할 공개 릴리스에 첨부한다. 서명한 XML이나 ZIP을 편집하면 다시 서명해야 한다.
5. Sparkle이 들어간 이전 버전을 설치한 다른 Mac에서, 더 높은 빌드 번호의 서명·공증된 업데이트를 확인하고 설치해 본다. Sparkle이 없는 기존 `0.1.0` 설치본은 업데이트 기능을 받으려면 새 번들을 한 번 직접 설치해야 한다.

피드와 업데이트 ZIP 모두 EdDSA 서명을 검증한다. 패키지 기반 업데이트와 서명 검증 실패 시 자동으로 풀리는 예외는 사용하지 않는다.

### 첫 공개 릴리스: Apple 서명·공증은 로컬, Sparkle 서명은 Actions

1. 릴리스 버전과 빌드 번호를 확정하고 Sparkle을 포함한 `.app`을 로컬에서 조립한다. Developer ID로 서명하고 Apple 공증을 받아 티켓을 붙인다. **Sparkle 없이 만들어 둔 예전 공증 ZIP은 이 절차에 사용하지 않는다.**
2. 공증 티켓이 붙은 앱을 `ditto -c -k --sequesterRsrc --keepParent`로 `Mactivity-<버전>-mac-arm64.zip`에 담고 SHA-256을 기록한다. GitHub에 `v<버전>` 태그의 **초안 릴리스**를 만들고 그 ZIP만 첨부한다.
3. GitHub `main`에 [`Prepare Sparkle appcast`](../.github/workflows/sparkle-appcast.yml) 워크플로가 등록되어 있어야 한다. Actions에서 수동 실행하고 초안의 태그와 ZIP SHA-256을 입력한다. 워크플로는 초안의 ZIP, Apple 서명 팀과 공증 티켓, 번들의 버전·피드·공개키를 확인한다. 확인이 끝난 뒤 등록한 `SPARKLE_PRIVATE_KEY`로 ZIP과 피드에 Sparkle 서명을 만든다.
4. Actions 결과물 `sparkle-appcast`에서 `appcast.xml`과 `SHA256SUMS`를 받는다. ZIP과 앱캐스트 파일을 대조하고 `appcast.xml`을 **같은 초안**에 첨부한다. 워크플로는 릴리스나 자산을 수정하거나 게시하지 않는다. 두 자산을 확인한 후 사람이 직접 게시하고 그 릴리스를 Latest로 지정한다.
5. 게시 후 고정된 `releases/latest/download/appcast.xml`이 공개 접근되는지 확인하고, 이전 Sparkle 적용 빌드에서 업데이트를 검사한다. 첫 릴리스 전에는 로컬로 준비한 낮은 빌드 번호의 검증용 앱을 사용한다.

이 작업을 첫 릴리스 이후에도 사용한다. 배포 ZIP 이름은 `Mactivity-<버전>-mac-arm64.zip`으로 통일한다.

### 다음 릴리스: Actions에서 Developer ID 서명과 공증

GitHub의 **Settings → Environments → `macos-release`**에 아래 환경 시크릿을 설정한다. 배포 브랜치는 `main`으로 제한한다. 인증서와 키는 로컬에서 준비하고, 원본이나 시크릿 값을 저장소·이슈·로그에 남기지 않는다.

| 시크릿 | 값 |
| --- | --- |
| `APPLE_CERTIFICATE_P12_BASE64` | 팀 `397452Z366`의 Developer ID Application 인증서와 개인키를 포함하는 암호화된 `.p12` 파일 전체의 Base64 |
| `APPLE_CERTIFICATE_PASSWORD` | `.p12` 내보내기 암호 |
| `APPLE_NOTARY_KEY_BASE64` | Apple 공증에 사용할 App Store Connect 팀 API 키 `.p8` 파일 전체의 Base64 |
| `APPLE_NOTARY_KEY_ID` | 해당 API 키 ID |
| `APPLE_NOTARY_ISSUER_ID` | 해당 팀 API 키의 Issuer ID |

`Cargo.toml` 버전을 확정한 `main`에서 **Build and notarize macOS ZIP and DMG**를 수동 실행한다. `build_number`에는 선행 0이 없는 양의 정수를 입력한다.

서명 시크릿을 전달하기 직전 별도 단계에서 인증 없이 GitHub Latest의 공개 `appcast.xml`을 받는다. `build_number`와 Cargo 버전은 각각 피드의 모든 `sparkle:version`과 `sparkle:shortVersionString`보다 커야 한다. 버전은 `X.Y.Z` 각 자리를 숫자로 비교하므로 `1.2.9` 다음에 `1.3.0`을 사용할 수 있다. 다운로드 실패, 빈 피드, 항목별 값 누락·중복·형식 오류도 서명 전에 차단한다. 저장한 공개 피드로 저장소 루트에서 같은 검사를 실행할 수 있다(서명·네트워크 불필요, Python 3.9 이상).

```sh
sh packaging/macos/check-appcast.sh /path/to/appcast.xml 2 release
```

검사를 통과하면 워크플로가 arm64 앱과 DMG를 Developer ID로 서명하고 각각 공증한다. 앱과 DMG에 공증 티켓을 붙인 뒤 최종 산출물의 서명·티켓·Gatekeeper 판정을 확인한다.

성공한 실행의 `mactivity-notarized-macos-arm64` 산출물에는 `Mactivity-<버전>-mac-arm64.zip`, `Mactivity-<버전>-mac-arm64.dmg`, `SHA256SUMS`, 공증 결과 두 개가 들어 있다. DMG는 직접 설치용이다. Finder에서 열고 `Mactivity.app`을 `Applications`로 드래그하면 된다. ZIP은 Sparkle 업데이트에 사용한다. 이 워크플로는 릴리스·태그·앱캐스트를 생성하거나 게시하지 않는다.

### 공증 도중 실행이 끊겼을 때

[공증 스크립트](../packaging/macos/notarize-release.sh)는 앱 제출용 ZIP과 DMG를 차례로 제출하고 각각 최대 25분간 결과를 기다린다. 시간 초과나 실행 취소는 Apple의 판정이 아니다. 앱만 승인됐더라도 중간 ZIP이나 DMG를 배포하지 않는다.

1. 실행 기록에서 중단된 단계와 대상을 구분한다. 제출했다면 확인 가능한 제출 ID로 권한 있는 배포 담당자가 해당 결과와 로그를 확인한다. 제출 여부나 결과가 불분명하거나 응답을 해석할 수 없으면 재제출·게시를 멈춘다. 인증서·키·암호를 로그나 이슈에 복사하지 않는다.
2. 제출 전 중단이 확인됐거나 제출의 최종 판정을 확인했다면 실패 원인을 해결한다. 검증된 최종 산출물이 없으면 현재 Latest 기준으로 버전과 빌드를 다시 검사하고 [공증 워크플로](../.github/workflows/macos-notarize.yml)를 처음부터 실행한다. 기존 제출 ID로 이어가는 입력은 없다.
3. 같은 성공 실행의 `notarization.json`과 `dmg-notarization.json`이 모두 `Accepted`이고 최종 ZIP·DMG가 `SHA256SUMS`와 일치해야 초안에 사용한다. 서로 다른 실행의 파일을 섞지 않는다.

### 다음 릴리스의 앱캐스트 갱신

새 버전의 GitHub 초안에 ZIP과 DMG를 첨부한 뒤 **Prepare Sparkle appcast**를 초안 태그와 ZIP SHA-256으로 수동 실행한다. `repair_latest`는 끈 채 실행한다. 워크플로는 최신 공개 앱캐스트를 기반으로 기존 항목과 다운로드 주소를 보존하고, 더 높은 빌드 번호의 새 항목을 추가한다. 생성된 `appcast.xml`을 초안에 첨부한 뒤 검토하고 게시한다. Sparkle은 DMG가 아니라 ZIP을 업데이트에 사용한다.

`repair_latest`는 **기존 피드가 있을 때만** 현재 Latest의 태그와 변경하지 않은 ZIP의 SHA-256으로 그 항목을 다시 생성한다. [워크플로](../.github/workflows/sparkle-appcast.yml)는 이 모드에서도 Latest의 `appcast.xml`을 내려받는다. [생성 스크립트](../packaging/macos/prepare-appcast.sh)는 ZIP 속 앱의 빌드 번호가 기존 피드에 정확히 한 번 있어야 진행한다. 결과는 검토용이며 자동 게시되지 않는다.

### Latest의 appcast.xml이 없을 때

1. 배포를 멈추고 현재 Latest의 태그와 첨부 자산을 확인한다. 다운로드 실패만으로 자산 누락을 단정하지 않는다. 새 피드를 시작하거나 기존 항목·자산을 삭제하지 않는다. `repair_latest`도 누락된 피드를 복원하지 못한다.
2. 해당 태그를 게시할 때 서명을 검증해 보관한 **최종 `appcast.xml` 원본**을 찾는다. 당시 `sparkle-appcast`의 신뢰할 수 있는 `SHA256SUMS`로 XML과 기존 ZIP을 대조하고, 빌드 이력과 태그별 ZIP 주소를 확인한다. [사전 검사](../packaging/macos/check-appcast.sh)는 EdDSA 서명을 검증하지 않는다. 보관본이나 검증 근거가 없거나 XML이 손상됐거나 값이 맞지 않으면 중단한다.
3. 누락이 확인되고 복원이 승인된 경우에만 **같은 Latest 릴리스**에 원본을 한 바이트도 바꾸지 않고 `appcast.xml`로 다시 첨부한다. 재서명이나 개인키가 필요 없다. 공개 `releases/latest/download/appcast.xml`을 다시 받아 원본과 바이트 단위로 일치할 때만 다음 배포의 사전 검사를 다시 실행한다.

## 외부 전달 전 점검

외부 배포가 승인된 별도 작업에서만 진행한다. 현재 단계에서는 인증서를 사용하지 않고, Apple에 제출하거나 배포 파일을 만들지 않는다.

1. 배포자가 관리할 고유하고 안정적인 번들 식별자, 사용자 표시 버전, 증가하는 빌드 번호를 확정한다. 릴리스 실행 파일·아이콘·메타데이터가 모두 최종 번들에 들어 있는지 확인한다.
2. 승인된 팀의 `Developer ID Application`으로 최종 앱을 서명한다. 중첩 실행 코드가 있다면 먼저 각각 서명한다. Hardened Runtime과 보안 타임스탬프를 적용하고, 디버그용 `get-task-allow`가 활성화되어 있지 않은지 확인한다. 서명 후에는 번들 내용이나 메타데이터를 바꾸지 않는다.
3. 서명된 산출물을 Apple 공증 서비스에 제출하고 `Accepted` 결과와 공증 로그를 확인한다. ZIP으로 제출했다면 ZIP 자체가 아니라 앱에 티켓을 붙이고(staple), 티켓을 검증한 앱으로 전달할 ZIP을 다시 만든다.
4. 최종 전달본의 서명, 공증 티켓, Gatekeeper 판정을 확인한다. 깨끗한 대상 Mac에서 실제 다운로드·압축 해제·Finder 첫 실행을 검증한다. Gatekeeper나 격리 속성을 해제해서 얻은 실행은 합격으로 보지 않는다.

**최소 macOS 확인:** [조립기](../packaging/macos/build-app.sh)는 Sparkle 포함 번들의 `LSMinimumSystemVersion`에 앱 실행 파일과 Sparkle의 arm64 `minos` 중 높은 값을 넣는다. 이 선언이나 CI 실행 환경만으로는 지원을 입증할 수 없다. 최소 지원 버전으로 안내하려면 해당 macOS를 실행하는 Apple Silicon Mac에서 최종 DMG 설치·Finder 첫 실행·첫 표본 표시와 이전 Sparkle 빌드에서의 ZIP 업데이트·재실행을 확인한다. OS 버전, 앱 버전·빌드와 각 결과를 기록하고 실행하지 못한 항목은 미검증으로 남긴다.

Apple 공식 문서: [Notarizing macOS software before distribution](https://developer.apple.com/documentation/security/notarizing-macos-software-before-distribution), [Customizing the notarization workflow](https://developer.apple.com/documentation/security/customizing-the-notarization-workflow).
