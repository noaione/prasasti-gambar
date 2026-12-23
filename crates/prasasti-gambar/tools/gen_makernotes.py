"""Generates the maker-note readers in src/makernotes/<vendor>/tables.rs.

    python3 crates/prasasti-gambar/tools/gen_makernotes.py [--report]

Runs tools/dump_tables.pl against the pinned ExifTool and writes Rust code:
one function per tag table, `match` functions for lookup tables, conditions
as `if` expressions and the values earlier tags keep as fields of a `State`
struct. ExifTool is only the data source. Its Perl snippets are not
translated: PORTS names the hand-written Rust for each snippet, and a tag
whose snippet has no port keeps its raw value. `--report` lists those
snippets by use count.
"""

from __future__ import annotations

import collections
import json
import re
import subprocess
import sys
from collections.abc import Callable
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[3]
CRATE = ROOT / "crates/prasasti-gambar"
EXIFTOOL = ROOT / "sandbox/exiftool-13.70/lib"
# each vendor folder and the root tables MakerNotes::Main reads it with
VENDORS = {
    "canon": ["Canon::Main"],
    "casio": ["Casio::Main", "Casio::Type2"],
    "jvc": ["JVC::Main"],
    "fujifilm": ["FujiFilm::Main"],
    "sanyo": ["Sanyo::Main"],
    "hasselblad": ["Hasselblad::Main"],
    "ricoh": ["Ricoh::Main"],
    "motorola": ["Motorola::Main"],
    "ge": ["GE::Main"],
    # with the binary records of FLIR FFF data, read by hand in flir/mod.rs
    "flir": [
        "FLIR::Main",
        "FLIR::Header",
        "FLIR::EmbeddedImage",
        "FLIR::CameraInfo",
        "FLIR::PaletteInfo",
        "FLIR::PiP",
        "FLIR::GPSInfo",
        "FLIR::MeterLink",
        "FLIR::AFF1",
        "FLIR::AFF5",
    ],
    "apple": ["Apple::Main"],
    "olympus": ["Olympus::Main"],
    "panasonic": ["Panasonic::Main"],
    "sigma": ["Sigma::Main"],
    "kodak": ["Kodak::Main"],
    "minolta": ["Minolta::Main"],
    "pentax": ["Pentax::Main", "Pentax::Type2"],
    # NEFInfo is read from tag 0xc7d5 of a NEF or NRW, not from a maker note
    "nikon": ["Nikon::Main", "Nikon::Type2", "Nikon::NEFInfo"],
    "samsung": ["Samsung::Main", "Samsung::Type2"],
    "sony": ["Sony::Main", "Sony::SR2SubIFD"],
    "phaseone": ["PhaseOne::Main"],
    # not maker notes: the CIFF heap of a Canon CRW file
    "canonraw": ["CanonRaw::Main"],
    # not maker notes: the segments of a Minolta MRW file
    "minoltaraw": ["MinoltaRaw::PRD", "MinoltaRaw::WBG", "MinoltaRaw::RIF"],
    # not maker notes: Canon DPP recipe data in VRD and DR4 files and trailers
    "canonvrd": ["CanonVRD::Edit", "CanonVRD::Edit4", "CanonVRD::DR4"],
}
DETECT = "Image::ExifTool::MakerNotes::Main"
# the tags whose lookup the LensID composite reads, with every alternative
LENS_TAGS = {"LensType", "LensType2", "LensType3", "RFLensType"}
# vendors whose tables reach another vendor's, by the vendor that lends its
# hand-written ports
LENDERS = {"canonraw": "canon"}

