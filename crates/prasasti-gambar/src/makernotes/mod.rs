//! Camera maker notes, read through tables generated from the reference.

mod convert;
mod table;
mod tables;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use regex::bytes::Regex;

use crate::{ByteOrder, Group, Metadata, Rational, ReadOptions, Tag, Value};

use self::table::{Compare, Cond, Conv, Count, Facts, Format, Info, Process, Table};

/// What the conditions see about the camera and the tag.
struct Context<'a> {
    facts: Facts<'a>,
    order: ByteOrder,
    unknown: bool,
    /// Values kept by earlier tags, the reference's `$$self{...}`.
    state: RefCell<HashMap<&'static str, f64>>,
}

/// Reads a maker note. `data` is the MakerNote field and `at` its offset in
/// the TIFF block, which the vendor's own offsets are relative to.
pub(crate) fn extract(
    data: &[u8],
    at: u64,
    order: ByteOrder,
    make: &str,
    model: &str,
    output: &mut Metadata,
    options: &ReadOptions,
) {
    let context = Context {
        facts: Facts { model },
        order,
        unknown: options.unknown_tags,
        state: RefCell::default(),
    };
    // shortcut: only Canon notes are read and their byte order is the EXIF
    // one, add the reference's MakerNotes.pm detection table per vendor
    if make.starts_with("Canon") {
        ifd(&tables::CANON_MAIN, data, at, &context, output);
    }
}

fn regex_matches(pattern: &'static str, haystack: &[u8]) -> bool {
    static CACHE: LazyLock<Mutex<HashMap<&'static str, Option<Regex>>>> =
        LazyLock::new(Mutex::default);
    let mut cache = CACHE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    cache
        .entry(pattern)
        .or_insert_with(|| Regex::new(pattern).ok())
        .as_ref()
        .is_some_and(|regex| regex.is_match(haystack))
}

fn holds(condition: &Cond, context: &Context, bytes: &[u8], count: usize) -> bool {
    match condition {
        Cond::Always => true,
        Cond::Model(pattern, want) => {
            regex_matches(pattern, context.facts.model.as_bytes()) == *want
        }
        Cond::State(name) => context
            .state
            .borrow()
            .get(name)
            .is_some_and(|value| *value != 0.0),
        Cond::StateCompare(name, compare, n) => context
            .state
            .borrow()
            .get(name)
            .is_some_and(|value| compared(*compare, *value, *n)),
        Cond::Remember(name) => {
            context.state.borrow_mut().insert(name, count as f64);
            count != 0
        }
        Cond::Bytes(pattern) => regex_matches(pattern, bytes),
        Cond::Count(compare, n) => compared(*compare, count as f64, *n as f64),
        Cond::All(items) => items.iter().all(|item| holds(item, context, bytes, count)),
        Cond::Any(items) => items.iter().any(|item| holds(item, context, bytes, count)),
        Cond::Not(item) => !holds(item, context, bytes, count),
        // shortcut: conditions on state the reference keeps while reading
        // fail, port them when a fixture needs one
        Cond::Unported => false,
    }
}

fn compared(compare: Compare, left: f64, right: f64) -> bool {
    match compare {
        Compare::Eq => left == right,
        Compare::Ne => left != right,
        Compare::Lt => left < right,
        Compare::Le => left <= right,
        Compare::Gt => left > right,
    }
}

fn select<'t>(
    table: &'t Table,
    id: i64,
    context: &Context,
    bytes: &[u8],
    count: usize,
) -> Option<&'t Info> {
    let index = table
        .tags
        .binary_search_by_key(&id, |entry| entry.id)
        .ok()?;
    table.tags[index]
        .infos
        .iter()
        .find(|info| holds(&info.condition, context, bytes, count))
}

fn tiff_format(kind: u16) -> Option<Format> {
    Some(match kind {
        1 => Format::Int8u,
        2 => Format::String,
        3 => Format::Int16u,
        4 | 13 => Format::Int32u,
        5 => Format::Rational64u,
        6 => Format::Int8s,
        7 => Format::Undef,
        8 => Format::Int16s,
        9 => Format::Int32s,
        10 => Format::Rational64s,
        11 => Format::Float,
        12 => Format::Double,
        _ => return None,
    })
}

