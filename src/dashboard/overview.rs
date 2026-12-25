use super::{
    DashboardView,
    core_motion::fraction,
    insight::{cpu_duration, discharge_comparison, measured_fact, measured_value, pressure_text},
    power_flow::diagram,
    resource_tab, tab_name,
    visual::{
        Metrics, TraceUnit, compact_fact, fact, heading, hint, missing, number, quantity,
        reading_provenance, recovered, ring, scalar, section, system, trace, window_text,
        with_reason,
    },
};
use crate::dashboard_model::{
    DashboardSample, PowerPresentation, Resource, RingBand, RingPresentation, Tab, TrendKey,
    current_value,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    Icon,
    button::{Button, ButtonVariants},
    h_flex, v_flex,
};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use mactivity::{
    metrics::{Missing, Observation, PowerPoint, Reading, Unit},
    power::{Charge, Flow, SensorAccess},
    system::{SensorScope, decimal_gigabytes},
};

const RESOURCE_TRACE_HEIGHT: Rems = Rems(2.8125);
const POWER_TRACE_HEIGHT: Rems = Rems(4.);
const CORE_MIN_WIDTH: Rems = Rems(1.65);
const POWER_CHANNELS: [PowerPoint; 3] = [
    PowerPoint::BatteryFlow,
    PowerPoint::MacInputDc,
    PowerPoint::WholeMacConsumption,
];

impl DashboardView {
    pub(super) fn overview(
        &self,
        sample: Option<&DashboardSample>,
        narrow: bool,
        m: Metrics,
        cx: &mut Context<Self>,
    ) -> Div {
        let legend = h_flex()
            .gap_x_3()
            .gap_y_1()
            .flex_wrap()
            .child(hint(m, "링 사용률").font_weight(FontWeight::SEMIBOLD))
            .children(
                [
                    (RingBand::Normal, "60% 미만"),
                    (RingBand::Caution, "60% 이상 · 85% 미만"),
                    (RingBand::High, "85% 이상"),
                    (RingBand::Unavailable, "— 미측정"),
                ]
                .into_iter()
                .map(|(band, label)| {
                    h_flex()
                        .gap_1()
                        .child(div().size_2().rounded_full().bg(m.band(band)))
                        .child(hint(m, label))
                }),
            )
            .child(hint(m, "메모리 압력이나 장애를 뜻하지 않습니다."));
        let (inline_legend, below_legend) = if narrow {
            (None, Some(legend))
        } else {
            (Some(legend), None)
        };
        let cards = div()
            .flex()
            .min_w_0()
            .items_stretch()
            .when(narrow, |d| d.flex_col())
            .children(Resource::ALL.into_iter().enumerate().map(|(i, resource)| {
                let tab = resource_tab(resource);
                let name = tab_name(tab);
                let open = Button::new(format!("overview-{name}"))
                    .ghost()
                    .w_full()
                    .h_auto()
                    .p_0()
                    .accessibility_label(format!("{name} 상세 열기"))
                    .child(resource_card(sample, resource, true, m))
                    .on_click(cx.listener(move |this, _, win, cx| this.switch_to(tab, win, cx)));
                div()
                    .flex_1()
                    .min_w_0()
                    .when(i > 0 && !narrow, |d| d.border_l_1().border_color(m.border))
                    .when(i > 0 && narrow, |d| d.border_t_1().border_color(m.border))
                    .child(open)
            }));
        let power = sample.and_then(DashboardSample::power);
        let direction = flow_description(power.map_or(Flow::Unknown, PowerPresentation::flow));
        let directions_note = format!("{direction} · 각 전력은 측정 지점이 다릅니다.");
        v_flex()
            .gap_2()
            .when(!m.compact, |d| d.gap_2p5())
            .child(
                v_flex()
                    .gap_1()
                    .child(
                        h_flex()
                            .justify_between()
                            .gap_2()
                            .child(heading("시스템 사용량").flex_shrink_0())
                            .children(inline_legend)
                            .child(hint(m, "최근 60초 · 0–100%").flex_shrink_0()),
                    )
                    .child(self.leader_strip(sample, m, cx))
                    .children(below_legend),
            )
            .child(
                div()
                    .pt(if m.compact { rems(0.25) } else { rems(0.875) })
                    .border_t_1()
                    .border_color(m.border)
                    .child(cards),
            )
            .child(self.cores(sample, m, cx))
            .child(
                section(m, "전력 흐름").child(
                    Button::new("overview-power")
                        .ghost()
                        .h_auto()
                        .w_full()
                        .p_0()
                        .accessibility_label(format!(
                            "Battery 상세 열기 · {}",
                            power_summary(power)
                        ))
                        .child(power_overview(power, m, self.allows_motion(cx)))
                        .on_click(
                            cx.listener(|this, _, win, cx| this.switch_to(Tab::Battery, win, cx)),
                        ),
                ),
            )
            .child(
                hint(m, directions_note.clone())
                    .id("power-overview-direction")
                    .role(Role::Label)
                    .aria_label(directions_note)
                    .test_support(),
            )
    }
}