# Value kinds in the generated code: int (i64), num (f64), rat (Rational),
# text (String), bytes (&[u8]), ints/nums/rats (Vec) and value (Value, an
# IFD entry's own type). A port is (Rust expression, output kind). In the
# expression `$N` is the value as f64, `$I` as i64 and `$V` the value itself.
# Output kinds beyond the value kinds: `filter` keeps the tag when true and
# `opt-<kind>` is the reference's undef on None.
PORTS: dict[str, tuple[str, str]] = {
    "Image::ExifTool::Canon::AFTrackingHistory($val)": (
        "af_tracking_history($V)",
        "opt-value",
    ),
    **{
        f"Image::ExifTool::Canon::AFTrackingHistory128($val{layout})": (
            f"af_tracking_history128($V, {code})",
            "opt-value",
        )
        for code, layout in enumerate(("", ", 1", ", 2"))
    },
    "sub Image::ExifTool::Nikon::FormatString": ("format_string(&$V)", "text"),
    'unpack "H*", pack "C*", split " ", $val': ("hex_bytes(&$V)", "text"),
    'join(" ", reverse split(" ", $val))': ("reversed_words(&$V)", "text"),
    'join " ", unpack "H2H2", $val': ("hex_pair($V)", "text"),
    "sub Image::ExifTool::Sony::ConvLensSpec": ("conv_lens_spec($V)", "text"),
    'my ($a,$b,$c) = (Get32u(\\$val,0), Get8u(\\$val,4), Get8u(\\$val,5)); sprintf("%.2d%.2d%.2d%.2d %d %d 0x%x",($a>>17)&0x1f,($a>>12)&0x1f,($a>>6)&0x3f,$a&0x3f,$b,$c,$a>>22);': (
        "pixel_shift_value(e.block.data(), e.block.order)",
        "opt-text",
    ),
    'my @v=split(" ",$val); $_/=1000 foreach @v; sprintf("%.2f %.2f",$v[0],$v[1])': (
        "thousandths(&$V)",
        "text",
    ),
    "return 0 if $val =~ /^AF_DEBUG_INFO: no valid AF debug info, maybe MF/; "
    "return 1 if $val =~ /^AF_DEBUG_INFO: focus point/; return undef": (
        "af_debug_focus($V)",
        "opt-int",
    ),
    r"$val =~ s/^(\d+) (\d+) (\d+) (\d+) (\d+) (\d+) (\d+)$/Count=$1 Center=$2,$3 Size=$4,$5 Unknown=$6,$7/; $val": (
        "print_af_box(&$V.to_string())",
        "text",
    ),
    "sub Image::ExifTool::Sony::PrintLensSpec": ("print_lens_spec(&$V)", "text"),
    "my @v = unpack('vC*', $val); "
    'return sprintf("%.4d:%.2d:%.2d %.2d:%.2d:%.2d", @v)': ("year_date($V)", "text"),
    "my @v = unpack('C*', $val); return undef unless $v[0] > 0; "
    'return sprintf("20%.2d:%.2d:%.2d %.2d:%.2d:%.2d", @v)': (
        "short_date($V)",
        "opt-text",
    ),
    "my @v = unpack('C*', $val); return sprintf(\"%.2d:%.2d\", @v)": (
        "hour_minute($V)",
        "text",
    ),
    # AFPointDetails' bit fields
    '(($val >> 13) & 0x7) . " " . (($val >> 12) & 0x1) . " " . (($val >> 11) & 0x1) . " " . # subject detect face and eye half press (($val >> 8) & 0x3) . " " . (($val >> 7) & 0x1) . " " . (($val >> 5) & 0x1) . " " . # eye AF face detect x-AF with MF (($val >> 4) & 0x1) . " " . (($val >> 3) & 0x1) . " " . ($val & 0x7)': (
        "af_point_bits($I)",
        "text",
    ),
    "$val =~ s/\\S* //; $val": (
        "$V.to_string().split_once(' ').map_or_else(String::new, |(_, rest)| rest.to_owned())",
        "text",
    ),
    "return 'n/a' if $val =~ /undef/; "
    'sprintf("(%d%%,%d%%) (%d%%,%d%%)", map {$_ * 100} split(" ",$val));': (
        "af_point_selected(&$V)",
        "text",
    ),
    "my ($a,$b) = split ' ',$val; return 'Off' unless $a; "
    '$b = ($b == 1) ? \'Full\' : "1/$b"; return "On ($b strength)";': (
        "manual_flash(&$V.to_string())",
        "text",
    ),
    'sprintf("%s:%s:%s %s:%s:%s.%s", unpack "H4H2H2H2H2H2H2", $val)': (
        "packed_time($V)",
        "text",
    ),
    "return 'none' if $val eq '16777216 16777216'; return 'n/a' if $val =~ /^4194303\\.9/; "
    "my @a = split ' ', $val; sprintf(\"%.2g %.2g\",@a);": (
        "af_point_position(&$V.to_string())",
        "text",
    ),
    'sprintf("%.2f", $val)': ('format!("{:.2}", $N)', "text"),
    'sprintf("%.4f", $val)': ('format!("{:.4}", $N)', "text"),
    '$val eq "9999:99:99 00:00:00" ? "(not set)" : $val': (
        'if $V == "9999:99:99 00:00:00" { "(not set)".to_owned() } else { $V.to_string() }',
        "text",
    ),
    '$val == 65535 ? "n/a" : $val': (
        'if $N == 65535.0 { "n/a".to_owned() } else { $V.to_string() }',
        "text",
    ),
    "$val * 1e-6": ("$N * 1e-6", "num"),
    "$val / 1000000": ("$N / 1e6", "num"),
    'IsInt($val) ? "$val C" : $val': (
        '{ let text = $V.to_string(); if text.parse::<i64>().is_ok() { format!("{text} C") } else { text } }',
        "text",
    ),
    "ConvertUnixTime($val)": ("unix_time($N)", "text"),
    # CanonVRD: tone curve points, the RGGB levels after their count, the
    # version digits, and the gamma values as stops
    "Image::ExifTool::CanonVRD::ToneCurvePrint($val)": (
        "tone_curve_points(&$V)",
        "text",
    ),
    r"$val =~ s/^\d+ //; $val": ("after_first_word(&$V)", "text"),
    r"$val =~ s/^(\d)(\d*)(\d)$/$1.$2.$3/; $val": ("dotted_version($V)", "text"),
    "length($val) == 2 ? undef : $val": ("$V.len() != 2", "filter"),
    "return 0 if $val <= 0; $val = log($val / 4.6875) / log(2) + 1; return abs($val) > 1e-10 ? $val : 0;": (
        "gamma_stops($N, 1.0, 0.0)",
        "num",
    ),
    "return $val if $val <= 0; $val = log($val / 4.6875) / log(2) - 11.77109325169954; return abs($val) > 1e-10 ? $val : 0;": (
        "gamma_stops($N, -11.77109325169954, $N)",
        "num",
    ),
    "return $val if $val <= 0; $val = log($val / 4.6875) / log(2) - 8; return abs($val) > 1e-10 ? $val : 0;": (
        "gamma_stops($N, -8.0, $N)",
        "num",
    ),
    "$val=~s/ .*//; $val": ("first_number(&$V)", "num"),
    r'$val =~ /\d/ ? "$val C" : $val': (
        '{ let shown = $V.to_string(); if shown.bytes().any(|byte| byte.is_ascii_digit()) { format!("{shown} C") } else { shown } }',
        "text",
    ),
    'my @a=split " ",$val;$a[0]*=2;$a[3]*=2;"@a"': (
        "nrw_levels(&$V)",
        "ints",
    ),
    "Image::ExifTool::Nikon::PrintPC($val)": (
        'print_picture_control($I, "Normal", "%+d")',
        "text",
    ),
    r"length($val) > 64 ? \$val : $val": ("long_table($V.clone())", "value"),
    "Image::ExifTool::Canon::PrintAFPoints1D($val)": (
        "print_af_points_1d(e.block.data())",
        "text",
    ),
    "sub Image::ExifTool::CanonCustom::ConvertPfn": (
        'match $I { 0 => "Off".into(), 1 => "On".into(), value => format!("On ({value})") }',
        "text",
    ),
    'Image::ExifTool::Nikon::PrintPC($val,"None")': (
        'print_picture_control($I, "None", "%+d")',
        "text",
    ),
    'Image::ExifTool::Nikon::PrintPC($val,"No Sharpening","%d")': (
        'print_picture_control($I, "No Sharpening", "%d")',
        "text",
    ),
    'Image::ExifTool::Nikon::PrintPC($val,undef,"%.2f",4)': (
        'print_picture_control($I, "Normal", "%.2f")',
        "text",
    ),
    'Image::ExifTool::Nikon::PrintPC($val,"None","%.2f",4)': (
        'print_picture_control($I, "None", "%.2f")',
        "text",
    ),
    r"$val=~s/( 0)+$//; $val": ("trim_retouch_history(&$V)", "text"),
    'my @a=split(" ",$val); $_/=500 foreach @a; join(" ",@a)': (
        "$V.iter().map(|&size| size as f64 / 500.0).collect::<Vec<_>>()",
        "nums",
    ),
    'sprintf("%.3f x %.3f mm", split(" ",$val))': (
        'format!("{:.3} x {:.3} mm", $V.first().copied().unwrap_or(0.0), $V.get(1).copied().unwrap_or(0.0))',
        "text",
    ),
    "$_=$val;s/ /x/;$_": ("$V.to_string().replacen(' ', \"x\", 1)", "text"),
    "my $on = ((($val >> 8) & 0x0f) == 1) ? 'On' : 'Off'; return sprintf('%s (0x%.4x)', $on, $val);": (
        'format!("{} (0x{:04x})", if ($I >> 8) & 0xf == 1 { "On" } else { "Off" }, $I)',
        "text",
    ),
    'my @a = split " ", $val; return ConvertUnixTime($a[0] + $a[1] * 65536 + $a[2] / 1000, 0, 3);': (
        "camera_info_timestamp(&$V)",
        "opt-text",
    ),
    "sub Image::ExifTool::Canon::SwapWords": (
        "$V.iter().map(|&word| (word as u32).rotate_left(16)).collect::<Vec<_>>()",
        "ints",
    ),
    "2 ** ($val / 2)": ("2.0_f64.powf($N / 2.0)", "num"),
    "abs($val)<100 ? 2**(-$val) : 0": (
        "if $N.abs() < 100.0 { 2.0_f64.powf(-$N) } else { 0.0 }",
        "num",
    ),
    'sprintf("%.2f C",$val)': ('format!("{:.2} C", $N)', "text"),
    "my @a = map { sprintf('%.3f', $_) } split ' ', $val; return \"@a\";": (
        'numbers(&Value::from($V.clone())).iter().map(|n| format!("{n:.3}")).collect::<Vec<_>>().join(" ")',
        "text",
    ),
    'my @a=split " ",$val;join " ", map { sprintf("%.5g",$_) } @a': (
        'numbers(&Value::from($V.clone())).iter().map(|n| general(*n, 5)).collect::<Vec<_>>().join(" ")',
        "text",
    ),
    "5 * 2**($val/24)": ("5.0 * 2.0_f64.powf($N / 24.0)", "num"),
    '$val ? sprintf("%.2f m",$val) : "inf"': ("focus_display($N)", "text"),
    "0.01 * 10**($val/40)": ("0.01 * 10.0_f64.powf($N / 40.0)", "num"),
    'sprintf("0x%02x", $val)': ('format!("0x{:02x}", $I)', "text"),
    "2**($val/24)": ("2.0_f64.powf($N / 24.0)", "num"),
    "$val ? 2048 / $val : $val": ("if $N == 0.0 { 0.0 } else { 2048.0 / $N }", "num"),
    '$val=~s/ / x /;"$val um"': (
        'format!("{} um", $V.to_string().replace(\' \', " x "))',
        "text",
    ),
    'my ($a,$b,$c)=unpack("C3",$val); $c ? $a*($b/$c) : 0': (
        "packed_fraction(e.block.data(), false)",
        "num",
    ),
    "$_ = ''; unless ($val & 0x87) { return 'Single-Frame' unless $val; $_ = 'Single-Frame, '; } return $_ . Image::ExifTool::DecodeBits($val, { 0 => 'Continuous', 1 => 'Delay', 2 => 'PC Control', 3 => 'Self-timer', #forum6281 (NC) 4 => 'Exposure Bracketing', 5 => $$self{Model}=~/D70\\b/ ? 'Unused LE-NR Slowdown' : 'Auto ISO', 6 => 'White-Balance Bracketing', 7 => 'IR Control', 8 => 'D-Lighting Bracketing', #forum6281 (NC) 11 => 'Pre-capture', #28 Z9 pre-release burst });": (
        "shooting_mode($I, cx.model)",
        "text",
    ),
    "sub Image::ExifTool::Exif::PrintLensInfo": ("print_lens_info(&$V)", "text"),
    "$_ = $val ? Image::ExifTool::DecodeBits($val, { 0 => 'MF', 1 => 'D', 2 => 'G', 3 => 'VR', 4 => '1', #PH 5 => 'FT-1', #PH/IB 6 => 'E', #PH (electromagnetic aperture mechanism) 7 => 'AF-P', #PH/IB }) : 'AF'; # remove commas and change \"D G\" to just \"G\" s/,//g; s/\\bD G\\b/G/; s/ E\\b// and s/^(G )?/E /; # put \"E\" at the start instead of \"G\" s/ 1// and $_ = \"1 $_\"; # put \"1\" at start s/FT-1 // and $_ .= ' FT-1'; # put \"FT-1\" at end return $_;": (
        "lens_type($I)",
        "text",
    ),
    "$_=$val;s/^0 //;$_": ("print_iso_pair(&$V, false)", "text"),
    '$val ? sprintf("%+.1f",$val) : 0': ("compensation_display($N)", "text"),
    'my ($a,$b,$c)=unpack("c3",$val); $c ? $a*($b/$c) : 0': (
        "packed_fraction(e.block.data(), true)",
        "num",
    ),
    "$_=$val;s/^0 //;s/^1 (\\d+)/Hi $1/;$_": ("print_iso_pair(&$V, true)", "text"),
    "$_=$val;s/^(\\d{2})/$1\\./;s/^0//;$_": ("version_display(&$V)", "text"),
    '$_=$val; /^[\\x00-\\x09]/ and $_=join("",unpack("CCCC",$_)); $_': (
        "version_value(e.block.data())",
        "text",
    ),
    'sprintf("%.1f", $val)': ('format!("{:.1}", $N)', "text"),
    'sprintf("%.0f", $val)': ('format!("{:.0}", $N)', "text"),
    'sprintf("%.2f s",$val) . ($val > 254.5/60 ? " or longer" : "")': (
        "half_press_time($N)",
        "text",
    ),
    '$val =~ /^(\\d{4})(\\d{2})(\\d{2})$/ and return "$1:$2:$3"; # Optio A10 and A20 leave "200" off the year $val =~ /^(\\d)(\\d{2})(\\d{2})$/ and return "200$1:$2:$3"; return "Unknown ($val)";': (
        "manufacture_date(&$V.to_string())",
        "text",
    ),
    '$val ? int($val + 0.5) : "n/a"': (
        'if $N == 0.0 { "n/a".into() } else { (($N + 0.5) as i64).to_string() }',
        "text",
    ),
    "return 0 unless $val; $val = -3 if $val == 29; # -3 is stored as 0x1d return 2**($val/16 + 4);": (
        "guide_number($I)",
        "num",
    ),
    'sprintf("%d (%.1fV, %d%%)",$val,$val*8.18/186,($val-152)*100/34)': (
        "battery_display($I, 152.0, 34.0)",
        "text",
    ),
    'sprintf("%d (%.1fV, %d%%)",$val,$val*8.18/186,($val-155)*100/35)': (
        "battery_display($I, 155.0, 35.0)",
        "text",
    ),
    "$val & 0x01 ? $val * 4 : $val / 2": (
        "if $I & 1 != 0 { $N * 4.0 } else { $N / 2.0 }",
        "num",
    ),
    "2**(($val-1)/32)": ("2.0_f64.powf(($N - 1.0) / 32.0)", "num"),
    "2**(($val+10)/4)": ("2.0_f64.powf(($N + 10.0) / 4.0)", "num"),
    "2**($val/4)": ("2.0_f64.powf($N / 4.0)", "num"),
    'sprintf("%.1f mm", $val)': ('format!("{:.1} mm", $N)', "text"),
    "10*($val>>2) * 4**(($val&0x03)-2)": (
        "10.0 * ($I >> 2) as f64 * 4.0_f64.powi((($I & 3) - 2) as i32)",
        "num",
    ),
    "5 + ($val ^ 0x07) / 2": ("5.0 + ($I ^ 7) as f64 / 2.0", "num"),
    "my @v = split(' ',$val); $v[0] &= 0x0f; $v[1] = $v[2] * 256 + $v[3]; # (always high byte first) return \"$v[0] $v[1]\";": (
        "lens_code(&$V)",
        "text",
    ),
    "($val-64)/8": ("($N - 64.0) / 8.0", "num"),
    "100*exp(($val-32)*log(2)/8)": (
        "100.0 * (($N - 32.0) * std::f64::consts::LN_2 / 8.0).exp()",
        "num",
    ),
    "exp(($val-68)*log(2)/16)": (
        "(($N - 68.0) * std::f64::consts::LN_2 / 16.0).exp()",
        "num",
    ),
    "24*exp(-($val-32)*log(2)/8)": (
        "24.0 * (-($N - 32.0) * std::f64::consts::LN_2 / 8.0).exp()",
        "num",
    ),
    "Image::ExifTool::Pentax::PentaxEv(64-$val)": ("pentax_ev(64 - $I)", "num"),
    "int(100*exp(Image::ExifTool::Pentax::PentaxEv($val-32)*log(2))+0.5)": (
        "(100.0 * (pentax_ev($I - 32) * std::f64::consts::LN_2).exp() + 0.5) as i64",
        "int",
    ),
    "exp(Image::ExifTool::Pentax::PentaxEv($val-68)*log(2)/2)": (
        "(pentax_ev($I - 68) * std::f64::consts::LN_2 / 2.0).exp()",
        "num",
    ),
    "exp(-Image::ExifTool::Pentax::PentaxEv($val-68)*log(2))": (
        "(-pentax_ev($I - 68) * std::f64::consts::LN_2).exp()",
        "num",
    ),
    "sub Image::ExifTool::Pentax::CryptShutterCount": (
        "shutter_count($I, cx.state.pentax_date, cx.state.pentax_time)",
        "opt-int",
    ),
    'length($val) == 4 ? unpack("N",$val) : undef': (
        "pentax_date_code(e.block.data())",
        "opt-int",
    ),
    '$val ? sprintf("%+.1f", $val) : 0': ("compensation_display($N)", "text"),
    "$val =~ s/ .*//; ($val - 50) / 10": (
        "(integers(&$V).first().copied().unwrap_or_default() as f64 - 50.0) / 10.0",
        "num",
    ),
    "($val - 50) / 10": ("($N - 50.0) / 10.0", "num"),
    '$val > 42949 ? "Unknown (Bulb)" : Image::ExifTool::Exif::PrintExposureTime($val)': (
        "exposure_display($N)",
        "text",
    ),
    'length($val)>=3 ? sprintf("%.2d:%.2d:%.2d",unpack("C3",$val)) : "Unknown ($val)"': (
        "time_display(e.block.data())",
        "text",
    ),
    'length($val)==4 ? sprintf("%.4d:%.2d:%.2d",unpack("nC2",$val)) : "Unknown ($val)"': (
        "date_display(e.block.data())",
        "text",
    ),
    'sprintf("%.2d:%.2d",split(" ", $val))': ("month_day(&$V)", "text"),
    'sprintf("%.2d:%.2d:%.2d.%.2d",split(" ", $val))': ("time_created(&$V)", "text"),
    '$val ? "Mode $val" : "Off"': ("stamp_mode($I)", "text"),
    "Image::ExifTool::Minolta::ConvertWhiteBalance($val)": (
        "minolta_white_balance($I)",
        "text",
    ),
    "2 ** (($val-48)/8) * 100": ("2.0_f64.powf(($N - 48.0) / 8.0) * 100.0", "num"),
    "int($val + 0.5)": ("($N + 0.5) as i64", "int"),
    "2 ** ((48-$val)/8)": ("2.0_f64.powf((48.0 - $N) / 8.0)", "num"),
    "2 ** (($val-8)/16)": ("2.0_f64.powf(($N - 8.0) / 16.0)", "num"),
    'sprintf("%.1f mm",$val)': ('format!("{:.1} mm", $N)', "text"),
    'sprintf("%4d:%.2d:%.2d",$val>>16,($val&0xff00)>>8,$val&0xff)': (
        "packed_date($I, 4)",
        "text",
    ),
    'sprintf("%.2d:%.2d:%.2d",$val>>16,($val&0xff00)>>8,$val&0xff)': (
        "packed_date($I, 2)",
        "text",
    ),
    "$val - ($self->{Model}=~/DiMAGE A2/ ? 5 : 3)": (
        '$I - if cx.model.contains("DiMAGE A2") { 5 } else { 3 }',
        "int",
    ),
    "($val - 6) / 3": ("($N - 6.0) / 3.0", "num"),
    "Image::ExifTool::Exif::PrintFraction($val)": ("print_fraction($N)", "text"),
    "$val =~ /^\\0{4}/ ? 'Off' : 'On, ' . (unpack('x44C',$val) & 0x01 ? 'Mode 1' : 'Mode 2')": (
        "stabilization(e.block.data())",
        "text",
    ),
    '$val=~s/ 0 0$//; "$val C"': ("sensor_temperature(&$V.to_string())", "text"),
    '$val ? "$val m" : "inf"': ("distance_display($N)", "text"),
    "my ($a,$b) = split ' ',$val; return 0 if $a == 0xffffffff; return $a / 1000;": (
        "focus_distance_metres(&$V)",
        "num",
    ),
    "$val=~s/(\\S+) (\\S+)/$1 m, $2 ft/; $val": ("manometer_display(&$V)", "text"),
    'my @a=split(" ",$val); $_ /= 10 foreach @a; "@a"': ("manometer(&$V)", "text"),
    'sprintf("Red %+d, Blue %+d", split(" ", $val))': (
        (
            "{ let v: Vec<i64> = integers(&$V).into_iter().chain([0; 2]).take(2).collect(); "
            'format!("Red {:+}, Blue {:+}", v[0], v[1]) }'
        ),
        "text",
    ),
    # the reference's source, its blanks squashed as `squash` does
    re.sub(
        r"\s+",
        " ",
        r"""if ($val =~ /^(.*?\s*)([0-9a-fA-F]*)(\d{2})(\d{2})(\d{2})(.{12})\s*\0*$/s
                and $4 >= 1 and $4 <= 12 and $5 >= 1 and $5 <= 31)
            {
                my $yr = $3 + ($3 < 70 ? 2000 : 1900);
                my $sn = pack 'H*', $2;
                return "$1$sn $yr:$4:$5 $6";
            } else {
                # handle a couple of models which use a slightly different format
                $val =~ s/\b(592D(3[0-9])+)/pack("H*",$1).' '/e;
            }
            return $val;""",
    ).strip(): ("fuji_serial(&$V)", "text"),
    'sprintf("%.2f %.2f %.2f",split(" ",$val))': (
        'numbers(&$V).into_iter().chain([0.0; 3]).take(3).map(|n| format!("{n:.2}")).collect::<Vec<_>>().join(" ")',
        "text",
    ),
    "my ($a,$b) = split ' ',$val; return 'Off' unless $a; my %a = ( 1 => 'Left to Right', 2 => 'Right to Left', 3 => 'Bottom to Top', 4 => 'Top to Bottom', ); return(($a{$a} || \"Unknown ($a)\") . ', Shot ' . $b);": (
        "panorama_mode(&$V)",
        "text",
    ),
    (
        "my ($a,$b,$c,$d,$e,$f) = split ' ',$val; if ($b) { $b = ', Shot ' . $b; } else { $b = ''; } if (not "
        "defined $e or $e == 4) { #KG: personally, I'd like to skip 'Electronic shutter' since this is the "
        "defacto default setting $e = ''; } else { $e = '; ' . ({ 0 => 'Mechanical shutter' , 2 => "
        "'Anti-shock' }->{$e} || \"Unknown ($e)\"); } if ($a == 5 and defined $c) { $a = DecodeBits($c, { #6 0 "
        "=> 'AE', 1 => 'WB', 2 => 'FL', 3 => 'MF', 4 => 'ISO', #forum8906 5 => 'AE Auto', #forum8906 6 => "
        "'Focus', #PH }) . ' Bracketing'; $a =~ s/, /+/g; } elsif ($f) { #25 # for newer models (E-M1 and "
        "later) look at byte 6 for other shooting modes my %f = ( # Mechanical shutter modes 0x01 => 'Single "
        "Shot', 0x02 => 'Sequential L', 0x03 => 'Sequential H', 0x07 => 'Sequential', # Anti-shock modes 0x11 "
        "=> 'Single Shot', 0x12 => 'Sequential L', 0x13 => 'Sequential H', 0x14 => 'Self-Timer 12 sec', 0x15 "
        "=> 'Self-Timer 2 sec', 0x16 => 'Custom Self-Timer', 0x17 => 'Sequential', # Electronical shutter "
        "modes 0x21 => 'Single Shot', 0x22 => 'Sequential L', 0x23 => 'Sequential H', 0x24 => 'Self-Timer 2 "
        "sec', 0x25 => 'Self-Timer 12 sec', 0x26 => 'Custom Self-Timer', 0x27 => 'Sequential', 0x28 => "
        "'Sequential SH1', 0x29 => 'Sequential SH2', 0x30 => 'HighRes Shot', # only E-M models 0x41 => "
        "'ProCap H', 0x42 => 'ProCap L', 0x43 => 'ProCap', 0x48 => 'ProCap SH1', 0x49 => 'ProCap SH2', ); $a "
        "= $f{$f} || \"Unknown ($f)\"; } else { my %a = ( 0 => 'Single Shot', 1 => 'Continuous Shooting', 2 => "
        "'Exposure Bracketing', 3 => 'White Balance Bracketing', 4 => 'Exposure+WB Bracketing', #6 ); $a = "
        '$a{$a} || "Unknown ($a)"; } return "$a$b$e";'
    ): ("drive_display(&$V)", "text"),
    'my @v=split " ",$val; "$v[0] (min $v[1], max $v[2])"': (
        "setting_range(&$V, false)",
        "text",
    ),
    (
        "my ($a,$b,$c)=split ' ',$val; if ($self->{Model} =~ /^E-1\\b/) { $a-=$b; $c-=$b; return \"CS$a (min "
        'CS0, max CS$c)"; } else { return "$a (min $b, max $c)"; }'
    ): (
        'setting_range(&$V, cx.model == "E-1" || cx.model.starts_with("E-1 "))',
        "text",
    ),
    '$val ? $val : "Auto"': (
        'if $N == 0.0 { "Auto".to_owned() } else { perl($N) }',
        "text",
    ),
    "Image::ExifTool::Olympus::PrintAFAreas($val)": ("af_areas(&$V)", "text"),
    "Image::ExifTool::MinoltaRaw::ConvertWBMode($val)": ("wb_mode($I)", "text"),
    # a block that exists only when the feature is on
    '"On"': ('"On".to_owned()', "text"),
    'my @a=split(" ",$val); sprintf("%x %.2x",@a[0,2])': (
        "lens_id(&$V, false)",
        "text",
    ),
    'sprintf("0x%x",$val)': ('format!("0x{:x}", $I)', "text"),
    'sprintf("%.1f",$val)': ('format!("{:.1}", $N)', "text"),
    "$val ? sqrt(2)**($val/256) : 0": ("aperture($N)", "num"),
    'my @a=split(" ",$val); sprintf("%x %.2x %.2x",@a[0,2,3])': (
        "lens_id(&$V, true)",
        "text",
    ),
    '$val=sprintf("%x",$val);$val=~s/(.{3})$/\\.$1/;$val': (
        "firmware_version($I)",
        "text",
    ),
    "$val=~s/\\s+$//;$val": ("$V.trim_end().to_owned()", "text"),
    "$val=~s/ .*//; $val / 256": ("balance(&$V)", "num"),
    "$val =~ s/\\s+$//; $val": ("$V.trim_end().to_owned()", "text"),
    '$val=~/\\./ or $val.=".0"; $val': ("zoom_display($N)", "text"),
    "Image::ExifTool::Exif::PrintExposureTime($val)": ("exposure_time($N)", "text"),
    'sprintf("%.2g",$val)': ("general($N, 2)", "text"),
    'sprintf("%.0f",$val)': ('format!("{:.0}", $N)', "text"),
    'sprintf("%.2f",$val)': ('format!("{:.2}", $N)', "text"),
    'sprintf("%.2f mm",$val)': ('format!("{:.2} mm", $N)', "text"),
    'sprintf("%.10u",$val)': ('format!("{:010}", $I)', "text"),
    'sprintf("%.6u",$val)': ('format!("{:06}", $I)', "text"),
    "$_=$val,s/(\\d+)(\\d{4})/$1-$2/,$_": ("file_number($I)", "text"),
    "$_=$val;s/(\\d+)(\\d{4})/$1-$2/;$_": ("file_number($I)", "text"),
    'sprintf("%.10d",$val)': ('format!("{:010}", $I)', "text"),
    "Image::ExifTool::Canon::CanonEv($val)": ("ev($N)", "num"),
    "Image::ExifTool::Canon::CanonEv($val * 4)": ("ev($N * 4.0)", "num"),
    "exp(4*log(2)*(1-Image::ExifTool::Canon::CanonEv($val-24)))": (
        "(4.0 * std::f64::consts::LN_2 * (1.0 - ev($N - 24.0))).exp()",
        "num",
    ),
    "exp(-Image::ExifTool::Canon::CanonEv($val*4)*log(2))*1000/8": (
        "(-ev($N * 4.0) * std::f64::consts::LN_2).exp() * 1000.0 / 8.0",
        "num",
    ),
    "exp(Image::ExifTool::Canon::CanonEv($val*4-32)*log(2)/2)": (
        "(ev($N * 4.0 - 32.0) * std::f64::consts::LN_2 / 2.0).exp()",
        "num",
    ),
    '$val > 655.345 ? "inf" : "$val m"': ("focus_distance($N)", "text"),
    "Image::ExifTool::DecodeBits($val, undef, 16)": ("decode_bits(&$V, 16)", "text"),
    "sub Image::ExifTool::Exif::PrintParameter": ("print_parameter($I)", "text"),
    '$val > 0 ? "+$val" : $val': ("plus_sign($I)", "text"),
    # shortcut: CRW keeps a zero exposure time, read FILE_TYPE when CRW is read
    '($val or $$self{FILE_TYPE} eq "CRW") ? $val : undef': ("$N != 0.0", "filter"),
    "Image::ExifTool::Canon::CameraISO($val)": ("camera_iso($I)", "opt-value"),
    "exp(Image::ExifTool::Canon::CanonEv($val)*log(2)/2)": ("aperture($N)", "num"),
    "exp(-Image::ExifTool::Canon::CanonEv($val)*log(2))": ("exposure($N)", "num"),
    "exp(-Image::ExifTool::Canon::CanonEv($val)*log(2))*1000/32": (
        "exposure($N) * 1000.0 / 32.0",
        "num",
    ),
    "exp($val/32*log(2))*100": ("iso($N)", "num"),
    "exp($val/32*log(2))*100/32": ("iso($N) / 32.0", "num"),
    "return 'Off' unless $val; return (($val&0xfff) / 10) . ' s' . ($val & 0x4000 ? ', Custom' : '');": (
        "self_timer($I)",
        "text",
    ),
    '$val == 8 ? "n/a" : $val': ("optical_zoom($I)", "text"),
    "($val > -1000 and ($val or $$self{Model}=~/(EOS|PowerShot|IXUS|IXY)/))? $val : undef": (
        "target_exposure_known($I, cx.model)",
        "filter",
    ),
    "($$self{Model}=~/(PowerShot|IXUS|IXY)/ or $val) ? $val : undef": (
        '($I != 0 || ["PowerShot", "IXUS", "IXY"].iter().any(|name| cx.model.contains(name)))',
        "filter",
    ),
    # the 20D and 350D file number: directory and file bits in one word
    "(($val&0xffc0)>>6)*10000+(($val>>16)&0xff)+(($val&0x3f)<<8)": (
        "(($I & 0xffc0) >> 6) * 10000 + (($I >> 16) & 0xff) + (($I & 0x3f) << 8)",
        "int",
    ),
    "Image::ExifTool::Canon::FindFirmVer($self, \\$val)": ("firmware($V)", "opt-text"),
    # preview images are kept as binary data whatever their first bytes
    r"$self->ValidateImage(ref $val ? $val : \$val, $tag)": ("", "binary"),
    r"$self->ValidateImage(\$val,$tag)": ("", "binary"),
    '$val ? $val : "Off"': (
        'if $I != 0 { $I.to_string() } else { "Off".to_owned() }',
        "text",
    ),
    "$val =~ tr/ /x/; $val": ("$V.to_string().replace(' ', \"x\")", "text"),
    '$val >= 0x20000000 ? "inf" : $val / 1000': ("object_distance($I)", "value"),
    '$val eq "inf" ? $val : "$val m"': ("metres(&$V)", "text"),
    "my @v = split ' ', $val; return 'n/a' if $v[0] == 65535 or not $v[1] or not $v[3]; "
    'sprintf "%.2g %.2g", $v[0]/$v[1], $v[2]/$v[3];': (
        "af_point_position(&$V)",
        "text",
    ),
    "$_ = $val; if (/^(\\d{2})(\\d{2})\\0\\0(\\d{2})(\\d{2})\\0\\0(\\d{2})(.{2})\\0{2}$/) { my $yr = $1 + "
    '($1 < 70 ? 2000 : 1900); my $sec = $6; $val = "$yr:$2:$3 $4:$5"; $val .= ":$sec" if '
    '$sec=~/^\\d{2}$/; return $val; } tr/\\0/./; s/\\.+$//; return "Unknown ($_)";': (
        "firmware_date($V, true)",
        "text",
    ),
    "$_ = $val; if (/^(\\d{2})(\\d{2})\\0\\0(\\d{2})(\\d{2})\\0\\0(\\d{2})\\0{4}$/) { my $yr = $1 + "
    '($1 < 70 ? 2000 : 1900); return "$yr:$2:$3 $4:$5"; } tr/\\0/./; s/\\.+$//; return '
    '"Unknown ($_)";': ("firmware_date($V, false)", "text"),
    '$val=~/^Rev(\\d+)$/ ? sprintf("%.2f",$1/100) : $val': (
        "revision(&$V.to_string())",
        "text",
    ),
    "$_=$val; s/(\\s*\\0)+$//; s/(\\s*\\0)+/, /g; $_": (
        "nul_list(&$V.to_string())",
        "text",
    ),
    "my @a = split ' ', $val; sprintf('%.2f - %.2f m', $a[0] <= $a[1] ? @a : reverse @a);": (
        "distance_range(&$V)",
        "text",
    ),
    r'$val=~/[\0-\x2f]/ ? join(" ",unpack("C*",$val)) : $val': (
        "firmware_version(e.block.data())",
        "text",
    ),
    r"return $val unless $val=~/^([A-Z][0-9A-Z]{2})(\d{2})(\d{2})(\d{2})(\d{4})/; "
    'my $yr = $2 + ($2 < 70 ? 2000 : 1900); return "($1) $yr:$3:$4 no. $5";': (
        "serial_number(&$V.to_string())",
        "text",
    ),
    # FLIR FFF records
    "length($val) ? $val : undef": ("!$V.is_empty()", "filter"),
    # the byte order is toggled before the table runs (see flir/mod.rs)
    "ToggleByteOrder() if $val >= 0x0100; undef": ("false", "filter"),
    r"$val =~ s/\0.*//; $val =~ /^[\x20-\x7e]{3,31}$/ ? $val : undef;": (
        "palette_name(&$V)",
        "filter",
    ),
    r"my $tm = Get32u(\$val, 0); my $ss = Get32u(\$val, 4) & 0xffff; my $tz = Get16s(\$val, 8); "
    "ConvertUnixTime($tm - $tz * 60) . sprintf('.%.3d', $ss) . TimeZoneString(-$tz);": (
        "flir_time($V, r.order)",
        "opt-text",
    ),
    r'$val =~ /^\x89PNG/s ? "PNG" : ($val =~ /^\xff\xd8\xff/ ? "JPG" : "DAT")': (
        "embedded_image_type($V)",
        "opt-text",
    ),
    r'$val eq "\0\0\0\0" ? undef : $val': ('$V != b"\\0\\0\\0\\0"', "filter"),
    # Canon: ImageUniqueID, BatteryType, the LensInfo counters, MPUVersion,
    # the level angles and the time zone
    r'$val eq "\0" x 16 ? undef : $val': ("$V != [0u8; 16]", "filter"),
    r"$val=~/^.{4}([^\0]+)/s ? $1 : undef": (
        "after_length(e.block.data())",
        "opt-text",
    ),
    r'$val eq "\0\0\0" || $val eq "\xff\xff\xff" ? undef : $val': (
        "$V != [0u8; 3] && $V != [0xffu8; 3]",
        "filter",
    ),
    r'unpack("N","\0$val")': ("i64::from(u32::from_be_bytes([0, $V[0], $V[1], $V[2]]))", "int"),
    "$val=$val>>24; $val ? $val : undef": ("Some($I >> 24).filter(|v| *v != 0)", "opt-int"),
    "$val > 1800 and $val -= 3600; -$val / 10": ("-level_angle($N) / 10.0", "num"),
    "$val > 1800 and $val -= 3600; $val / 10": ("level_angle($N) / 10.0", "num"),
    "Image::ExifTool::TimeZoneString($val)": ("time_zone($N)", "text"),
    'join ".", split //, $val': ("dotted_chars($V)", "text"),
    'Image::ExifTool::GPS::ToDMS($self, $val, 1, "N")': (
        "gps_dms($N, 'N', 'S')",
        "text",
    ),
    'Image::ExifTool::GPS::ToDMS($self, $val, 1, "E")': (
        "gps_dms($N, 'E', 'W')",
        "text",
    ),
    **{
        f"return $val - 273.15 if $$self{{Reading{n}Units}} == 0x0d and "
        f"$$self{{Reading{n}Description}} != 11; return $val *= 1000 if "
        f"$$self{{Reading{n}Units}} == 0x24; return $val;": (
            f"meter_reading($N, cx.state.reading{n}_units, cx.state.reading{n}_description)",
            "num",
        )
        for n in range(1, 5)
    },
}

