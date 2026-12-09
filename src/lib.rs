//! PrintCraft library: color-managed photo printing over IPP.

#![allow(clippy::chunks_exact_to_as_chunks)]

pub mod app;
pub mod canvas;
pub mod color;
pub mod cups;
pub mod discover;
pub mod display;
pub mod heic;
pub mod imgio;
pub mod source;
pub mod job;
pub mod layout;
pub mod paper;
pub mod profiles;
pub mod quiet;
pub mod chart;
pub mod settings;
pub mod sheet;
pub mod raster;
pub mod offscreen;
pub mod style;
pub mod wayland_dnd;
#[cfg(test)]
mod tests;

pub mod bench;
