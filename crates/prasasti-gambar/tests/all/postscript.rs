//! PostScript and EPS files built for these tests, checked against the
//! digests of ExifTool 13.64's outputs for the same edits. postscript-dos.eps
//! wraps ExifTool's PostScript.eps in a DOS EPS header with a 1x1 TIFF
//! preview whose IFD0 holds `Artist: Preview`.

use std::io::Cursor;

use md5::{Digest, Md5};

use prasasti_gambar::{
    Edit, EditPlan, Error, Group, ReadOptions, TagSelector, WriteOptions, read_bytes, rewrite,
};

fn md5_hex(bytes: &[u8]) -> String {
    Md5::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

fn write(data: &[u8], group: Group, name: &str, value: &str) -> Result<Vec<u8>, Error> {
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let plan = EditPlan::from([Edit::set(TagSelector::qualified(group, name), value)]);
    let mut out = Vec::new();
    rewrite(&mut Cursor::new(data), &mut out, &plan, &options)?;
    Ok(out)
}

fn plain_ps_file() -> &'static [u8] {
    fixture!("tests/data/postscript-plain.ps")
}
fn plain_eps_file() -> &'static [u8] {
    fixture!("tests/data/postscript-plain.eps")
}
fn dos_eps_file() -> &'static [u8] {
    fixture!("tests/data/postscript-dos.eps")
}

#[test]
fn creates_blocks_like_the_reference() {
    for (data, group, name, value, digest) in [
        (
            plain_ps_file(),
            Group::Xmp,
            "Title",
            "T",
            "e313a7d41957335ede251dc794102721",
        ),
        (
            plain_ps_file(),
            Group::Iptc,
            "City",
            "C",
            "3fe80d9d33316f6e7861e58a9c986562",
        ),
        (
            plain_ps_file(),
            Group::PostScript,
            "Author",
            "A",
            "c2891cf199f82bd558312d13cf41568e",
        ),
        (
            plain_eps_file(),
            Group::Xmp,
            "Title",
            "T",
            "525a2339782910387364c352610401c8",
        ),
    ] {
        let out = write(data, group, name, value).unwrap();
        assert_eq!(md5_hex(&out), digest, "{group:?}:{name}");
    }
}

#[test]
fn refuses_a_document_before_dsc_3() {
    let data = fixture!("tests/data/postscript-old.ps");
    assert!(matches!(
        write(data, Group::PostScript, "Title", "New"),
        Err(Error::UnsafeRewrite(
            "Document does not conform to DSC spec. Metadata may be unreadable by other apps"
        ))
    ));
}

#[test]
fn reads_and_writes_a_dos_eps() {
    let metadata = read_bytes(dos_eps_file(), &ReadOptions::default()).unwrap();
    let get = |group, name| {
        metadata
            .get(&TagSelector::qualified(group, name))
            .map(|tag| tag.display_value())
    };
    assert_eq!(get(Group::File, "FileType").as_deref(), Some("EPS"));
    assert_eq!(get(Group::Ifd0, "Artist").as_deref(), Some("Preview"));
    assert_eq!(get(Group::PostScript, "Title").as_deref(), Some("c.eps"));
    for (group, name, value, digest) in [
        (
            Group::PostScript,
            "Title",
            "New",
            "4a761d582412e55293a1a4d9bf20b898",
        ),
        (
            Group::Ifd0,
            "Artist",
            "Me",
            "d7ba89e3cf09cbe996db99e9b68a1849",
        ),
    ] {
        let out = write(dos_eps_file(), group, name, value).unwrap();
        assert_eq!(md5_hex(&out), digest, "{group:?}:{name}");
    }
}