# The dumper gives anonymous subs in a package the same name.
# anonymous `OTHER` subs of lookups, by the sub and the tag that has it
OTHER_PORTS = {
    **{
        ("sub Image::ExifTool::FujiFilm::__ANON__", name): ("$V.to_string()", "text")
        for name in ("AFAreaPointSize", "AFAreaZoneSize")
    },
    **{
        ("sub Image::ExifTool::Panasonic::__ANON__", name): ("$V.to_string()", "text")
        # `sub { shift }`: an unlisted value prints as itself
        for name in ("VideoFrameRate", "ProgramISO", "ISOSelected")
    },
    ("sub Image::ExifTool::Sony::__ANON__", "ShutterType"): (
        'format!("Mechanical ({})", word_string(&$V))',
        "text",
    ),
    # `sub { shift }`: an unlisted value prints as itself
    ("sub Image::ExifTool::Sony::__ANON__", "SequenceNumber"): (
        "$V.to_string()",
        "text",
    ),
    ("sub Image::ExifTool::Sony::__ANON__", "PixelShiftInfo"): (
        "print_pixel_shift(&$V)",
        "text",
    ),
    # Canon's `sub { shift }`: an unlisted value prints as itself
    **{
        ("sub Image::ExifTool::Canon::__ANON__", name): ("$V.to_string()", "text")
        for name in (
            "Clarity",
            "AFTrackingSensitivity",
            "AFAccelDecelTracking",
            "AFPointSwitching",
        )
    },
    ("sub Image::ExifTool::Canon::__ANON__", "AFConfigTool"): (
        'format!("Case {}", perl($N))',
        "text",
    ),
    ("sub Image::ExifTool::MinoltaRaw::__ANON__", "ISOSetting"): (
        "((2f64.powf(($N - 48.0) / 8.0) * 100.0 + 0.5) as i64).to_string()",
        "text",
    ),
}
ANONYMOUS_PORTS = {
    **{
        ("sub Image::ExifTool::Pentax::__ANON__", name, phase): port
        for name in (
            "ColorTempDaylight",
            "ColorTempShade",
            "ColorTempCloudy",
            "ColorTempTungsten",
            "ColorTempFluorescentD",
            "ColorTempFluorescentN",
            "ColorTempFluorescentW",
            "ColorTempFlash",
        )
        for phase, port in (
            ("Value", ("color_temperature(e.block.data())", "text")),
            ("Print", ("print_color_temperature(&$V)", "text")),
        )
    },
    **{
        ("sub Image::ExifTool::Pentax::__ANON__", f"KelvinWB_{suffix}", "Value"): (
            "kelvin_gains(&$V)",
            "text",
        )
        for suffix in ("Daylight", *(f"{index:02d}" for index in range(1, 17)))
    },
    ("sub Image::ExifTool::Sony::__ANON__", "TiffMeteringImage", "Value"): (
        "metering_image($V)",
        "value",
    ),
    ("sub Image::ExifTool::Pentax::__ANON__", "AEMeteringSegments", "Print"): (
        "metering_display(&$V)",
        "text",
    ),
    ("sub Image::ExifTool::Pentax::__ANON__", "SlaveFlashMeteringSegments", "Print"): (
        "metering_display(&$V)",
        "text",
    ),
    ("sub Image::ExifTool::Pentax::__ANON__", "FlashMeteringSegments", "Print"): (
        "metering_display(&$V)",
        "text",
    ),
    ("sub Image::ExifTool::Pentax::__ANON__", "CPUFirmwareVersion", "Value"): (
        "pentax_firmware(e.block.data())",
        "text",
    ),
    ("sub Image::ExifTool::Pentax::__ANON__", "DSPFirmwareVersion", "Value"): (
        "pentax_firmware(e.block.data())",
        "text",
    ),
    ("sub Image::ExifTool::Pentax::__ANON__", "AutoBracketing", "Print"): (
        "bracket_display(&$V)",
        "text",
    ),
    ("sub Image::ExifTool::Olympus::__ANON__", "SpecialMode", "Print"): (
        "special_mode(&$V)",
        "text",
    ),
    ("sub Image::ExifTool::Panasonic::__ANON__", "TimeSincePowerOn", "Print"): (
        "elapsed_time($N)",
        "text",
    ),
}

FORMATS = {
    # name: (width, kind, Block reader)
    "int8u": (1, "int", "u8"),
    "int8s": (1, "int", "i8"),
    "int16u": (2, "int", "u16"),
    "int16s": (2, "int", "i16"),
    "int16uRev": (2, "int", "u16_rev"),
    "int32u": (4, "int", "u32"),
    "int32s": (4, "int", "i32"),
    # read as a number: the reference rounds it to 7 digits
    "rational32u": (4, "num", "rational32u"),
    "rational64u": (8, "rat", "rational64u"),
    "rational64s": (8, "rat", "rational64s"),
    "fixed32u": (4, "num", "fixed32u"),
    "float": (4, "num", "f32"),
    "double": (8, "num", "f64"),
    "string": (1, "text", ""),
    "undef": (1, "bytes", ""),
    "binary": (1, "bytes", ""),
}
# an IFD entry's value kind from the reference's Writable type
WRITABLE = {
    "int8u": "int",
    "int16u": "int",
    "int32u": "int",
    "int16s": "int",
    "int32s": "int",
    "string": "text",
    "rational64u": "rat",
    "rational64s": "rat",
}
NEGATE = {"==": "!=", "!=": "==", "<": ">=", ">=": "<", ">": "<=", "<=": ">"}
NUMBER = r"(-?(?:0x[0-9a-fA-F]+|\d+(?:\.\d+)?(?:[eE][+-]?\d+)?))"
STORE = re.compile(
    r"\(?\$\$self\{(\w+)\} ?= ?\$val\)?(?:; \$val)?(?P<undef> \|\| undef)?"
    # a tag kept only for later conditions, shown with -U -U
    r"(?P<hidden>; \$\$self\{OPTIONS\}\{Unknown\} ?< ?2 ? \? ?undef ?: ?\$val)?"
)

# a store followed by a filter on the value
STORE_THEN = re.compile(r"\$\$self\{(\w+)\} ?= ?\$val; (?P<rest>.+)")

unported: collections.Counter[str] = collections.Counter()


def squash(code: str) -> str:
    return re.sub(r"\s+", " ", code).strip()


def text(value: str) -> str:
    """A Rust string literal."""
    if '"' not in value and "\\" not in value:
        return f'"{value}"'
    hashes = "#"
    while f'"{hashes}' in value:
        hashes += "#"
    return f'r{hashes}"{value}"{hashes}'


def snake(name: str) -> str:
    name = re.sub(r"(?<=[a-z0-9])(?=[A-Z])|(?<=[A-Z])(?=[A-Z][a-z])", "_", name)
    name = re.sub(r"\W+", "_", name).strip("_").lower()
    if name[:1].isdigit():
        return f"_{name}"
    return f"{name}_" if name in KEYWORDS else name


KEYWORDS = {
    "abstract",
    "as",
    "become",
    "box",
    "break",
    "const",
    "continue",
    "crate",
    "do",
    "dyn",
    "else",
    "enum",
    "extern",
    "false",
    "final",
    "fn",
    "for",
    "gen",
    "if",
    "impl",
    "in",
    "let",
    "loop",
    "macro",
    "match",
    "mod",
    "move",
    "mut",
    "override",
    "priv",
    "pub",
    "ref",
    "return",
    "self",
    "static",
    "struct",
    "super",
    "trait",
    "true",
    "try",
    "type",
    "typeof",
    "unsafe",
    "unsized",
    "use",
    "virtual",
    "where",
    "while",
    "yield",
}


def defined(path: Path) -> list[str]:
    """The functions a hand-written module defines, for the generated imports."""
    return re.findall(
        r"^(?:pub\((?:super|crate)\) )?fn (\w+)", path.read_text(), re.MULTILINE
    )


def number(literal: str) -> float:
    return float(int(literal, 0)) if "x" in literal else float(literal)


def rust_float(value: float) -> str:
    shown = repr(value)
    return shown if "." in shown or "e" in shown else f"{shown}.0"


def arithmetic(
    source: str,
    n: str | None,
    truth: bool = False,
    member: Callable[[str], str | None] | None = None,
) -> str | None:
    """A Perl numeric expression of `$val` as a Rust f64 expression, or None.

    Covers numbers, `$val`, `+ - * / **`, comparisons, `and`/`&&`, `or`/`||`, `? :`
    and the exp, log, abs and int functions.
    """
    tokens = re.findall(
        # numbers without a sign: a minus is an operator here
        r"\s*(\*\*|<<|>>|<=|>=|==|!=|&&|\|\||\band\b|\bor\b|\$val\b|\$\$self\{\w+\}|"
        + NUMBER.replace("(-?", "(", 1)
        + r"|exp|log|abs|int|[-+*/()?:<>&|])",
        source,
    )
    if "".join(t[0] for t in tokens).replace(" ", "") != source.replace(" ", ""):
        return None
    items = [t[0].strip() for t in tokens]
    at = 0

    def peek() -> str | None:
        return items[at] if at < len(items) else None

    def take(expected: str | None = None) -> str:
        nonlocal at
        token = peek()
        if token is None or (expected is not None and token != expected):
            raise ValueError(token)
        at += 1
        return token

    def bare(code: str) -> str:
        # an expression that stands alone needs no outer parentheses
        while code.startswith("(") and code.endswith(")") and balanced(code[1:-1]):
            code = code[1:-1]
        return code

    def as_bool(node: tuple[str, str]) -> str:
        kind, code = node
        return bare(code) if kind == "bool" else f"{code} != 0.0"

    def as_num(node: tuple[str, str]) -> str:
        kind, code = node
        if kind == "bool":
            raise ValueError("boolean as number")
        return code

    def ternary() -> tuple[str, str]:
        test = disjunction()
        if peek() != "?":
            return test
        take("?")
        yes = ternary()
        take(":")
        no = ternary()
        return (
            "num",
            f"(if {as_bool(test)} {{ {bare(as_num(yes))} }} else {{ {bare(as_num(no))} }})",
        )

    def disjunction() -> tuple[str, str]:
        node = conjunction()
        while peek() in ("or", "||"):
            take()
            node = "bool", f"{as_bool(node)} || {as_bool(conjunction())}"
        return node

    def conjunction() -> tuple[str, str]:
        # an `or` inside keeps its parentheses
        def operand(node: tuple[str, str]) -> str:
            code = as_bool(node)
            return f"({code})" if "||" in code else code

        node = bitwise("|")
        while peek() in ("and", "&&"):
            take()
            node = "bool", f"{operand(node)} && {operand(bitwise('|'))}"
        return node

    def integer(node: tuple[str, str]) -> str:
        code = as_num(node)
        if re.fullmatch(r"\d+\.0", code):
            return code[:-2]
        if m := re.fullmatch(r"\((\w+) as f64\)|(\w+) as f64", code):
            # an integer value already
            return m[1] or m[2]
        return (
            f"({code} as i64)"
            if re.fullmatch(r"[\w.]+", code)
            else f"(({code}) as i64)"
        )

    def bitwise(op: str) -> tuple[str, str]:
        # Perl's integer operators, on the values as integers
        inner = (lambda: bitwise("&")) if op == "|" else comparison
        node = inner()
        while peek() == op:
            take()
            node = "num", f"(({integer(node)} {op} {integer(inner())}) as f64)"
        return node

    def comparison() -> tuple[str, str]:
        node = shift()
        if peek() in ("==", "!=", "<", ">", "<=", ">="):
            op = take()
            node = "bool", f"{as_num(node)} {op} {as_num(shift())}"
        return node

    def shift() -> tuple[str, str]:
        node = additive()
        while peek() in ("<<", ">>"):
            op = take()
            node = "num", f"(({integer(node)} {op} {integer(additive())}) as f64)"
        return node

    def additive() -> tuple[str, str]:
        node = multiplicative()
        while peek() in ("+", "-"):
            op = take()
            node = "num", f"{as_num(node)} {op} {as_num(multiplicative())}"
        return node

    def multiplicative() -> tuple[str, str]:
        node = unary()
        while peek() in ("*", "/"):
            op = take()
            node = "num", f"{as_num(node)} {op} {as_num(unary())}"
        return node

    def unary() -> tuple[str, str]:
        if peek() == "-":
            take()
            # Perl negates an integer zero to 0, where -0.0 would print "-0"
            return "num", f"(0.0 - {as_num(unary())})"
        return power()

    def power() -> tuple[str, str]:
        base = atom()
        if peek() == "**":
            take()
            exponent = bare(as_num(unary()))
            base_code = as_num(base)
            if re.fullmatch(r"[\d.]+", base_code):
                return "num", f"{base_code}_f64.powf({exponent})"
            return "num", f"{base_code}.powf({exponent})"
        return base

    def atom() -> tuple[str, str]:
        token = take()
        if token == "$val":
            if n is None:
                raise ValueError(token)
            return "num", n if re.fullmatch(r"\w+", n) else f"({n})"
        if m := re.fullmatch(r"\$\$self\{(\w+)\}", token):
            code = member(m[1]) if member else None
            if code is None:
                raise ValueError(token)
            return "num", code
        if token == "(":
            node = ternary()
            take(")")
            code = node[1]
            if code.startswith("(") and code.endswith(")") and balanced(code[1:-1]):
                return node
            return node[0], f"({code})"
        if token in ("exp", "log", "abs", "int"):
            take("(")
            inner = bare(as_num(ternary()))
            take(")")
            method = {"exp": "exp", "log": "ln", "abs": "abs", "int": "trunc"}[token]
            if re.fullmatch(r"[\d.]+", inner):
                return "num", f"{inner}_f64.{method}()"
            return "num", f"({inner}).{method}()"
        if re.fullmatch(NUMBER, token):
            return "num", rust_float(number(token))
        raise ValueError(token)

    try:
        node = ternary()
        if peek() is not None:
            return None
        return as_bool(node) if truth else bare(as_num(node))
    except ValueError:
        return None


def split_ternary(source: str) -> tuple[str, str, str] | None:
    """`a ? b : c` at the top level, outside quotes and parentheses."""
    depth, quote, marks = 0, None, []
    for index, char in enumerate(source):
        if quote:
            quote = None if char == quote else quote
        elif char in "\"'":
            quote = char
        elif char == "(":
            depth += 1
        elif char == ")":
            depth -= 1
        elif depth == 0 and char in "?:" and source[index - 1 : index + 1] != "::":
            if char == ":" and source[index + 1 : index + 2] == ":":
                continue
            marks.append((char, index))
    if [mark for mark, _ in marks] != ["?", ":"]:
        return None
    (_, ask), (_, colon) = marks
    return (
        source[:ask].strip(),
        source[ask + 1 : colon].strip(),
        source[colon + 1 :].strip(),
    )


def printf(spec: str, argument: str) -> tuple[str, str] | None:
    """A Perl `%` conversion of an f64 expression as a Rust placeholder
    and its argument."""
    m = re.fullmatch(r"%(\+?)(\d*)(?:\.(\d+))?([dfgx])", spec)
    if m is None:
        return None
    sign, width, precision, kind = m[1], m[2], m[3], m[4]
    if sign and (kind not in "fd" or width or (kind == "d" and precision)):
        return None
    align = f">{width}" if width else sign
    if kind == "g" and not width:
        # C's %g: six significant digits unless a precision is given
        return "{}", f"crate::number::general({argument}, {precision or 6})"
    if kind == "f":
        return f"{{:{align}.{precision or 6}}}", argument
    if (m := re.fullmatch(r"\(?\((.+)\) as f64\)?", argument)) and balanced(m[1]):
        # already an integer from Perl's integer operators
        whole = m[1] if precision and kind == "d" else f"({m[1]})"
    else:
        receiver = argument if re.fullmatch(r"\w+", argument) else f"({argument})"
        whole = f"{receiver}.trunc() as i64"
    if kind == "x":
        return (f"{{:0{precision}x}}" if precision else "{:x}"), whole
    if precision:
        whole = f"crate::number::precision_int({whole}, {precision})"
    return f"{{:{align}}}" if align else "{}", whole


def print_text(source: str, var: str, kind: str) -> str | None:
    """A Perl print expression of `$val` as Rust that makes a String.

    Handles `cond ? a : b` around sprintf with one conversion, `$val`,
    string literals, interpolated `"... $val ..."` and the EXIF exposure
    time and F-number printers.
    """
    forms = views(var, kind)
    number_of = forms.get("$N")
    if source.startswith("(") and source.endswith(")") and balanced(source[1:-1]):
        return print_text(source[1:-1].strip(), var, kind)
    if parts := split_ternary(source):
        if number_of is None:
            return None
        test = arithmetic(parts[0], number_of, truth=True)
        yes, no = (print_text(part, var, kind) for part in parts[1:])
        if None in (test, yes, no):
            return None
        return f"if {test} {{ {yes} }} else {{ {no} }}"
    if source == "$val":
        value = shown(var, kind)
        return value if value.startswith("perl(") else f"{value}.to_string()"
    if m := re.fullmatch(r'"([^"$@\\]*)"', source):
        return f"{text(m[1])}.to_owned()"
    if m := re.fullmatch(r'"([^"$@\\{}]*)\$val([^"$@\\{}\[]*)"', source):
        return f'format!("{m[1]}{{}}{m[2]}", {shown(var, kind)})'
    if number_of is None:
        return None
    if source == "Image::ExifTool::Exif::PrintExposureTime($val)":
        return f"exposure_time({number_of})"
    if source == "Image::ExifTool::Exif::PrintFNumber($val)":
        return f"print_fnumber({number_of})"
    m = re.fullmatch(r'sprintf\( ?"([^"$@\\]*)" ?, ?(.+)\)', source)
    # the same call without parentheses
    m = m or re.fullmatch(r'sprintf "([^"$@\\]*)" ?, ?(.+)', source)
    if m is None:
        expression = arithmetic(source, number_of)
        return expression and f"perl({expression})"
    fields = re.findall(r"%(?!%)\+?\d*(?:\.\d+)?[a-zA-Z]", m[1])
    arguments = [arithmetic(part, number_of) for part in split_arguments(m[2])]
    if not fields or len(fields) != len(arguments) or None in arguments:
        return None
    pieces = re.split(r"%(?!%)\+?\d*(?:\.\d+)?[a-zA-Z]", m[1])
    template, values = "", []
    for index, spec in enumerate(fields):
        converted = printf(spec, arguments[index])
        if converted is None:
            return None
        template += escape_format(pieces[index]) + converted[0]
        values.append(converted[1])
    template += escape_format(pieces[-1])
    if template == "{}":
        argument = values[0]
        return argument if argument.startswith("crate::") else f"{argument}.to_string()"
    return f'format!("{template}", {", ".join(values)})'


