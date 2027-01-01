use super::{
    DashboardView,
    core_motion::fraction,
    insight::{cpu_duration, discharge_comparison, measured_value, pressure_text},
    power_flow::diagram,
    resource_tab, tab_name,
    visual::{
        Metrics, TraceUnit, heading, hint, memory_capacity, memory_size, missing, number, observed,
        panel, panel_title, percent, quantity, recovered, resource_meter, resource_percent, scalar,
        system, trace, with_reason,
    },
};
use crate::dashboard_model::{
    DashboardSample, PowerPresentation, Resource, RingPresentation, Tab, TrendKey, compact,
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
    power::{Charge, Flow},
    system::{MemorySample, NativeSample, SensorScope, SystemScope},
};

#[cfg(all(test, debug_assertions))]
mod tests;

const RESOURCE_TRACE_HEIGHT: Rems = Rems(2.8125);
const POWER_TRACE_HEIGHT: Rems = Rems(4.);
const CORE_MIN_WIDTH: Rems = Rems(1.65);
const POWER_CHANNELS: [(PowerPoint, &str); 3] = [
    (PowerPoint::MacInputDc, "power-current-input"),
    (PowerPoint::WholeMacConsumption, "power-current-consumption"),
    (PowerPoint::BatteryFlow, "power-current-battery"),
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
        let readings = div()
            .flex()
            .min_w_0()
            .items_stretch()
            .when(narrow, |d| d.flex_col())
            .children(
                Resource::ALL
                    .into_iter()
                    .enumerate()
                    .map(|(index, resource)| {
                        let tab = resource_tab(resource);
                        let name = tab_name(tab);
                        let open = Button::new(format!("overview-{name}"))
                            .ghost()
                            .w_full()
                            .h_auto()
                            .p_0()
                            .accessibility_label(format!("{name} 상세 열기"))
                            .child(resource_summary(sample, resource, narrow, m))
                            .on_click(
                                cx.listener(move |this, _, win, cx| this.switch_to(tab, win, cx)),
                            );
                        div()
                            .min_w_0()
                            .border_color(m.border)
                            .when(narrow && index > 0, |row| row.border_t_1())
                            .when(!narrow, |column| column.flex_1().px_3())
                            .when(!narrow && index > 0, |column| column.border_l_1())
                            .when(!narrow && index == 0, |column| column.pl_0())
                            .when(!narrow && index == Resource::ALL.len() - 1, |column| {
                                column.pr_0()
                            })
                            .child(open)
                    }),
            );
        let power = self.power_snapshot();
        let power_card = v_flex()
            .w_full()
            .min_w_0()
            .gap_1()
            .py_2()
            .child(
                h_flex()
                    .justify_between()
                    .child(heading("전력 흐름"))
                    .child(
                        Icon::new(IconName::ArrowUpRight)
                            .size_3()
                            .text_color(m.muted),
                    ),
            )
            .child(power_overview(power, narrow, m, self.allows_motion(cx)));
        v_flex()
            .gap_2()
            .when(!m.compact, |d| d.gap_3())
            .when_some(sample, |body, sample| {
                body.child(self.leader_strip(sample, m, cx))
            })
            .child(
                v_flex()
                    .gap_2()
                    .pt_2()
                    .border_t_1()
                    .border_color(m.border)
                    .child(heading("이 Mac의 사용량"))
                    .child(readings),
            )
            .when_some(sample, |body, sample| {
                body.child(self.cores(Some(sample), m, cx))
            })
            .child(
                div().border_t_1().border_color(m.border).child(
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
                        .child(power_card)
                        .on_click(
                            cx.listener(|this, _, win, cx| this.switch_to(Tab::Battery, win, cx)),
                        ),
                ),
            )
    }
}

