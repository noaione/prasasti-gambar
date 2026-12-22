//! Edits that move another maker's note inside the EXIF of a JPEG.

use std::io::Cursor;

use prasasti_gambar::{
    Edit, EditPlan, Error, Group, ReadOptions, TagSelector, WriteOptions, read_bytes, rewrite,
};

fn sample(name: &str) -> Vec<u8> {
    let images = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../sandbox/exiftool-13.70/t/images"
    );
    std::fs::read(format!("{images}/{name}.jpg")).unwrap()
}

fn add_artist(source: &[u8]) -> Result<Vec<u8>, Error> {
    let artist = Edit::Set(TagSelector::named("Artist"), "someone".into());
    let plan = [artist].into_iter().collect::<EditPlan>();
    let mut output = Vec::new();
    rewrite(
        &mut Cursor::new(source),
        &mut output,
        &plan,
        &WriteOptions::default(),
    )?;
    Ok(output)
}

/// The maker note tags, without the offsets that move with the note.
fn notes(data: &[u8]) -> Vec<String> {
    let metadata = read_bytes(data, &ReadOptions::default()).unwrap();
    metadata
        .tags()
        .iter()
        .filter(|tag| tag.group() == Group::MakerNotes)
        .filter(|tag| !tag.name().ends_with("Start") && !tag.name().ends_with("Offset"))
        .map(|tag| format!("{} {:?}", tag.name(), tag.value()))
        .collect()
}

#[test]
fn keeps_every_maker_tag() {
    // offsets from the note, then from the TIFF header
    for name in ["FujiFilm", "Apple", "FLIR", "Hasselblad"] {
        let source = sample(name);
        let edited = add_artist(&source).unwrap();
        assert_ne!(edited, source, "{name}");
        assert!(!notes(&source).is_empty(), "{name}");
        assert_eq!(notes(&edited), notes(&source), "{name}");
    }
}

#[test]
fn refuses_a_note_it_cannot_move_whole() {
    // nested directories, and a preview kept outside the note
    for name in ["OlympusE1", "Casio2"] {
        assert!(
            matches!(add_artist(&sample(name)), Err(Error::UnsafeRewrite(_))),
            "{name}"
        );
    }
}

#[test]
fn moves_an_unknown_note_as_it_is() {
    let source = sample("Unknown");
    let at = source.windows(10).position(|w| w == b"Rollei    ").unwrap();
    let note = &source[at..at + 5812];
    let edited = add_artist(&source).unwrap();
    assert!(edited.windows(note.len()).any(|window| window == note));
}
