//! The reference's LensID composite: which lens of a LensType's table,
//! narrowed by focal length, aperture and the lens model.

use std::fmt;
use std::sync::LazyLock;

use regex::Regex;

use crate::{Group, Metadata, Tag, TagSelector};

/// A maker-note lens table: (key, lens) sorted by key bytes, with the
/// reference's `<type>.<n>` keys for lenses sharing a type.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct LensTable(pub(crate) &'static [(&'static str, &'static str)]);

impl LensTable {
    pub(crate) fn get(self, key: &str) -> Option<&'static str> {
        self.0
            .binary_search_by(|(k, _)| k.as_bytes().cmp(key.as_bytes()))
            .ok()
            .map(|at| self.0[at].1)
    }

    /// The lenses sharing `key`, the first without its " or ..." tail.
    fn alternatives(self, key: &str) -> Option<Vec<String>> {
        let first = self.get(key)?;
        self.get(&format!("{key}.1"))?;
        let mut lenses = vec![first.split(" or ").next().unwrap_or(first).to_owned()];
        lenses.extend(
            (1..)
                .map_while(|index| self.get(&format!("{key}.{index}")))
                .map(str::to_owned),
        );
        Some(lenses)
    }
}

impl fmt::Debug for LensTable {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LensTable({} lenses)", self.0.len())
    }
}

/// Perl's numeric value of a string: its leading number, or 0.
fn num(text: &str) -> f64 {
    let text = text.trim_start();
    let mut end = 0;
    let bytes = text.as_bytes();
    if matches!(bytes.first(), Some(b'+' | b'-')) {
        end = 1;
    }
    let digits = |from: usize| {
        bytes[from..]
            .iter()
            .take_while(|byte| byte.is_ascii_digit())
            .count()
    };
    end += digits(end);
    if bytes.get(end) == Some(&b'.') {
        end += 1 + digits(end + 1);
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let mut exponent = end + 1;
        if matches!(bytes.get(exponent), Some(b'+' | b'-')) {
            exponent += 1;
        }
        let count = digits(exponent);
        if count > 0 {
            end = exponent + count;
        }
    }
    text[..end].parse().unwrap_or(0.0)
}

/// Perl truth of a string value.
fn truthy(text: &Option<String>) -> bool {
    text.as_deref()
        .is_some_and(|text| !text.is_empty() && text != "0")
}

/// The reference's GetLensInfo: short and long focal lengths and the
/// maximum apertures at each, from a lens name.
fn lens_info(lens: &str) -> Option<[f64; 4]> {
    static PATTERN: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(\d+(?:\.\d+)?)(?:-(\d+(?:\.\d+)?))?\s*mm.*?(?:[fF]/?\s*)(\d+(?:\.\d+)?)(?:-(\d+(?:\.\d+)?))?")
            .expect("lens pattern")
    });
    let found = PATTERN.captures(lens)?;
    let part = |index: usize| found.get(index).map(|m| num(m.as_str()));
    let short = part(1)?;
    let wide = part(3)?;
    let long = part(2).filter(|value| *value != 0.0).unwrap_or(short);
    let tele = part(4).filter(|value| *value != 0.0).unwrap_or(wide);
    Some([short, long, wide, tele])
}

