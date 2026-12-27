use super::*;
use std::collections::VecDeque;

pub const HISTORY_SPAN: Duration = Duration::from_secs(900);

pub(super) type Frames = VecDeque<(Instant, Arc<TrendFrame>)>;

/// Worker-owned time index. A separate delivery owner can index the same frame
/// references before coalescing, without retaining any DashboardSample.
#[derive(Default)]
pub struct HistoryIndex {
    frames: History<Arc<TrendFrame>>,
    last: Option<Stamp>,
}

impl HistoryIndex {
    pub(in crate::dashboard_model) fn check(&self, stamp: Stamp) -> Result<(), ClockError> {
        match self.last {
            Some(last) if stamp.epoch < last.epoch => Err(ClockError::OldEpoch),
            Some(last) if stamp.at <= last.at => Err(ClockError::NonAdvancing),
            _ => Ok(()),
        }
    }

    pub(in crate::dashboard_model) fn changes_epoch(&self, stamp: Stamp) -> bool {
        self.last.is_some_and(|last| last.epoch != stamp.epoch)
    }

    pub(in crate::dashboard_model) fn entries(&mut self, now: Instant) -> &Frames {
        self.frames.entries(now)
    }

    pub(in crate::dashboard_model) fn push(&mut self, frame: Arc<TrendFrame>) {
        if self.changes_epoch(frame.stamp) {
            self.frames = History::new();
        }
        self.last = Some(frame.stamp);
        self.frames.push(frame.stamp.at, frame);
    }

    /// Accept each publication at most once, even if several windows see it.
    pub fn record(&mut self, sample: &DashboardSample) -> bool {
        let Some(frame) = sample.history.last() else {
            return false;
        };
        if self.check(frame.stamp).is_err() {
            return false;
        }
        self.push(Arc::clone(frame));
        true
    }

    pub(crate) const fn last_publication(&self) -> Option<Stamp> {
        self.last
    }

    /// Age on read too, including when the worker has stopped producing.
    pub fn view(&mut self, now: Stamp) -> HistoryView<'_> {
        HistoryView {
            frames: self.entries(now.at),
            now,
        }
    }
}

impl DashboardStream {
    pub fn history(&mut self, now: Stamp) -> HistoryView<'_> {
        self.history.view(now)
    }
}

/// Borrowed for one request. Only the selected summary needs to leave the worker.
pub struct HistoryView<'a> {
    frames: &'a Frames,
    now: Stamp,
}

impl HistoryView<'_> {
    pub fn len(&self) -> usize {
        if self
            .frames
            .back()
            .is_some_and(|(_, f)| f.stamp.epoch == self.now.epoch)
        {
            self.frames.partition_point(|(at, _)| *at <= self.now.at)
        } else {
            0
        }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn get(&self, key: SampleKey) -> Option<Arc<HistoricalSample>> {
        if key.epoch != self.now.epoch {
            return None;
        }
        let ix = self
            .frames
            .partition_point(|(_, f)| f.sample.key.sequence < key.sequence);
        let (_, frame) = self.frames.get(ix)?;
        (frame.sample.key == key && frame.stamp.at <= self.now.at)
            .then(|| Arc::clone(&frame.sample))
    }

    /// `end` can stay frozen while `now` advances. Never pull newer publications
    /// into a frozen range even if one of their readings predates that range end.
    pub fn timeline(&self, key: &TrendKey, end: Stamp, span: Duration) -> Timeline {
        Range {
            now: self.now,
            end,
            span: span.min(HISTORY_SPAN),
        }
        .project(key, self.frames.iter().map(|(_, frame)| frame.as_ref()))
    }
}

impl DashboardSample {
    pub fn timeline(&self, key: &TrendKey) -> Timeline {
        Range {
            now: self.stamp,
            end: self.stamp,
            span: TRACE_SPAN,
        }
        .project(key, self.history.iter().map(Arc::as_ref))
    }

    pub fn visible_frame_count(&self) -> usize {
        self.history.len()
    }
}

