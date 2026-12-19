//! Output formats.

mod address;
pub(crate) mod draw;
pub mod einvoice;
#[cfg(feature = "encryption")]
pub(crate) mod encrypt;
#[cfg(feature = "signatures")]
mod fits;
mod form;
pub(crate) mod html;
pub mod pages;
pub mod pdf;
pub(crate) mod pixels;
pub(crate) mod raster;
pub(crate) mod revise;
#[cfg(feature = "signatures")]
mod sound;
mod svg;
mod tags;