pub(super) fn resource_card(
    sample: Option<&DashboardSample>,
    resource: Resource,
    link: bool,
    m: Metrics,
) -> Div {
    let name = tab_name(resource_tab(resource));
    let reading = sample.map(|s| s.ring(resource));
    let value = reading.as_ref().map_or(
        Observation::Missing(Missing::Pending),
        RingPresentation::value,
    );
    let content = if link {
        v_flex()
            .gap_1()
            .child(
                h_flex().justify_between().child(heading(name)).child(
                    Icon::new(IconName::ArrowUpRight)
                        .size_4()
                        .text_color(m.muted),
                ),
            )
            .child(
                h_flex()
                    .justify_center()
                    .when(!m.compact, |d| d.py_2())
                    .child(ring(m, resource, reading.as_ref())),
            )
    } else {
        let label = match resource {
            Resource::Cpu => "기기 전체 CPU 사용률",
            Resource::Gpu => "GPU 장치 사용률",
            Resource::Ram => "물리 메모리 사용률",
        };
        let opacity = m.ring_motion(resource, reading.as_ref()).opacity;
        let text = reading
            .as_ref()
            .map_or_else(|| "—".into(), RingPresentation::text);
        let value = recovered(
            number(text.clone()).text_2xl().line_height(relative(1.15)),
            opacity,
        );
        let value = match resource {
            Resource::Cpu => value.into_any_element(),
            Resource::Gpu => {
                measured_value(value, "gpu-device-usage", label, text).into_any_element()
            }
            Resource::Ram => {
                measured_value(value, "ram-capacity-percent", label, text).into_any_element()
            }
        };
        v_flex().child(
            h_flex()
                .gap_2()
                .justify_between()
                .child(heading(label))
                .child(value),
        )
    };
    content
        .w_full()
        .min_w_0()
        .gap_1()
        .px_4()
        .py_1()
        .whitespace_normal()
        .children(sample.map(|s| {
            trace(
                m,
                s.timeline(&TrendKey::Resource(resource)),
                m.trace(resource),
                if link && !m.compact {
                    RESOURCE_TRACE_HEIGHT
                } else {
                    rems(2.)
                },
                TraceUnit::Percent,
            )
        }))
        .when(sample.is_none(), |d| {
            d.child(hint(m, "최근 60초 · 표본 없음"))
        })
        .when(
            matches!(value, Observation::Missing(_) | Observation::Partial { .. }),
            |d| d.child(hint(m, quantity(value, 0, "%"))),
        )
        .child(resource_stats(sample, resource, !link, m))
}