def escape_format(literal: str) -> str:
    return literal.replace("%%", "%").replace("{", "{{").replace("}", "}}")


def split_arguments(source: str) -> list[str]:
    """Comma-separated arguments outside parentheses and quotes."""
    parts, depth, quote, current = [], 0, None, ""
    for char in source:
        if quote:
            quote = None if char == quote else quote
        elif char in "\"'":
            quote = char
        elif char == "(":
            depth += 1
        elif char == ")":
            depth -= 1
        elif char == "," and depth == 0:
            parts.append(current.strip())
            current = ""
            continue
        current += char
    return [*parts, current.strip()]


def views(var: str, kind: str) -> dict[str, str]:
    """The `$N`, `$I` and `$V` forms a value has."""
    match kind:
        case "int":
            return {"$N": f"{var} as f64", "$I": var, "$V": var}
        case "num":
            return {"$N": var, "$I": f"{var} as i64", "$V": var}
        case "rat":
            return {"$N": f"{var}.as_f64()", "$I": f"{var}.as_f64() as i64", "$V": var}
        case _:
            return {"$V": var}


def shown(var: str, kind: str) -> str:
    """The value as the reference prints it inside a string."""
    return {
        "num": f"perl({var})",
        "rat": f"perl({var}.as_f64())",
        "value": f"&{var}",
    }.get(kind, var)


def raw_value(var: str, kind: str) -> str:
    # the reference reads undefined bytes as a string
    bytes_text = f"Value::Text(String::from_utf8_lossy({var}).into_owned())"
    return {"text": f"{var}.as_str()", "bytes": bytes_text}.get(
        kind, f"{var}.clone()" if kind in ("ints", "nums", "rats") else var
    )


def balanced(code: str) -> bool:
    depth = 0
    for char in code:
        depth += {"(": 1, ")": -1}.get(char, 0)
        if depth < 0:
            return False
    return depth == 0


def split_top(code: str, words: tuple[str, ...]) -> list[str] | None:
    """Splits on a logical operator outside parentheses and regexes."""
    parts, depth, start, at = [], 0, 0, 0
    in_regex = False
    while at < len(code):
        char = code[at]
        if char == "\\":
            at += 2
            continue
        if char == "/" and (in_regex or re.search(r"[=!]~\s*$", code[:at])):
            in_regex = not in_regex
        elif not in_regex and char == "(":
            depth += 1
        elif not in_regex and char == ")":
            depth -= 1
        elif not in_regex and depth == 0:
            for word in words:
                if code.startswith(f" {word} ", at):
                    parts.append(code[start:at])
                    start = at + len(word) + 2
                    at = start - 1
                    break
        at += 1
    parts.append(code[start:])
    return parts if len(parts) > 1 else None


def process(table: dict[str, Any]) -> str | None:
    proc = table.get("process_proc")
    if proc is None or proc == "sub Image::ExifTool::Nikon::ProcessNikon":
        return "ifd"
    if proc.endswith(
        (
            "::ProcessBinaryData",
            "Nikon::ProcessNikonEncrypted",
            "Sony::ProcessEnciphered",
        )
    ):
        return "binary"
    if proc.endswith("Canon::ProcessSerialData"):
        return "serial"
    if proc.endswith("CanonCustom::ProcessCanonCustom"):
        return "custom"
    if proc.endswith("CanonCustom::ProcessCanonCustom2"):
        return "custom2"
    if proc.endswith("PLIST::ProcessBinaryPLIST"):
        return "plist"
    if proc.endswith("Nikon::ProcessNikonCaptureOffsets"):
        return "offsets"
    if proc.endswith("NikonCapture::ProcessNikonCapture"):
        return "capture"
    if proc.endswith("PhaseOne::ProcessPhaseOne"):
        return "phaseone"
    if proc.endswith("CanonRaw::ProcessCanonRaw"):
        return "ciff"
    if proc.endswith("CanonVRD::ProcessDR4"):
        return "dr4"
    if proc.endswith("CanonVRD::ProcessEditData"):
        return "edit"
    return None


def signature(name: str, lines: list[str]) -> str:
    """A table function's signature, marking the parameters its body leaves unused."""
    code = "\n".join(lines)
    params = [
        f"{'' if re.search(rf'\b{param}\b', code) else '_'}{param}: {kind}"
        for param, kind in (
            ("r", "Block"),
            ("cx", "&mut Context"),
            ("out", "&mut Tags"),
        )
    ]
    return f"pub(super) fn {name}({', '.join(params)}) {{"


def finish(function: str) -> str:
    """Writes the signature a binary or serial function's body asked for."""
    head, _, body = function.partition("\n")
    if not head.startswith("@signature "):
        return function
    # Removing an unused state store can leave a nested unknown-tag guard.
    body = re.sub(
        r"^if (.+) \{\n    if out\.unknown \{\n((?:        .*\n)+)    \}\n\}",
        lambda match: "\n".join(
            collapse(
                match[1],
                [
                    "if out.unknown {",
                    *(line[4:] for line in match[2].splitlines()),
                    "}",
                ],
            )
        ),
        body,
        flags=re.MULTILINE,
    )
    return f"{signature(head.removeprefix('@signature '), body.splitlines())}\n{body}"


def reachable(functions: list[str], roots: list[str]) -> list[str]:
    """The functions the root tables call, directly or not, in their order."""
    by_name = {
        re.search(r"(?:fn |@signature )(\w+)", function)[1]: function
        for function in functions
    }
    seen, queue = set(roots), list(roots)
    while queue:
        for called in re.findall(
            r"\b(\w+)\((?:r\b|e\.|&sub\b|entry, cx\b|Block::new\(&data\b)",
            by_name[queue.pop()],
        ):
            if called in by_name and called not in seen:
                seen.add(called)
                queue.append(called)
    return [function for name, function in by_name.items() if name in seen]


def merge_nested(code: str) -> str:
    """`if a {` holding only `if b { .. }` as `if a && b {`: pruning an
    unread store can leave that shape, which clippy refuses."""
    lines = code.split("\n")
    index = 0
    while index < len(lines) - 1:
        outer, inner = lines[index].strip(), lines[index + 1].strip()
        if not (
            outer.startswith("if ")
            and outer.endswith("{")
            and inner.startswith("if ")
            and inner.endswith("{")
        ):
            index += 1
            continue
        depth, end = 0, None
        for at in range(index + 1, len(lines)):
            depth += lines[at].count("{") - lines[at].count("}")
            if depth == 0:
                end = at
                break
        block = [line.strip() for line in lines[index + 1 : (end or 0) + 1]]
        if (
            end is None
            or end + 1 >= len(lines)
            or lines[end + 1].strip() != "}"
            or any(line.startswith("} else") for line in block)
        ):
            index += 1
            continue
        guards = [
            f"({guard})" if "||" in guard else guard
            for guard in (outer[3:-1].strip(), inner[3:-1].strip())
        ]
        lines[index] = f"if {guards[0]} && {guards[1]} {{"
        del lines[end + 1]
        del lines[index + 1]
    return "\n".join(lines)


def collapse(condition: str, body: list[str]) -> list[str]:
    """`if a { if b { .. } }` as `if a && b { .. }`, as clippy asks."""
    if not body:
        return []
    depth = 0
    for index, line in enumerate(body):
        depth += line.count("{") - line.count("}")
        if depth == 0 and index != len(body) - 1:
            break
    else:
        if (
            body[0].startswith("if ")
            and body[0].endswith("{")
            and not any(line.startswith("} else") for line in body)
        ):
            guard = f"({condition})" if "||" in condition else condition
            inner = body[0][3:-1].strip()
            inner = f"({inner})" if "||" in inner else inner
            return [f"if {guard} && {inner} {{", *body[1:]]
    return [f"if {condition} {{", *indent(body), "}"]


def indent(lines: list[str]) -> list[str]:
    return [f"    {line}" for line in lines]


def chain(branches: list[tuple[str, list[str]]], otherwise: list[str]) -> list[str]:
    """`if`/`else if` over alternatives, the first that holds winning."""
    if not branches:
        return otherwise
    if branches[0][0] == "true":
        return branches[0][1]
    # alternatives that read the same way share a branch
    merged: list[tuple[str, list[str]]] = []
    for condition, body in branches:
        if merged and merged[-1][1] == body and condition == "true":
            merged[-1] = ("true", body)
            continue
        if (
            merged
            and merged[-1][1] == body
            and "true" not in (condition, merged[-1][0])
        ):
            merged[-1] = (f"{merged[-1][0]} || {condition}", body)
        else:
            merged.append((condition, body))
    branches = merged
    if branches[0][0] == "true":
        return branches[0][1]
    if len(branches) == 1 and not otherwise:
        return collapse(*branches[0])
    lines: list[str] = []
    for index, (condition, body) in enumerate(branches):
        if condition == "true":
            return [*lines, "} else {", *indent(body), "}"] if body else [*lines, "}"]
        if index == len(branches) - 1 and not otherwise and index > 0:
            # the last alternative can take its body's condition as well
            tail = collapse(condition, body)
            return [*lines, f"}} else {tail[0]}", *tail[1:]] if tail else [*lines, "}"]
        lines += [
            f"{'if' if index == 0 else '} else if'} {condition} {{",
            *indent(body),
        ]
    if otherwise:
        lines += ["} else {", *indent(otherwise)]
    return [*lines, "}"]


@dataclass
class Value:
    """A bound value: its variable, kind and the conditions that guard it."""

    var: str
    kind: str
    conds: list[str] = field(default_factory=list)
    lets: list[str] = field(default_factory=list)
    # a RawConv made it a binary value
    binary: bool = False