/// The reference's MatchLensModel: narrows the candidates by the focal
/// length, aperture, version and USM in the lens model, never to none.
fn match_lens_model(lenses: &mut Vec<String>, model: Option<&str>) {
    let Some(model) = model.filter(|model| !model.is_empty()) else {
        return;
    };
    if lenses.len() < 2 {
        return;
    }
    let keep = |lenses: &mut Vec<String>, pattern: &Regex| {
        let kept: Vec<String> = lenses
            .iter()
            .filter(|lens| pattern.is_match(lens))
            .cloned()
            .collect();
        if !kept.is_empty() && kept.len() < lenses.len() {
            *lenses = kept;
        }
    };
    static FOCAL: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"((\d+-)?\d+mm)").expect("focal pattern"));
    if let Some(focal) = FOCAL.captures(model)
        && let Ok(pattern) = Regex::new(&focal[1])
    {
        keep(lenses, &pattern);
    }
    static APERTURE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)(?:F/?|1:)(\d+(\.\d+)?)").expect("aperture pattern"));
    if lenses.len() > 1
        && let Some(found) = APERTURE.captures(model)
        && let Ok(pattern) = Regex::new(&format!(
            r"(?i)(F/?|1:){}(\b|[A-Z])",
            regex::escape(&found[1]).replace(r"\.", ".")
        ))
    {
        keep(lenses, &pattern);
    }
    for word in ["I+", "USM"] {
        let Ok(pattern) = Regex::new(&format!(r"\b({word})\b")) else {
            continue;
        };
        if lenses.len() > 1
            && let Some(found) = pattern.captures(model)
            && let Ok(pattern) = Regex::new(&format!(r"\b{}\b", regex::escape(&found[1])))
        {
            keep(lenses, &pattern);
        }
    }
}

/// The reference's Canon LensWithTC: the teleconverter factor that the
/// short focal length shows, for a lens without one in its name.
fn with_teleconverter(lens: &str, short: f64) -> String {
    static FIRST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d+)").expect("digits"));
    if !lens.ends_with('x')
        && let Some(found) = FIRST.captures(lens)
    {
        let focal = num(&found[1]);
        for factor in [1.0, 1.4, 2.0, 2.8] {
            if (short - focal * factor).abs() > 0.9 {
                continue;
            }
            if factor > 1.0 {
                return format!("{lens} + {}x", crate::number::perl(factor));
            }
            break;
        }
    }
    lens.to_owned()
}

struct CanonInputs<'a> {
    table: LensTable,
    canon: bool,
    lens_type: &'a str,
    short: f64,
    long: f64,
    max_aperture: f64,
    model: Option<&'a str>,
}

