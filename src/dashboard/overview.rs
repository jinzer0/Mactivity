use super::{
    DashboardView,
    core_motion::fraction,
    insight::{cpu_duration, discharge_comparison, measured_fact, measured_value, pressure_text},
    power_flow::diagram,
    resource_tab, tab_name,
    visual::{
        Metrics, TraceUnit, compact_fact, fact, heading, hint, memory_capacity, missing, number,
        percent, quantity, recovered, resource_percent, ring, scalar, section, system, trace,
        with_reason,
    },
};
use crate::dashboard_model::{
    DashboardSample, PowerPresentation, Resource, RingBand, RingPresentation, Tab, TrendKey,
    compact, current_value,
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
    power::{Charge, Flow},
    system::{SensorScope, decimal_gigabytes},
};

#[cfg(all(test, debug_assertions))]
mod tests;

const RESOURCE_TRACE_HEIGHT: Rems = Rems(2.8125);
const POWER_TRACE_HEIGHT: Rems = Rems(4.);
const CORE_MIN_WIDTH: Rems = Rems(1.65);
const POWER_CHANNELS: [PowerPoint; 3] = [
    PowerPoint::BatteryFlow,
    PowerPoint::MacInputDc,
    PowerPoint::WholeMacConsumption,
];

impl DashboardView {
    fn power_snapshot(&self) -> Result<&PowerPresentation, Missing> {
        if let Some(reason) = self.interruption {
            return Err(match reason {
                crate::live::Interruption::Delayed(_) => Missing::Stale,
                crate::live::Interruption::Stopped => Missing::Unavailable,
            });
        }
        match self.latest.as_deref() {
            None => Err(Missing::Pending),
            Some(Err(_)) => Err(Missing::Stale),
            Some(Ok(sample)) => sample.power().ok_or(Missing::Unavailable),
        }
    }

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
            );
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
        let power = self.power_snapshot();
        let direction = match power {
            Ok(p) => flow_description(p.flow()).unwrap_or("공급 방향 —"),
            Err(Missing::Pending) => "공급 방향 확인 중",
            Err(Missing::Stale) => "공급 방향 갱신 지연",
            Err(_) => "공급 방향 —",
        };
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
                    .when_some(sample, |row, sample| {
                        row.child(self.leader_strip(Some(sample), m, cx))
                    })
                    .children(below_legend),
            )
            .child(
                div()
                    .pt(if m.compact { rems(0.25) } else { rems(0.875) })
                    .border_t_1()
                    .border_color(m.border)
                    .child(cards),
            )
            .when_some(sample, |body, sample| {
                body.child(self.cores(Some(sample), m, cx))
            })
            .child(
                section(m, "전력 흐름").child(
                    Button::new("overview-power")
                        .ghost()
                        .h_auto()
                        .w_full()
                        .p_0()
                        .accessibility_label(format!(
                            "{} 상세 열기 · {}",
                            tab_name(Tab::Battery),
                            power_summary(power),
                        ))
                        .child(power_overview(power, m, self.allows_motion(cx)))
                        .on_click(
                            cx.listener(|this, _, win, cx| this.switch_to(Tab::Battery, win, cx)),
                        ),
                ),
            )
            .child(
                hint(m, direction)
                    .id("power-overview-direction")
                    .role(Role::Label)
                    .aria_label(direction)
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
    let (label, value, text) = resource_percent(
        resource,
        reading.as_ref().map_or(
            Observation::Missing(Missing::Pending),
            RingPresentation::value,
        ),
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
        let id = match resource {
            Resource::Cpu => "cpu-device-usage",
            Resource::Gpu => "gpu-device-usage",
            Resource::Ram => "ram-capacity-percent",
        };
        let opacity = m.ring_motion(resource, reading.as_ref()).opacity;
        v_flex().child(
            h_flex()
                .flex_wrap()
                .gap_2()
                .justify_between()
                .child(heading(label))
                .child(measured_value(
                    recovered(
                        number(scalar(value).map_or_else(|| "—".into(), percent))
                            .text_2xl()
                            .line_height(relative(1.15)),
                        opacity,
                    ),
                    id,
                    label,
                    text.clone(),
                )),
        )
    };
    if link && sample.is_none() {
        return content.w_full().min_w_0().px_4().py_1();
    }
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
                match resource {
                    Resource::Cpu => TraceUnit::DeviceCpuPercent,
                    Resource::Gpu | Resource::Ram => TraceUnit::Percent,
                },
            )
        }))
        .when(!matches!(value, Observation::Measured(_)), |d| {
            if link && resource == Resource::Cpu && matches!(value, Observation::Partial { .. }) {
                d.child(hint(m, format!("{label} {text}")))
            } else {
                d.child(hint(m, text))
            }
        })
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
                .child(sensor(&readings, Unit::Hertz, "클럭", m, verbose))
        }
        Resource::Ram => {
            let bytes = |reading: fn(&mactivity::system::MemorySample) -> &_| {
                let Some(sample) = sample else {
                    return Observation::Missing(Missing::Pending);
                };
                let match_reading = |native: &mactivity::system::NativeSample| {
                    current_value(reading(&native.system.memory), sample.stamp())
                };
                match system {
                    Observation::Measured(native) => match_reading(native),
                    Observation::Partial { subtotal, reason } => match match_reading(subtotal) {
                        Observation::Measured(subtotal) => {
                            Observation::Partial { subtotal, reason }
                        }
                        value => value,
                    },
                    Observation::Missing(reason) => Observation::Missing(reason),
                }
            };
            let capacity = memory_capacity(bytes(|m| &m.used), bytes(|m| &m.physical));
            let pressure = pressure_text(sample.map_or(
                Observation::Missing(Missing::Pending),
                DashboardSample::memory_pressure,
            ));
            if !verbose {
                return body.child(compact_fact(m, format!("메모리 압력 {pressure}"), capacity));
            }
            body.child(measured_fact(m, "memory-pressure", "메모리 압력", pressure))
                .child(fact(m, "사용량 / 전체 용량", capacity))
                .child(fact(
                    m,
                    "스왑 사용",
                    quantity(decimal_gigabytes(bytes(|m| &m.swap)), 2, " GB"),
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
                    SensorScope::Group(_) => String::new(),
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

fn core_percentage(value: Observation<f64>) -> String {
    match scalar(value) {
        Some(v) if v < 1. => percent(v),
        Some(v) => format!("{v:.0}%"),
        None => "—".into(),
    }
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
                let percentage = core_percentage(value);
                let description = format!("{label} · {}", with_reason(value, percentage.clone()));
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
    let status = &power.aligned().status;
    if status.present == Observation::Measured(false) {
        return "내장 배터리 없음".into();
    }
    let charge = match status.charge {
        Observation::Measured(Charge::Charging) => "충전 중".into(),
        Observation::Measured(Charge::Full) => "충전 완료".into(),
        Observation::Measured(Charge::NotCharging) => "충전 안 함".into(),
        Observation::Measured(Charge::Discharging) => "방전 중".into(),
        Observation::Missing(r) | Observation::Partial { reason: r, .. } => missing(r),
    };
    format!("배터리 {} · {charge}", quantity(status.percent, 0, "%"))
}

pub(super) const fn flow_name(point: PowerPoint) -> &'static str {
    match point {
        PowerPoint::BatteryFlow => "배터리 충·방전",
        PowerPoint::MacInputDc => "어댑터 입력",
        PowerPoint::WholeMacConsumption => "Mac 소비전력",
        PowerPoint::AdapterRating => "어댑터 정격",
    }
}

fn battery_flow_name(value: Observation<f64>) -> &'static str {
    match value {
        Observation::Measured(watts) if watts.is_finite() && watts > 0. => "배터리 충전",
        Observation::Measured(watts) if watts.is_finite() && watts < 0. => "배터리 방전",
        _ => flow_name(PowerPoint::BatteryFlow),
    }
}

fn actual(power: &PowerPresentation, point: PowerPoint) -> String {
    match power.simultaneous(point).value {
        // The flow label already identifies charge or discharge. The trace stays signed.
        Observation::Measured(watts) if point == PowerPoint::BatteryFlow => {
            compact(watts.abs(), " W")
        }
        Observation::Partial { reason, .. } => missing(reason),
        value => with_reason(value, power.text(point)),
    }
}

fn flow_description(flow: Flow) -> Option<&'static str> {
    use Flow::*;
    match flow {
        AdapterToMacAndBattery => Some("어댑터 → Mac · 어댑터 → 배터리"),
        AdapterAndBatteryToMac => Some("어댑터 → Mac · 배터리 → Mac"),
        AdapterToMac => Some("어댑터 → Mac"),
        BatteryToMac => Some("배터리 → Mac"),
        UpsToMac => Some("UPS → Mac"),
        Unknown => None,
    }
}