fn ifd(table: &Table, data: &[u8], at: u64, context: &Context, output: &mut Metadata) {
    let order = context.order;
    let Some(count) = data.get(..2).map(|bytes| usize::from(order.u16(bytes))) else {
        return;
    };
    for raw in data
        .get(2..2 + count * 12)
        .unwrap_or_default()
        .as_chunks::<12>()
        .0
    {
        let id = order.u16(raw);
        let Some(kind) = tiff_format(order.u16(&raw[2..])) else {
            continue;
        };
        let items = order.u32(&raw[4..]) as usize;
        let Some(size) = items.checked_mul(kind.width()) else {
            continue;
        };
        let value = if size <= 4 {
            &raw[8..8 + size]
        } else {
            // shortcut: values outside the maker note are skipped, read them
            // through the TIFF block when a file points there
            let offset = u64::from(order.u32(&raw[8..]));
            let Some(value) = offset
                .checked_sub(at)
                .and_then(|start| usize::try_from(start).ok())
                .and_then(|start| data.get(start..start.checked_add(size)?))
            else {
                continue;
            };
            value
        };
        let Some(info) = select(table, id.into(), context, value, items) else {
            if context.unknown {
                let mut tag = Tag::new(
                    Group::MakerNotes,
                    format!("{}_0x{id:04x}", table.group),
                    decode(kind, value, items, order),
                );
                tag.location = Some(table.group.into());
                output.tags.push(tag);
            }
            continue;
        };
        if let Some(sub) = info.sub {
            if !info.unknown || context.unknown {
                directory(sub, value, context, output);
            }
            continue;
        }
        if info.unknown && !context.unknown {
            continue;
        }
        let format = info.format.unwrap_or(kind);
        let width = format.width();
        let raw_value = decode(format, value, size / width, order);
        found(table, info, raw_value, context, output);
    }
}

fn directory(table: &Table, data: &[u8], context: &Context, output: &mut Metadata) {
    match table.process {
        Process::Ifd => ifd(table, data, 0, context, output),
        Process::Binary => binary(table, data, context, output),
        Process::Serial => serial(table, data, context, output),
        Process::Unported => {}
    }
}

/// The number of values an entry holds, from its count and earlier values.
fn resolve(count: Count, values: &HashMap<i64, Value>, rest: usize) -> Option<usize> {
    let earlier = |index| match values.get(&index)? {
        Value::Signed(value) => usize::try_from(*value).ok(),
        Value::Unsigned(value) => usize::try_from(*value).ok(),
        _ => None,
    };
    match count {
        Count::Default => Some(1),
        Count::Fixed(n) => Some(n),
        Count::Value(index) => earlier(index),
        Count::Words(index, add) => Some(earlier(index)?.div_ceil(16) + add),
        Count::Rest => Some(rest),
    }
}

fn binary(table: &Table, data: &[u8], context: &Context, output: &mut Metadata) {
    let step = table.format.width();
    let mut values = HashMap::new();
    for entry in table.tags {
        let Some(offset) = usize::try_from(entry.id)
            .ok()
            .filter(|_| entry.id >= table.first_entry)
            .and_then(|id| id.checked_mul(step))
            .filter(|offset| *offset < data.len())
        else {
            continue;
        };
        let bytes = &data[offset..];
        let Some(info) = entry
            .infos
            .iter()
            .find(|info| holds(&info.condition, context, bytes, 1))
        else {
            continue;
        };
        let format = info.format.unwrap_or(table.format);
        let width = format.width();
        let Some(count) = resolve(info.count, &values, bytes.len() / width) else {
            continue;
        };
        let Some(field) = bytes.get(..count * width) else {
            continue;
        };
        let value = decode(format, field, count, context.order);
        values.insert(entry.id, value.clone());
        if let Some(sub) = info.sub {
            directory(sub, field, context, output);
        } else if !info.unknown || context.unknown {
            found(table, info, value, context, output);
        }
    }
}