/// The reference's Canon PrintLensID.
fn canon_lens_id(input: CanonInputs) -> String {
    let CanonInputs {
        table,
        canon,
        lens_type,
        short,
        long,
        max_aperture,
        model,
    } = input;
    let unknown = matches!(lens_type, "-1" | "65535");
    let lens = (!unknown).then(|| table.get(lens_type)).flatten();
    if let Some(lens) = lens {
        let Some(lenses) = table.alternatives(lens_type) else {
            return with_teleconverter(lens, short);
        };
        let model_text = model.unwrap_or("");
        static MODEL_TC: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r" \+ ((EXTENDER )?RF)?(\d+(\.\d*)?)x\b").expect("tc pattern")
        });
        let mut factors = vec![
            ("1".to_owned(), 1.0),
            ("1.4".to_owned(), 1.4),
            ("2".to_owned(), 2.0),
            ("2.8".to_owned(), 2.8),
        ];
        let mut model_tc = None;
        if let Some(found) = MODEL_TC.captures(model_text) {
            let factor = found[3].to_owned();
            let name = format!(
                "{}{factor}x",
                if found.get(1).is_some() { "RF" } else { "" }
            );
            factors = vec![(factor.clone(), num(&factor)), ("1".to_owned(), 1.0)];
            model_tc = Some(name);
        }
        static SPEC: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(\d+)(?:-(\d+))?mm.*?(?:[fF]/?)(\d+(?:\.\d+)?)(?:-(\d+(?:\.\d+)?))?")
                .expect("canon lens pattern")
        });
        static CONVERTER: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r" \+ (\d+(\.\d+)?)x$").expect("converter pattern"));
        static NAMED: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"^(.*) \+ (RF)?(\d+(\.\d*)?)x$").expect("named converter pattern")
        });
        let (mut maybe, mut likely, mut matches) = (Vec::new(), Vec::new(), Vec::new());
        for (factor_text, factor) in &factors {
            for lens in &lenses {
                let Some(found) = SPEC.captures(lens) else {
                    continue;
                };
                let part = |index: usize| found.get(index).map_or(0.0, |m| num(m.as_str()));
                let (mut sf, mut lf, mut sa, mut la) = (part(1), part(2), part(3), part(4));
                if sf != 0.0 && lf == 0.0 {
                    lf = sf;
                }
                if sa != 0.0 && la == 0.0 {
                    la = sa;
                }
                if let Some(converter) = CONVERTER.captures(lens) {
                    let scale = num(&converter[1]);
                    sf *= scale;
                    lf *= scale;
                    sa *= scale;
                    la *= scale;
                }
                if (short - sf * factor).abs() > 0.9 {
                    continue;
                }
                let mut named = lens.clone();
                if let Some(converter) = NAMED.captures(lens) {
                    if converter[3] != *factor_text {
                        continue;
                    }
                    let base = converter[1].to_owned();
                    for list in [&mut maybe, &mut likely, &mut matches] {
                        if list
                            .last()
                            .is_some_and(|last: &String| last.starts_with(&base))
                        {
                            list.pop();
                        }
                    }
                } else if *factor > 1.0 {
                    named = format!("{named} + {factor_text}x");
                } else if let Some(name) = &model_tc {
                    named = format!("{named} + {name}");
                }
                maybe.push(named.clone());
                if (long - lf * factor).abs() > 0.9 {
                    continue;
                }
                likely.push(named.clone());
                if max_aperture != 0.0
                    && (max_aperture < sa * factor - 0.18 || max_aperture > la * factor + 0.18)
                {
                    continue;
                }
                matches.push(named);
            }
            if !maybe.is_empty() {
                break;
            }
        }
        static SIGMA_LINE: LazyLock<Regex> =
            LazyLock::new(|| Regex::new(r"(\| [ACS])").expect("sigma line pattern"));
        if matches.len() > 1
            && let Some(found) = SIGMA_LINE.captures(model_text)
        {
            let best: Vec<String> = matches
                .iter()
                .filter(|lens| lens.contains(&found[1]))
                .cloned()
                .collect();
            if !best.is_empty() {
                matches = best;
            }
        }
        if matches.is_empty() {
            matches = likely;
        }
        if matches.is_empty() {
            matches = maybe;
        }
        static RANGE: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(r"(?i)(\d+(?:\.\d+)?(?:-\d+(?:\.\d+)?)?) ?mm ?f/?(\d+(?:\.\d+)?(?:-\d+(?:\.\d+)?)?)")
                .expect("range pattern")
        });
        if matches.len() > 1
            && let Some(found) = RANGE.captures(model_text)
        {
            let best: Vec<String> = matches
                .iter()
                .filter(|lens| {
                    RANGE
                        .captures(lens)
                        .is_some_and(|other| other[1] == found[1] && other[2] == found[2])
                })
                .cloned()
                .collect();
            if !best.is_empty() {
                matches = best;
            }
        }
        match_lens_model(&mut matches, model);
        if !matches.is_empty() {
            return matches.join(" or ");
        }
    } else if let Some(model) = model.filter(|model| model.bytes().any(|b| b.is_ascii_digit())) {
        // the camera's own lens model; Canon bodies know only Canon lenses
        return if canon {
            format!("Canon {model}")
        } else {
            model.to_owned()
        };
    }
    let mut range = String::new();
    if short != 0.0 {
        range = format!(" {}", short.trunc() as i64);
        if long != 0.0 && long != short {
            range.push_str(&format!("-{}", long.trunc() as i64));
        }
        range.push_str("mm");
    }
    if unknown {
        format!("Unknown{range}")
    } else {
        format!("Unknown ({lens_type}){range}")
    }
}