class Generator:
    def __init__(self, vendor: str, tables: dict[str, Any], roots: list[str]) -> None:
        self.vendor = vendor
        self.roots = roots
        # the tables of the roots' family 0 groups, as CanonVRD's own
        families = {
            tables[root].get("groups", {}).get("0", "MakerNotes") for root in roots
        }
        self.tables = {
            name: table
            for name, table in tables.items()
            if table.get("groups", {}).get("0", "MakerNotes") in families
        }
        self.skipped = set(tables) - set(self.tables)
        self.group = tables[roots[0]]["groups"]["1"]
        self.lookups: dict[tuple[Any, ...], str] = {}
        self.lookup_code: list[str] = []
        self.patterns: dict[tuple[str, str], str] = {}
        self.state: set[str] = set()
        self.table_priority: str | None = None
        self.hoisted: list[str] = []
        self.ciff = False
        prefix = roots[0].split("::")[2] + "::"
        self.names = {
            name: snake(
                name.removeprefix("Image::ExifTool::")
                .removeprefix(prefix)
                .replace("::", "_")
            )
            for name in self.tables
        }
        assert len(set(self.names.values())) == len(self.names), (
            "table function names collide"
        )

    @staticmethod
    def note(kind: str, code: str) -> None:
        unported[f"{kind}: {squash(code)}"] += 1

    # conditions

    def pattern(self, regex: str, on: str) -> str | None:
        # in a character class `\1` is a byte, not a back-reference
        outside = re.sub(r"\[(?:\\.|[^\]\\])*\]", "", regex)
        if re.search(r"\(\?[=!<]|\\[1-9]|\\[zZG]", outside):
            return None
        regex = re.sub(r"\\0(?![0-7])", r"\\x00", regex)
        regex = re.sub(
            r"\\([1-7][0-7]{0,2})", lambda m: f"\\x{int(m[1], 8):02x}", regex
        )
        key = (regex, on)
        if key not in self.patterns:
            self.patterns[key] = f"{on.upper()}_{len(self.patterns)}"
        return self.patterns[key]

    def condition(self, code: str | None, data: str, count: str) -> str:
        if code is None:
            return "true"
        kept = set(self.state)
        expression = "\n".join(
            line for line in code.splitlines() if not line.lstrip().startswith("#")
        )
        result = self.translate(squash(expression), data, count)
        if result is None:
            self.state = kept
            self.note("Cond", code)
            return "false"
        if result.startswith("(") and result.endswith(")") and balanced(result[1:-1]):
            result = result[1:-1]
        return result

    def translate(self, code: str, data: str, count: str) -> str | None:
        code = code.strip().replace("$self->{", "$$self{")
        code = re.sub(r"\(\$\$self\{(\w+)\} \|\| 0\)", r"$$self{\1}", code)
        if code == 'GetByteOrder() eq "MM"' and data.startswith("r."):
            return "r.order == ByteOrder::Big"
        if m := re.fullmatch(r'substr\(\$\$valPt, (0x\w+), 1\) eq "\\0"', code):
            return f"{data}.get({m[1]}) == Some(&0)"
        if code == r"$$valPt =~ /^02(\d{2})/ and $1 < 11":
            return f"early_color_balance({data})"
        while code.startswith("(") and code.endswith(")") and balanced(code[1:-1]):
            code = code[1:-1].strip()
        for words, joiner in ((("or", "||"), " || "), (("and", "&&"), " && ")):
            if parts := split_top(code, words):
                items = [self.translate(part, data, count) for part in parts]
                if any(item is None for item in items):
                    return None
                return (
                    "("
                    + joiner.join(dict.fromkeys(item for item in items if item))
                    + ")"
                )
        if code.startswith("not "):
            inner = self.translate(code[4:], data, count)
            return inner and f"!({inner})"
        # CIFF records know the heap they are in by its record id
        if m := re.fullmatch(r'\$\$self\{DIR_NAME\} ?(eq|ne) ?"(\w+)"', code):
            ids = [
                key
                for root in self.roots
                for key, entries in self.tables[root]["tags"].items()
                if any(entry.get("name") == m[2] for entry in entries)
            ]
            if len(ids) == 1:
                return (
                    f"cx.directory {'==' if m[1] == 'eq' else '!='} 0x{int(ids[0]):04x}"
                )
            return None
        if code == "$$self{MetaVersion}":
            return f"!cx.state.{self.kept('MetaVersion')}.is_empty()"
        if m := re.fullmatch(
            r"""\$\$self\{MetaVersion\} (eq|ne) ["']([A-Za-z0-9]+)["']""", code
        ):
            return f"cx.state.{self.kept('MetaVersion')} {'==' if m[1] == 'eq' else '!='} {text(m[2])}"
        if code == '$$self{ColorBalanceVersion} ge "0104"':
            return 'cx.state.color_balance_version_text.as_str() >= "0104"'
        if code == "$$self{TagB042} = Get16u($valPt, 0)" and data == "e.block.data()":
            field = self.kept("TagB042")
            self.hoisted.append(
                f"cx.state.{field} = e.block.u16(0).unwrap_or_default() as f64;"
            )
            return f"cx.state.{field} != 0.0"
        if m := re.fullmatch(
            r"\$\$self\{(Model|Make)\} ?(=~|!~) ?m?/((?:\\.|[^/])*)/(i?)", code
        ):
            name = self.pattern(("(?i)" if m[4] else "") + m[3], "model")
            field = "cx.model" if m[1] == "Model" else "out.make"
            return name and f"{'' if m[2] == '=~' else '!'}{name}.is_match({field})"
        if m := re.fullmatch(r"\$\$valPt ?(=~|!~) ?/((?:\\.|[^/])*)/s?", code):
            name = self.pattern("(?s-u)" + m[2], "bytes")
            return name and f"{'' if m[1] == '=~' else '!'}{name}.is_match({data})"
        if m := re.fullmatch(
            r"\$\$self\{Software\} ?(=~|!~) ?m?/((?:\\.|[^/])*)/(i?)", code
        ):
            name = self.pattern(("(?i)" if m[3] else "") + m[2], "model")
            return name and f"{'' if m[1] == '=~' else '!'}{name}.is_match(cx.software)"
        if m := re.fullmatch(r"defined \$\$self\{(\w+)\}", code):
            # set by the member's stores (see `generate`)
            return f"cx.state.{self.kept(m[1] + '_defined')}"
        if m := re.fullmatch(r"\$\$self\{(\w+)\} ?(=~|!~) ?/((?:\\.|[^/])*)/", code):
            # a number the note stored, matched as the reference prints it
            name = self.pattern(m[3], "model")
            # the member's text or printed number, decided in `generate`
            return (
                name
                and f"{'' if m[2] == '=~' else '!'}{name}.is_match(@MEMBER[{snake(m[1])}])"
            )
        if m := re.fullmatch(r"\$\$self\{TIFF_TYPE\} ?(eq|ne) ?[\"'](\w+)[\"']", code):
            return f"cx.tiff_type {'==' if m[1] == 'eq' else '!='} {text(m[2])}"
        if m := re.fullmatch(r"\$\$self\{Model\} ?(eq|ne) ?[\"']([^\"']*)[\"']", code):
            return f"cx.model {'==' if m[1] == 'eq' else '!='} {text(m[2])}"
        if data == "e.block.data()":
            if code == "defined $$self{ImageStabilization}":
                return 'out.has("ImageStabilization")'
            if m := re.fullmatch(r'\$\$valPt ?(eq|ne) ?"([A-Za-z0-9 ]+)"', code):
                return f"e.text() {'==' if m[1] == 'eq' else '!='} {text(m[2])}"
            if m := re.fullmatch(r"\$format ?(eq|ne) ?[\"'](\w+)[\"']", code):
                return f"e.format() {'==' if m[1] == 'eq' else '!='} {text(m[2])}"
            if m := re.fullmatch(r"\$format ?=~ ?/\^(\w+)/", code):
                return f"e.format().starts_with({text(m[1])})"
        if m := re.fullmatch(r"\$count ?(==|!=|<=|>=|<|>|eq|ne) ?(\d+)", code):
            operator = {"eq": "==", "ne": "!="}.get(m[1], m[1])
            return f"{count} {operator} {m[2]}"
        if m := re.fullmatch(r"\$\$self\{(\w+)\} ?= ?\$count", code):
            # the reference assigns while testing; the store goes before the alternatives
            self.hoisted.append(f"cx.state.{self.kept(m[1])} = {count} as f64;")
            return f"{count} != 0"
        if m := re.fullmatch(
            rf"\$\$self\{{(\w+)\}}(?: ?(==|!=|<=|>=|<|>) ?{NUMBER})?", code
        ):
            name = self.kept(m[1])
            if m[2]:
                return f"cx.state.{name} {m[2]} {rust_float(number(m[3]))}"
            return f"cx.state.{name} != 0.0"
        # arithmetic on the numbers the note stored
        strings = ("Model", "Make", "Software", "TIFF_TYPE", "FILE_TYPE", "MetaVersion")
        test = arithmetic(
            code,
            None,
            truth=True,
            member=lambda name: (
                None if name in strings else f"cx.state.{self.kept(name)}"
            ),
        )
        return test

    def kept(self, name: str) -> str:
        """A state field a condition reads."""
        self.state.add(snake(name))
        return snake(name)

    # conversions

    def lookup(self, mapping: dict[str, str], name: str) -> tuple[str, bool]:
        """A `match` function for a lookup table, and whether its keys are integers."""
        if name in LENS_TAGS:
            return self.lens_lookup(mapping, name), False
        integral = [key for key in mapping if re.fullmatch(r"-?\d+", key)]
        numeric = bool(integral) and len(integral) >= len(mapping) * 0.9
        # fractional keys only serve the reference's OTHER lens matching
        entries: list[tuple[Any, str]] = sorted(
            [(int(key), mapping[key]) for key in integral]
            if numeric
            else mapping.items()
        )
        key = (numeric, tuple(entries))
        if not entries:
            return "", numeric
        if key not in self.lookups:
            function = snake(name)
            while function in self.lookups.values() or function in self.names.values():
                function += "_"
            self.lookups[key] = function
            arms = "\n".join(
                f"{k if numeric else text(k)} => {text(label)}," for k, label in entries
            )
            argument = "value: i64" if numeric else "value: &str"
            self.lookup_code.append(
                f"fn {function}({argument}) -> Option<&'static str> {{\n"
                f"Some(match value {{\n{arms}\n_ => return None,\n}})\n}}\n"
            )
        return self.lookups[key], numeric

    def lens_lookup(self, mapping: dict[str, str], name: str) -> str:
        """A lens table as sorted (key, lens) data, every key kept: the
        LensID composite looks up a type's alternatives `<type>.1`, `.2`."""
        entries = tuple(sorted(mapping.items(), key=lambda item: item[0].encode()))
        key = ("lens", entries)
        if key not in self.lookups:
            function = snake(name)
            while function in self.lookups.values() or function in self.names.values():
                function += "_"
            self.lookups[key] = function
            rows = "\n".join(f"({text(k)}, {text(label)})," for k, label in entries)
            self.lookup_code.append(
                f"pub(crate) static {function.upper()}: KeyTable = KeyTable(&[\n{rows}\n]);\n"
                f"fn {function}(value: &str) -> Option<&'static str> {{\n"
                f"{function.upper()}.get(value)\n}}\n"
            )
        return self.lookups[key]

    def lens_table(self, info: dict[str, Any]) -> str | None:
        """The static lens table a LensType tag prints with, if any."""
        conv = info.get("printconv")
        if (
            info["name"] not in LENS_TAGS
            or not isinstance(conv, dict)
            or "map" not in conv
        ):
            return None
        if not conv["map"]:
            return None
        return self.lens_lookup(conv["map"], info["name"]).upper()

    def printed_lookup(
        self,
        conv: dict[str, Any],
        value: Value,
        name: str,
        hex_flag: bool,
        per_word: int = 32,
    ) -> str | None:
        function, numeric = self.lookup(conv["map"], name)
        extra = conv.get("extra", {})
        var, kind = value.var, value.kind
        if numeric:
            found = {
                "int": f"{function}({var})",
                "num": f"whole({var}).and_then({function})",
                "text": f"{var}.parse().ok().and_then({function})",
                "value": f"int(&{var}).and_then({function})",
                # the reference looks up the joined words, so only one matches
                "ints": f"match {var}[..] {{ [word] => {function}(word), _ => None }}",
            }.get(kind)
        else:
            found = {
                "text": f"{function}(&{var})",
                "int": f"{function}(&{var}.to_string())",
                "ints": f"{function}(&word_string(&{var}))",
                "value": f"{function}(&{var}.to_string())",
            }.get(kind)
        if found is None:
            return None
        if not function:
            found = "None::<&str>"
        if "OTHER" in extra:
            if extra["OTHER"] == "sub Image::ExifTool::Canon::__ANON__" and conv[
                "map"
            ] == {"-559038737": "n/a"}:
                # Canon's picture-style OTHER returns the number unchanged.
                return f"{found}.map_or_else(|| {var}.to_string(), str::to_owned)"
            other = PORTS.get(extra["OTHER"]) or OTHER_PORTS.get((extra["OTHER"], name))
            expression = other and self.port(other[0], value)
            if expression:
                return f"{found}.map_or_else(|| {expression}, str::to_owned)"
            self.note("Other", extra["OTHER"])
        if "BITMASK" in extra and kind == "int":
            names = ", ".join(
                f"({int(bit)}, {text(label)})"
                for bit, label in sorted(
                    extra["BITMASK"].items(), key=lambda item: int(item[0])
                )
            )
            return f"{found}.map_or_else(|| bits({var}, &[{names}]), str::to_owned)"
        if "BITMASK" in extra and kind in ("value", "ints", "text"):
            # a list: DecodeBits counts bits across its words
            names = ", ".join(
                f"({int(bit)}, {text(label)})"
                for bit, label in sorted(
                    extra["BITMASK"].items(), key=lambda item: int(item[0])
                )
            )
            return f"{found}.map_or_else(|| word_bits(&{var}, {per_word}, &[{names}]), str::to_owned)"
        if (hex_flag or extra.get("PrintHex")) and kind == "int":
            return f"label_hex({found}, {var})"
        fallback = {"text": f"&{var}", "ints": f"word_string(&{var})"}.get(
            kind, shown(var, kind)
        )
        return f"label({found}, {fallback})"

    @staticmethod
    def port(template: str, value: Value) -> str | None:
        forms = views(value.var, value.kind)
        for token in ("$N", "$I", "$V"):
            if token in template:
                if token not in forms:
                    return None
                template = template.replace(token, forms[token])
        return template

    def raw_conv(self, conv: dict[str, Any] | None, value: Value) -> None:
        """Adds the reference's RawConv as conditions on the value."""
        if conv is None:
            return
        source = squash(conv.get("code", ""))
        if source == "$$self{OPTIONS}{Unknown} ? $val : undef":
            value.conds.append("out.unknown")
            return
        if value.kind in ("text", "bytes") and (
            match := re.fullmatch(
                r"\$val ?=~ ?/((?:\\.|[^/])*)/ ?\? ?(\$val ?: ?undef|undef ?: ?\$val)",
                source,
            )
        ):
            name = self.pattern("(?-u)" + match[1], "bytes")
            if name:
                bytes_of = ".as_bytes()" if value.kind == "text" else ""
                negate = "" if match[2].startswith("$val") else "!"
                value.conds.append(f"{negate}{name}.is_match({value.var}{bytes_of})")
                return
        # the flag is set up front (see `minolta_prd` in `generate`)
        if source == '$$self{MinoltaPRD} = 1 if $$self{FILE_TYPE} eq "MRW"; $val':
            return
        if (
            source
            == 'my @a = split " ", $val; return(($a[0] or $a[1]) && $a[2] < 1000 ? $val : undef);'
        ):
            # camera_info_timestamp validates the fields before converting.
            return
        if store := STORE.fullmatch(source):
            if store["undef"]:
                self.raw_conv({"code": "$val ? $val : undef"}, value)
            return
        if store := STORE_THEN.fullmatch(source):
            # `tag` stores the value before any condition
            self.raw_conv({"code": store["rest"]}, value)
            return
        var, forms = value.var, views(value.var, value.kind)
        if source in ("$val ? $val : undef", "$val || undef"):
            truth = {
                "int": f"{var} != 0",
                "num": f"{var} != 0.0",
                "text": f'!{var}.is_empty() && {var} != "0"',
            }.get(value.kind)
            if truth:
                value.conds.append(truth)
                return
        # a count an earlier tag stored decides whether this one exists
        if m := re.fullmatch(
            rf"\$\$self\{{(\w+)\}} ?(==|!=|<=|>=|<|>) ?{NUMBER} ?\? ?undef ?: ?\$val",
            source,
        ):
            value.conds.append(
                f"cx.state.{snake(m[1])} {NEGATE[m[2]]} {rust_float(number(m[3]))}"
            )
            return
        pattern = rf"\$val ?(==|!=|<=|>=|<|>) ?{NUMBER} ?\? ?(undef ?: ?\$val|\$val ?: ?undef)"
        if "$N" in forms and (m := re.fullmatch(pattern, source)):
            op = m[1] if m[3].startswith("$val") else NEGATE[m[1]]
            limit = number(m[2])
            if value.kind == "int" and limit.is_integer():
                value.conds.append(f"{var} {op} {int(limit)}")
            else:
                value.conds.append(f"({forms['$N']}) {op} {rust_float(limit)}")
            return
        # a test of the value that keeps or drops it
        forms = views(value.var, value.kind)
        strings = ("Model", "Make", "Software", "TIFF_TYPE", "FILE_TYPE", "MetaVersion")
        if (
            (parts := split_ternary(source))
            and {parts[1], parts[2]} == {"$val", "undef"}
            and (
                test := (
                    "$N" in forms
                    and arithmetic(
                        parts[0],
                        forms["$N"],
                        truth=True,
                        member=lambda name: (
                            None if name in strings else f"cx.state.{self.kept(name)}"
                        ),
                    )
                )
                or ("$val" not in parts[0] and self.translate(parts[0], "&[]", "1"))
            )
        ):
            value.conds.append(test if parts[1] == "$val" else f"!({test})")
            return
        if source == r'$val eq "\0\0\0\0" ? undef : $val' and value.kind != "bytes":
            # a number list never prints as four NULs, so the tag stays
            return
        if source in PORTS:
            template, out = PORTS[source]
            expression = self.port(template, value)
            if expression and out == "filter":
                value.conds.append(expression)
                return
            if expression and out.startswith("opt-"):
                value.conds.append(f"let Some({var}) = {expression}")
                value.kind = out.removeprefix("opt-")
                return
            if out == "binary":
                value.binary = True
                return
        self.note("Conv", f"Raw {source}")

    def converted(
        self,
        conv: dict[str, Any] | None,
        value: Value,
        phase: str,
        info: dict[str, Any],
    ) -> Value | None:
        """A ValueConv or PrintConv as a new binding, or None to keep the value."""
        if conv is None:
            return None
        target = "value" if phase == "Value" else "printed"
        if "list" in conv:
            collection = conv["list"]
            # per-element formulas, ported by hand in makernotes/canon
            if self.vendor == "canon" and info["name"] in ("ShutterSpeedRange", "ApertureRange"):
                if phase == "Print":
                    return Value(target, "text", lets=["let printed = ranged;"])
                helper = snake(info["name"])
                return Value(target, "value", lets=[f"let (value, ranged) = {helper}(&{value.var});"])
            if (
                self.vendor == "pentax"
                and info["name"] == "AutoBracketing"
                and phase == "Value"
            ):
                return Value(
                    target,
                    "text",
                    lets=[f"let {target} = bracket_values(&{value.var});"],
                )
            if (
                self.vendor == "pentax"
                and phase == "Print"
                and all(entry and "map" in entry for entry in collection)
            ):
                groups = info.get("relist")
                arms = [
                    f"{index} => {self.printed_lookup(entry, Value('item', 'text'), info['name'], False)},"
                    for index, entry in enumerate(collection)
                ]
                shown_words = (
                    f"word_string(&{value.var})"
                    if value.kind == "ints"
                    else f"{value.var}.to_string()"
                )
                if groups:
                    slices = ", ".join(
                        "&["
                        + ", ".join(
                            map(str, group if isinstance(group, list) else [group])
                        )
                        + "]"
                        for group in groups
                    )
                    expression = f"relist(&{shown_words}, &[{slices}]).into_iter()"
                else:
                    expression = f"{shown_words}.split_whitespace().map(str::to_owned)"
                expression += (
                    f".enumerate().map(|(index, item)| match index {{ {''.join(arms)}"
                    '_ => item, }).collect::<Vec<_>>().join("; ")'
                )
                return Value(
                    target, "text", lets=[f"let {target} = {{ {expression} }};"]
                )
            if info["name"] == "Gradation" and self.vendor == "olympus":
                return Value(
                    target, "text", lets=[f"let {target} = gradation(&{value.var});"]
                )
            if phase == "Print" and value.kind in ("value", "ints", "text"):
                # each value prints with its entry, those past the list as they are
                hex_flag = "PrintHex" in info.get("flags", []) or info.get(
                    "printhex"
                ) not in (None, "0")
                arms = []
                for index, entry in enumerate(collection):
                    if not entry:
                        continue
                    if "map" in entry and all(
                        re.fullmatch(r"-?\d+", key) for key in entry["map"]
                    ):
                        found = self.printed_lookup(
                            entry, Value("item", "int"), info["name"], hex_flag
                        )
                    elif "code" in entry and (
                        m := re.fullmatch(
                            r'"([^"$]*)\$val([^"$]*)"', squash(entry["code"])
                        )
                    ):
                        found = f"format!({text(m[1] + '{item}' + m[2])})"
                    elif "code" in entry and squash(entry["code"]) in PORTS:
                        template, _ = PORTS[squash(entry["code"])]
                        found = self.port(template, Value("item", "int"))
                    else:
                        found = None
                    if found is None:
                        break
                    arms.append(f"{index} => {found},")
                else:
                    words = {
                        "ints": f"{value.var}.clone()",
                        "text": f"{value.var}.split_whitespace().filter_map(|word| word.parse::<i64>().ok()).collect::<Vec<_>>()",
                    }.get(value.kind, f"integers(&{value.var})")
                    expression = (
                        f"{words}.into_iter().enumerate().map(|(index, item)| match index {{"
                        f"{''.join(arms)} _ => item.to_string(),"
                        '}).collect::<Vec<_>>().join("; ")'
                    )
                    return Value(target, "text", lets=[f"let {target} = {expression};"])
            self.note("Conv", f"{phase} list")
            return None
        if "map" in conv:
            hex_flag = "PrintHex" in info.get("flags", []) or info.get(
                "printhex"
            ) not in (None, "0")
            expression = self.printed_lookup(
                conv, value, info["name"], hex_flag, int(info.get("bitsperword", 32))
            )
            if expression is None:
                self.note("Conv", f"{phase} lookup on {value.kind}")
                return None
            return Value(target, "text", lets=[f"let {target} = {expression};"])
        source = squash(conv["code"])
        if source == "$self->ConvertDateTime($val)":
            # without a DateFormat option the reference prints the value as is
            return None
        forms = views(value.var, value.kind)
        if prefix := re.fullmatch(r"\$val =~ s/([A-Za-z]+:)\\s\*//, \$val", source):
            call = f"strip_field(&{value.var}.to_string(), {text(prefix[1])})"
            return Value(target, "text", lets=[f"let {target} = {call};"])
        if source == "$val=~tr/ /./; $val" and value.kind in ("text", "ints", "value"):
            expression = (
                f"{value.var}.replace(' ', \".\")"
                if value.kind in ("text", "value")
                else f'{value.var}.iter().map(i64::to_string).collect::<Vec<_>>().join(".")'
            )
            if value.kind == "value":
                expression = f"{value.var}.to_string().replace(' ', \".\")"
            return Value(target, "text", lets=[f"let {target} = {expression};"])
        if source == 'unpack("H*", $val)' and value.kind in ("bytes", "value"):
            # an IFD entry's value is its string, so its own bytes are read
            data = value.var if value.kind == "bytes" else "e.block.data()"
            expression = f'{data}.iter().map(|byte| format!("{{byte:02x}}")).collect::<String>()'
            return Value(target, "text", lets=[f"let {target} = {expression};"])
        port = PORTS.get(source) or ANONYMOUS_PORTS.get((source, info["name"], phase))
        if port:
            template, out = port
            expression = self.port(template, value)
            if expression and out.startswith("opt-"):
                return Value(
                    target,
                    out.removeprefix("opt-"),
                    conds=[f"let Some({target}) = {expression}"],
                )
            if expression and out != "filter":
                return Value(target, out, lets=[f"let {target} = {expression};"])
        elif "$N" in forms and (
            steps := re.fullmatch(
                rf"\$val((?: ?[*/] ?{NUMBER})*)((?: ?[+-] ?{NUMBER})*)", source
            )
        ):
            if steps[1] or steps[3]:
                expression = forms["$N"]
                for op, literal in re.findall(
                    rf"([*/+-]) ?{NUMBER}", steps[1] + steps[3]
                ):
                    expression = f"{expression} {op} {rust_float(number(literal))}"
                return Value(target, "num", lets=[f"let {target} = {expression};"])
        elif (
            m := re.fullmatch(r'"([^"$\\@{}]*)\$val([^"$\\@{}\[]*)"', source)
        ) and value.kind in (
            "int",
            "num",
            "rat",
            "text",
            "value",
        ):
            printed = (
                value.var if value.kind == "value" else shown(value.var, value.kind)
            )
            return Value(
                target,
                "text",
                lets=[f'let {target} = format!("{m[1]}{{}}{m[2]}", {printed});'],
            )
        if (
            phase == "Value"
            and "$N" in forms
            and "$val" in source
            and (expression := arithmetic(source, forms["$N"]))
        ):
            return Value(target, "num", lets=[f"let {target} = {expression};"])
        if expression := print_text(source, value.var, value.kind):
            return Value(target, "text", lets=[f"let {target} = {expression};"])
        self.note("Conv", f"{phase} {source}")
        return None

    # tags

    def tag(self, info: dict[str, Any], value: Value, raw: str) -> list[str]:
        """The statements that add one tag from a bound raw value."""
        lines: list[str] = []
        store = info.get("datamember")
        raw_source = squash((info.get("rawconv") or {}).get("code", ""))
        if m := STORE.fullmatch(raw_source) or STORE_THEN.fullmatch(raw_source):
            store = m[1]
        forms = views(value.var, value.kind)
        if store and "$N" in forms:
            lines.append(f"cx.state.{snake(store)} = {forms['$N']};")
        elif store and value.kind == "text" and store != "MetaVersion":
            lines.append(f"cx.state.{snake(store)}_text.clone_from(&{value.var});")
        elif store == "ColorBalanceVersion" and value.kind == "bytes":
            lines.append(
                f"cx.state.color_balance_version_text.clone_from(&String::from_utf8_lossy({value.var}).into_owned());"
            )
        if store == "MetaVersion" and value.kind == "text":
            lines.append(f"cx.state.meta_version.clone_from(&{value.var});")
        if store in ("PentaxDate", "PentaxTime"):
            field = snake(store)
            lines.append(f"cx.state.{field} = {field}_code(e.block.data());")
        if (m := STORE.fullmatch(raw_source)) and m["hidden"]:
            # shortcut: the reference lists these only with -U -U, which
            # has no read option yet
            return lines
        kind = value.kind
        self.raw_conv(info.get("rawconv"), value)
        if value.kind != kind:
            raw = raw_value(value.var, value.kind)
        # the reference converts at output, after later tags set the divisor
        late = None
        valueconv = info.get("valueconv")
        if (
            valueconv
            and "code" in valueconv
            and (
                m := re.fullmatch(
                    r"\$val ?/ ?\(\$\$self\{(\w+)\} ?\|\| ?1\)",
                    squash(valueconv["code"]),
                )
            )
        ):
            late, valueconv = m[1], None
        converted = self.converted(valueconv, value, "Value", info)
        # a print of a value the generator could not convert would read the
        # wrong input; the tag keeps its raw value instead
        printed = (
            None
            if valueconv and converted is None
            else self.converted(
                info.get("printconv"), converted or value, "Print", info
            )
        )
        conds = list(value.conds)
        body: list[str] = []
        for step in (converted, printed):
            if step:
                conds += step.conds
                body += step.lets
        if info.get("binary") or value.binary:
            # the reference keeps a binary tag's value as the bytes of its string
            if raw == "e.value()":
                raw = "Value::Bytes(e.binary())"
            elif value.kind == "bytes":
                raw = f"Value::Bytes({value.var}.to_vec())"
            elif value.kind == "value":
                raw = f"Value::Bytes({value.var}.to_string().into_bytes())"
            else:
                raw = f"Value::Bytes(Value::from({raw}).to_string().into_bytes())"
        add = f"out.add({text(info['name'])}, {raw})"
        # a tag's own Priority, else its table's PRIORITY
        priority = info.get("priority", self.table_priority)
        if priority is not None and priority != "1":
            add += f".set_priority({int(priority)})"
        if converted:
            clone = (
                ".clone()" if printed and converted.kind in ("text", "value") else ""
            )
            add += f".set_value(value{clone})"
        if printed:
            add += (
                ".set_print(printed)"
                if printed.kind == "text"
                else ".set_print(printed.to_string())"
            )
            if lenses := self.lens_table(info):
                add += f".set_lens({lenses})"
        body.append(f"{add};")
        if late:
            body.append(f"out.divide_later({text(late)});")
        if info.get("unknown"):
            conds.insert(0, "out.unknown")
        if conds:
            if len(conds) > 1:
                conds = [f"({cond})" if "||" in cond else cond for cond in conds]
            return [*lines, *collapse(" && ".join(conds), body)]
        return [*lines, *body]

    def read(
        self, spec: str | None, default: str, offset: str, count: str | None = None
    ) -> tuple[str, str, str] | None:
        """(read expression, kind, byte length) of the value at `offset` of block `r`."""
        name, inner = default, None
        if spec is not None:
            m = re.fullmatch(r"(\w+)(?:\[(.+)\])?", spec)
            if m is None or m[1] not in FORMATS:
                raise SystemExit(
                    f"format {spec!r} has no reader yet, add one to makernotes/mod.rs"
                )
            name, inner = m[1], m[2]
        inner = inner or count
        width, kind, reader = FORMATS[name]
        if inner is None:
            if name == "string":
                # a string with no size runs to the end of the block
                inner = "$size"
            elif kind in ("text", "bytes"):
                inner = "1"
            else:
                return f"r.{reader}({offset})", kind, str(width)
        n = self.count(inner, offset)
        if n is None:
            return None
        if kind == "text":
            return f"r.text({offset}, {n})", "text", n
        if kind == "bytes":
            return f"r.bytes({offset}, {n})", "bytes", n
        plural = {"int": "ints", "num": "nums", "rat": "rats"}[kind]
        length = f"{n} * {width}" if re.fullmatch(r"\d+", n) else f"({n}) * {width}"
        return f"r.values({offset}, {n}, {width}, Block::{reader})", plural, length

    def count(self, expression: str, offset: str) -> str | None:
        expression = expression.strip()
        if expression.startswith("r.len()"):
            return expression
        if re.fullmatch(r"\d+|0x[0-9a-fA-F]+", expression):
            return str(int(expression, 0))
        if expression == "$size":
            return f"r.len().saturating_sub({offset})"
        # the reference's `$size` is the whole block
        if m := re.fullmatch(r"\$size ?- ?(0x[0-9a-fA-F]+|\d+)", expression):
            return f"r.len().saturating_sub({int(m[1], 0)})"
        if m := re.fullmatch(r"(\d+) ?\* ?\$\$self\{(\w+)\}", expression):
            return f"{m[1]} * cx.state.{snake(m[2])} as usize"
        if m := re.fullmatch(r"\$val\{(\d+)\}", expression):
            return f"usize::try_from(v{m[1]}).unwrap_or(0)"
        if m := re.fullmatch(r"\$\$self\{(\w+)\}", expression):
            return f"cx.state.{snake(m[1])} as usize"
        if m := re.fullmatch(
            r"int\(\(\$val\{(\d+)\}\+15\)/16\)(?:\+(\d+))?", expression
        ):
            words = f"usize::try_from(v{m[1]}).unwrap_or(0).div_ceil(16)"
            return f"{words} + {m[2]}" if m[2] else words
        self.note("Count", expression)
        return None

    def call(
        self, table: str, block: str, sub: dict[str, Any] | None = None
    ) -> list[str]:
        target = self.tables.get(table)
        original = block
        # ProcessVignettingCorr finds its curves in the data, read by hand
        if table.endswith(("::Canon::VignettingCorr", "::Canon::VignettingCorrUnknown")):
            known = str(table.endswith("::VignettingCorr")).lower()
            return [f"vignetting_corr({block}, cx.model, {known}, out);"]
        # ProcessFilters walks its own records, read by hand
        if table.endswith("::Canon::FilterInfo"):
            return [f"filter_info({block}, out);"]
        if (
            self.vendor == "olympus"
            and table.endswith("::Olympus::TextInfo")
            and target
        ):
            names, _ = self.lookup(
                target["tags"]["Type"][0]["printconv"]["map"], "camera_type"
            )
            return [f"text_info({block}.data(), {names}, out);"]
        if target is None or process(target) is None:
            if target is not None:
                self.note("Process", target.get("process_proc", ""))
            elif table in self.skipped:
                self.note("Group", table)
            return []
        if process(target) == "ifd":
            return self.sub_ifd(table, block, sub or {})
        if sub is not None:
            proc = sub.get("ProcessProc") or target.get("process_proc", "")
            if proc.endswith("Nikon::ProcessNikonEncrypted"):
                if (target.get("vars") or {}).get("NIKON_OFFSETS"):
                    self.note(
                        "Process", f"encrypted directory with dynamic offsets: {table}"
                    )
                    return []
                start = int(sub.get("DecryptStart", 0))
                offset = start + int(sub["DirOffset"]) if "DirOffset" in sub else 0
                order = {
                    None: "None",
                    "BigEndian": "Some(ByteOrder::Big)",
                    "LittleEndian": "Some(ByteOrder::Little)",
                }.get(sub.get("ByteOrder"))
                if order is None:
                    self.note("Process", f"encrypted directory byte order: {sub}")
                    return []
                return collapse(
                    f"let Some(data) = decrypt({block}.data(), {start}, cx.keys)",
                    [
                        f"let r = decrypted_block(&data, {block}, {order});",
                        f"{self.names[table]}(r.rest({offset}), cx, out);",
                    ],
                )
            if start := re.fullmatch(r"\$valuePtr ?\+ ?(\d+)", sub.get("Start", "")):
                block = f"{block}.rest({start[1]})"
            if order := {"BigEndian": "Big", "LittleEndian": "Little"}.get(
                sub.get("ByteOrder") or ""
            ):
                block = f"{block}.with_order(ByteOrder::{order})"
        read = [f"{self.names[table]}({block}, cx, out);"]
        proc = (sub or {}).get("ProcessProc") or target.get("process_proc", "")
        if proc.endswith("Sony::ProcessEnciphered"):
            # shortcut: the DoubleCipher of ExifTool 9.04-9.10 edits is not
            # undone, add it with a file that has one
            read = [
                f"let data = decipher({block}.data());",
                f"{self.names[table]}(Block::new(&data, {block}.order), cx, out);",
            ]
        group = target.get("groups", {}).get("1")
        if group and group != self.group:
            read = [f"out.with_group({text(group)}, |out| {{", *read, "});"]
        validate = (sub or {}).get("Validate")
        if validate and (m := re.fullmatch(r"\$val =~ /((?:\\.|[^/])*)/", validate)):
            read = collapse(
                f"{self.pattern('(?s-u)' + m[1], 'bytes')}.is_match({original}.data())",
                read,
            )
        elif validate:
            self.note("Validate", f"{table} {validate}")
        return read

    def sub_ifd(self, table: str, block: str, sub: dict[str, Any]) -> list[str]:
        """An IFD inside an IFD entry's value."""
        start = re.fullmatch(
            r"\$valuePtr(?: ?\+ ?(\d+))?", sub.get("Start", "$valuePtr")
        )
        order = {
            None: "None",
            "BigEndian": "Some(ByteOrder::Big)",
            "LittleEndian": "Some(ByteOrder::Little)",
            "Unknown": None,
        }
        base = re.fullmatch(r"\$start ?([+-]) ?(\d+)", sub.get("Base", "$start + 0"))
        group = self.tables[table].get("groups", {}).get("1")
        if (
            block == "e.block"
            and set(sub) == {"Start", "TagTable", "MaxSubdirs"}
            and sub["Start"] == "$val"
            and group
        ):
            # the reference numbers each directory after the first
            most = int(sub["MaxSubdirs"])
            names = ", ".join(text(group + (str(n) if n else "")) for n in range(most))
            return [
                f"const GROUPS: [&str; {most}] = [{names}];",
                f"for (sub, group) in e.pointed_ifds({most}).iter().zip(GROUPS) {{",
                "out.with_group(group, |out| {",
                f"for entry in sub {{ {self.names[table]}(entry, cx, out); }}",
                "});",
                "}",
            ]
        if block == "e.block" and sub == {"Start": "$val", "TagTable": table}:
            entries = "e.pointed_ifd()"
        elif (
            block == "e.block"
            and table == "Image::ExifTool::Nikon::PreviewIFD"
            and sub.get("ByteOrder") == "Unknown"
            and sub.get("Start") in ("$val", "$val - 36")
        ):
            shift = -36 if sub["Start"].endswith("36") else 0
            entries = f"e.external_ifd({shift})"
        elif (
            block != "e.block"
            or start is None
            or base is None
            or sub.get("ByteOrder") not in order
        ):
            self.note("SubIFD", f"{table} {sub}")
            return []
        else:
            rebase = (
                f"Some({'-' if base[1] == '-' else ''}{base[2]})"
                if "Base" in sub
                else "None"
            )
            if sub.get("ByteOrder") == "Unknown":
                entries = f"e.embedded_ifd({start[1] or 0}, {rebase})"
            else:
                entries = (
                    f"e.ifd({start[1] or 0}, {order[sub.get('ByteOrder')]}, {rebase})"
                )
        loop = [
            f"for sub in {entries} {{",
            f"{self.names[table]}(&sub, cx, out);",
            "}",
        ]
        group = self.tables[table].get("groups", {}).get("1")
        if group and group != self.group:
            loop = [f"out.with_group({text(group)}, |out| {{", *loop, "});"]
        validate = sub.get("Validate")
        if validate is None:
            return loop
        if m := re.fullmatch(r"\$val =~ /((?:\\.|[^/])*)/", validate):
            return collapse(
                f"{self.pattern('(?s-u)' + m[1], 'bytes')}.is_match(e.block.data())",
                loop,
            )
        self.note("SubIFD", f"{table} Validate {validate}")
        return []

    def plist(self, name: str, table: dict[str, Any]) -> str:
        """A binary property list's dictionary, its keys as tag IDs."""
        arms = []
        for key, infos in sorted(table["tags"].items()):
            info = infos[0]
            if info.get("printconv") or info.get("valueconv"):
                body = collapse(
                    "let Some(v) = int(&value)", self.tag(info, Value("v", "int"), "v")
                )
            else:
                body = self.tag(info, Value("value", "value"), "value")
            arms.append(f"{text(key)} => {{\n" + "\n".join(body) + "\n}")
        return "\n".join(
            [
                f"@signature {self.names[name]}",
                "// shortcut: keys the table does not name are skipped",
                "for (key, value) in plist::dictionary(r.data()) {",
                "match key.as_str() {",
                *arms,
                "_ => {}",
                "}",
                "}",
                "}\n",
            ]
        )

    # tables

    def ifd(self, name: str, table: dict[str, Any]) -> str:
        self.table_priority = table.get("priority")
        # a CIFF value stored in its entry is one value of its format
        self.ciff = process(table) == "ciff"
        arms = []
        for tag_id in sorted(table["tags"], key=float):
            if not re.fullmatch(r"\d+", tag_id):
                continue
            branches = []
            for info in table["tags"][tag_id]:
                condition = self.condition(
                    info.get("condition"), "e.block.data()", "e.count"
                )
                if condition != "false":
                    if (
                        name == "Image::ExifTool::Nikon::Main"
                        and "printconv" not in info
                        and info.get("writable") == "string"
                    ):
                        info = {
                            **info,
                            "printconv": {
                                "code": "sub Image::ExifTool::Nikon::FormatString"
                            },
                        }
                    branches.append((condition, self.ifd_tag(info)))
                if condition == "true":
                    break
            body = [*self.hoisted, *chain(branches, ["out.unknown(e);"])]
            self.hoisted = []
            arms.append(f"0x{int(tag_id):04x} => {{\n" + "\n".join(body) + "\n}")
        body = "\n".join(arms)
        cx = "cx" if re.search(r"\bcx\b", body) else "_cx"
        body = (
            "match e.id {\n" + body + "\n_ => out.unknown(e),\n}"
            if body
            else "out.unknown(e);"
        )
        return (
            f"pub(super) fn {self.names[name]}(e: &Entry, {cx}: &mut Context, out: &mut Tags) {{\n"
            + body
            + "\n}\n"
        )

    def ifd_tag(self, info: dict[str, Any]) -> list[str]:
        sub = (info.get("subdirectory") or {}).get("TagTable")
        if sub:
            if sub == "Image::ExifTool::PrintIM::Main":
                return ["out.print_im(e);"]
            return (
                []
                if info.get("unknown")
                else self.call(sub, "e.block", info["subdirectory"])
            )
        if self.vendor == "samsung" and info["name"] == "FocalLengthIn35mmFormat":
            return collapse(
                "let Some(v) = e.block.u32(0)", self.tag(info, Value("v", "int"), "v")
            )
        raw_source = squash((info.get("rawconv") or {}).get("code", ""))
        if raw_source == '$$self{EncryptionKey} = [ split(" ",$val) ]; $val':
            return [
                "let v = e.value();",
                "cx.state.encryption_key = integers(&v);",
                *self.tag({**info, "rawconv": None}, Value("v", "value"), "v"),
            ]
        if match := re.fullmatch(
            r"Image::ExifTool::Samsung::Crypt\(\$self,\$val,\$tagInfo,(.+)\)",
            raw_source,
        ):
            salts = [part.strip('" ') for part in match[1].split(",")]
            values = ", ".join(
                f"({abs(int(salt))}, {str(salt.startswith('-')).lower()})"
                for salt in salts
            )
            format = text(info["writable"])
            return collapse(
                f"let Some(v) = crypt(&e.value(), &cx.state.encryption_key, {format}, &[{values}])",
                self.tag({**info, "rawconv": None}, Value("v", "value"), "v"),
            )
        if info.get("format"):
            width = FORMATS[re.match(r"\w+", info["format"])[0]][0]
            read = self.read(
                info["format"],
                "undef",
                "0",
                None
                if (WRITABLE.get(info.get("writable")) == "int" or self.ciff)
                and not info.get("count")
                # the reference reads the whole entry as bytes or a string
                and info["format"] not in ("undef", "string")
                else "r.len()"
                if width == 1
                else f"r.len() / {width}",
            )
            if read is None:
                return []
            expression, kind, _ = read
            value = Value("v", kind)
            return [
                "let r = e.block;",
                *collapse(
                    f"let Some(v) = {expression}",
                    self.tag(info, value, raw_value("v", kind)),
                ),
            ]
        kind = WRITABLE.get(info.get("writable", ""), "value")
        if self.vendor == "samsung" and (
            info["name"] == "CameraTemperature"
            or (info.get("valueconv") or {}).get("code") == "$val=~s/ .*//; $val"
        ):
            kind = "value"
        if self.vendor == "olympus" and info["name"] in (
            "PanoramaMode",
            "SensorTemperature",
        ):
            kind = "value"
        if info.get("count") not in (None, "1") and kind in ("int", "rat"):
            # a list keeps its decoded value
            kind = "value"
        if self.vendor == "sigma" and info["name"] == "ExposureTime2":
            kind = "num"
        offset = info.get("isoffset") in ("1", "2", "3") and kind == "int"
        value = Value("v", kind)
        # the raw value keeps every item of a list the conversions read one of
        raw = {"bytes": "Value::Bytes(v.to_vec())", "text": "v.as_str()"}.get(
            kind, "e.value()"
        )
        lines = self.tag(info, value, "v" if offset else raw)
        if not re.search(r"\bv\b", "\n".join(lines)):
            return lines
        if (
            (port := PORTS.get(raw_source))
            and port[1].startswith("opt-")
            and "$" not in port[0]
        ):
            return lines
        match kind:
            case "int" if offset:
                # the reference makes offsets absolute in the file
                return collapse("let Some(v) = e.int().map(|v| v + cx.offsets)", lines)
            case "int":
                return collapse("let Some(v) = e.int()", lines)
            case "rat":
                return collapse("let Some(v) = e.rational()", lines)
            case "num":
                return collapse(
                    "let Some(v) = e.value().as_f64().or_else(|| e.text().parse().ok())",
                    lines,
                )
            case "text":
                return ["let v = e.text();", *lines]
            case "bytes":
                return ["let v = e.block.data();", *lines]
            case _:
                return ["let v = e.value();", *lines]

    def binary(self, name: str, table: dict[str, Any]) -> str:
        self.table_priority = table.get("priority")
        default = table.get("format", "int8u")
        step = FORMATS[default][0]
        referenced = set(re.findall(r"\$val\{(\d+)\}", json.dumps(table["tags"])))
        lines = []
        # the reference's $varSize: a Hook shifts the offsets of later tags
        shifted = False
        for tag_id in sorted(table["tags"], key=float):
            if not re.fullmatch(r"\d+(?:\.\d+)?", tag_id):
                continue
            offset: int | str = int(tag_id.split(".")[0]) * step
            if shifted:
                offset = (
                    f"{offset}_usize.checked_add_signed(var_size).unwrap_or(usize::MAX)"
                )
            infos = table["tags"][tag_id]
            if infos[0].get("format") == "var_int16u":
                # an int16u size, then that many bytes; later tags move by
                # the size, as $varSize does
                info = infos[0]
                if not shifted:
                    lines.insert(0, "let mut var_size: isize = 0;")
                shifted = True
                body = self.tag(info, Value("v", "bytes"), raw_value("v", "bytes"))
                lines += [
                    f"// {info['name']}",
                    f"let at = {offset};",
                    "let size = r.u16(at).map_or(0, |n| n as usize + 2).min(r.len().saturating_sub(at));",
                    *collapse("let Some(v) = r.bytes(at, size)", body),
                    "var_size += size as isize - 2;",
                ]
                continue
            if tag_id in referenced:
                reader = FORMATS[
                    re.match(r"\w+", infos[0].get("format") or default)[0]
                ][2]
                lines.append(f"let v{tag_id} = r.{reader}({offset}).unwrap_or(0);")
            branches = []
            for info in infos:
                condition = self.condition(
                    info.get("condition"), f"r.rest({offset}).data()", "1"
                )
                if condition != "false":
                    branches.append((condition, self.binary_tag(info, default, offset)))
                if condition == "true":
                    break
            body = chain(branches, [])
            if body:
                lines += [f"// {', '.join(info['name'] for info in infos)}", *body]
            for info in infos:
                if (hook := info.get("hook")) and (shift := self.hook(hook, offset)):
                    # the reference runs a Hook only for a tag whose Condition holds
                    condition = self.condition(
                        info.get("condition"), f"r.rest({offset}).data()", "1"
                    )
                    if condition == "false":
                        continue
                    if condition != "true":
                        shift = f"if {condition} {{ {shift} }}"
                    if "var_size" in shift and not shifted:
                        lines.insert(0, "let mut var_size: isize = 0;")
                        shifted = True
                    lines.append(shift)
        code = "\n".join(lines)
        code = re.sub(
            r"^let (v\d+) = r\..*?;\n",
            lambda m: m[0] if len(re.findall(rf"\b{m[1]}\b", code)) > 1 else "",
            code,
            flags=re.MULTILINE,
        )
        self.hoisted = []
        return "\n".join([f"@signature {self.names[name]}", code, "}\n"])

    def hook(self, code: str, offset: int | str = 0) -> str | None:
        """A Hook of the form `$varSize += N if condition`, as a statement
        run after its tag is read; other hooks are noted."""
        if squash(code).startswith("$$self{LensInfoSerial} = substr($$dataPt,$pos,4)"):
            # Canon LensInfo: whether the lens reports a serial, and which
            # counter layout it uses
            return (
                f"let at = {offset};"
                "cx.state.lens_info_serial = f64::from(u8::from(r.data().get(at..at + 4) != Some(&[0u8; 4][..])));"
                "cx.state.lens_info_layout2 = f64::from(u8::from(r.len() >= at + 18"
                " && r.data()[at + 7..at + 9] == [0, 0] && r.data()[at + 12..at + 18] != [0u8; 6]));"
            )
        # a size a stored member gives, as CanonVRD's DLO data
        if m := re.fullmatch(
            r"\$varSize ([+-])= \$\$self\{(\w+)\}(?: ?\+ ?(0x[0-9a-fA-F]+|\d+))?",
            squash(code),
        ):
            extra = f" + {int(m[3], 0)}" if m[3] else ""
            return f"var_size {m[1]}= cx.state.{snake(m[2])} as isize{extra};"
        m = re.fullmatch(r"\$varSize ([+-])= (\d+) if (.+)", squash(code))
        # shortcut: only camera-name conditions; CanonFirm needs FindFirmVer
        # and FirmwareVersion string comparisons, port them with those
        members = set(re.findall(r"\$\$self\{(\w+)\}", m[3])) if m else set()
        amount = m and members <= {"Model", "Make", "Software"} and m[2]
        condition = amount and self.translate(m[3], "r.data()", "1")
        if not (amount and condition):
            self.note("Hook", code)
            return None
        return f"if {condition} {{ var_size {m[1]}= {amount}; }}"

    def binary_tag(
        self, info: dict[str, Any], default: str, offset: int | str
    ) -> list[str]:
        # a hooked tag reads right only once its hook is translated (`binary`)
        if (hook := info.get("hook")) and self.hook(hook) is None:
            return []
        if squash((info.get("rawconv") or {}).get("code", "")) == "undef":
            return []
        sub = (info.get("subdirectory") or {}).get("TagTable")
        if sub:
            # as in `ifd_tag`: the reference reads it only with -u
            return [] if info.get("unknown") else self.call(sub, f"r.rest({offset})")
        read = self.read(info.get("format"), default, str(offset))
        if read is None:
            return []
        expression, kind, _ = read
        if mask := info.get("mask"):
            shift = int(info.get("bitshift", 0))
            masked = f"v & {int(mask)}"
            if shift:
                masked = f"({masked}) >> {shift}"
            expression += f".map(|v| {masked})"
        value = Value("v", kind)
        return collapse(
            f"let Some(v) = {expression}", self.tag(info, value, raw_value("v", kind))
        )

    def serial(self, name: str, table: dict[str, Any]) -> str:
        self.table_priority = table.get("priority")
        default = table.get("format", "int8u")
        lines = ["let mut at = 0;"]
        last = max(int(key) for key in table["tags"] if re.fullmatch(r"\d+", key))
        index = 0
        while str(index) in table["tags"]:
            infos = table["tags"][str(index)]
            branches = []
            for info in infos:
                condition = self.condition(
                    info.get("condition"), "r.rest(at).data()", "1"
                )
                if condition == "false":
                    continue
                spec = info.get("format")
                read = self.read(
                    "string[$size]" if spec == "string" else spec, default, "at"
                )
                if read is None:
                    branches.append((condition, ["return;"]))
                    break
                expression, kind, length = read
                var = f"v{index}"
                body = [f"let Some({var}) = {expression} else {{ return }};"]
                if index != last:
                    body.append(f"at += {length};")
                tag = self.tag(info, Value(var, kind), raw_value(var, kind))
                if kind in ("ints", "nums", "rats", "text", "bytes"):
                    tag = collapse(f"!{var}.is_empty()", tag)
                branches.append((condition, body + tag))
                if condition == "true":
                    break
            lines += [
                f"// {', '.join(info['name'] for info in infos)}",
                # the last entry has nothing after it to skip
                *chain(branches, [] if index == last else ["return;"]),
            ]
            index += 1
        return "\n".join([f"@signature {self.names[name]}", *lines, "}\n"])

    def custom(self, name: str, table: dict[str, Any]) -> str:
        """The reference's ProcessCanonCustom: a size word, then one word per
        function with its number in the high byte and its value in the low."""
        d60 = self.condition(r"$$self{Model} =~ /\bD60\b/", "r.data()", "1")
        lines = [
            "let Ok(size) = i64::try_from(r.len()) else { return };",
            "let Some(len) = r.u16(0) else { return };",
            f"if len != size && !({d60} && len + 2 == size) {{ return; }}",
            "let mut at = 2;",
            "while at + 1 < r.len() {",
            "let Some(word) = r.u16(at) else { return };",
            "let v = word & 0xff;",
            "match word >> 8 {",
        ]
        for tag_id in sorted(table["tags"], key=float):
            if not re.fullmatch(r"\d+", tag_id):
                continue
            branches = []
            for info in table["tags"][tag_id]:
                condition = self.condition(info.get("condition"), "r.data()", "1")
                if condition != "false":
                    branches.append(
                        (
                            condition,
                            self.tag(info, Value("v", "int"), raw_value("v", "int")),
                        )
                    )
                if condition == "true":
                    break
            body = chain(branches, [])
            if body:
                lines += [f"{tag_id} => {{", *body, "}"]
        if lines[-1] == "match word >> 8 {":
            # no known functions: nothing to read
            lines = []
        else:
            lines += ["_ => {}", "}", "at += 2;", "}"]
        return "\n".join([f"@signature {self.names[name]}", *lines, "}\n"])

    def custom2(self, name: str, table: dict[str, Any]) -> str:
        """The reference's ProcessCanonCustom2: a size word and a group count,
        then groups of records holding an ID, a count and signed words."""
        arms = []
        for tag_id in sorted(table["tags"], key=float):
            branches = []
            for info in table["tags"][tag_id]:
                condition = self.condition(info.get("condition"), "r.data()", "num")
                if condition != "false":
                    printed = info.get("printconv")
                    listed = not printed or "list" in printed
                    listed = listed or info.get("count") not in (None, "1")
                    value = Value("v", "ints" if listed else "int")
                    tag = self.tag(info, value, raw_value("v", value.kind))
                    if not listed:
                        tag = ["let Some(&v) = v.first() else { return };", *tag]
                    branches.append((condition, tag))
                if condition == "true":
                    break
            body = chain(branches, [])
            if body:
                arms += [f"{tag_id} => {{", *body, "}"]
        return "\n".join(
            [
                f"@signature {self.names[name]}",
                "let word = |at: usize| r.u32(at).and_then(|word| usize::try_from(word).ok());",
                "if r.len() < 8 || r.u16(0).and_then(|size| usize::try_from(size).ok()) != Some(r.len()) { return; }",
                "let mut at = 8;",
                "while at + 12 <= r.len() {",
                "let Some(size) = word(at + 4) else { return };",
                "if size < 8 { return; }",
                "at += 12;",
                "let end = at.saturating_add(size - 8);",
                "if end > r.len() { return; }",
                "let mut pos = at;",
                "while pos + 8 < end {",
                "let (Some(id), Some(mut num)) = (r.u32(pos), word(pos + 4)) else { return };",
                "let next = |num: usize| num.saturating_mul(4).saturating_add(pos + 8);",
                "if next(num) > end { break; }",
                "// the 1D X Mark III's firmware 1.0.0 miscounts 0x70c",
                "if id == 0x70c && num == 0x66 && next(num) + 8 < end && word(next(num) + 4) == Some(0x70f) { num += 1; }",
                "let Some(v) = r.values(pos + 8, num, 4, Block::i32) else { return };",
                "match id {",
                *arms,
                "_ => {}",
                "}",
                "pos = next(num);",
                "}",
                "at = end;",
                "}",
                "}\n",
            ]
        )

    def offsets(self, name: str, table: dict[str, Any]) -> str:
        """The reference's ProcessNikonCaptureOffsets: a count, then 12-byte
        records holding a 32-bit tag ID and a 32-bit value."""
        arms = []
        for tag_id in sorted(table["tags"], key=float):
            info = table["tags"][tag_id][0]
            body = self.tag(info, Value("v", "int"), raw_value("v", "int"))
            arms.append(f"{tag_id} => {{\n" + "\n".join(body) + "\n}")
        return "\n".join(
            [
                f"@signature {self.names[name]}",
                "let Some(count) = r.u16(0) else { return };",
                "let count = count as usize;",
                "if count == 0 || count * 12 + 2 > r.len() { return; }",
                "for index in 0..count {",
                "let at = 2 + 12 * index;",
                "let (Some(id), Some(v)) = (r.u32(at), r.u32(at + 4)) else { return };",
                "match id {",
                *arms,
                "_ => {}",
                "}",
                "}",
                "}\n",
            ]
        )

    def capture(self, name: str, table: dict[str, Any]) -> str:
        """The reference's ProcessNikonCapture: little-endian 22-byte record
        headers with a 32-bit tag ID and, at 18, the value size plus 4."""
        arms = []
        for tag_id in sorted(table["tags"], key=float):
            if not re.fullmatch(r"\d+", tag_id):
                continue
            info = table["tags"][tag_id][0]
            sub = (info.get("subdirectory") or {}).get("TagTable")
            if sub:
                body = self.call(sub, "r")
            else:
                spec = info.get("format") or info.get("writable")
                if spec in ("string", "undef"):
                    spec = f"{spec}[r.len()]"
                if not spec:
                    # an unnamed format is read by its size, as the reference does
                    body = []
                    for size, reader in ((1, "u8"), (2, "u16"), (4, "u32")):
                        tag = self.tag(info, Value("v", "int"), raw_value("v", "int"))
                        body += [
                            f"if r.len() == {size} && let Some(v) = r.{reader}(0) {{",
                            *tag,
                            "}",
                        ]
                else:
                    read = self.read(spec, "int8u", "0")
                    if read is None:
                        continue
                    expression, kind, _ = read
                    body = collapse(
                        f"let Some(v) = {expression}",
                        self.tag(info, Value("v", kind), raw_value("v", kind)),
                    )
            if body:
                arms.append(f"{int(tag_id)} => {{\n" + "\n".join(body) + "\n}")
        return "\n".join(
            [
                f"@signature {self.names[name]}",
                "let data = r.data();",
                "let mut at = 22;",
                "while at + 22 < data.len() {",
                "let r = Block::new(&data[at..], ByteOrder::Little);",
                "let (Some(id), Some(size)) = (r.u32(0), r.u32(18)) else { return };",
                "at += 22;",
                "let Some(size) = usize::try_from(size - 4).ok().filter(|size| at + size <= data.len()) else { return };",
                "let r = Block::new(&data[at..at + size], ByteOrder::Little);",
                "match id {",
                *arms,
                "_ => {}",
                "}",
                "at += size;",
                "}",
                "}\n",
            ]
        )

    def phaseone(self, name: str, table: dict[str, Any]) -> str:
        """The reference's ProcessPhaseOne: a header naming the byte order and
        the directory, then entries of a tag ID, (in 16-byte entries) a format
        size, a value size and the value or its offset."""
        size = int(table["vars"]["ENTRY_SIZE"])
        header = (
            '(data.starts_with(b"IIII") && &data[5..8] == b"waR" || data.starts_with(b"MMMMRaw"))'
            if size == 16
            else 'matches!(&data[..8], b"IIII\\x01\\0\\0\\0" | b"MMMM\\0\\0\\0\\x01")'
        )
        arms = []
        for tag_id in sorted(table["tags"], key=float):
            if not re.fullmatch(r"\d+", tag_id):
                continue
            info = table["tags"][tag_id][0]
            sub = (info.get("subdirectory") or {}).get("TagTable")
            spec = info.get("format")
            if sub:
                body = self.call(sub, "r")
            elif spec:
                width = FORMATS[spec][0]
                # the reference sizes every value by its entry; a print
                # conversion that splits it needs the whole list
                splits = "split" in json.dumps(info.get("printconv") or {})
                if spec in ("string", "undef") or "count" in info or splits:
                    spec = (
                        f"{spec}[r.len()]"
                        if width == 1
                        else f"{spec}[r.len() / {width}]"
                    )
                read = self.read(spec, "int8u", "0")
                if read is None:
                    continue
                expression, kind, _ = read
                body = collapse(
                    f"let Some(v) = {expression}",
                    self.tag(info, Value("v", kind), raw_value("v", kind)),
                )
            elif info.get("printconv") or info.get("valueconv"):
                body = collapse(
                    "let Some(v) = int(&value)",
                    self.tag(info, Value("v", "int"), "v"),
                )
            else:
                body = self.tag(info, Value("value", "value"), "value")
            if body:
                arms.append(f"{tag_id} => {{\n" + "\n".join(body) + "\n}")
        dynamic = any("value" in re.findall(r"\w+", arm) for arm in arms)
        return "\n".join(
            [
                f"@signature {self.names[name]}",
                "let data = r.data();",
                f"if data.len() < 12 || !({header}) {{ return; }}",
                'let order = if data.starts_with(b"II") { ByteOrder::Little } else { ByteOrder::Big };',
                "let note = Block::new(data, order);",
                "let Some(ifd) = note.u32(8).and_then(|ifd| usize::try_from(ifd).ok()) else { return };",
                "if ifd + 8 > data.len() { return; }",
                "let Some(count) = note.u32(ifd).and_then(|count| usize::try_from(count).ok()) else { return };",
                f"if !(2..=300).contains(&count) || ifd + 8 + {size} * count > data.len() {{ return; }}",
                "for index in 0..count {",
                f"let entry = ifd + 8 + {size} * index;",
                f"let (Some(id), Some(size)) = (note.u32(entry), note.u32(entry + {size - 8})) else {{ return }};",
                f"let format = {'phase_one_format(note.u32(entry + 4))' if size == 16 else 'if size % 4 != 0 { "undef" } else { "int32s" }'};",
                f"let mut at = entry + {size - 4};",
                "if size > 4 {",
                "if size > 0x7fff_ffff { return; }",
                "let Some(offset) = note.u32(at).and_then(|offset| usize::try_from(offset).ok()) else { return };",
                "at = offset;",
                "}",
                "let Some(value) = data.get(at..).and_then(|rest| rest.get(..size as usize)) else { return };",
                "let r = Block::new(value, order);",
                *(
                    ["let value = phase_one_value(r, format);"]
                    if dynamic
                    else ["let _ = format;"]
                ),
                "match id {",
                *arms,
                "_ => {}",
                "}",
                "}",
                "}\n",
            ]
        )

    def edit(self, name: str, table: dict[str, Any]) -> str:
        """The reference's ProcessEditData: records of an int32u size and
        data, of which the first holds sections read in turn, each of a fixed
        size, of a leading int32u size, or of the rest of the record."""
        lines = [
            f"@signature {self.names[name]}",
            "let Some(data) = first_edit_record(&r, out) else { return };",
            "let mut start = 0;" if len(table["tags"]) > 1 else "let start = 0;",
        ]
        for index in sorted(table["tags"], key=int):
            info = table["tags"][index][0]
            size = info.get("size", "rest")
            lines.append(f"// {info['name']}")
            if size == "rest":
                lines.append("let size = data.len() - start;")
            elif size == "0":
                lines += [
                    "let Some(size) = Block::new(data, r.order).u32(start).and_then(|size| usize::try_from(size).ok()) else { return };",
                    "start += 4;",
                    "let size = size.min(data.len().saturating_sub(start));",
                ]
            else:
                lines.append(
                    f"let size = {int(size, 0)}.min(data.len().saturating_sub(start));"
                )
            call = self.call(
                info["subdirectory"]["TagTable"],
                "Block::new(&data[start..start + size], r.order)",
            )
            lines += collapse("size > 0", call)
            lines.append("start += size;")
        # the last section's end is not read
        lines.pop()
        return "\n".join([*lines, "}\n"])

    def dr4(self, name: str, table: dict[str, Any]) -> str:
        """The reference's ProcessDR4: a 32-byte header (its byte order, then
        the entry count at 28), then 28-byte entries of a tag ID, a format,
        three flags, an offset and a size. Flag `n` of tag `id` is the tag
        `id.n`."""
        arms, flags = [], []
        for tag_id, infos in sorted(table["tags"].items()):
            info = infos[0]
            sub = (info.get("subdirectory") or {}).get("TagTable")
            if tag_id == "header":
                continue
            if m := re.fullmatch(r"0x([0-9a-f]+)\.(\d)", tag_id):
                body = collapse(
                    "let Some(v) = int(&flag)", self.tag(info, Value("v", "int"), "v")
                )
                flags.append(f"(0x{m[1]}, {m[2]}) => {{\n" + "\n".join(body) + "\n}")
                continue
            if sub:
                body = self.call(sub, "r")
            elif info.get("binary"):
                body = self.tag(
                    info, Value("r.data()", "bytes"), raw_value("r.data()", "bytes")
                )
            else:
                printconv = info.get("printconv") or {}
                code = printconv.get("code", "") if isinstance(printconv, dict) else ""
                if "map" in printconv:
                    body = collapse(
                        "let Some(v) = int(&value)",
                        self.tag(info, Value("v", "int"), "v"),
                    )
                elif "=~" in code:
                    body = [
                        "let v = value.to_string();",
                        *self.tag(info, Value("v", "text"), "v.as_str()"),
                    ]
                elif code or info.get("valueconv"):
                    body = collapse(
                        "let Some(v) = value.as_f64()",
                        self.tag(info, Value("v", "num"), "v"),
                    )
                else:
                    body = self.tag(info, Value("value", "value"), "value")
            if body:
                arms.append(f"0x{int(tag_id):x} => {{\n" + "\n".join(body) + "\n}")
        header = table["tags"]["header"][0]["subdirectory"]["TagTable"]
        return "\n".join(
            [
                f"@signature {self.names[name]}",
                "let data = r.data();",
                'let order = match data.get(..2) { Some(b"II") => ByteOrder::Little, Some(b"MM") => ByteOrder::Big, _ => {',
                'out.warn("Invalid DR4 directory");',
                "return;",
                "} };",
                "if data.len() < 32 {",
                'out.warn("Invalid DR4 directory");',
                "return;",
                "}",
                "let note = Block::new(data, order);",
                *self.call(header, "Block::new(&data[..32], order)"),
                "let Some(count) = note.u32(28).and_then(|count| usize::try_from(count).ok()) else { return };",
                "if count.checked_mul(28).and_then(|size| size.checked_add(36)).is_none_or(|end| end > data.len()) {",
                'out.warn("Invalid DR4 directory");',
                "return;",
                "}",
                "for index in 0..count {",
                "let entry = 36 + 28 * index;",
                "let (Some(id), Some(format), Some(offset), Some(size)) = (note.u32(entry), note.u32(entry + 4), note.u32(entry + 20), note.u32(entry + 24)) else { break };",
                "let (offset, size) = (offset as usize, size as usize);",
                "if offset.saturating_add(size) >= data.len() { continue; }",
                "let r = Block::new(&data[offset..offset + size], order);",
                "let value = dr4_value(r.data(), u32::try_from(format).unwrap_or(0), order);",
                "match id {",
                *arms,
                "_ => {}",
                "}",
                "for flag_index in 0..3 {",
                "let flag = Value::from(note.u32(entry + 8 + 4 * flag_index).unwrap_or(0));",
                "match (id, flag_index) {",
                *flags,
                "_ => {}",
                "}",
                "}",
                "}",
                "}\n",
            ]
        )

    def uses(self, code: str) -> list[str]:
        """`use` lines for the hand-written ports and types the code calls."""
        called = lambda names: [
            name for name in names if re.search(rf"(?<![.\w]){name}\(", code)
        ]
        lines = []
        if ports := called(defined(CRATE / f"src/makernotes/{self.vendor}/mod.rs")):
            lines.append(f"use super::{{{', '.join(ports)}}};")
        # a vendor whose tables lead into another vendor's uses its ports
        if (lender := LENDERS.get(self.vendor)) and (
            ports := called(defined(CRATE / f"src/makernotes/{lender}/mod.rs"))
        ):
            lines.append(f"use crate::makernotes::{lender}::{{{', '.join(ports)}}};")
        if shared := called(defined(CRATE / "src/makernotes/convert.rs")):
            lines.append(f"use crate::makernotes::convert::{{{', '.join(shared)}}};")
        if types := [
            name
            for name in ("ByteOrder", "Rational", "Value")
            if re.search(rf"\b{name}\b", code)
        ]:
            lines.append(f"use crate::{{{', '.join(types)}}};")
        if "plist::" in code:
            lines.append("use crate::makernotes::plist;")
        return lines

    def imports(self, functions: list[str]) -> list[str]:
        code = "\n".join(functions)
        types = [
            name
            for name in ("Block", "Entry", "Tags")
            if re.search(rf"\b{name}\b", code)
        ]
        calls = ["bits", "int", "label", "label_hex", "whole"]
        if re.search(r"\bKeyTable\b", code):
            types.append("KeyTable")
        return types + [
            name for name in calls if re.search(rf"(?<![.\w]){name}\b(?=[(),])", code)
        ]

    def generate(self) -> str:
        functions = []
        for name in sorted(self.tables):
            table = self.tables[name]
            match process(table):
                # a CIFF record reads like an IFD entry
                case "ifd" | "ciff":
                    functions.append(self.ifd(name, table))
                case "binary":
                    functions.append(self.binary(name, table))
                case "serial":
                    functions.append(self.serial(name, table))
                case "custom":
                    functions.append(self.custom(name, table))
                case "custom2":
                    functions.append(self.custom2(name, table))
                case "plist":
                    functions.append(self.plist(name, table))
                case "offsets":
                    functions.append(self.offsets(name, table))
                case "capture":
                    functions.append(self.capture(name, table))
                case "phaseone":
                    functions.append(self.phaseone(name, table))
                case "dr4":
                    functions.append(self.dr4(name, table))
                case "edit":
                    functions.append(self.edit(name, table))
        functions = reachable(functions, [self.names[root] for root in self.roots])
        # a value is kept only when a reachable condition reads it
        code = "\n".join(functions)
        texts = set(re.findall(r"cx\.state\.(\w+)_text\.clone_from", code))
        functions = [
            re.sub(
                r"@MEMBER\[(\w+)\]",
                lambda m: (
                    f"&cx.state.{m[1]}_text"
                    if m[1] in texts
                    else f"&perl(cx.state.{m[1]})"
                ),
                f,
            )
            for f in functions
        ]
        code = "\n".join(functions)
        state = sorted(
            set(re.findall(r"cx\.state\.(\w+)\b(?!\s*=[^=]|\.clone_from)", code))
        )
        stores = re.compile(
            r"^(\s*)cx\.state\.(\w+?)(?:_text\.clone_from\(.*\)| = .*);\n", re.MULTILINE
        )

        def keep(m: re.Match[str]) -> str:
            text_store = "_text.clone_from" in m[0]
            field = f"{m[2]}_text" if text_store else m[2]
            kept = m[0] if field in state else ""
            # a member a `defined` test reads records that a store set it
            if m[2] + "_defined" in state:
                return kept + f"{m[1]}cx.state.{m[2]}_defined = true;\n"
            return kept

        functions = [finish(merge_nested(stores.sub(keep, f))) for f in functions]
        state = sorted(set(state))
        code = "\n".join(functions)
        lookups = [
            part
            for part in self.lookup_code
            if re.search(rf"(?<![.\w]){re.search(r'fn (\w+)\(', part)[1]}\b", code)
        ]
        patterns = sorted(
            (static, regex, on)
            for (regex, on), static in self.patterns.items()
            if re.search(rf"\b{static}\b", code)
        )
        statics = []
        for static, regex, on in patterns:
            kind = "regex::Regex" if on == "model" else "regex::bytes::Regex"
            statics.append(
                f"static {static}: LazyLock<{kind}> =\n"
                f'LazyLock::new(|| {kind}::new({text(regex)}).expect("generated pattern"));'
            )
        forced = "\n".join(f"LazyLock::force(&{static});" for static, _, _ in patterns)
        numbers = [
            name
            for name in ("general", "perl")
            if re.search(rf"(?<![:\w]){name}\(", code + "".join(lookups))
        ]
        types = {
            "pentax_date": "Option<u32>",
            "pentax_time": "Option<u32>",
            "meta_version": "String",
            "encryption_key": "Vec<i64>",
        }
        fields = "\n".join(
            f"pub {name}: {'bool' if name.endswith('_defined') else 'String' if name.endswith('_text') else types.get(name, 'f64')},"
            for name in state
        )
        initial_state = "State::default()"
        if "maker_note_sigma_ver" in state:
            initial_state = (
                "State { maker_note_sigma_ver: note_version(data), ..State::default() }"
            )
            if state == ["maker_note_sigma_ver"]:
                initial_state = "State { maker_note_sigma_ver: note_version(data) }"
            code += "\nnote_version(data)"
        if state == ["minolta_prd"]:
            # PRD sets the flag in MRW files, the only ones these tables are
            # read from; each segment is read with its own context
            initial_state = "State { minolta_prd: 1.0 }"
        context = ["model: &'a str,"] if "cx.model" in code else []
        if "cx.software" in code:
            context.append("software: &'a str,")
        directory = "cx.directory" in code
        keys = "cx.keys" in code
        offsets = "cx.offsets" in code
        tiff_type = "cx.tiff_type" in code
        reads = []
        for index, root in enumerate(self.roots):
            if process(self.tables[root]) == "ifd":
                body = [
                    "for entry in entries(data, at, *layout) {",
                    f"{self.names[root]}(&entry, &mut cx, out);",
                    "}",
                ]
                if keys and root == "Image::ExifTool::Nikon::Main":
                    body = [
                        "let directory = entries(data, at, *layout);",
                        "cx.keys = decryption_keys(&directory, model);",
                        f"for entry in directory {{ {self.names[root]}(&entry, &mut cx, out); }}",
                    ]
                    code += "\ndecryption_keys(&directory, model)"
            elif process(self.tables[root]) == "ciff":
                code += "\nrecords(data)"
                ids = sorted(
                    int(key)
                    for key, entries in self.tables[root]["tags"].items()
                    if any(
                        (entry.get("subdirectory") or {}).get("TagTable")
                        for entry in entries
                    )
                )
                lookups.append(
                    "/// The records read as directories, which keep the whole value\n"
                    "/// an entry holds.\n"
                    "pub(super) const SUBDIRECTORIES: &[u16] = &["
                    + ", ".join(f"0x{id:04x}" for id in ids)
                    + "];"
                )
                body = [
                    "for (directory, entry) in records(data, *layout) {",
                    "cx.directory = directory;",
                    f"{self.names[root]}(&entry, &mut cx, out);",
                    "}",
                ]
            else:
                block = "Block::new(data.get(layout.start..).unwrap_or_default(), layout.order)"
                body = [f"{self.names[root]}({block}, &mut cx, out);"]
            keyword = "if" if index == 0 else "} else if"
            reads += [f"{keyword} table == Table::{Detector.variant(root)} {{", *body]
        reads.append("}")
        uses_entries = any(process(self.tables[root]) == "ifd" for root in self.roots)
        at = "at" if uses_entries else "_at"
        model = "model" if context or keys else "_model"
        lifetime = "<'a>" if context else ""
        return "\n".join(
            [
                "//! Generated by tools/gen_makernotes.py from ExifTool 13.70; do not edit.\n",
                "use std::sync::LazyLock;\n" if statics else "",
                *self.uses(code + "\n".join(lookups)),
                "use crate::makernotes::{"
                + ", ".join(self.imports([*functions, *lookups]))
                + "};",
                f"use crate::number::{{{', '.join(numbers)}}};\n" if numbers else "",
                "use crate::makernotes::detect::Table;",
                "use crate::makernotes::{Layout, entries};\n"
                if uses_entries
                else "use crate::makernotes::Layout;\n",
                "/// What the readers see while reading one maker note.",
                f"pub(super) struct Context{lifetime} {{",
                *context,
                *(["offsets: i64,"] if offsets else []),
                *(["tiff_type: &'static str,"] if tiff_type else []),
                *(["directory: u16,"] if directory else []),
                *(["keys: Option<(u8, u8)>,"] if keys else []),
                *(["state: State,"] if state else []),
                "}\n",
                *(
                    [
                        "/// Values earlier tags keep for later conditions.",
                        f"#[derive(Default)]\npub(super) struct State {{\n{fields}\n}}\n",
                    ]
                    if state
                    else []
                ),
                f"/// Reads a {self.group} maker note with its root `table`.",
                f"pub(in crate::makernotes) fn read(table: Table, data: &[u8], {at}: u64, layout: &Layout, {model}: &str, out: &mut Tags) {{",
                "let mut cx = Context {"
                + ("model," if "cx.model" in code else "")
                + ("software: layout.software," if "cx.software" in code else "")
                + ("offsets: layout.base + layout.file," if offsets else "")
                + ("tiff_type: layout.tiff_type," if tiff_type else "")
                + ("directory: 0," if directory else "")
                + ("keys: None," if keys else "")
                + (f"state: {initial_state}," if state else "")
                + "};",
                *reads,
                "}\n",
                *functions,
                *lookups,
                *statics,
                "",
                "#[cfg(test)]\n#[test]\nfn patterns_compile() {",
                forced,
                "}",
            ]
        )