fn resource_stats(sample: Option<&DashboardSample>, r: Resource, verbose: bool, m: Metrics) -> Div {
    let system = system(sample);
    let body = v_flex().gap_1().pt_1().border_t_1().border_color(m.border);
    match r {
        Resource::Cpu | Resource::Gpu => {
            let body = body.children(
                (r == Resource::Cpu)
                    .then(|| cpu_duration(m, sample))
                    .flatten(),
            );
            let s = match system {
                Observation::Measured(s) | Observation::Partial { subtotal: s, .. } => s,
                Observation::Missing(reason) => {
                    return body.child(compact_fact(m, "온도 · 클럭", missing(reason)));
                }
            };
            let readings: Vec<_> = s
                .system
                .sensors
                .iter()
                .filter(|sensor| match (&sensor.scope, r) {
                    (
                        SensorScope::Cpu | SensorScope::Core(_) | SensorScope::Group(_),
                        Resource::Cpu,
                    ) => true,
                    (SensorScope::Gpu(gpu), Resource::Gpu) => *gpu == s.system.gpu.scope,
                    _ => false,
                })
                .collect();
            if !verbose
                && let Some(first) = readings.first()
                && let Observation::Missing(reason) = first.value
                && readings.iter().all(|s| s.value == first.value)
            {
                return body.child(compact_fact(m, "온도 · 클럭", missing(reason)));
            }
            body.child(sensor(&readings, Unit::Celsius, "온도", m, verbose))
                .child(sensor(&readings, Unit::Hertz, "현재 클럭", m, verbose))
        }
        Resource::Ram => {
            let used = system.map(|s| s.system.memory.used.value);
            let physical = system.map(|s| s.system.memory.physical.value);
            let get = |nested| match nested {
                Observation::Measured(value)
                | Observation::Partial {
                    subtotal: value, ..
                } => value,
                Observation::Missing(reason) => Observation::Missing(reason),
            };
            let used = decimal_gigabytes(get(used));
            let physical = decimal_gigabytes(get(physical));
            let capacity = match (used, physical) {
                (Observation::Measured(used), Observation::Measured(physical)) => {
                    format!("{used:.1} / {physical:.1} GB")
                }
                _ => format!(
                    "{} / {}",
                    quantity(used, 1, " GB"),
                    quantity(physical, 1, " GB")
                ),
            };
            let pressure = pressure_text(sample);
            if !verbose {
                return body.child(compact_fact(m, format!("메모리 압력 {pressure}"), capacity));
            }
            body.child(measured_fact(m, "memory-pressure", "메모리 압력", pressure))
                .child(fact(m, "사용 / 물리 용량", capacity))
                .child(fact(
                    m,
                    "스왑 사용",
                    quantity(
                        decimal_gigabytes(get(system.map(|s| s.system.memory.swap.value))),
                        2,
                        " GB",
                    ),
                ))
        }
    }
}

fn sensor(
    sensors: &[&Reading<f64, SensorScope>],
    unit: Unit,
    label: &'static str,
    m: Metrics,
    verbose: bool,
) -> Div {
    let row = |label: String, value| {
        if verbose {
            fact(m, label, value)
        } else {
            compact_fact(m, label, value)
        }
    };
    let readings: Vec<_> = sensors.iter().copied().filter(|s| s.unit == unit).collect();
    let any_scoped = readings.iter().any(|s| scalar(s.value).is_some());
    let body = v_flex().min_w_0();
    if readings.is_empty() {
        return body.child(row(label.into(), missing(Missing::Unsupported)));
    }
    body.children(
        readings
            .into_iter()
            .filter(|s| !(any_scoped && s.scope == SensorScope::Cpu && scalar(s.value).is_none()))
            .map(|s| {
                let scope = match &s.scope {
                    SensorScope::Cpu if !verbose => String::new(),
                    SensorScope::Gpu(_) if !verbose => String::new(),
                    SensorScope::Cpu => "CPU".into(),
                    SensorScope::Core(core) => format!("코어 {}", core.0),
                    SensorScope::Group(group) => format!("그룹 {group}"),
                    SensorScope::Gpu(id) => format!("GPU {}", id.0),
                };
                let value = match unit {
                    Unit::Hertz => quantity(s.value.map(|v| v / 1_000_000_000.), 1, " GHz"),
                    _ => quantity(s.value, 0, " °C"),
                };
                row(
                    if scope.is_empty() {
                        label.into()
                    } else {
                        format!("{label} · {scope}")
                    },
                    value,
                )
            }),
    )
}