/// The reference's Exif LensID composite, from the highest-priority
/// LensType and the lens details it desires; `None` without a LensType or
/// when its print is neither a lens table nor a lens name.
pub(crate) fn lens_id(output: &Metadata) -> Option<Tag> {
    let get = |name: &str| output.get(&TagSelector::named(name));
    let lens_type = get("LensType")?;
    let raw = lens_type.value().to_string();
    if lens_type.lenses.is_none() {
        static NAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(mm|\d/F)").expect("name"));
        if !NAME.is_match(&raw) {
            return None;
        }
    }
    let value = |name: &str| get(name).map(|tag| tag.value().to_string());
    let print = |name: &str| get(name).map(Tag::display_value);
    let make = value("Make").unwrap_or_default();
    let camera = value("Model").unwrap_or_default();
    let mut key = raw.clone();
    let mut printed = lens_type.display_value();
    let mut table = lens_type.lenses;
    // Sony E-mount: LensType2, or LensType3 when LensType2 is 0
    if let Some(second) = get("LensType2") {
        let second_value = num(&second.value().to_string()) as i64;
        if second_value & 0x8000 != 0 || second_value == 0 {
            key = second.value().to_string();
            printed = second.display_value();
            if second_value == 0
                && let Some(third) = get("LensType3")
                && (num(&third.value().to_string()) as i64) & 0x8000 != 0
            {
                key = third.value().to_string();
                printed = third.display_value();
            }
            table = second.lenses;
        }
    }
    if let Some(rf) = get("RFLensType").filter(|tag| truthy(&Some(tag.value().to_string()))) {
        key = rf.value().to_string();
        printed = rf.display_value();
        table = rf.lenses;
    }
    let display = print_lens_id(PrintInputs {
        make: &make,
        camera: &camera,
        key,
        printed,
        table,
        lens_spec: print("LensSpec"),
        focal: value("FocalLength"),
        max_aperture: value("MaxAperture"),
        max_aperture_value: value("MaxApertureValue"),
        short: value("MinFocalLength"),
        long: value("MaxFocalLength"),
        model: value("LensModel"),
        range: value("LensFocalRange"),
    });
    let mut display = display?;
    if let (Some(lens_focal), Some(focal)) = (value("LensFocalLength"), value("FocalLength"))
        && num(&lens_focal) != 0.0
        && num(&focal) != 0.0
        && !display.is_empty()
    {
        let converter = num(&focal) / num(&lens_focal);
        if converter > 1.1 {
            display.push_str(&format!(" + {converter:.1}x converter"));
        }
    }
    let mut tag = Tag::new(Group::Composite, "LensID", lens_type.value().clone());
    tag.display = Some(display);
    Some(tag)
}

struct PrintInputs<'a> {
    make: &'a str,
    camera: &'a str,
    key: String,
    printed: String,
    table: Option<LensTable>,
    lens_spec: Option<String>,
    focal: Option<String>,
    max_aperture: Option<String>,
    max_aperture_value: Option<String>,
    short: Option<String>,
    long: Option<String>,
    model: Option<String>,
    range: Option<String>,
}