/// Canon's serial data: each value follows the last, and a value's count may
/// come from an earlier one. Reading stops at the first tag that cannot be.
fn serial(table: &Table, data: &[u8], context: &Context, output: &mut Metadata) {
    let mut values = HashMap::new();
    let mut at = 0;
    for (index, entry) in table.tags.iter().enumerate() {
        if entry.id != index as i64 {
            break;
        }
        let bytes = data.get(at..).unwrap_or_default();
        let Some(info) = entry
            .infos
            .iter()
            .find(|info| holds(&info.condition, context, bytes, 1))
        else {
            break;
        };
        let format = info.format.unwrap_or(table.format);
        let width = format.width();
        let rest = bytes.len() / width;
        let count = match (info.format, info.count) {
            (Some(Format::String), Count::Default) => rest,
            (_, count) => match resolve(count, &values, rest) {
                Some(count) => count,
                None => break,
            },
        };
        let Some(field) = bytes.get(..count * width) else {
            break;
        };
        at += field.len();
        let value = decode(format, field, count, context.order);
        values.insert(entry.id, value.clone());
        if let Some(sub) = info.sub {
            directory(sub, field, context, output);
        } else if count > 0 && (!info.unknown || context.unknown) {
            found(table, info, value, context, output);
        }
    }
}

fn decode(format: Format, bytes: &[u8], count: usize, order: ByteOrder) -> Value {
    let swapped = match order {
        ByteOrder::Little => ByteOrder::Big,
        ByteOrder::Big => ByteOrder::Little,
    };
    match format {
        Format::String => {
            let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
            return Value::Text(String::from_utf8_lossy(&bytes[..end]).into_owned());
        }
        Format::Undef => return Value::Bytes(bytes.to_vec()),
        _ => {}
    }
    let width = format.width();
    let mut values = bytes
        .chunks_exact(width)
        .take(count)
        .map(|item| match format {
            Format::Int8u => Value::Unsigned(item[0].into()),
            Format::Int8s => Value::Signed((item[0] as i8).into()),
            Format::Int16u => Value::Unsigned(order.u16(item).into()),
            Format::Int16s => Value::Signed((order.u16(item) as i16).into()),
            Format::Int16uRev => Value::Unsigned(swapped.u16(item).into()),
            Format::Int32u => Value::Unsigned(order.u32(item).into()),
            Format::Int32s => Value::Signed((order.u32(item) as i32).into()),
            Format::Rational32u => Value::Rational(Rational::new(
                order.u16(item).into(),
                order.u16(&item[2..]).into(),
            )),
            Format::Rational64u => Value::Rational(Rational::new(
                order.u32(item).into(),
                order.u32(&item[4..]).into(),
            )),
            Format::Rational64s => Value::Rational(Rational::new(
                (order.u32(item) as i32).into(),
                (order.u32(&item[4..]) as i32).into(),
            )),
            Format::Float => Value::Float(f32::from_bits(order.u32(item)).into()),
            Format::Double => Value::Float(f64::from_bits(order.u64(item))),
            Format::String | Format::Undef => unreachable!(),
        });
    if count == 1 {
        values.next().unwrap_or(Value::List(Vec::new()))
    } else {
        Value::List(values.collect())
    }
}

/// The outcome of one conversion.
enum Converted {
    /// No conversion, or one without a port: the value stays.
    Same,
    /// The reference's `undef`.
    Undef,
    Value(Value),
}

