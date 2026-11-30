//! Callgrind instruction counts for the hot paths, on a small synthetic photo (1752x1168).
//! Run: `cargo bench` (needs valgrind and `gungraun-runner` 0.20.1).

use gungraun::{library_benchmark, library_benchmark_group, main, Callgrind, LibraryBenchmarkConfig};
use printcraft::bench::synthetic;
use printcraft::color::{self, Proxy};
use printcraft::imgio::Image;
use printcraft::layout::{self, Crop, Fit, Margins, Params};
use std::hint::black_box;

/// Run rayon on the calling thread so Callgrind counts the parallel code too.
fn one_thread() {
    let _ = rayon::ThreadPoolBuilder::new().num_threads(1).use_current_thread().build_global();
}

fn img() -> Image {
    one_thread();
    synthetic(1752, 1168)
}

fn params(img: &Image, crop: Crop, dpi: f64) -> Params {
    Params { paper_mm: (101.6, 152.4), landscape: img.w > img.h, borderless: true, margins: Margins::default(), dpi, fit: Fit::Fill, img: (img.w, img.h), crop }
}

fn with_proxy() -> (Image, Proxy) {
    one_thread();
    let i = img();
    let p = Proxy::new(&i).unwrap();
    (i, p)
}

#[library_benchmark]
#[bench::small(setup = img)]
fn proxy_build(i: Image) -> Proxy {
    black_box(Proxy::new(&i).unwrap())
}

#[library_benchmark]
#[bench::small(setup = with_proxy)]
fn rotate((i, p): (Image, Proxy)) -> (Image, Proxy) {
    black_box(rotate_impl(i, p))
}

#[library_benchmark]
#[bench::small(setup = with_proxy)]
fn crop_zoom_frame((i, p): (Image, Proxy)) -> Vec<u8> {
    black_box(frame_impl(&i, &p))
}

#[library_benchmark]
#[bench::small(setup = img)]
fn print_prepare(i: Image) -> Vec<u8> {
    let lay = layout::layout(&params(&i, Crop::default(), 300.0));
    black_box(color::render_page(&i, &lay, None, lcms2::Intent::RelativeColorimetric).unwrap())
}

/// Rotate as the app does it: crop state and texture coordinates only (the pixels turn at Print).
fn rotate_impl(i: Image, p: Proxy) -> (Image, Proxy) {
    let c = black_box(Crop { zoom: 2.0, cx: 0.4, cy: 0.5 });
    black_box(Crop { zoom: c.zoom, cx: 1.0 - c.cy, cy: c.cx });
    (i, p)
}

fn frame_impl(i: &Image, p: &Proxy) -> Vec<u8> {
    let full = layout::layout(&params(i, Crop::default(), 300.0));
    let s = 1100.0 / full.page_px.0.max(full.page_px.1) as f64;
    let lay = layout::layout(&params(i, Crop { zoom: 2.0, cx: 0.4, cy: 0.5 }, 300.0 * s));
    // Per frame the app only recomputes this layout and the texture coordinates; the picture is cached.
    let _ = p;
    vec![lay.src.x as u8]
}

#[library_benchmark]
#[bench::small(setup = with_proxy)]
fn display_picture((_i, p): (Image, Proxy)) -> color::Display {
    black_box(color::render_display(&p, None, None).unwrap())
}

#[library_benchmark]
#[bench::small(setup = img)]
fn print_rotate_pixels(i: Image) -> Image {
    black_box(i.rotate_cw())
}

library_benchmark_group!(name = hot; benchmarks = proxy_build, rotate, crop_zoom_frame, display_picture, print_rotate_pixels, print_prepare);
main!(
    config = LibraryBenchmarkConfig::default().tool(Callgrind::with_args(["--cache-sim=no"])).clone();
    library_benchmark_groups = hot
);
