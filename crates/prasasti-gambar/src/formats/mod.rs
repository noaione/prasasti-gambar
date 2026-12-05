//! File formats: each carries the shared metadata families in its own way.

pub(crate) mod jpeg;
pub(crate) mod sidecar;
pub(crate) mod tiff;

mod blocks;
mod boxes;
mod cr3;
mod crw;
pub(crate) mod flif;
mod fpx;
mod fpx_charsets;
mod fpx_doc;
pub(crate) mod gif;
pub(crate) mod heif;
pub(crate) mod indesign;
pub(crate) mod jpeg2000;
mod jumbf;
mod kyocera;
pub(crate) mod mie;
mod miff;
mod mime_types;
mod mrw;
pub(crate) mod netpbm;
mod openexr;
mod photocd;
mod pict;
mod pmp;
pub(crate) mod png;
pub(crate) mod psd;
mod psp;
mod qtif;
mod raf;
pub(crate) mod raster;
pub(crate) mod webp;
mod wpg;
pub(crate) mod x3f;
mod xcf;