impl DashboardView {
    pub(super) fn cores(&self, sample: Option<&DashboardSample>, m: Metrics, cx: &App) -> Div {
        let body = v_flex()
            .gap_2()
            .pt_2()
            .when(!m.compact, |d| d.pt_3().gap_3())
            .border_t_1()
            .border_color(m.border);
        let title = heading("코어별 사용률");
        let s = match system(sample) {
            Observation::Measured(s) | Observation::Partial { subtotal: s, .. } => s,
            Observation::Missing(reason) => {
                return body.child(title).child(hint(m, missing(reason)));
            }
        };
        let cores = &s.system.cpu.cores;
        if cores.is_empty() {
            return body
                .child(title)
                .child(hint(m, missing(Missing::Unavailable)));
        }
        let tiers = [
            ("P", "성능", m.trace(Resource::Cpu)),
            ("E", "효율", m.trace(Resource::Gpu)),
            ("S", "슈퍼", m.super_core),
        ];
        let legend = h_flex()
            .gap_3()
            .children(tiers.iter().filter_map(|&(code, name, color)| {
                let count = cores
                    .iter()
                    .filter(|c| c.tier.as_deref() == Some(code))
                    .count();
                (count > 0).then(|| {
                    h_flex()
                        .gap_1()
                        .child(div().size_2().rounded_full().bg(color))
                        .child(hint(m, format!("{name} {code} · {count}개")))
                })
            }));
        let mut ordinals = [0; 3];
        let now = cx.background_executor().now();
        let animate = self.allows_motion(cx);
        let mut animating = false;
        let meters = h_flex()
            .id("core-strip")
            .relative()
            .w_full()
            .overflow_x_scroll()
            .children(cores.iter().map(|core| {
                let value = core.busy.value;
                let core_id = core.busy.scope;
                let id = core_id.0;
                let (label, color) =
                    match tiers.iter().position(|t| Some(t.0) == core.tier.as_deref()) {
                        Some(index) => {
                            ordinals[index] += 1;
                            let (code, _, color) = tiers[index];
                            (format!("{code}{}", ordinals[index]), color)
                        }
                        None => (format!("#{id}"), m.muted),
                    };
                let percentage = scalar(value).map_or_else(|| "—".into(), |v| format!("{v:.0}%"));
                let description = format!("{label} · {}", quantity(value, 0, "%"));
                v_flex()
                    .flex_1()
                    .min_w(CORE_MIN_WIDTH)
                    .items_center()
                    .gap_1()
                    .child(hint(m, label))
                    .child(
                        v_flex()
                            .id(format!("core-meter-{id}"))
                            .role(Role::Group)
                            .aria_label(description)
                            .test_support()
                            .h(if m.compact { rems(3.25) } else { rems(4.5) })
                            .w(relative(0.72))
                            .max_w(rems(1.875))
                            .justify_end()
                            .overflow_hidden()
                            .rounded_sm()
                            .bg(color.opacity(0.14))
                            .children(scalar(value).map(|v| {
                                let (height, moving) = if animate {
                                    self.core_motion.at(core_id, v, now)
                                } else {
                                    (fraction(v), false)
                                };
                                animating |= moving;
                                div()
                                    .id(format!("core-fill-{id}"))
                                    .test_support()
                                    .w_full()
                                    .bg(color)
                                    .h(relative(height))
                            })),
                    )
                    .child(
                        div()
                            .text_size(rems(0.6875))
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(relative(1.2))
                            .child(percentage),
                    )
            }));
        body.child(
            h_flex()
                .justify_between()
                .gap_2()
                .child(title)
                .child(legend),
        )
        .child(meters.when(animating, |strip| {
            strip.child(
                canvas(
                    |bounds, window, _| {
                        if window.is_visible() && window.content_mask().bounds.intersects(&bounds) {
                            window.request_animation_frame();
                        }
                    },
                    |_, (), _, _| {},
                )
                .absolute()
                .size_full(),
            )
        }))
    }
}

fn battery_state(power: &PowerPresentation) -> String {
    let status = power.aligned().status.clone();
    if status.present == Observation::Measured(false) {
        return "내장 배터리 없음".into();
    }
    let charge = match status.charge {
        Observation::Measured(Charge::Charging) => "충전 중".into(),
        Observation::Measured(Charge::Full) => "완전히 충전됨".into(),
        Observation::Measured(Charge::NotCharging) => "충전하지 않음".into(),
        Observation::Measured(Charge::Discharging) => "방전 중".into(),
        Observation::Missing(r) | Observation::Partial { reason: r, .. } => missing(r),
    };
    format!("배터리 {} · {charge}", quantity(status.percent, 0, "%"))
}

fn flow_name(point: PowerPoint) -> &'static str {
    match point {
        PowerPoint::BatteryFlow => "배터리 충·방전",
        PowerPoint::MacInputDc => "어댑터 입력 · Mac 단자 DC",
        PowerPoint::WholeMacConsumption => "Mac 소비",
        PowerPoint::AdapterRating => "어댑터 정격",
    }
}

