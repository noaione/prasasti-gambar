//! File formats: each carries the shared metadata families in its own way.

pub(crate) mod jpeg;
pub(crate) mod sidecar;
pub(crate) mod tiff;

mod blocks;
pub(crate) mod gif;
pub(crate) mod png;
pub(crate) mod webp;