fn power_summary(power: Result<&PowerPresentation, Missing>) -> String {
    let consumption = flow_name(PowerPoint::WholeMacConsumption);
    power.map_or_else(
        |reason| match reason {
            Missing::Pending => format!("전원 상태 확인 중 · {consumption} 측정 중"),
            Missing::Stale => format!("전원 갱신 지연 · {consumption} —"),
            _ => format!("전원 — · {consumption} —"),
        },
        |p| {
            format!(
                "{} · {consumption} {} · {} {} · {} {}",
                flow_description(p.flow()).unwrap_or("공급 방향 —"),
                actual(p, PowerPoint::WholeMacConsumption),
                flow_name(PowerPoint::MacInputDc),
                actual(p, PowerPoint::MacInputDc),
                battery_flow_name(p.simultaneous(PowerPoint::BatteryFlow).value),
                actual(p, PowerPoint::BatteryFlow),
            )
        },
    )
}

fn power_overview(
    power: Result<&PowerPresentation, Missing>,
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
    let power = match power {
        Ok(power) => power,
        Err(reason) => {
            return body.children(POWER_CHANNELS.map(|p| fact(m, flow_name(p), missing(reason))));
        }
    };
    let flow = power.flow();
    let status = flow_description(flow).map_or("전원 —", |_| power.supply_text());
    let consumption = actual(power, PowerPoint::WholeMacConsumption);
    let battery_label = battery_flow_name(power.simultaneous(PowerPoint::BatteryFlow).value);
    body.child(
        h_flex()
            .justify_between()
            .items_center()
            .gap_2()
            .flex_wrap()
            .child(
                v_flex()
                    .child(
                        hint(m, flow_name(PowerPoint::WholeMacConsumption))
                            .font_weight(FontWeight::SEMIBOLD),
                    )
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
                (flow_name(PowerPoint::MacInputDc), PowerPoint::MacInputDc),
                (
                    flow_name(PowerPoint::WholeMacConsumption),
                    PowerPoint::WholeMacConsumption,
                ),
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

pub(super) fn battery(view: &DashboardView, narrow: bool, m: Metrics, animate: bool) -> Div {
    let sample = view.sample();
    let power = view.power_snapshot();
    let snapshot = sample.zip(power.ok());
    let gap = power.err().unwrap_or(Missing::Unavailable);
    let summary = section(m, "전원 공급과 배터리")
        .child(power_overview(power, m, animate))
        .child(fact(
            m,
            "공급 방향",
            power.map_or_else(missing, |p| {
                flow_description(p.flow()).unwrap_or("—").into()
            }),
        ));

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
                let reading = snapshot.map_or(Observation::Missing(gap), |(sample, power)| {
                    current_value(power.reading(point), sample.stamp())
                });
                let value = quantity(reading, 1, " W");
                let label = flow_name(point);
                v_flex()
                    .id(label)
                    .min_w_0()
                    .when(narrow, |d| d.w_full())
                    .when(!narrow, |d| d.flex_1())
                    .gap_2()
                    .child(heading(label))
                    .child(measured_value(
                        number(value.clone()).text_lg(),
                        channel,
                        label,
                        value,
                    ))
                    .children(sample.map(|sample| {
                        trace(
                            m,
                            sample.timeline(&TrendKey::Power(point)),
                            m.trace(color),
                            POWER_TRACE_HEIGHT,
                            TraceUnit::Watts,
                        )
                    }))
            }),
        );
    let rating =
        snapshot.map(|(sample, power)| (power.reading(PowerPoint::AdapterRating), sample.stamp()));
    v_flex()
        .gap_4()
        .child(summary)
        .children(sample.and_then(|sample| discharge_comparison(m, sample)))
        .child(section(m, "최근 60초").child(charts))
        .child(section(m, "전원 정보").child(fact(
            m,
            flow_name(PowerPoint::AdapterRating),
            rating.map_or_else(
                || missing(gap),
                |(reading, stamp)| quantity(current_value(reading, stamp), 0, " W"),
            ),
        )))
}