/// The reference's PrintLensID.
fn print_lens_id(input: PrintInputs) -> Option<String> {
    let PrintInputs {
        make,
        camera,
        mut key,
        mut printed,
        table,
        lens_spec,
        focal,
        max_aperture,
        max_aperture_value,
        mut short,
        mut long,
        model,
        range,
    } = input;
    let Some(mut table) = table else {
        if printed.contains("mm") {
            return Some(printed);
        }
        static SLASH_F: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(\d)/F").expect("f"));
        if SLASH_F.is_match(&printed) {
            return Some(SLASH_F.replacen(&printed, 1, "${1}mm F").into_owned());
        }
        return None;
    };
    let spec = lens_spec
        .as_deref()
        .filter(|spec| !spec.is_empty() && *spec != "0")
        .and_then(lens_info)
        .filter(|[_, _, wide, _]| *wide != 0.0);
    let mut max_aperture = max_aperture;
    if !truthy(&max_aperture) {
        max_aperture = max_aperture_value;
    }
    static RANGE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(\d+)(?: (?:to )?(\d+))?$").expect("range"));
    if let Some(found) = range.as_deref().and_then(|range| RANGE.captures(range)) {
        short = Some(found[1].to_owned());
        long = Some(found.get(2).map_or(&found[1], |m| m.as_str()).to_owned());
    }
    let focal_number = focal.as_deref().map_or(0.0, num);
    let aperture = max_aperture.as_deref().map_or(0.0, num);
    if make == "SONY" {
        if key == "65535" {
            if let Some(lens) = table.get(&key)
                && focal_number == 0.0
                && aperture == 1.0
            {
                return Some(lens.to_owned());
            }
            if camera.contains("NEX") || camera.contains("ILCE") {
                table = sony_e_mount();
            }
        } else if num(&key) as i64 != 0xff00 {
            let id = num(&key) as i64;
            if metabones(id & 0xff00) {
                let id = id
                    - if id >= 0xef00 {
                        0xef00
                    } else if id >= 0xbc00 {
                        0xbc00
                    } else {
                        0x7700
                    };
                key = id.to_string();
                table = super::CANON_LENSES;
                if let Some(lens) = table.get(&key) {
                    printed = lens.to_owned();
                }
            } else if (0x4900..=0x590a).contains(&id) {
                key = (id - 0x4900).to_string();
                table = super::SIGMA_LENSES;
                if let Some(lens) = table.get(&key) {
                    printed = lens.to_owned();
                }
            }
        }
    } else if truthy(&short)
        && truthy(&long)
        && !model.as_deref().is_some_and(|model| {
            static TAMRON: LazyLock<Regex> =
                LazyLock::new(|| Regex::new(r"^TAMRON.*-\d+mm").expect("tamron"));
            TAMRON.is_match(model)
        })
    {
        return Some(canon_lens_id(CanonInputs {
            table,
            canon: table == super::CANON_LENSES,
            lens_type: &key,
            short: short.as_deref().map_or(0.0, num),
            long: long.as_deref().map_or(0.0, num),
            max_aperture: aperture,
            model: model.as_deref().filter(|model| !model.is_empty()),
        }));
    }
    let model_text = model
        .as_deref()
        .filter(|model| !model.is_empty() && *model != "0");
    let Some(lens) = table.get(&key) else {
        return Some(model_text.map_or(printed, str::to_owned));
    };
    let Some(lenses) = table.alternatives(&key) else {
        return Some(lens.to_owned());
    };
    let (mut matches, mut best) = (Vec::new(), Vec::new());
    let mut difference: Option<f64> = None;
    static CONVERTER: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r" \+ .*? (\d+(\.\d+)?)x( |$)").expect("converter"));
    for lens in &lenses {
        let Some([mut sf, mut lf, mut sa, mut la]) = lens_info(lens) else {
            continue;
        };
        if sf == 0.0 {
            continue;
        }
        if let Some([sf0, lf0, sa0, la0]) = spec {
            if (sf - sf0).abs() > 0.5
                || (sa - sa0).abs() > 0.15
                || (lf - lf0).abs() > 0.5
                || (la - la0).abs() > 0.15
            {
                continue;
            }
            if let Some(spec_text) = &lens_spec
                && Regex::new(&format!(r" {}( \(| GM$|$)", regex::escape(spec_text)))
                    .is_ok_and(|pattern| pattern.is_match(lens))
            {
                best = vec![lens.clone()];
                break;
            }
            if !lens.starts_with("Sony ") {
                best.push(lens.clone());
            }
            continue;
        }
        if let Some(found) = CONVERTER.captures(lens) {
            let scale = num(&found[1]);
            sf *= scale;
            lf *= scale;
            sa *= scale;
            la *= scale;
        }
        if focal_number != 0.0 && (focal_number < sf - 0.5 || focal_number > lf + 0.5) {
            continue;
        }
        if aperture != 0.0 {
            if aperture < sa - 0.15 || aperture > la + 0.15 {
                continue;
            }
            let approximate = if sf == lf || sa == la || focal_number <= sf {
                sa
            } else if focal_number >= lf {
                la
            } else {
                (sa.ln()
                    + (la.ln() - sa.ln()) / (lf.ln() - sf.ln()) * (focal_number.ln() - sf.ln()))
                .exp()
            };
            let d = (aperture - approximate).abs();
            if let Some(previous) = difference {
                if d > previous + 0.15 {
                    continue;
                }
                if d < previous - 0.15 {
                    best.clear();
                }
            }
            difference = Some(d);
            best.push(lens.clone());
        }
        matches.push(lens.clone());
    }
    if best.is_empty() {
        best = matches;
    }
    if !best.is_empty() {
        match_lens_model(&mut best, model_text);
        return Some(best.join(" or "));
    }
    let lens = table.get(&key).unwrap_or_default();
    if let Some(model) = model_text
        && lens.contains(" or ")
    {
        return Some(model.to_owned());
    }
    Some(lens.to_owned())
}