fn resource_summary(
    sample: Option<&DashboardSample>,
    resource: Resource,
    narrow: bool,
    m: Metrics,
) -> Div {
    let reading = sample.map(|s| s.ring(resource));
    let (label, value, text) = resource_percent(
        resource,
        reading.as_ref().map_or(
            Observation::Missing(Missing::Pending),
            RingPresentation::value,
        ),
    );
    let title = h_flex()
        .min_w_0()
        .gap_2()
        .child(
            heading(if resource == Resource::Ram {
                "메모리 사용량"
            } else {
                label
            })
            .text_sm()
            .flex_1(),
        )
        .child(
            Icon::new(IconName::ArrowUpRight)
                .size_3()
                .flex_shrink_0()
                .text_color(m.muted),
        );
    let metric = v_flex()
        .min_w_0()
        .gap_1()
        .when(narrow, |d| d.w_40().flex_shrink_0())
        .child(resource_meter(
            m,
            resource,
            reading.as_ref(),
            (resource == Resource::Ram)
                .then(|| memory_amount(sample, m, rems(1.75)).into_any_element()),
        ))
        .when(
            sample.is_some() && !matches!(value, Observation::Measured(_)),
            |metric| metric.child(hint(m, text)),
        );
    let trend = v_flex()
        .min_w_0()
        .gap_1()
        .when(narrow, |d| d.flex_1())
        .children(sample.map(|sample| {
            resource_trace(
                sample,
                resource,
                m,
                if m.compact {
                    rems(1.75)
                } else {
                    RESOURCE_TRACE_HEIGHT
                },
            )
        }))
        .children(match resource {
            Resource::Cpu => cpu_duration(m, sample),
            Resource::Gpu => None,
            Resource::Ram => sample.map(|sample| resource_stats(Some(sample), resource, false, m)),
        });
    let readings = if narrow {
        h_flex().items_center().gap_3().child(metric).child(trend)
    } else {
        v_flex().gap_2().child(metric).child(trend)
    };
    v_flex()
        .w_full()
        .min_w_0()
        .gap_1()
        .py_2()
        .when(!m.compact, |row| row.gap_2())
        .whitespace_normal()
        .child(title)
        .child(readings)
}

pub(super) fn resource_card(
    sample: Option<&DashboardSample>,
    resource: Resource,
    m: Metrics,
) -> Div {
    use gpui_kit::component::{Sizable, progress::Progress};

    let reading = sample.map(|s| s.ring(resource));
    let (label, value, text) = resource_percent(
        resource,
        reading.as_ref().map_or(
            Observation::Missing(Missing::Pending),
            RingPresentation::value,
        ),
    );
    let id = match resource {
        Resource::Cpu => "cpu-device-usage",
        Resource::Gpu => "gpu-device-usage",
        Resource::Ram => "ram-capacity-percent",
    };
    let accent = m.trace(resource);
    let opacity = m.ring_motion(resource, reading.as_ref()).opacity;
    let main = if resource == Resource::Ram {
        div().child(memory_amount(sample, m, rems(2.25)))
    } else {
        number(scalar(value).map_or_else(|| "—".into(), percent))
            .text_size(if m.compact { rems(2.5) } else { rems(3.25) })
            .font_weight(FontWeight::BOLD)
            .line_height(relative(1.))
    };
    let meter = v_flex()
        .w(if resource == Resource::Ram {
            rems(12.)
        } else {
            rems(11.)
        })
        .flex_shrink_0()
        .gap_1()
        .child(
            heading(if resource == Resource::Ram {
                "메모리 사용량"
            } else {
                label
            })
            .text_sm(),
        )
        .child(measured_value(
            recovered(main, opacity),
            id,
            label,
            text.clone(),
        ))
        .children(match value {
            Observation::Measured(value) => Some(
                Progress::new((ElementId::from(id), "composition"))
                    .xsmall()
                    .color(accent)
                    .value(value as f32)
                    .accessibility_label(label),
            ),
            _ => None,
        })
        .when(
            resource != Resource::Ram && !matches!(value, Observation::Measured(_)),
            |d| d.child(hint(m, text)),
        );
    panel(m).gap_3().child(
        h_flex()
            .w_full()
            .min_w_0()
            .items_center()
            .gap_4()
            .child(meter)
            .child(
                resource_stats(sample, resource, true, m)
                    .flex_1()
                    .min_w_0()
                    .border_l_1()
                    .border_color(m.border)
                    .pl_4(),
            ),
    )
}

