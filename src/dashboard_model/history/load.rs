use super::{query::Frames, *};

const SUSTAINED: Duration = Duration::from_secs(30);
const RECOVERY: Duration = Duration::from_secs(10);

/// First qualifying publication, not an assertion that a leader caused the load.
#[derive(Clone)]
#[non_exhaustive]
pub struct LoadEvent {
    pub resource: Resource,
    pub duration: Duration,
    pub sample: Arc<HistoricalSample>,
}

/// Owned by the notification sender, not the collector. Call only at dispatch
/// after checking consent. Independent events always reach summary consumers.
#[derive(Default)]
pub struct NotificationCooldown {
    last: [Option<Instant>; Resource::ALL.len()],
}

impl NotificationCooldown {
    pub fn admit(&mut self, event: &LoadEvent, now: Instant) -> bool {
        let last = &mut self.last[event.resource.ix()];
        if last.is_some_and(|sent| now.saturating_duration_since(sent) < Duration::from_secs(300)) {
            return false;
        }
        *last = Some(now);
        true
    }
}

#[derive(Default)]
pub(in crate::dashboard_model) struct Insights {
    cpu_high: Option<Duration>,
    pub(super) discharge_average: Option<f64>,
    events: Vec<LoadEvent>,
}

impl DashboardSample {
    pub fn events(&self) -> &[LoadEvent] {
        &self.insights.events
    }

    /// Elapsed since the first high observation end, including zero on entry.
    pub const fn cpu_high_duration(&self) -> Option<Duration> {
        self.insights.cpu_high
    }
}

#[derive(Default)]
pub(in crate::dashboard_model) struct LoadTracker {
    cpu: Detector,
    pressure: Detector,
}

impl LoadTracker {
    pub(in crate::dashboard_model) fn observe(&mut self, frames: &Frames) -> Insights {
        let mut insights = Insights::default();
        let mut recent = frames.iter().rev().map(|(_, frame)| frame.as_ref());
        let Some(current) = recent.next() else {
            return insights;
        };
        let previous = recent.next();
        insights.discharge_average =
            discharge::average(current, previous.into_iter().chain(recent));
        let sample = &current.sample;
        let cpu = &sample.cpu;
        let pressure = &sample.pressure;
        let cpu_edge =
            previous.is_some_and(|old| current.connects(old, (old.sample.cpu.view(), cpu.view())));
        let pressure_edge = previous.is_some_and(|old| {
            let last = &old.sample.pressure;
            last.source == pressure.source
                && last.method == pressure.method
                && last.scope == pressure.scope
                && current.follows(old, (last.window, pressure.window))
        });
        let cpu_level = match cpu.value {
            Observation::Measured(value) => {
                if value >= 85.0 {
                    Level::High
                } else if value < 80.0 {
                    Level::Recovered
                } else {
                    Level::Interrupted
                }
            }
            Observation::Partial { .. } | Observation::Missing(_) => Level::Interrupted,
        };
        let pressure_level = match pressure.value {
            Observation::Measured(MemoryPressure::Critical) => Level::High,
            Observation::Measured(MemoryPressure::Normal) => Level::Recovered,
            Observation::Measured(MemoryPressure::Warning)
            | Observation::Partial { .. }
            | Observation::Missing(_) => Level::Interrupted,
        };
        let cpu_end = window_end(cpu.window).at;
        let pressure_end = window_end(pressure.window).at;
        let cpu_event = self.cpu.advance(cpu_level, cpu_end, cpu_edge);
        let ram_event = self
            .pressure
            .advance(pressure_level, pressure_end, pressure_edge);
        insights.cpu_high = self
            .cpu
            .high_since
            .map(|start| cpu_end.duration_since(start));
        for (resource, event) in [(Resource::Cpu, cpu_event), (Resource::Ram, ram_event)] {
            if let Some(duration) = event {
                insights.events.push(LoadEvent {
                    resource,
                    duration,
                    sample: Arc::clone(sample),
                });
            }
        }
        insights
    }
}

enum Level {
    High,
    Recovered,
    Interrupted,
}

#[derive(Default)]
struct Detector {
    high_since: Option<Instant>,
    recovering_since: Option<Instant>,
    fired: bool,
}

impl Detector {
    fn advance(&mut self, level: Level, end: Instant, connected: bool) -> Option<Duration> {
        // Losing continuity breaks both timers, but cannot itself rearm an event.
        if !connected {
            self.high_since = None;
            self.recovering_since = None;
        }
        match level {
            Level::High => {
                self.recovering_since = None;
                let duration = end.duration_since(*self.high_since.get_or_insert(end));
                if !self.fired && duration >= SUSTAINED {
                    self.fired = true;
                    return Some(duration);
                }
            }
            Level::Recovered => {
                self.high_since = None;
                if end.duration_since(*self.recovering_since.get_or_insert(end)) >= RECOVERY {
                    self.fired = false;
                }
            }
            Level::Interrupted => {
                self.high_since = None;
                self.recovering_since = None;
            }
        }
        None
    }
}