/// The reference's Minolta metabonesID: the high bytes Canon EF adapters on
/// Sony E-mount add to a Canon LensType.
fn metabones(high: i64) -> bool {
    matches!(
        high,
        0xef00
            | 0xf000
            | 0xf100
            | 0xff00
            | 0x7700
            | 0x7800
            | 0x7900
            | 0x8700
            | 0xbc00
            | 0xbd00
            | 0xbe00
            | 0xcc00
    )
}

/// The reference's E-mount table for a Sony LensType of 65535: each
/// distinct LensType2 lens, keyed 65535, 65535.1 and on in key order.
fn sony_e_mount() -> LensTable {
    static TABLE: LazyLock<Vec<(&'static str, &'static str)>> = LazyLock::new(|| {
        let mut seen = std::collections::HashSet::new();
        let mut keys: Vec<(String, &'static str)> = Vec::new();
        for (_, lens) in super::SONY_E_LENSES.0 {
            let name = lens.split(" or ").next().unwrap_or(lens);
            if !seen.insert(name) {
                continue;
            }
            let key = match keys.len() {
                0 => "65535".to_owned(),
                index => format!("65535.{index}"),
            };
            keys.push((key, name));
        }
        let mut rows: Vec<(&'static str, &'static str)> = keys
            .into_iter()
            .map(|(key, name)| (&*Box::leak(key.into_boxed_str()), name))
            .collect();
        rows.sort_by(|a, b| a.0.as_bytes().cmp(b.0.as_bytes()));
        rows
    });
    LensTable(TABLE.as_slice())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn perl_numbers_and_lens_ranges() {
        assert_eq!(num("10 mm"), 10.0);
        assert_eq!(num("f/4"), 0.0);
        assert_eq!(num("4.5e1x"), 45.0);
        assert_eq!(
            lens_info("Canon EF-S 17-85mm f/4-5.6 IS USM"),
            Some([17.0, 85.0, 4.0, 5.6])
        );
        assert_eq!(lens_info("Sigma 50mm F1.4"), Some([50.0, 50.0, 1.4, 1.4]));
    }

    #[test]
    fn canon_unknown_lens_reports_its_range() {
        static ROWS: [(&str, &str); 1] = [("1", "Canon EF 50mm f/1.8")];
        let unknown = canon_lens_id(CanonInputs {
            table: LensTable(&ROWS),
            canon: true,
            lens_type: "65535",
            short: 10.0,
            long: 20.0,
            max_aperture: 4.0,
            model: None,
        });
        assert_eq!(unknown, "Unknown 10-20mm");
    }
}