pub(super) fn resource_detail_trend(
    sample: &DashboardSample,
    resource: Resource,
    m: Metrics,
) -> Div {
    let (label, height) = match resource {
        Resource::Gpu => (
            "GPU 사용률 추이",
            if m.compact { rems(6.) } else { rems(7.) },
        ),
        Resource::Cpu | Resource::Ram => (
            "실시간 사용률",
            if m.compact { rems(2.) } else { rems(3.5) },
        ),
    };
    panel(m)
        .border_t_1()
        .border_color(m.border)
        .child(heading(label))
        .child(resource_trace(sample, resource, m, height))
}

fn resource_trace(
    sample: &DashboardSample,
    resource: Resource,
    m: Metrics,
    height: Rems,
) -> impl IntoElement {
    trace(
        m,
        sample.timeline(&TrendKey::Resource(resource)),
        m.trace(resource),
        height,
        match resource {
            Resource::Cpu => TraceUnit::DeviceCpuPercent,
            Resource::Gpu | Resource::Ram => TraceUnit::Percent,
        },
    )
}

fn memory_bytes(
    sample: Option<&DashboardSample>,
    reading: fn(&MemorySample) -> &Reading<u64, SystemScope>,
) -> Observation<u64> {
    let Some(sample) = sample else {
        return Observation::Missing(Missing::Pending);
    };
    let read =
        |native: &NativeSample| current_value(reading(&native.system.memory), sample.stamp());
    match sample.system() {
        Observation::Measured(native) => read(native),
        Observation::Partial { subtotal, reason } => match read(subtotal) {
            Observation::Measured(subtotal) => Observation::Partial { subtotal, reason },
            value => value,
        },
        Observation::Missing(reason) => Observation::Missing(reason),
    }
}

fn memory_amount(sample: Option<&DashboardSample>, m: Metrics, size: Rems) -> impl IntoElement {
    let used = memory_bytes(sample, |memory| &memory.used);
    let total = memory_bytes(sample, |memory| &memory.physical);
    let amount = match (used, total) {
        (Observation::Measured(used), Observation::Measured(total)) => h_flex()
            .min_w_0()
            .items_baseline()
            .flex_wrap()
            .gap_x_1()
            .child(
                number(memory_size(used))
                    .text_size(size)
                    .line_height(relative(1.)),
            )
            .child(hint(m, format!("/ {}", memory_size(total)))),
        _ => div().child(hint(m, memory_capacity(used, total))),
    };
    measured_value(
        amount,
        "ram-used-capacity",
        "메모리 사용량",
        format!(
            "{} / {}",
            observed(used, memory_size),
            observed(total, memory_size)
        ),
    )
}

fn matching_sensors(
    native: &NativeSample,
    resource: Resource,
    unit: Unit,
) -> impl Iterator<Item = &Reading<f64, SensorScope>> {
    native.system.sensors.iter().filter(move |reading| {
        reading.unit == unit
            && match (&reading.scope, resource) {
                (
                    SensorScope::Cpu | SensorScope::Core(_) | SensorScope::Group(_),
                    Resource::Cpu,
                ) => true,
                (SensorScope::Gpu(gpu), Resource::Gpu) => *gpu == native.system.gpu.scope,
                _ => false,
            }
    })
}

fn strongest_sensor(
    native: &NativeSample,
    resource: Resource,
    unit: Unit,
) -> Option<&Reading<f64, SensorScope>> {
    matching_sensors(native, resource, unit)
        .filter_map(|reading| scalar(reading.value).map(|value| (reading, value)))
        .max_by(|(_, a), (_, b)| a.total_cmp(b))
        .map(|(reading, _)| reading)
}

pub(super) fn temperature(
    sample: Option<&DashboardSample>,
    resource: Resource,
) -> Observation<f64> {
    let native = match system(sample) {
        Observation::Measured(native)
        | Observation::Partial {
            subtotal: native, ..
        } => native,
        Observation::Missing(reason) => return Observation::Missing(reason),
    };
    strongest_sensor(native, resource, Unit::Celsius)
        .or_else(|| matching_sensors(native, resource, Unit::Celsius).next())
        .map_or(Observation::Missing(Missing::Unsupported), |reading| {
            reading.value
        })
}

