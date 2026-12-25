use super::super::{
    MAX_LEADERS, MAX_NAME, SpikeLeader, SpikeMeasurement, SpikeReading, SpikeSummary, SpikeValue,
    invalid, safe_name,
};
use std::{
    io,
    time::{Duration, SystemTime},
};

pub(super) const RECORD_FIXED: usize = 8 + 4 + 1 + 8 + 8 + 1;
pub(super) const RECORD_MAX: usize = RECORD_FIXED + MAX_LEADERS * (1 + MAX_NAME + 8);

pub(super) fn encode(record: &SpikeSummary, file: &mut Vec<u8>) -> io::Result<()> {
    let reading = record.reading();
    let utc = reading
        .first_at
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let size = RECORD_FIXED
        + record
            .leaders()
            .iter()
            .map(|leader| 1 + leader.name.len() + 8)
            .sum::<usize>();
    file.extend_from_slice(&u16::try_from(size).map_err(io::Error::other)?.to_le_bytes());
    file.extend_from_slice(&utc.as_secs().to_le_bytes());
    file.extend_from_slice(&utc.subsec_nanos().to_le_bytes());
    let (tag, raw_value) = match reading.measurement {
        SpikeMeasurement::Measured(SpikeValue::CpuPercent(value)) => (0, value.to_bits()),
        SpikeMeasurement::Measured(SpikeValue::RamBytes(value)) => (1, value),
        SpikeMeasurement::RamPressureOnly => (2, 0),
    };
    file.push(tag);
    file.extend_from_slice(&raw_value.to_le_bytes());
    file.extend_from_slice(&reading.sustained_seconds.to_le_bytes());
    file.push(u8::try_from(record.leaders().len()).map_err(io::Error::other)?);
    for leader in record.leaders() {
        file.push(u8::try_from(leader.name.len()).map_err(io::Error::other)?);
        file.extend_from_slice(leader.name.as_bytes());
        let value = match leader.value {
            SpikeValue::CpuPercent(percent) => percent.to_bits(),
            SpikeValue::RamBytes(bytes) => bytes,
        };
        file.extend_from_slice(&value.to_le_bytes());
    }
    Ok(())
}

pub(super) fn decode(mut bytes: &[u8]) -> io::Result<SpikeSummary> {
    let seconds = u64::from_le_bytes(take(&mut bytes)?);
    let nanos = u32::from_le_bytes(take(&mut bytes)?);
    if nanos >= 1_000_000_000 {
        return Err(invalid("invalid spike UTC nanoseconds"));
    }
    let first_at = SystemTime::UNIX_EPOCH
        .checked_add(Duration::new(seconds, nanos))
        .ok_or_else(|| invalid("invalid spike UTC time"))?;
    let [tag] = take(&mut bytes)?;
    let raw_value = u64::from_le_bytes(take(&mut bytes)?);
    let measurement = match tag {
        0 => SpikeMeasurement::Measured(SpikeValue::CpuPercent(f64::from_bits(raw_value))),
        1 => SpikeMeasurement::Measured(SpikeValue::RamBytes(raw_value)),
        2 if raw_value == 0 => SpikeMeasurement::RamPressureOnly,
        _ => return Err(invalid("unknown spike metric")),
    };
    let sustained_seconds = u64::from_le_bytes(take(&mut bytes)?);
    let [count] = take(&mut bytes)?;
    let count = usize::from(count);
    if count > MAX_LEADERS {
        return Err(invalid("too many spike leaders"));
    }
    let mut names = [None; MAX_LEADERS];
    for entry in names.iter_mut().take(count) {
        let [name_len] = take(&mut bytes)?;
        let (name, rest) = bytes
            .split_at_checked(usize::from(name_len))
            .ok_or_else(|| invalid("truncated spike name"))?;
        let name = std::str::from_utf8(name)
            .ok()
            .filter(|name| safe_name(name))
            .ok_or_else(|| invalid("unsafe spike name"))?;
        bytes = rest;
        let value = u64::from_le_bytes(take(&mut bytes)?);
        let value = match measurement {
            SpikeMeasurement::Measured(SpikeValue::CpuPercent(_)) => {
                SpikeValue::CpuPercent(f64::from_bits(value))
            }
            SpikeMeasurement::Measured(SpikeValue::RamBytes(_))
            | SpikeMeasurement::RamPressureOnly => SpikeValue::RamBytes(value),
        };
        *entry = Some((name, value));
    }
    if !bytes.is_empty() {
        return Err(invalid("trailing bytes in spike record"));
    }
    let leaders = names
        .into_iter()
        .flatten()
        .map(|(name, value)| SpikeLeader {
            name: name.to_owned(),
            value,
        })
        .collect();
    SpikeSummary::validated(
        SpikeReading {
            first_at,
            measurement,
            sustained_seconds,
        },
        leaders,
    )
}

fn take<const N: usize>(bytes: &mut &[u8]) -> io::Result<[u8; N]> {
    let (value, rest) = bytes
        .split_first_chunk()
        .ok_or_else(|| invalid("truncated spike field"))?;
    *bytes = rest;
    Ok(*value)
}