fn apply(conv: &Conv, value: &Value, facts: &Facts) -> Converted {
    match conv {
        Conv::None | Conv::Unported => Converted::Same,
        Conv::Fn(port) => port(value, facts).map_or(Converted::Undef, Converted::Value),
        Conv::UndefIf(compare, n) => match value.as_f64() {
            Some(number) if compared(*compare, number, *n) => Converted::Undef,
            _ => Converted::Same,
        },
        Conv::Arith(steps) => match value.as_f64() {
            Some(start) => {
                let result = steps.iter().fold(start, |value, (op, n)| match op {
                    '*' => value * n,
                    '/' => value / n,
                    '+' => value + n,
                    _ => value - n,
                });
                Converted::Value(if result.fract() == 0.0 && result.abs() < 9e15 {
                    Value::Signed(result as i64)
                } else {
                    Value::Float(result)
                })
            }
            None => Converted::Same,
        },
        Conv::Text(prefix, suffix) => Converted::Value(format!("{prefix}{value}{suffix}").into()),
        Conv::Map {
            entries,
            bits,
            hex,
            other,
        } => {
            let key = value.to_string();
            if let Some((_, label)) = entries.iter().find(|(entry, _)| *entry == key) {
                return Converted::Value((*label).into());
            }
            if let Some(other) = other
                && let Some(converted) = other(value, facts)
            {
                return Converted::Value(converted);
            }
            if !bits.is_empty()
                && let Some(number) = value.as_f64()
            {
                let number = number as i64 as u64;
                let labels: Vec<String> = (0..32)
                    .filter(|bit| number >> bit & 1 != 0)
                    .map(|bit| {
                        bits.iter()
                            .find(|(known, _)| *known == bit)
                            .map_or_else(|| format!("[{bit}]"), |(_, label)| (*label).into())
                    })
                    .collect();
                return Converted::Value(if labels.is_empty() {
                    "(none)".into()
                } else {
                    labels.join(", ").into()
                });
            }
            Converted::Value(
                match (hex, value.as_f64()) {
                    (true, Some(number)) => format!("Unknown (0x{:x})", number as i64),
                    _ => format!("Unknown ({key})"),
                }
                .into(),
            )
        }
        Conv::List(convs) => {
            let Value::List(items) = value else {
                return convs
                    .first()
                    .map_or(Converted::Same, |conv| apply(conv, value, facts));
            };
            let items = items
                .iter()
                .enumerate()
                .map(
                    |(index, item)| match convs.get(index).map(|conv| apply(conv, item, facts)) {
                        Some(Converted::Value(converted)) => converted,
                        _ => item.clone(),
                    },
                )
                .collect();
            Converted::Value(Value::List(items))
        }
    }
}

fn found(table: &Table, info: &Info, raw: Value, context: &Context, output: &mut Metadata) {
    let facts = &context.facts;
    if let (Some(name), Some(number)) = (info.store, raw.as_f64()) {
        context.state.borrow_mut().insert(name, number);
    }
    let raw = match apply(&info.raw_conv, &raw, facts) {
        Converted::Undef => return,
        Converted::Same => raw,
        Converted::Value(value) => value,
    };
    let mut tag = Tag::new(Group::MakerNotes, info.name, raw);
    tag.location = Some(table.group.into());
    if let Converted::Value(value) = apply(&info.value_conv, &tag.raw, facts) {
        tag.converted = Some(value);
    }
    let value = tag.converted.as_ref().unwrap_or(&tag.raw);
    match apply(&info.print_conv, value, facts) {
        Converted::Value(printed) => tag.display = Some(printed.to_string()),
        // the reference prints an undefined print conversion as the value
        Converted::Same | Converted::Undef => {}
    }
    output.tags.push(tag);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every generated regex compiles, so a condition never fails silently.
    #[test]
    fn generated_conditions_compile() {
        fn check(condition: &Cond) {
            match condition {
                Cond::Model(pattern, _) | Cond::Bytes(pattern) => {
                    Regex::new(pattern).unwrap_or_else(|error| panic!("{pattern}: {error}"));
                }
                Cond::All(items) | Cond::Any(items) => items.iter().for_each(check),
                Cond::Not(item) => check(item),
                _ => {}
            }
        }
        for table in tables::ALL {
            for entry in table.tags {
                entry.infos.iter().for_each(|info| check(&info.condition));
            }
        }
    }
}
