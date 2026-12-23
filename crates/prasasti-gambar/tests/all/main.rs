//! Every integration test, in one program: a program each copied the whole
//! library into the build. A new test file needs its `mod` line here.

/// Reads a file when the test runs, so that it is not built into the program.
/// The path is relative to the crate.
macro_rules! fixture {
    ($path:literal) => {
        &*std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/", $path))
            .unwrap()
            .leak()
    };
}

mod camera_composites;
mod canon_custom2;
mod clear_all;
mod cr3_movie;
mod dicom;
mod exif_strips;
mod filesystem;
mod fits_pfm;
mod flir;
mod fpx_documents;
mod gain_maps;
mod hasselblad_xml;
mod icc;
mod imaging_xml;
mod indesign;
mod itc;
mod jpeg;
mod jpeg_comment;
mod jpeg_google;
mod jpeg_mie;
mod jpeg_trailers;
mod jxl_jbrd;
mod jxl_preview;
mod maker_note_moves;
mod mie_file;
mod mrc;
mod msf3;
mod nikon_sidecars;
mod onp;
mod pdf;
mod postscript;
mod psd;
mod seal;
mod sidecar;
mod still_images;
mod tiff;
mod tiff_c2pa;
