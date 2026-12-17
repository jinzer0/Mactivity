# 전력 측정 범위

어댑터 정격은 공급 능력이지 사용량이 아니다. 배터리 단자의 충·방전, Mac 쪽 DC 입력, **배터리 충전분을 제외한** Mac 소비는 서로 다른 측정 지점이다. Mac 소비를 확인하지 못하면 Dashboard 제목도 `—`다. 입력에서 충전량을 뺀 값, 부품 소비 합계, 남는 전력 또는 콘센트 AC 전력은 보고하지 않는다.

## 실기기 지원표

2026-12-15, Apple Silicon `Mac17,8`, macOS `26.7.1` (`25G241`). 읽기 전용이며 물리 전원 연결이나 충전 설정을 바꾸지 않았다. 이때 확인된 상태는 AC 연결, 85%, 충전하지 않음이다.

| 지점 | 출처와 단위 | 해당 기기·빌드 결과 |
|---|---|---|
| 현재 공급원 | `IOPSGetProvidingPowerSourceType` | 관측: AC. UPS는 배터리나 어댑터로 바꾸지 않는다. |
| 내장 배터리 상태·잔량 | `IOPSGetPowerSourceDescription`: `Type`, `Is Present`, `Is Charging`, `Is Charged`, `100 × Current Capacity / Max Capacity` | 내장 배터리 있음, 85%, 충전하지 않음. 충전 보류의 원인이나 충전 전력을 상태 플래그에서 추정하지 않는다. |
| 어댑터 정격 | `IOPSCopyExternalPowerAdapterDetails.Watts`, W | 관측: 100 W. 별도 메타데이터이며 DC 입력 칸에 넣지 않는다. |
| 배터리 단자 | AppleSMC `B0AV` (`ui16` mV) × `B0AC` (`si16` mA) / 1,000,000 | 파생값: 12,482 mV, 0 mA → **0 W**. 양수는 충전, 음수는 방전이다. 현장에서 비영(非零) 충·방전 전환을 관찰한 것은 아니다. |
| Mac 쪽 어댑터 DC 입력 | AppleSMC `PDTR` (`flt `, W); 교차 확인 `VD0R` (V), `ID0R` (A) | 관측: 25.750 W. 별도 진단 읽기에서 충전기 입력 20.063 V × 1.284 A ≈ 25.76 W. 이 값은 벽면 AC, 협상된 전력 한도, Mac 소비가 아니다. |
| Mac 소비 | 후보 `PSTR` (`flt `); AppleSmartBattery `PowerTelemetryData.SystemLoad` | **미지원**: 수치는 읽히지만 배터리 충전분 제외 여부를 이 기기에서 검증하지 못했다. `PPBR` 역시 배터리 전류가 0일 때 약 0.89였으므로 배터리 단자값으로 쓰지 않는다. |
| 콘센트 AC | 해당 측정기 없음 | 미측정. 변환 효율을 가정하지 않는다. |

| 다른 환경 | 정책 |
|---|---|
| 다른 모델 또는 다른 OS 빌드 | 공개 IOPS 경로는 시도한다. 비공개 센서는 `UnverifiedProfile` / `Unavailable`이며 기기 자체가 미지원이라는 뜻이 아니다. 검증 대상은 센서이고 앱 실행을 막지 않는다. |
| 배터리 없는 데스크톱 | **모델 테스트만** 수행했다. 내장 배터리가 없다고 확인되면 잔량·배터리 W는 해당 없음. 독립 검증된 입력·소비는 모델에서 그대로 보존한다. 실물 데스크톱을 인증한 것이 아니다. |
| 선택 센서 꺼짐·접근 거부·키 없음 | 각각 `Disabled`, `PermissionDenied`, `Unsupported`. 원인을 알 수 없는 실패는 `Unavailable`. IOPS 상태는 계속 수집한다. |

**근거.** 설치된 Apple SDK `IOPowerSources.h` / `IOPSKeys.h`가 공개 키와 소유권·단위를 정의한다. 비공개 키는 범용 API가 아니다. Asahi Linux `drivers/power/supply/macsmc-power.c`의 `VOLTAGE_NOW` / `CURRENT_NOW` 매핑과 Linux `Documentation/ABI/testing/sysfs-class-power`의 `current_now` 부호 규약을 함께 확인했다. Asahi의 `arch/arm64/boot/dts/apple/hwmon-{common,laptop}.dtsi`는 입력 전력 및 충전기 입력 전압 채널을 식별하며, `drivers/hwmon/macsmc-hwmon.c`의 전력 단위는 W다. 다른 보드의 이름만 신뢰하지 않고, 위 기기에서 매 키의 타입·길이, 독립 전압·전류와 전원 상태를 대조했다. `PSTR`의 “Total System Power”라는 이름만으로는 충전분을 제외한다는 근거가 되지 않는다.

## Dashboard와 Battery

- 세션의 샘플러는 `PowerAdapter` 하나를 소유하며 탭을 바꿔도 다시 만들지 않는다. 앱의 `고급 센서`는 기본적으로 꺼져 있고 이 실행에만 적용된다. 켜거나 끄면 같은 워커에서 다음 표본부터 적용하며, 끄면 센서 연결을 닫는다. 실패해도 권한을 요청하지 않는다.
- `sample(tick.stamp)`의 `PowerSnapshot`을 Dashboard와 Battery가 공유한다. `status`는 고급 센서와 별도로 수집한 IOPS 상태, `sensors`는 선택 센서 접근 결과다. `flow()`는 공급 **방향**이지 전력 분할 계산이 아니다. 소비 제목에는 `consumption`만, 정격에는 `rating`만 사용한다.
- `reading(PowerPoint)`으로 `source`, `method`, `unit`, `window`, `value`를 조회한다. 점은 OS에서 읽은 시각이며 펌웨어 변환 시각이 아니다. 배터리 파생값의 구간은 두 게이지를 읽은 시작~끝이지 평균 구간이 아니다. 독립 추이는 각자의 시각에 그린다. 결측 구간은 연결하지 않는다.
- Dashboard와 Battery의 전력 흐름은 `aligned_to(window)`를 사용해 상태 시각과 일치하는 값만 나란히 표시한다. 일치하지 않는 채널은 `Stale`이 되고 원본은 유지된다. Battery의 독립 측정 채널은 원본 값을 표시한다. 두 IOPS 읽기 사이에 상태가 바뀌거나 직전 표본 대비 공급원·배터리 유무·wake 세대가 바뀌면 해당 숫자는 전환 표본에서 쓰지 않는다. 다음 안정된 읽기에서 재개한다. `NotCharging`만으로 `0 W`를 만들지 않는다.

`cargo test --locked power::`는 결정론적이다. 물리 확인은 별도로 `cargo test --locked power::live_probe -- --ignored --nocapture`를 실행한다. 이 검사는 실행 중 고급 센서를 껐다 켰다가 다시 끈다. `pmset -g batt`는 공급원·잔량·충전 상태 대조용이지 전력계가 아니다.
