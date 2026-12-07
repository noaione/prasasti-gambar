// scratch: applies ExifTool-style edits, for comparing with the reference
use prasasti_gambar::{Edit, EditPlan, Group, TagSelector, Value, WriteOptions, rewrite};
use std::io::Cursor;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let input = std::fs::read(&args[1]).unwrap();
    let mut edits = Vec::new();
    for arg in &args[3..] {
        let arg = arg.strip_prefix('-').unwrap();
        let (op, at) = ["+=", "-=", "="]
            .iter()
            .filter_map(|op| arg.find(op).map(|at| (*op, at)))
            .min_by_key(|(_, at)| *at)
            .unwrap();
        let (name, value) = (&arg[..at], &arg[at + op.len()..]);
        let selector = match name.split_once(':') {
            Some(("MIE", name)) => TagSelector::qualified(Group::Mie, name),
            Some(("IPTC", name)) => TagSelector::qualified(Group::Iptc, name),
            Some(("XMP", name)) => TagSelector::qualified(Group::Xmp, name),
            Some(("PhotoMechanic", name)) => TagSelector::qualified(Group::PhotoMechanic, name),
            Some(("FotoStation", name)) => TagSelector::qualified(Group::FotoStation, name),
            Some(("AFCP", name)) => TagSelector::qualified(Group::Afcp, name),
            Some(("Vivo", name)) => TagSelector::qualified(Group::Vivo, name),
            Some(("Trailer", name)) => TagSelector::qualified(Group::Trailer, name),
            Some(("EXIF" | "IFD0", name)) => TagSelector::qualified(Group::Ifd0, name),
            Some((group, _)) => panic!("group {group}"),
            None => TagSelector::named(name),
        };
        let print = std::env::var_os("PRINT").is_some();
        let one = |text: &str| -> Value {
            if print {
                return text.into();
            }
            text.parse::<u64>()
                .map_or_else(|_| text.into(), Value::Unsigned)
        };
        let value = if value.contains("||") {
            Value::List(value.split("||").map(one).collect())
        } else {
            one(value)
        };
        edits.push(match op {
            "=" if value == Value::from("") => Edit::remove(selector),
            "=" => Edit::Set(selector, value),
            "+=" => Edit::AddItems(selector, value),
            _ => Edit::RemoveItems(selector, value),
        });
    }
    let mut out = Vec::new();
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    match rewrite(
        &mut Cursor::new(input),
        &mut out,
        &edits.into_iter().collect::<EditPlan>(),
        &options,
    ) {
        Ok(report) => {
            eprintln!("{:?} {:?}", report.outcomes(), report.warnings());
            std::fs::write(&args[2], out).unwrap();
        }
        Err(error) => eprintln!("error: {error:?}"),
    }
}