fn resource_stats(
    sample: Option<&DashboardSample>,
    resource: Resource,
    verbose: bool,
    m: Metrics,
) -> Div {
    use super::insight::metric_cell;
    let body = h_flex().flex_wrap().gap_x_4().gap_y_2();
    if resource != Resource::Ram {
        let native = match system(sample) {
            Observation::Measured(native)
            | Observation::Partial {
                subtotal: native, ..
            } => Some(native),
            Observation::Missing(_) => None,
        };
        return body
            .children(
                native
                    .and_then(|native| strongest_sensor(native, resource, Unit::Celsius))
                    .map(|reading| {
                        let label = if reading.source.starts_with("AppleSMC")
                            || matches!(reading.scope, SensorScope::Core(_) | SensorScope::Group(_))
                        {
                            "센서 최고 온도"
                        } else {
                            "온도"
                        };
                        let text = quantity(reading.value, 0, " °C");
                        metric_cell(
                            m,
                            label,
                            measured_value(
                                number(text.clone()),
                                "temperature-reading",
                                label,
                                text,
                            ),
                        )
                    }),
            )
            .children(
                native
                    .and_then(|native| strongest_sensor(native, resource, Unit::Hertz))
                    .map(|reading| {
                        let label = if matches!(
                            reading.scope,
                            SensorScope::Core(_) | SensorScope::Group(_)
                        ) {
                            "최고 동작 속도"
                        } else {
                            "동작 속도"
                        };
                        metric_cell(
                            m,
                            label,
                            number(quantity(
                                reading.value.map(|value| value / 1_000_000_000.),
                                1,
                                " GHz",
                            )),
                        )
                    }),
            )
            .children(
                (resource == Resource::Cpu)
                    .then(|| sample?.cpu_high_duration())
                    .flatten()
                    .map(|elapsed| {
                        let label = "CPU 85% 이상 유지";
                        let text = format!("{}초", elapsed.as_secs());
                        metric_cell(
                            m,
                            label,
                            measured_value(number(text.clone()), "cpu-high-duration", label, text),
                        )
                    }),
            );
    }

    use mactivity::system::MemoryPressure;
    let pressure = sample.map_or(
        Observation::Missing(Missing::Pending),
        DashboardSample::memory_pressure,
    );
    let label = "메모리 압력";
    let pressure_label = pressure_text(pressure);
    if !verbose {
        return body.child(measured_value(
            hint(m, format!("{label} {pressure_label}")),
            "memory-pressure",
            label,
            pressure_label,
        ));
    }
    let color = match pressure {
        Observation::Measured(MemoryPressure::Critical) => m.high,
        Observation::Measured(MemoryPressure::Warning) => m.caution,
        _ => m.text,
    };
    let swap = memory_bytes(sample, |memory| &memory.swap);
    body.child(metric_cell(
        m,
        label,
        measured_value(
            number(pressure_label.clone()).text_color(color),
            "memory-pressure",
            label,
            pressure_label,
        ),
    ))
    .when(matches!(swap, Observation::Measured(bytes) | Observation::Partial { subtotal: bytes, .. } if bytes > 0), |body| {
        body.child(metric_cell(m, "스왑 사용", number(observed(swap, memory_size))))
    })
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
        let body = panel(m).gap_2().border_t_1().border_color(m.border);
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
        let partial = cores
            .iter()
            .any(|core| matches!(core.busy.value, Observation::Partial { .. }));
        let missing_core = cores
            .iter()
            .any(|core| matches!(core.busy.value, Observation::Missing(_)));
        let tiers = [
            ("P", "성능", m.trace(Resource::Cpu)),
            ("E", "효율", m.trace(Resource::Gpu)),
            ("S", "슈퍼", m.super_core),
        ];
        let legend = h_flex()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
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
                    .child(hint(m, label).text_xs())
                    .child(
                        v_flex()
                            .id(format!("core-meter-{id}"))
                            .role(Role::Group)
                            .aria_label(description)
                            .test_support()
                            .h(if m.compact { rems(2.25) } else { rems(3.5) })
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
                                    .rounded_t_sm()
                                    .h(relative(height))
                            })),
                    )
                    .child(
                        div()
                            .text_size(rems(0.6875))
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(relative(1.2))
                            .child(if matches!(value, Observation::Partial { .. }) {
                                format!("{percentage}*")
                            } else {
                                percentage
                            }),
                    )
            }));
        body.child(
            h_flex()
                .flex_wrap()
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
        .when(partial || missing_core, |body| {
            body.child(hint(
                m,
                match (partial, missing_core) {
                    (true, true) => "* 일부 측정 · — 측정값 없음",
                    (true, false) => "* 일부 측정",
                    _ => "— 측정값 없음",
                },
            ))
        })
    }
}

