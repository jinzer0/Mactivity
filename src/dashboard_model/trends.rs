//! App traces keep the exact five observations per owner, but a sweep usually
//! has just one set of acquisition windows, sources and units for all owners.
use super::*;

#[derive(PartialEq)]
struct Channel {
    source: Cow<'static, str>,
    window: Window,
    unit: Unit,
}

impl Channel {
    fn reading<T, S>(reading: &Reading<T, S>) -> Self {
        Self {
            source: reading.source.clone(),
            window: reading.window,
            unit: reading.unit,
        }
    }
}

// Bound the scan even when a producer supplies an independent clock per row.
fn layout_index<const N: usize>(layouts: &mut Vec<[Channel; N]>, row: [Channel; N]) -> usize {
    if let Some(ix) = layouts.iter().take(8).position(|layout| *layout == row) {
        return ix;
    }
    if layouts.last() != Some(&row) {
        layouts.push(row);
    }
    layouts.len() - 1
}

struct TransferRow {
    scope: TransferScope,
    layout: usize,
    values: [Observation<f64>; 2],
}

#[derive(Default)]
pub(super) struct TransferTrends {
    rows: Vec<TransferRow>,
    layouts: Vec<[Channel; 2]>,
    // Keep independent producer scopes without a second name on every native row.
    outgoing: Vec<(usize, TransferScope)>,
}

impl TransferTrends {
    pub(super) fn capture(samples: &[mactivity::system::TransferSample], now: Stamp) -> Self {
        let mut index = Self {
            rows: Vec::with_capacity(samples.len()),
            layouts: Vec::with_capacity(usize::from(!samples.is_empty())),
            outgoing: Vec::new(),
        };
        for sample in samples {
            let (rx, tx) = (&sample.incoming, &sample.outgoing);
            if rx.scope != tx.scope {
                index.outgoing.push((index.rows.len(), tx.scope.clone()));
            }
            let layout = layout_index(
                &mut index.layouts,
                [Channel::reading(rx), Channel::reading(tx)],
            );
            index.rows.push(TransferRow {
                scope: rx.scope.clone(),
                layout,
                values: [current_value(rx, now), current_value(tx, now)],
            });
        }
        index
    }

    fn get<'a>(
        &'a self,
        key: &'a TrendKey,
        scope: &TransferScope,
        direction: usize,
    ) -> Option<TrendView<'a>> {
        let mut overrides = self.outgoing.iter().peekable();
        for (i, row) in self.rows.iter().enumerate() {
            let id = if direction == 1 {
                overrides.next_if(|(ix, _)| *ix == i).map(|(_, id)| id)
            } else {
                None
            };
            if id.unwrap_or(&row.scope) == scope {
                let channel = &self.layouts[row.layout][direction];
                return Some(TrendView {
                    key,
                    source: &channel.source,
                    unit: channel.unit,
                    window: channel.window,
                    value: row.values[direction],
                });
            }
        }
        None
    }

    #[cfg(all(test, debug_assertions))]
    pub(super) fn payload_bytes(&self) -> usize {
        let names = self
            .rows
            .iter()
            .map(|row| &row.scope)
            .chain(self.outgoing.iter().map(|(_, id)| id))
            .map(|id| match id {
                TransferScope::Interface(name) => name.capacity(),
                TransferScope::PhysicalDevice(_) => 0,
            })
            .sum::<usize>();
        self.rows.capacity() * size_of::<TransferRow>()
            + self.outgoing.capacity() * size_of::<(usize, TransferScope)>()
            + layout_bytes(&self.layouts)
            + names
    }
}

#[cfg(all(test, debug_assertions))]
fn layout_bytes<const N: usize>(layouts: &Vec<[Channel; N]>) -> usize {
    layouts.capacity() * size_of::<[Channel; N]>()
        + layouts
            .iter()
            .flatten()
            .map(|channel| match &channel.source {
                Cow::Owned(s) => s.capacity(),
                Cow::Borrowed(_) => 0,
            })
            .sum::<usize>()
}

// The resource columns use Resource::ix; the remaining two are byte rates.
const RECEIVED: usize = Resource::ALL.len();
const SENT: usize = RECEIVED + 1;
const CHANNELS: usize = SENT + 1;