fn actual(power: &PowerPresentation, point: PowerPoint) -> String {
    match power.simultaneous(point).value {
        Observation::Partial { reason, .. } => missing(reason),
        value => with_reason(value, power.text(point)),
    }
}

fn flow_description(flow: Flow) -> &'static str {
    use Flow::*;
    match flow {
        AdapterToMacAndBattery => "어댑터 → Mac · 어댑터 → 배터리",
        AdapterAndBatteryToMac => "어댑터 → Mac · 배터리 → Mac",
        AdapterToMac => "어댑터 → Mac",
        BatteryToMac => "배터리 → Mac",
        UpsToMac => "UPS → Mac",
        Unknown => "공급 방향 확인 중",
    }
}

fn power_summary(power: Option<&PowerPresentation>) -> String {
    power.map_or_else(
        || "전원 상태 확인 중 · 현재 Mac 소비전력 —".into(),
        |p| {
            format!(
                "{} · {} · Mac 소비 {} · 어댑터 입력 {} · 배터리 충·방전 {}",
                p.supply_text(),
                flow_description(p.flow()),
                actual(p, PowerPoint::WholeMacConsumption),
                actual(p, PowerPoint::MacInputDc),
                actual(p, PowerPoint::BatteryFlow),
            )
        },
    )
}

fn power_overview(
    power: Option<&PowerPresentation>,
    m: Metrics,
    animate: bool,
) -> impl IntoElement {
    let body = v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .px_4()
        .py_2()
        .when(!m.compact, |d| d.px_5().py_4().gap_2())
        .rounded(m.radius)
        .bg(m.surface)
        .whitespace_normal()
        .id("power-flow")
        .role(Role::Group)
        .aria_label(power_summary(power))
        .test_support();
    let Some(power) = power else {
        return body
            .child(heading("현재 Mac 소비전력 · —"))
            .child(hint(m, "전원 상태 확인 중"))
            .children(POWER_CHANNELS.map(|p| fact(m, flow_name(p), missing(Missing::Pending))));
    };
    use Flow::*;
    let flow = power.flow();
    let status = power.supply_text();
    let consumption = power.text(PowerPoint::WholeMacConsumption);
    let battery_label = match flow {
        AdapterToMacAndBattery => "배터리 충전",
        BatteryToMac | AdapterAndBatteryToMac => "배터리 방전",
        _ => "배터리 충·방전",
    };
    body.child(
        h_flex()
            .justify_between()
            .items_center()
            .gap_2()
            .flex_wrap()
            .child(
                v_flex()
                    .child(hint(m, "현재 Mac 소비전력").font_weight(FontWeight::SEMIBOLD))
                    .child(
                        h_flex()
                            .gap_2()
                            .items_baseline()
                            .child(
                                div()
                                    .text_2xl()
                                    .when(!m.compact, |d| d.text_3xl())
                                    .font_weight(FontWeight::BOLD)
                                    .line_height(relative(1.1))
                                    .child(consumption)
                                    .when_some(m.power_recovery, recovered),
                            )
                            .child(hint(m, status).font_weight(FontWeight::SEMIBOLD)),
                    ),
            )
            .child(hint(m, battery_state(power))),
    )
    .child(diagram(m, flow, animate))
    .child(
        h_flex().items_start().gap_2().children(
            [
                (
                    if flow == UpsToMac {
                        "UPS 공급 · 어댑터 DC 별도"
                    } else {
                        "어댑터 입력 · DC"
                    },
                    PowerPoint::MacInputDc,
                ),
                ("Mac 소비", PowerPoint::WholeMacConsumption),
                (battery_label, PowerPoint::BatteryFlow),
            ]
            .map(|(label, point)| {
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .items_center()
                    .gap_1()
                    .child(hint(m, label).text_center())
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_center()
                            .when(scalar(power.simultaneous(point).value).is_none(), |d| {
                                d.text_sm().text_color(m.muted)
                            })
                            .child(actual(power, point)),
                    )
            }),
        ),
    )
}