fn battery_state(power: &PowerPresentation) -> String {
    let status = &power.aligned().status;
    match status.present {
        Observation::Measured(true) => {}
        Observation::Measured(false) => return "내장 배터리 없음".into(),
        Observation::Missing(reason) | Observation::Partial { reason, .. } => {
            return format!("배터리 상태 {}", missing(reason));
        }
    }
    let charge = charge_state(status.charge);
    format!("배터리 {} · {charge}", quantity(status.percent, 0, "%"))
}

fn charge_state(charge: Observation<Charge>) -> String {
    match charge {
        Observation::Measured(Charge::Charging) => "충전 중".into(),
        Observation::Measured(Charge::Full) => "충전 완료".into(),
        Observation::Measured(Charge::NotCharging) => "충전 안 함".into(),
        Observation::Measured(Charge::Discharging) => "방전 중".into(),
        Observation::Missing(r) | Observation::Partial { reason: r, .. } => missing(r),
    }
}

fn charge_level(power: Result<&PowerPresentation, Missing>, m: Metrics) -> Div {
    use gpui_kit::component::{Sizable, progress::Progress};

    let status = power
        .ok()
        .map(|p| &p.aligned().status)
        .filter(|status| status.present == Observation::Measured(true));
    let icon = match status.map(|s| s.charge) {
        Some(Observation::Measured(Charge::Charging)) => IconName::BatteryCharging,
        Some(Observation::Measured(Charge::Full)) => IconName::BatteryFull,
        _ => IconName::Battery,
    };
    let level = status.map(|s| s.percent);
    let measured = match level {
        Some(Observation::Measured(value)) if (0. ..=100.).contains(&value) => Some(value as f32),
        _ => None,
    };
    v_flex()
        .min_w_0()
        .justify_center()
        .gap_1()
        .py_2()
        .child(
            h_flex()
                .gap_2()
                .child(Icon::new(icon).size_4().flex_shrink_0().text_color(m.power))
                .child(hint(m, "배터리 잔량")),
        )
        .when_some(level, |body, level| {
            body.child(
                number(quantity(level, 0, "%"))
                    .text_sm()
                    .when(measured.is_some(), |d| {
                        d.text_xl().when(!m.compact, |d| d.text_3xl())
                    })
                    .line_height(relative(1.1))
                    .when(measured.is_none(), |d| d.text_color(m.muted)),
            )
        })
        .when_some(measured, |body, level| {
            body.child(
                Progress::new("power-charge-level")
                    .value(level)
                    .color(m.power)
                    .xsmall()
                    .accessibility_label("배터리 잔량"),
            )
        })
        .child(hint(
            m,
            match status {
                Some(status) => charge_state(status.charge),
                None => power.map_or_else(missing, battery_state),
            },
        ))
}

pub(super) const fn flow_name(point: PowerPoint) -> &'static str {
    match point {
        PowerPoint::BatteryFlow => "배터리 충·방전",
        PowerPoint::MacInputDc => "어댑터 DC 입력",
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
                "{} · {} · {consumption} {} · {} {} · {} {}",
                flow_description(p.flow()).unwrap_or("공급 방향 —"),
                battery_state(p),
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
    narrow: bool,
    m: Metrics,
    animate: bool,
) -> impl IntoElement {
    power_content(power, narrow, m, animate, true)
}

