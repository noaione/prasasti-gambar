//! The shapes of the generated maker-note tables in `tables.rs`.

use crate::Value;

/// What a ported snippet may read besides the value.
pub(crate) struct Facts<'a> {
    pub model: &'a str,
}

/// A ported snippet; `None` is the reference's `undef`.
pub(crate) type Port = fn(&Value, &Facts) -> Option<Value>;

pub(crate) struct Table {
    /// The family 1 group of the tags.
    pub group: &'static str,
    pub process: Process,
    /// The default format of a binary table.
    pub format: Format,
    pub first_entry: i64,
    /// Sorted by id.
    pub tags: &'static [Entry],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Process {
    Ifd,
    Binary,
    /// Values one after another, sized by earlier values.
    Serial,
    /// A reference processor without a port.
    Unported,
}

pub(crate) struct Entry {
    pub id: i64,
    /// Alternatives in order; the first whose condition holds is used.
    pub infos: &'static [Info],
}

pub(crate) struct Info {
    pub name: &'static str,
    pub format: Option<Format>,
    pub count: Count,
    pub condition: Cond,
    pub raw_conv: Conv,
    pub value_conv: Conv,
    pub print_conv: Conv,
    pub sub: Option<&'static Table>,
    /// Shown only when unknown tags are requested.
    pub unknown: bool,
    /// Keeps the raw value for later conditions, the reference's `DataMember`.
    pub store: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Format {
    Int8u,
    Int8s,
    Int16u,
    Int16s,
    /// int16u with its two bytes swapped.
    Int16uRev,
    Int32u,
    Int32s,
    Rational32u,
    Rational64u,
    Rational64s,
    Float,
    Double,
    String,
    Undef,
}

impl Format {
    pub fn width(self) -> usize {
        match self {
            Self::Int8u | Self::Int8s | Self::String | Self::Undef => 1,
            Self::Int16u | Self::Int16s | Self::Int16uRev => 2,
            Self::Int32u | Self::Int32s | Self::Float | Self::Rational32u => 4,
            Self::Double | Self::Rational64u | Self::Rational64s => 8,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Count {
    /// One value, or the whole field in an IFD.
    Default,
    Fixed(usize),
    /// `$val{index}`: a value read earlier in the same directory.
    Value(i64),
    /// `int(($val{index}+15)/16)+add`: 16-bit words of a bit field.
    Words(i64, usize),
    /// `$size`: the rest of the directory.
    Rest,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Cond {
    Always,
    /// A regex over the camera model; `true` means it must match.
    Model(&'static str, bool),
    /// A regex over the tag's raw bytes.
    Bytes(&'static str),
    /// The entry's value count.
    Count(Compare, usize),
    /// A value kept by an earlier tag is set and not zero.
    State(&'static str),
    StateCompare(&'static str, Compare, f64),
    /// `$$self{name} = $count`: keeps the count and holds when it is not zero.
    Remember(&'static str),
    All(&'static [Cond]),
    Any(&'static [Cond]),
    Not(&'static Cond),
    Unported,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Compare {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
}

#[derive(Clone, Copy)]
pub(crate) enum Conv {
    None,
    /// A lookup table keyed by the value's text; `hex` prints misses in hex.
    Map {
        entries: &'static [(&'static str, &'static str)],
        bits: &'static [(u32, &'static str)],
        hex: bool,
        /// The reference's `OTHER` handler for values not in the table.
        other: Option<Port>,
    },
    /// `$val OP n ? undef : $val`: undefined when the comparison holds.
    UndefIf(Compare, f64),
    /// `$val * a / b + c`: operations applied left to right.
    Arith(&'static [(char, f64)]),
    /// `"prefix$valsuffix"`
    Text(&'static str, &'static str),
    /// One conversion per space-separated value.
    List(&'static [Conv]),
    Fn(Port),
    Unported,
}