pub(super) fn battery(
    sample: Option<&DashboardSample>,
    narrow: bool,
    m: Metrics,
    animate: bool,
) -> Div {
    let power = sample.and_then(DashboardSample::power);
    let snapshot = sample.zip(power);
    let gap = if sample.is_some() {
        Missing::Unavailable
    } else {
        Missing::Pending
    };
    let summary = section(m, "전원 공급과 배터리")
        .child(power_overview(power, m, animate))
        .child(fact(
            m,
            "공급 방향",
            power.map_or_else(|| missing(gap), |p| flow_description(p.flow()).into()),
        ))
        .children(snapshot.map(|(sample, power)| {
            hint(
                m,
                format!(
                    "공급원·배터리 상태 · IOPS · {}",
                    window_text(power.aligned().status.window, sample.stamp())
                ),
            )
        }));

    let charts = div()
        .flex()
        .min_w_0()
        .items_start()
        .gap_3()
        .when(narrow, |d| d.flex_col())
        .children(
            [
                (
                    PowerPoint::WholeMacConsumption,
                    "battery-consumption",
                    Resource::Ram,
                ),
                (PowerPoint::MacInputDc, "battery-dc-input", Resource::Gpu),
                (PowerPoint::BatteryFlow, "battery-flow", Resource::Cpu),
            ]
            .map(|(point, channel, color)| {
                let reading =
                    snapshot.map(|(sample, power)| (power.reading(point), sample.stamp()));
                let source = reading.map(|(reading, _)| reading.source.as_ref());
                let value = reading.map_or_else(
                    || missing(gap),
                    |(reading, stamp)| quantity(current_value(reading, stamp), 1, " W"),
                );
                v_flex()
                    .id(flow_name(point))
                    .min_w_0()
                    .when(narrow, |d| d.w_full())
                    .when(!narrow, |d| d.flex_1())
                    .gap_2()
                    .child(heading(flow_name(point)))
                    .child(
                        number(value.clone())
                            .text_lg()
                            .id(channel)
                            .role(Role::Label)
                            .aria_label(source.unwrap_or(flow_name(point)).to_owned())
                            .aria_value(value)
                            .test_support(),
                    )
                    .children(sample.map(|sample| {
                        let timeline = sample.timeline(&TrendKey::Power(point));
                        let mut earlier_sources = Vec::new();
                        for p in timeline
                            .points()
                            .iter()
                            .filter(|p| scalar(p.value()).is_some())
                        {
                            let origin = p.source();
                            if Some(origin) != source && !earlier_sources.contains(&origin) {
                                earlier_sources.push(origin);
                            }
                        }
                        let note = (!earlier_sources.is_empty()).then(|| {
                            hint(
                                m,
                                format!("이전 측정 출처 · {}", earlier_sources.join(" · ")),
                            )
                        });
                        v_flex()
                            .gap_1()
                            .child(trace(
                                m,
                                timeline,
                                m.trace(color),
                                POWER_TRACE_HEIGHT,
                                TraceUnit::Watts,
                            ))
                            .children(reading.map(|(reading, stamp)| {
                                hint(m, reading_provenance(reading, stamp))
                            }))
                            .children(note)
                    }))
            }),
        );
    let rating =
        snapshot.map(|(sample, power)| (power.reading(PowerPoint::AdapterRating), sample.stamp()));
    v_flex()
        .gap_4()
        .child(summary)
        .children(sample.and_then(|sample| discharge_comparison(m, sample)))
        .child(
            section(m, "최근 60초 · 독립 측정 채널")
                .child(hint(
                    m,
                    "각 채널은 따로 측정합니다. 배터리 전력의 양수는 충전, 음수는 방전입니다.",
                ))
                .child(charts),
        )
        .child(
            section(m, "전원 정보")
                .child(fact(
                    m,
                    "어댑터 정격 · 실측 아님",
                    rating.map_or_else(
                        || missing(gap),
                        |(reading, stamp)| quantity(current_value(reading, stamp), 0, " W"),
                    ),
                ))
                .children(
                    rating.map(|(reading, stamp)| hint(m, reading_provenance(reading, stamp))),
                )
                .children(power.map(|power| {
                    let sensors = match power.raw().sensors {
                        SensorAccess::Off => "고급 센서 꺼짐".into(),
                        SensorAccess::UnverifiedProfile => {
                            "이 모델·OS 조합의 고급 센서가 아직 검증되지 않음".into()
                        }
                        SensorAccess::Connected => "고급 센서 연결됨".into(),
                        SensorAccess::OpenFailed(r) => missing(r),
                    };
                    fact(m, "고급 센서", sensors)
                }))
                .child(hint(m, "콘센트 AC 전력은 측정하지 않습니다.")),
        )
}