fn power_content(
    power: Result<&PowerPresentation, Missing>,
    narrow: bool,
    m: Metrics,
    animate: bool,
    overview: bool,
) -> impl IntoElement {
    let direction = match power {
        Ok(p) => flow_description(p.flow()).unwrap_or("공급 방향 —"),
        Err(Missing::Pending) => "공급 방향 확인 중",
        Err(Missing::Stale) => "공급 방향 갱신 지연",
        Err(_) => "공급 방향 —",
    };
    let supply = power.map_or_else(
        |reason| format!("전원 {}", missing(reason)),
        |p| match p.aligned().status.supply {
            Observation::Measured(_) => p.supply_text().into(),
            Observation::Missing(reason) | Observation::Partial { reason, .. } => {
                format!("전원 {}", missing(reason))
            }
        },
    );
    let [input, consumption, battery] = POWER_CHANNELS;
    let inline_tiles = overview && m.compact && !narrow;
    v_flex()
        .w_full()
        .min_w_0()
        .gap_2()
        .when(inline_tiles, |d| d.gap_1())
        .when(!m.compact, |d| d.gap_3())
        .whitespace_normal()
        .id("power-flow")
        .role(Role::Group)
        .aria_label(power_summary(power))
        .test_support()
        .child(
            h_flex()
                .min_w_0()
                .items_baseline()
                .justify_between()
                .gap_x_3()
                .gap_y_1()
                .flex_wrap()
                .child(heading(supply).text_sm())
                .child(
                    hint(m, direction)
                        .id("power-overview-direction")
                        .role(Role::Label)
                        .aria_label(direction)
                        .test_support(),
                ),
        )
        .child(
            div()
                .flex()
                .min_w_0()
                .gap_2()
                .child(
                    charge_level(power, m)
                        .w(if narrow {
                            relative(0.32)
                        } else {
                            relative(0.27)
                        })
                        .flex_shrink_0(),
                )
                .child(
                    diagram(
                        m,
                        power.map_or(Flow::Unknown, PowerPresentation::flow),
                        animate,
                    )
                    .flex_1(),
                ),
        )
        .child(h_flex().min_w_0().items_stretch().gap_3().children(
            [consumption, input, battery].map(|(point, id)| {
                let reading =
                    power.map_or_else(Observation::Missing, |p| p.simultaneous(point).value);
                let label = if point == PowerPoint::BatteryFlow {
                    battery_flow_name(reading)
                } else {
                    flow_name(point)
                };
                let measured = matches!(reading, Observation::Measured(v) if v.is_finite());
                let text = power.map_or_else(missing, |p| actual(p, point));
                let (icon, color) = power_channel(m, point);
                let value = number(text.clone())
                    .line_height(relative(1.15))
                    .when(measured && !m.compact, |d| d.text_xl())
                    .when(!measured, |d| d.text_sm().text_color(m.muted))
                    .when(point == PowerPoint::WholeMacConsumption, |d| {
                        d.when_some(m.power_recovery, recovered)
                    });
                div()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .gap_1()
                    .when(inline_tiles, |d| {
                        d.items_baseline().justify_between().flex_wrap()
                    })
                    .when(!inline_tiles, |d| d.flex_col())
                    .py_1()
                    .when(point != PowerPoint::WholeMacConsumption, |d| {
                        d.pl_3().border_l_1().border_color(m.border)
                    })
                    .child(
                        h_flex()
                            .gap_1()
                            .child(Icon::new(icon).size_4().flex_shrink_0().text_color(color))
                            .child(hint(m, label)),
                    )
                    .child(measured_value(value, id, label, text))
            }),
        ))
}

fn power_channel(m: Metrics, point: PowerPoint) -> (IconName, Hsla) {
    match point {
        PowerPoint::WholeMacConsumption => (IconName::Laptop, m.consumption_trace),
        PowerPoint::MacInputDc => (IconName::Plug, m.accent),
        PowerPoint::BatteryFlow => (IconName::Battery, m.power),
        PowerPoint::AdapterRating => (IconName::Plug, m.accent),
    }
}

