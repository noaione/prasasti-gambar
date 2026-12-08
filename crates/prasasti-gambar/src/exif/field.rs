use std::borrow::Cow;

use crate::{ByteOrder, Rational, Value};

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
pub(crate) enum Kind {
    Byte = 1,
    Ascii = 2,
    Short = 3,
    Long = 4,
    Rational = 5,
    SignedByte = 6,
    Undefined = 7,
    SignedShort = 8,
    SignedLong = 9,
    SignedRational = 10,
    Float = 11,
    Double = 12,
    Ifd = 13,
    /// BigTIFF types.
    Long8 = 16,
    SignedLong8 = 17,
    Ifd8 = 18,
}

impl Kind {
    pub fn from_id(id: u16) -> Option<Self> {
        Some(match id {
            1 => Self::Byte,
            2 => Self::Ascii,
            3 => Self::Short,
            4 => Self::Long,
            5 => Self::Rational,
            6 => Self::SignedByte,
            7 => Self::Undefined,
            8 => Self::SignedShort,
            9 => Self::SignedLong,
            10 => Self::SignedRational,
            11 => Self::Float,
            12 => Self::Double,
            13 => Self::Ifd,
            16 => Self::Long8,
            17 => Self::SignedLong8,
            18 => Self::Ifd8,
            _ => return None,
        })
    }

    /// The reference's name for the type, as conditions compare it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Byte => "int8u",
            Self::Ascii => "string",
            Self::Short => "int16u",
            Self::Long => "int32u",
            Self::Rational => "rational64u",
            Self::SignedByte => "int8s",
            Self::Undefined => "undef",
            Self::SignedShort => "int16s",
            Self::SignedLong => "int32s",
            Self::SignedRational => "rational64s",
            Self::Float => "float",
            Self::Double => "double",
            Self::Ifd => "ifd",
            Self::Long8 => "int64u",
            Self::SignedLong8 => "int64s",
            Self::Ifd8 => "ifd64",
        }
    }

    pub fn width(self) -> usize {
        match self {
            Self::Byte | Self::SignedByte | Self::Ascii | Self::Undefined => 1,
            Self::Short | Self::SignedShort => 2,
            Self::Long | Self::SignedLong | Self::Float | Self::Ifd => 4,
            Self::Rational
            | Self::SignedRational
            | Self::Double
            | Self::Long8
            | Self::SignedLong8
            | Self::Ifd8 => 8,
        }
    }

    pub fn decode(self, bytes: &[u8], order: ByteOrder) -> Value {
        match self {
            Self::Ascii => return Value::Text(text(bytes)),
            Self::Undefined => return Value::Bytes(bytes.to_vec()),
            _ => {}
        }
        if bytes.len() / self.width() > 1024 {
            return Value::Bytes(bytes.to_vec());
        }
        let mut values = bytes.chunks_exact(self.width()).map(|item| match self {
            Self::Byte => Value::Unsigned(item[0].into()),
            Self::SignedByte => Value::Signed((item[0] as i8).into()),
            Self::Short => Value::Unsigned(order.u16(item).into()),
            Self::SignedShort => Value::Signed((order.u16(item) as i16).into()),
            Self::Long | Self::Ifd => Value::Unsigned(order.u32(item).into()),
            Self::SignedLong => Value::Signed((order.u32(item) as i32).into()),
            Self::Rational => Value::Rational(Rational::new(
                order.u32(item).into(),
                order.u32(&item[4..]).into(),
            )),
            Self::SignedRational => Value::Rational(Rational::new(
                (order.u32(item) as i32).into(),
                (order.u32(&item[4..]) as i32).into(),
            )),
            Self::Float => Value::Float(f32::from_bits(order.u32(item)).into()),
            Self::Double => Value::Float(f64::from_bits(order.u64(item))),
            Self::Long8 | Self::Ifd8 => Value::Unsigned(order.u64(item)),
            Self::SignedLong8 => Value::Signed(order.u64(item) as i64),
            Self::Ascii | Self::Undefined => unreachable!(),
        });
        if values.len() == 1 {
            values.next().expect("one complete TIFF element")
        } else {
            Value::List(values.collect())
        }
    }

    pub fn encode(self, value: &Value, order: ByteOrder) -> Option<Vec<u8>> {
        if let (Self::Ascii, Value::Text(text)) = (self, value) {
            if text.as_bytes().contains(&0) {
                return None;
            }
            let mut bytes = text.as_bytes().to_vec();
            bytes.push(0);
            return Some(bytes);
        }
        if let (Self::Undefined, Value::Bytes(bytes)) = (self, value) {
            return Some(bytes.clone());
        }

        let items = match value {
            Value::List(items) if !items.is_empty() => items.as_slice(),
            Value::List(_) => return None,
            item => std::slice::from_ref(item),
        };
        let signed = |item: &Value| -> Option<i64> {
            match item {
                Value::Signed(value) => Some(*value),
                Value::Unsigned(value) => i64::try_from(*value).ok(),
                _ => None,
            }
        };
        let mut output = Vec::new();
        for item in items {
            match self {
                Self::Byte => output.push(u8::try_from(item.as_u64()?).ok()?),
                Self::SignedByte => output.push(i8::try_from(signed(item)?).ok()? as u8),
                Self::Short => output.extend(order.put16(u16::try_from(item.as_u64()?).ok()?)),
                Self::SignedShort => {
                    output.extend(order.put16(i16::try_from(signed(item)?).ok()? as u16))
                }
                Self::Long => output.extend(order.put32(u32::try_from(item.as_u64()?).ok()?)),
                Self::SignedLong => {
                    output.extend(order.put32(i32::try_from(signed(item)?).ok()? as u32))
                }
                Self::Float => {
                    let number = item.as_f64().filter(|number| number.is_finite())?;
                    output.extend(order.put32((number as f32).to_bits()));
                }
                Self::Double => {
                    let number = item.as_f64().filter(|number| number.is_finite())?;
                    output.extend(order.put64(number.to_bits()));
                }
                Self::Rational | Self::SignedRational => {
                    let value = match item {
                        Value::Rational(value) if value.denominator > 0 => *value,
                        Value::Unsigned(value) => Rational::new(i64::try_from(*value).ok()?, 1),
                        Value::Signed(value) => Rational::new(*value, 1),
                        Value::Float(number) if number.is_finite() => {
                            let max = if matches!(self, Self::Rational) {
                                if *number < 0.0 {
                                    return None;
                                }
                                u32::MAX
                            } else {
                                i32::MAX as u32
                            };
                            let (numerator, denominator) = crate::number::rationalize(*number, max);
                            Rational::new(numerator, denominator)
                        }
                        _ => return None,
                    };
                    let pair = if matches!(self, Self::Rational) {
                        [
                            u32::try_from(value.numerator).ok()?,
                            u32::try_from(value.denominator).ok()?,
                        ]
                    } else {
                        [
                            i32::try_from(value.numerator).ok()? as u32,
                            i32::try_from(value.denominator).ok()? as u32,
                        ]
                    };
                    for component in pair {
                        output.extend(order.put32(component));
                    }
                }
                _ => return None,
            }
        }
        Some(output)
    }
}