# MakerNotes::Main entries whose condition is Perl code or reads a capture,
# written out by hand as plain conditions
DETECT_CONDITIONS = {
    "MakerNotePhaseOne": r"$$valPt =~ /^(IIII.waR|MMMMRaw.)/s",
    # shortcut: MakerNoteSigmaVer is not kept, keep it when Sigma is read
    "MakerNoteSigma": r"$$self{Make}=~/^(SIGMA|FOVEON)/i",
    "MakerNoteReconyxHyperFire": r"$$valPt =~ /^\x01\xf1[\x02\x03]\x00/ or "
    r'($$valPt =~ /^\x01\xf1/ and $$self{Make} eq "RECONYX")',
}
BYTE_ORDERS = {"Unknown": "Guess", "LittleEndian": "Little", "Little-endian": "Little"}


class Detector:
    """Writes detect.rs: which maker-note table a note is and where it starts."""

    def __init__(self, entries: list[dict[str, Any]]) -> None:
        self.entries = entries
        self.patterns: dict[tuple[str, str], str] = {}

    def pattern(self, regex: str, on: str) -> str:
        regex = re.sub(r"\\0(?![0-7])", r"\\x00", regex)
        regex = re.sub(
            r"\\([1-7][0-7]{0,2})", lambda m: f"\\x{int(m[1], 8):02x}", regex
        )
        key = (regex, on)
        if key not in self.patterns:
            self.patterns[key] = f"{on.upper()}_{len(self.patterns)}"
        return self.patterns[key]

    def translate(self, code: str) -> str:
        code = code.strip()
        while code.startswith("(") and code.endswith(")") and balanced(code[1:-1]):
            code = code[1:-1].strip()
        for words, joiner in ((("or",), " || "), (("and",), " && ")):
            if parts := split_top(code, words):
                return "(" + joiner.join(self.translate(part) for part in parts) + ")"
        regex = r"(=~|!~) ?(?:/((?:\\.|[^/])*)/|m\{(.*)\})([is]*)"
        if m := re.fullmatch(rf"\$\$self\{{(Make|Model)\}} ?{regex}", code):
            flags = "(?i)" if "i" in m[5] else ""
            name = self.pattern(flags + (m[3] or m[4]), m[1].lower())
            return f"{'' if m[2] == '=~' else '!'}{name}.is_match({m[1].lower()})"
        if m := re.fullmatch(rf"\$\$valPt ?{regex}", code):
            flags = "(?" + "".join(f for f in "is" if f in m[4]) + "-u)"
            name = self.pattern(flags + (m[2] or m[3]), "note")
            return f"{'' if m[1] == '=~' else '!'}{name}.is_match(note)"
        if m := re.fullmatch(
            r"(uc )?\$\$self\{(Make|Model)\} ?(eq|ne) ?[\"']([^\"']*)[\"']", code
        ):
            op = "==" if m[3] == "eq" else "!="
            if m[1]:
                return f"{'' if op == '==' else '!'}{m[2].lower()}.eq_ignore_ascii_case({text(m[4])})"
            return f"{m[2].lower()} {op} {text(m[4])}"
        if re.fullmatch(r"\$\$self\{OlympusCAMER\} ?= ?1", code):
            # shortcut: the OlympusCAMER flag is not kept, keep it when Olympus is read
            return "true"
        if code == "$$self{TIFF_TYPE} eq 'SRW'":
            # only JPEG and TIFF EXIF reach maker notes so far, never SRW
            return "false"
        raise SystemExit(f"maker-note condition without a translation: {code}")

    def condition(self, entry: dict[str, Any]) -> str:
        code = DETECT_CONDITIONS.get(entry["name"], entry.get("condition"))
        if code is None:
            return "true"
        code = squash(re.sub(r"#[^\n]*", "", code))
        # the reference also refuses MM and II with a second condition
        code = code.replace("(?!MM|II)", "")
        result = self.translate(code)
        if result.startswith("(") and result.endswith(")") and balanced(result[1:-1]):
            result = result[1:-1]
        return result

    @staticmethod
    def variant(table: str) -> str:
        return table.removeprefix("Image::ExifTool::").replace("::", "")

    @staticmethod
    def offset(expression: str | None, variable: str) -> int:
        if expression is None:
            return 0
        if m := re.fullmatch(rf"\{variable} ?(?:([+-]) ?(\d+))?", expression.strip()):
            return int(m[2] or 0) * (-1 if m[1] == "-" else 1)
        raise SystemExit(f"maker-note {variable} without a translation: {expression}")

    def base(self, expression: str | None) -> str:
        if expression is None or expression == "0":
            return "Base::Parent"
        if expression == "-$base":
            return "Base::File"
        if re.fullmatch(r"\d+", expression):
            return f"Base::Fixed({expression})"
        return f"Base::Start({self.offset(expression, '$start')})"

    def generate(self) -> str:
        arms, tables = [], []
        for entry in self.entries:
            sub = entry.get("subdirectory") or {}
            table = sub.get("TagTable")
            if table and self.variant(table) not in tables:
                tables.append(self.variant(table))
            order = sub.get("ByteOrder")
            if sub.get("ProcessProc", "").endswith(
                ("::ProcessUnknown", "::ProcessUnknownOrPreview")
            ):
                order = "Scan"
            offset_pt = sub.get("OffsetPt")
            fields = [
                f"table: {f'Some(Table::{self.variant(table)})' if table else 'None'},",
                f"start: {self.offset(sub.get('Start'), '$valuePtr')},",
                f"base: {self.base(sub.get('Base'))},",
                f"order: Order::{BYTE_ORDERS.get(order, order.removesuffix('Endian')) if order else 'Parent'},",
                f"offset_pt: {f'Some({self.offset(offset_pt, chr(36) + "valuePtr")})' if offset_pt else 'None'},",
                f"fix_base: {int(sub.get('FixBase', 0))},",
                f"keep_base: {str('Base' in sub or 'FixOffsets' in sub).lower()},",
                f"entry_based: {str(bool(sub.get('EntryBased'))).lower()},",
            ]
            condition = self.condition(entry)
            if condition == "true":
                # the last entry takes every note the others did not
                arms += [f"// {entry['name']}", "Some(Note {", *fields, "})"]
                break
            body = ["return Some(Note {", *fields, "});"]
            arms += [f"// {entry['name']}", *collapse(condition, body)]
        statics = []
        for (regex, on), static in sorted(
            self.patterns.items(), key=lambda item: item[1]
        ):
            kind = "regex::bytes::Regex" if on == "note" else "regex::Regex"
            statics.append(
                f"static {static}: LazyLock<{kind}> =\n"
                f'LazyLock::new(|| {kind}::new({text(regex)}).expect("generated pattern"));'
            )
        forced = "\n".join(
            f"LazyLock::force(&{static});" for static in sorted(self.patterns.values())
        )
        # roots the vendor folders read that no maker note leads to
        for roots in VENDORS.values():
            for root in roots:
                if self.variant(f"Image::ExifTool::{root}") not in tables:
                    tables.append(self.variant(f"Image::ExifTool::{root}"))
        variants = "\n".join(f"{name}," for name in tables)
        if arms[-1] != "})":
            arms.append("None")
        return "\n".join(
            [
                "//! Generated by tools/gen_makernotes.py from ExifTool 13.70's",
                "//! MakerNotes::Main; do not edit.\n",
                "use std::sync::LazyLock;\n",
                "use super::{Base, Note, Order};\n",
                "/// The tag table a maker note is read with.",
                f"#[derive(Clone, Copy, Debug, PartialEq, Eq)]\npub(crate) enum Table {{\n{variants}\n}}\n",
                "/// The first entry of the reference's list whose condition holds.",
                "pub(super) fn detect(note: &[u8], make: &str, model: &str) -> Option<Note> {",
                *arms,
                "}\n",
                *statics,
                "",
                "#[cfg(test)]\n#[test]\nfn patterns_compile() {",
                forced,
                "}",
            ]
        )