struct Row {
    identity: Arc<AppIdentity>,
    layout: usize,
    cpu: Observation<f64>,
    ram: Observation<f64>,
    extra: Option<usize>,
}

const UNSUPPORTED: [Observation<f64>; 3] = [Observation::Missing(Missing::Unsupported); 3];

pub(super) struct AppTrends {
    rows: Vec<Row>,
    layouts: Vec<[Channel; CHANNELS]>,
    extra: Vec<[Observation<f64>; 3]>,
}

impl AppTrends {
    pub(super) fn capture(apps: &[AppPresentation]) -> Self {
        let mut rows = Vec::with_capacity(apps.len());
        let mut layouts = Vec::with_capacity(usize::from(!apps.is_empty()));
        let mut extra = Vec::new();
        for app in apps {
            let activity = app.activity();
            let usage = activity.usage();
            let channels = [
                Channel::reading(&usage.cpu),
                Channel::reading(&usage.gpu),
                Channel {
                    unit: Unit::Percent,
                    ..Channel::reading(&usage.footprint)
                },
                Channel::reading(&usage.received),
                Channel::reading(&usage.sent),
            ];
            let layout = layout_index(&mut layouts, channels);
            // The native sampler has no per-app GPU or network counters.
            // Preserve any other result, including a zero or a different gap.
            let optional = [
                current_value(&usage.gpu, activity.stamp),
                current_value(&usage.received, activity.stamp),
                current_value(&usage.sent, activity.stamp),
            ];
            rows.push(Row {
                identity: Arc::clone(&app.identity),
                layout,
                cpu: current_value(&usage.cpu, activity.stamp),
                ram: activity.percent(Resource::Ram),
                extra: (optional != UNSUPPORTED).then(|| {
                    extra.push(optional);
                    extra.len() - 1
                }),
            });
        }
        // Native sweeps are already in owner order. Other producers need
        // not be; only sort the index, never the presentation itself.
        if !rows.is_sorted_by(|a, b| a.identity.owner <= b.identity.owner) {
            rows.sort_by(|a, b| a.identity.owner.cmp(&b.identity.owner));
        }
        Self {
            rows,
            layouts,
            extra,
        }
    }

    #[cfg(all(test, debug_assertions))]
    pub(super) fn payload_bytes(&self) -> usize {
        self.rows.capacity() * size_of::<Row>()
            + self.extra.capacity() * size_of::<[Observation<f64>; 3]>()
            + layout_bytes(&self.layouts)
    }
}

impl TrendFrame {
    pub(super) fn datum<'a>(&'a self, key: &'a TrendKey) -> Option<TrendView<'a>> {
        let (owner, column) = match key {
            TrendKey::App(owner, resource) => (owner, resource.ix()),
            TrendKey::AppReceived(owner) => (owner, RECEIVED),
            TrendKey::AppSent(owner) => (owner, SENT),
            TrendKey::Resource(Resource::Cpu) => return Some(self.sample.cpu.view()),
            TrendKey::Resource(Resource::Ram) => return Some(self.sample.ram.view()),
            TrendKey::Power(PowerPoint::BatteryFlow) => {
                return self.battery.as_ref().map(TrendDatum::view);
            }
            TrendKey::Incoming(scope) => return self.transfers.get(key, scope, 0),
            TrendKey::Outgoing(scope) => return self.transfers.get(key, scope, 1),
            TrendKey::Resource(Resource::Gpu) | TrendKey::Power(_) => {
                return self
                    .values
                    .iter()
                    .find(|d| &d.key == key)
                    .map(TrendDatum::view);
            }
        };
        let rows = &self.apps.rows;
        let ix = rows.partition_point(|row| &row.identity.owner < owner);
        let row = rows.get(ix).filter(|row| &row.identity.owner == owner)?;
        let channel = &self.apps.layouts[row.layout][column];
        let extra = || row.extra.map_or(&UNSUPPORTED, |ix| &self.apps.extra[ix]);
        let value = match column {
            RECEIVED => extra()[1],
            SENT => extra()[2],
            c if c == Resource::Gpu.ix() => extra()[0],
            c if c == Resource::Cpu.ix() => row.cpu,
            _ => row.ram,
        };
        Some(TrendView {
            key,
            source: &channel.source,
            window: channel.window,
            unit: channel.unit,
            value,
        })
    }
}