pub(super) fn text(bytes: &[u8]) -> String {
    let end = bytes
        .iter()
        .position(|byte| *byte == 0)
        .unwrap_or(bytes.len());
    super::interpret::fix_utf8(&bytes[..end])
}

impl ByteOrder {
    pub(crate) fn u16(self, bytes: &[u8]) -> u16 {
        let array = [bytes[0], bytes[1]];
        match self {
            Self::Little => u16::from_le_bytes(array),
            Self::Big => u16::from_be_bytes(array),
        }
    }

    pub(crate) fn u32(self, bytes: &[u8]) -> u32 {
        let array = [bytes[0], bytes[1], bytes[2], bytes[3]];
        match self {
            Self::Little => u32::from_le_bytes(array),
            Self::Big => u32::from_be_bytes(array),
        }
    }

    pub(crate) fn u64(self, bytes: &[u8]) -> u64 {
        let array: [u8; 8] = bytes[..8].try_into().expect("TIFF double has width eight");
        match self {
            Self::Little => u64::from_le_bytes(array),
            Self::Big => u64::from_be_bytes(array),
        }
    }

    pub(crate) fn put16(self, value: u16) -> [u8; 2] {
        match self {
            Self::Little => value.to_le_bytes(),
            Self::Big => value.to_be_bytes(),
        }
    }

    pub(crate) fn put32(self, value: u32) -> [u8; 4] {
        match self {
            Self::Little => value.to_le_bytes(),
            Self::Big => value.to_be_bytes(),
        }
    }

    pub(crate) fn put64(self, value: u64) -> [u8; 8] {
        match self {
            Self::Little => value.to_le_bytes(),
            Self::Big => value.to_be_bytes(),
        }
    }
}

pub(super) struct Entry<'a> {
    pub id: u16,
    pub kind: Kind,
    pub count: u32,
    pub data: Cow<'a, [u8]>,
    pub child: Option<Box<super::Directory<'a>>>,
    pub sub_ifds: Vec<(usize, super::Directory<'a>)>,
    /// Where an out-of-line value starts in the TIFF block, else 0.
    pub offset: u64,
}

impl Entry<'_> {
    pub fn owned(id: u16, kind: Kind, data: Vec<u8>) -> Self {
        let count =
            u32::try_from(data.len() / kind.width()).expect("entry size checked before allocation");
        Self {
            id,
            kind,
            count,
            data: Cow::Owned(data),
            child: None,
            sub_ifds: Vec::new(),
            offset: 0,
        }
    }

    pub fn integer(&self, order: ByteOrder) -> Option<u64> {
        if self.count != 1 {
            return None;
        }
        match self.kind {
            Kind::Short => Some(order.u16(&self.data).into()),
            Kind::Long | Kind::Ifd => Some(order.u32(&self.data).into()),
            Kind::Long8 | Kind::Ifd8 => Some(order.u64(&self.data)),
            _ => None,
        }
    }
}
