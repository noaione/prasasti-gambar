//! Phase One maker notes.

mod tables;

pub(super) use tables::read;

use super::Block;
use crate::Value;

/// The format a 16-byte entry names by its size, as the reference's
/// `@formatName`; an unknown size reads as bytes.
fn phase_one_format(size: Option<i64>) -> &'static str {
    match size {
        Some(1) => "string",
        Some(2) => "int16s",
        Some(4) => "int32s",
        _ => "undef",
    }
}

/// A value read in its entry's format. An `int32s` value whose first word
/// has a float's exponent is read as a float, as the reference guesses.
fn phase_one_value(r: Block, format: &str) -> Value {
    let list = |values: Vec<Value>| match <[Value; 1]>::try_from(values) {
        Ok([value]) => value,
        Err(values) => Value::List(values),
    };
    match format {
        "string" => Value::Text(r.text(0, r.len()).unwrap_or_default()),
        "int16s" => list(
            (0..r.len() / 2)
                .filter_map(|index| r.i16(2 * index).map(Value::Signed))
                .collect(),
        ),
        "int32s" => {
            let float = r
                .i32(0)
                .is_some_and(|word| (121..140).contains(&((word & 0x7f80_0000) >> 23)));
            list(
                (0..r.len() / 4)
                    .filter_map(|index| {
                        if float {
                            r.f32(4 * index).map(Value::Float)
                        } else {
                            r.i32(4 * index).map(Value::Signed)
                        }
                    })
                    .collect(),
            )
        }
        _ => Value::Bytes(r.data().to_vec()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ByteOrder;

    #[test]
    fn int32_values_with_a_float_exponent_read_as_floats() {
        let one = 1.5f32.to_le_bytes();
        assert_eq!(
            phase_one_value(Block::new(&one, ByteOrder::Little), "int32s"),
            Value::Float(1.5)
        );
        let words = [7, 0, 0, 0, 8, 0, 0, 0];
        assert_eq!(
            phase_one_value(Block::new(&words, ByteOrder::Little), "int32s"),
            Value::List(vec![Value::Signed(7), Value::Signed(8)])
        );
    }
}
