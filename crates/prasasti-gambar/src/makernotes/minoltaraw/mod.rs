//! The segments of a Minolta MRW file, read with generated tables.

mod tables;

pub(super) use tables::read;

/// The white balance mode of a RIF segment: the mode in the low nibble, a
/// fine adjustment from -2 to +4 in the high one (`ConvertWBMode`).
fn wb_mode(value: i64) -> String {
    let low = value & 0x0f;
    let mut mode = match low {
        0 => "Auto".to_owned(),
        1 => "Daylight".to_owned(),
        2 => "Cloudy".to_owned(),
        3 => "Tungsten".to_owned(),
        4 => "Flash/Fluorescent".to_owned(),
        5 => "Fluorescent".to_owned(),
        6 => "Shade".to_owned(),
        7 => "User 1".to_owned(),
        8 => "User 2".to_owned(),
        9 => "User 3".to_owned(),
        10 => "Temperature".to_owned(),
        _ => format!("Unknown ({low})"),
    };
    let high = value >> 4;
    if (6..=12).contains(&high) {
        mode += &format!(" ({})", high - 8);
    }
    mode
}

#[cfg(test)]
mod tests {
    use super::wb_mode;

    #[test]
    fn white_balance_modes_carry_their_adjustment() {
        assert_eq!(wb_mode(0x80), "Auto (0)");
        assert_eq!(wb_mode(0x63), "Tungsten (-2)");
        assert_eq!(wb_mode(0x0b), "Unknown (11)");
    }
}
