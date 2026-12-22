//! PDF and Illustrator files built for these tests, checked against
//! ExifTool 13.64's reads and the digests of its outputs for the same
//! edits. The qpdf variants of the upstream PDF.pdf/PDF2.pdf cover object
//! and xref streams (pdf-objstm.pdf), RC4 (pdf-rc4.pdf), AES-256
//! (pdf-aes256.pdf) and a user password (pdf-password.pdf);
//! pdf-illustrator.ai carries Illustrator's PieceInfo, pdf-icc.pdf a
//! compressed DefaultRGB profile and unknown Info entries.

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

fn write(data: &[u8], edit: Edit) -> Result<Vec<u8>, Error> {
    let mut options = WriteOptions::default();
    options.xmp_toolkit = Some("Image::ExifTool 13.64".into());
    let mut out = Vec::new();
    rewrite(
        &mut Cursor::new(data),
        &mut out,
        &EditPlan::from([edit]),
        &options,
    )?;
    Ok(out)
}

fn display(data: &[u8], group: Group, name: &str) -> Option<String> {
    read_bytes(data, &ReadOptions::default())
        .unwrap()
        .get(&TagSelector::qualified(group, name))
        .map(|tag| tag.display_value())
}

fn objstm_file() -> &'static [u8] {
    fixture!("tests/data/pdf-objstm.pdf")
}
fn rc4_file() -> &'static [u8] {
    fixture!("tests/data/pdf-rc4.pdf")
}
fn illustrator_file() -> &'static [u8] {
    fixture!("tests/data/pdf-illustrator.ai")
}
fn icc_file() -> &'static [u8] {
    fixture!("tests/data/pdf-icc.pdf")
}

#[test]
fn writes_updates_like_the_reference() {
    let title = |group| Edit::set(TagSelector::qualified(group, "Title"), "New");
    for (name, data, digests) in [
        (
            "objstm",
            objstm_file(),
            [
                "e7661af4e0c40862f1c2f1c325e3e136",
                "2ccb0614bd905e699d54edf14d463042",
                "cc1dffd0fd1d6b28f044949a68d0ce9c",
            ],
        ),
        (
            "rc4",
            rc4_file(),
            [
                "865091261773141f481cb11d8ea8f694",
                "c3abf6501df3f3cf68bdfc6986c15fd6",
                "804694812bbdd5dc982100497804acd2",
            ],
        ),
        (
            "illustrator",
            illustrator_file(),
            [
                "b300412acc8e4144207dfe0bad47ed23",
                "e199cca08500c610ca05ef9ec92d16b0",
                "0ed4b98b6915696448703b5a1a382b9a",
            ],
        ),
        (
            "icc",
            icc_file(),
            [
                "4139a8b90f6d7f147bbda418408fea89",
                "c61a5b57d7e77e922a28c1235d1c8efc",
                "c69069872f57c1144d32f917b8c8cb8f",
            ],
        ),
    ] {
        for (edit, digest) in [title(Group::Pdf), title(Group::Xmp), Edit::clear_all()]
            .into_iter()
            .zip(digests)
        {
            let out = write(data, edit).unwrap();
            assert_eq!(md5_hex(&out), digest, "{name}");
        }
    }
}

#[test]
fn reads_encrypted_documents() {
    let aes = fixture!("tests/data/pdf-aes256.pdf");
    assert_eq!(
        display(aes, Group::Pdf, "Encryption").as_deref(),
        Some("Standard V5.6 (256-bit)")
    );
    assert_eq!(
        display(aes, Group::Xmp, "Title").as_deref(),
        Some("Test IPTC picture")
    );
    assert_eq!(
        display(rc4_file(), Group::Pdf, "UserAccess").as_deref(),
        Some("Print, Modify, Copy, Annotate, Fill forms, Extract, Assemble, Print high-res")
    );
    let password = fixture!("tests/data/pdf-password.pdf");
    assert!(matches!(
        write(password, Edit::set(TagSelector::named("Title"), "New")),
        Err(Error::UnsafeRewrite(
            "Document is password protected (use Password option)"
        ))
    ));
}

#[test]
fn reads_illustrator_and_profiles() {
    assert_eq!(
        display(illustrator_file(), Group::File, "FileType").as_deref(),
        Some("AI")
    );
    assert_eq!(
        display(illustrator_file(), Group::Pdf, "CreatorVersion").as_deref(),
        Some("13")
    );
    assert_eq!(
        display(illustrator_file(), Group::PostScript, "Title").as_deref(),
        Some("art.ai")
    );
    assert_eq!(
        display(icc_file(), Group::Pdf, "Title").as_deref(),
        Some("Äbcd")
    );
    assert_eq!(
        display(icc_file(), Group::Pdf, "CustomKey").as_deref(),
        Some("x")
    );
    assert_eq!(
        display(icc_file(), Group::Pdf, "TaggedPDF").as_deref(),
        Some("Yes")
    );
    assert_eq!(
        display(icc_file(), Group::IccProfile, "ProfileDescription").as_deref(),
        Some("Nikon Adobe RGB 4.0.0.3000")
    );
}