struct Range {
    now: Stamp,
    end: Stamp,
    span: Duration,
}

impl Range {
    fn project<'a>(
        &self,
        key: &TrendKey,
        frames: impl Iterator<Item = &'a TrendFrame>,
    ) -> Timeline {
        let mut points = Vec::new();
        let mut previous: Option<(&TrendFrame, TrendView<'_>)> = None;
        for frame in frames {
            if frame.stamp.at > self.end.at || self.end.at > self.now.at || self.span.is_zero() {
                break;
            }
            let Some(datum) = frame.datum(key) else {
                previous = None;
                continue;
            };
            // A missing producer or stale timestamp is a break at publication.
            let at = if is_fresh(datum.window, frame.stamp) {
                window_end(datum.window)
            } else {
                frame.stamp
            };
            let age = self.end.at.saturating_duration_since(at.at);
            if at.epoch != self.end.epoch
                || at.epoch != self.now.epoch
                || age > self.span
                || self.now.at.saturating_duration_since(at.at) > HISTORY_SPAN
            {
                previous = None;
                continue;
            }
            let connects = previous.is_some_and(|(old, value)| frame.connects(old, (value, datum)));
            points.push(TimelinePoint {
                key: frame.sample.key,
                at,
                published: frame.stamp,
                x: 1.0 - age.as_secs_f64() / self.span.as_secs_f64(),
                value: datum.value,
                connects,
                window: datum.window,
                source: datum.source.clone(),
            });
            previous = Some((frame, datum));
        }
        Timeline {
            end: self.end,
            span: self.span,
            points,
            percent_axis: matches!(
                key,
                TrendKey::Resource(_) | TrendKey::App(_, Resource::Cpu | Resource::Ram)
            ),
        }
    }
}

impl Timeline {
    pub const fn end(&self) -> Stamp {
        self.end
    }

    /// Exact missing samples are selectable. Between observations only a
    /// connected edge permits selecting its left sample, never interpolation.
    pub fn at(&self, cursor: Stamp) -> Option<&TimelinePoint> {
        if cursor.epoch != self.end.epoch || cursor.at > self.end.at {
            return None;
        }
        let (ix, point) = self
            .points
            .iter()
            .enumerate()
            .filter(|(_, p)| p.at.at <= cursor.at)
            .max_by_key(|(_, p)| p.at.at)?;
        if point.at == cursor {
            return Some(point);
        }
        match self.points.get(ix + 1) {
            Some(next) if next.connects && next.at.at > cursor.at => Some(point),
            None if cursor.at <= point.published.at
                && matches!(point.value, Observation::Measured(_)) =>
            {
                Some(point)
            }
            _ => None,
        }
    }
}

impl TrendFrame {
    pub(super) fn follows(&self, previous: &Self, windows: (Window, Window)) -> bool {
        // The arriving tick owns this edge, including after a cadence change.
        let target = self.interval.duration();
        let budget = target.saturating_add((target / 2).min(Duration::from_millis(250)));
        let within =
            |start, end| Interval::between(start, end).is_some_and(|gap| gap.elapsed() <= budget);
        let contiguous = match windows.1 {
            Window::Point(_) => true,
            Window::Interval(interval) => interval.start() == window_end(windows.0),
        };
        contiguous
            && within(previous.stamp, self.stamp)
            && within(window_end(windows.0), window_end(windows.1))
    }

    pub(super) fn connects(&self, previous: &Self, pair: (TrendView<'_>, TrendView<'_>)) -> bool {
        let (old, new) = pair;
        // BatteryFlow intervals bound one voltage/current acquisition, not a delta.
        let window = match new.key {
            TrendKey::Power(PowerPoint::BatteryFlow) => Window::Point(window_end(new.window)),
            _ => new.window,
        };
        new.source == old.source
            && new.unit == old.unit
            && matches!(old.value, Observation::Measured(_))
            && matches!(new.value, Observation::Measured(_))
            && self.follows(previous, (old.window, window))
    }
}