pub(super) fn battery(
    view: &DashboardView,
    narrow: bool,
    m: Metrics,
    animate: bool,
    cx: &mut Context<DashboardView>,
) -> Div {
    let sample = view.sample();
    let power = view.power_snapshot();
    let snapshot = sample.zip(power.ok());
    let gap = power.err().unwrap_or(Missing::Unavailable);
    let sensor_off = !view.advanced
        && power.is_ok_and(|p| {
            POWER_CHANNELS.iter().any(|&(point, _)| {
                p.reading(point).value == Observation::Missing(Missing::Disabled)
            })
        });
    let summary = panel(m)
        .child(panel_title(m, IconName::Zap, "전원 공급과 배터리"))
        .child(power_content(power, narrow, m, animate, false))
        .when(sensor_off, |d| {
            d.child(view.sensor_settings_route(
                m,
                "전력 센서가 꺼져 있습니다. 추가 측정을 켜면 이 Mac에서 지원되는 값을 볼 수 있습니다.",
                cx,
            ))
        })
        .when(
            power.is_ok_and(|p| p.raw().sensors == mactivity::power::SensorAccess::UnverifiedProfile),
            |d| d.child(hint(m, "이 Mac의 전력 센서 지원 여부를 확인하지 못했습니다.")),
        );

    let charts = div()
        .flex()
        .min_w_0()
        .items_stretch()
        .gap_3()
        .when(narrow, |d| d.flex_col())
        .children(
            [
                (
                    PowerPoint::WholeMacConsumption,
                    "battery-consumption",
                    "배터리 충전분 제외",
                ),
                (
                    PowerPoint::MacInputDc,
                    "battery-dc-input",
                    "어댑터에서 Mac으로 공급",
                ),
                (
                    PowerPoint::BatteryFlow,
                    "battery-flow",
                    "양수는 충전, 음수는 방전",
                ),
            ]
            .map(|(point, channel, caption)| {
                let reading = snapshot.map_or(Observation::Missing(gap), |(sample, power)| {
                    current_value(power.reading(point), sample.stamp())
                });
                let value = quantity(reading, 1, " W");
                let label = flow_name(point);
                let (icon, color) = power_channel(m, point);
                v_flex()
                    .min_w_0()
                    .when(narrow, |d| d.w_full())
                    .when(!narrow, |d| d.flex_1())
                    .gap_2()
                    .when(narrow && point != PowerPoint::WholeMacConsumption, |d| {
                        d.pt_2().border_t_1().border_color(m.border)
                    })
                    .child(
                        h_flex()
                            .gap_2()
                            .child(Icon::new(icon).size_4().flex_shrink_0().text_color(color))
                            .child(heading(label).text_sm()),
                    )
                    .child(measured_value(
                        number(value.clone())
                            .text_lg()
                            .line_height(relative(1.15))
                            .when(scalar(reading).is_none(), |d| {
                                d.text_sm().text_color(m.muted)
                            }),
                        channel,
                        label,
                        value,
                    ))
                    .children(sample.map(|sample| {
                        trace(
                            m,
                            sample.timeline(&TrendKey::Power(point)),
                            color,
                            POWER_TRACE_HEIGHT,
                            TraceUnit::Watts,
                        )
                    }))
                    .child(hint(m, caption))
            }),
        );
    let rating =
        snapshot.map(|(sample, power)| (power.reading(PowerPoint::AdapterRating), sample.stamp()));
    v_flex()
        .gap_3()
        .when(!m.compact, |d| d.gap_4())
        .child(summary)
        .children(sample.and_then(|sample| discharge_comparison(m, sample)))
        .child(
            panel(m)
                .child(panel_title(m, IconName::Activity, "최근 60초"))
                .child(charts)
                .child(
                    h_flex()
                        .flex_wrap()
                        .justify_between()
                        .gap_x_3()
                        .gap_y_1()
                        .pt_2()
                        .border_t_1()
                        .border_color(m.border)
                        .child(hint(m, flow_name(PowerPoint::AdapterRating)))
                        .child(
                            number(rating.map_or_else(
                                || missing(gap),
                                |(reading, stamp)| quantity(current_value(reading, stamp), 0, " W"),
                            ))
                            .text_sm(),
                        ),
                ),
        )
}