# lookup hashes only composite tags print with, by the Rust static they become
# lookup hashes only composite tags print with: the Rust static, the module
# to load, and a Perl expression for the hash reference, with what it names
COMPOSITE_TABLES = {
    "NIKON_LENS_IDS": (
        "Nikon",
        r"\%Image::ExifTool::Nikon::nikonLensIDs",
        "%Nikon::nikonLensIDs",
    ),
    "PANASONIC_SCENES": (
        "Panasonic",
        "$Image::ExifTool::Panasonic::Composite{AdvancedSceneMode}{PrintConv}",
        "the Panasonic AdvancedSceneMode composite's print table",
    ),
    "PANASONIC_SHOOTING_MODES": (
        "Panasonic",
        "$Image::ExifTool::Panasonic::Main{0x1f}{PrintConv}",
        "the Panasonic %shootingMode table",
    ),
}


def composite_tables() -> None:
    """src/makernotes/composite_tables.rs: the composites' own lookups, as sorted data."""
    parts = [
        "//! Generated by tools/gen_makernotes.py from ExifTool 13.70; do not edit.\n",
        "use super::KeyTable;\n",
    ]
    for static, (module, expression, about) in COMPOSITE_TABLES.items():
        script = (
            f"use Image::ExifTool::{module}; use JSON::PP; "
            f"my %h = %{{{expression}}}; "
            "delete @h{qw(Notes OTHER BITMASK)}; "
            "print JSON::PP->new->canonical->encode(\\%h);"
        )
        dump = subprocess.run(
            ["perl", "-I", str(EXIFTOOL), "-e", script], check=True, capture_output=True
        )
        mapping = json.loads(dump.stdout)
        rows = "\n".join(
            f"({text(key)}, {text(value)}),"
            for key, value in sorted(mapping.items(), key=lambda item: item[0].encode())
        )
        parts.append(
            f"/// The reference's {about}.\n"
            f"pub(super) static {static}: KeyTable = KeyTable(&[\n{rows}\n]);\n"
        )
    output = CRATE / "src/makernotes/composite_tables.rs"
    output.write_text("\n".join(parts))
    subprocess.run(["rustfmt", "--edition", "2024", str(output)], check=True)


def main() -> None:
    dump = subprocess.run(
        [
            "perl",
            "-I",
            str(EXIFTOOL),
            str(CRATE / "tools/dump_tables.pl"),
            "@" + DETECT,
        ],
        check=True,
        capture_output=True,
    )
    output = CRATE / "src/makernotes/detect.rs"
    output.write_text(Detector(json.loads(dump.stdout)["lists"][DETECT]).generate())
    subprocess.run(["rustfmt", "--edition", "2024", str(output)], check=True)
    dispatch = []
    total: collections.Counter[str] = collections.Counter()
    for vendor, roots in VENDORS.items():
        roots = [f"Image::ExifTool::{root}" for root in roots]
        dump = subprocess.run(
            ["perl", "-I", str(EXIFTOOL), str(CRATE / "tools/dump_tables.pl"), *roots],
            check=True,
            capture_output=True,
        )
        tables = json.loads(dump.stdout)["tables"]
        unported.clear()
        generator = Generator(vendor, tables, roots)
        output = CRATE / f"src/makernotes/{vendor}/tables.rs"
        output.write_text(generator.generate())
        subprocess.run(["rustfmt", "--edition", "2024", str(output)], check=True)
        print(
            f"{vendor}: {len(tables)} tables, {sum(unported.values())} unported uses of {len(unported)} snippets"
        )
        total.update(unported)
        variants = " | ".join(f"Table::{Detector.variant(root)}" for root in roots)
        if vendor == "sony":
            variants += " | Table::SonyPIC"
        dispatch.append(
            f"{variants} => {vendor}::read(table, data, at, layout, model, "
            f"&mut Tags::new(output, {text(generator.group)}, &parent.make, unknown)),"
        )
        if vendor == "sony":
            # ProcessSRF walks an encrypted IFD chain, read by hand
            dispatch.append(
                "Table::SonySRF => sony::read_srf(data, at, layout, &parent.make, output, unknown),"
            )
    output = CRATE / "src/makernotes/vendors.rs"
    output.write_text(
        "\n".join(
            [
                "//! Generated by tools/gen_makernotes.py; do not edit.\n",
                "use super::detect::Table;",
                f"use super::{{Layout, Parent, Tags, {', '.join(VENDORS)}}};",
                "use crate::Metadata;\n",
                "/// Reads a maker note with the vendor folder of its root `table`.",
                "pub(super) fn read(table: Table, data: &[u8], at: u64, layout: &Layout, parent: &Parent, output: &mut Metadata, unknown: bool) {",
                "let model = &parent.model;",
                "match table {",
                *dispatch,
                "// shortcut: vendors without a folder are detected and skipped",
                "_ => {}",
                "}",
                "}",
            ]
        )
    )
    subprocess.run(["rustfmt", "--edition", "2024", str(output)], check=True)
    composite_tables()
    if "--report" in sys.argv:
        for snippet, uses in total.most_common():
            print(f"{uses:5} {snippet[:150]}")


if __name__ == "__main__":
    main()
