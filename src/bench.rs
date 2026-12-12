//! Developer timing harness: `PRINTCRAFT_BENCH=photo.png printcraft` times each user action through the app's own
//! functions; `PRINTCRAFT_BENCH_GEN=dir printcraft` writes synthetic test images (never real photos).

use crate::color::{self, Curve, REC709};
use crate::imgio::{self, Image};
use crate::layout::{self, Crop, Fit, Margins, Params};
use std::path::Path;
use std::sync::OnceLock;
use std::time::Instant;

/// True when `PRINTCRAFT_TIMING` is set: the app then logs the duration of each action to stderr.
pub fn timing() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("PRINTCRAFT_TIMING").is_some())
}

/// Stopwatch for one action; `lap` logs a stage, `done` the total. Does nothing unless timing is on.
pub struct Tm(&'static str, Instant, std::cell::Cell<Instant>);

impl Tm {
    pub fn start(name: &'static str) -> Tm {
        let n = Instant::now();
        Tm(name, n, std::cell::Cell::new(n))
    }
    pub fn lap(&self, stage: &str) {
        if timing() {
            eprintln!("[timing] {stage:<44} {:>8.1} ms", self.2.get().elapsed().as_secs_f64() * 1000.0);
        }
        self.2.set(Instant::now());
    }
    pub fn done(&self) {
        if timing() {
            eprintln!("[timing] {:<44} {:>8.1} ms", self.0, self.1.elapsed().as_secs_f64() * 1000.0);
        }
    }
}

/// Synthetic photo: smooth gradients plus a chart of color patches and fine lines.
pub fn synthetic(w: usize, h: usize) -> Image {
    let mut rgb = vec![0u16; w * h * 3];
    for y in 0..h {
        for x in 0..w {
            let (fx, fy) = (x as f32 / w as f32, y as f32 / h as f32);
            let mut p = [fx, fy, 1.0 - (fx + fy) / 2.0];
            if (0.6..0.9).contains(&fy) && fx < 0.9 {
                let cell = (fx * 10.0) as usize + 10 * ((fy - 0.6) * 10.0) as usize;
                p = [(cell % 5) as f32 / 4.0, (cell / 5 % 3) as f32 / 2.0, ((cell * 7) % 5) as f32 / 4.0];
            }
            if (x / 8 + y / 8) % 9 == 0 && fy < 0.5 {
                p = [1.0 - p[0], 1.0 - p[1], 1.0 - p[2]];
            }
            for c in 0..3 {
                rgb[(y * w + x) * 3 + c] = (p[c] * 65535.0) as u16;
            }
        }
    }
    Image { w, h, rgb, icc: None, note: None }
}

/// PNG bytes of `img` at 8 or 16 bit.
pub fn encode_png(img: &Image, bits: u8) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, img.w as u32, img.h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(if bits == 16 { png::BitDepth::Sixteen } else { png::BitDepth::Eight });
    enc.set_compression(png::Compression::Fast);
    let mut w = enc.write_header().unwrap();
    let data: Vec<u8> = if bits == 16 { img.rgb.iter().flat_map(|v| v.to_be_bytes()).collect() } else { img.rgb.iter().map(|v| (v >> 8) as u8).collect() };
    w.write_image_data(&data).unwrap();
    w.finish().unwrap();
    out
}

pub fn generate(dir: &Path) {
    let img = synthetic(7008, 4672);
    for bits in [16u8, 8] {
        let p = dir.join(format!("synthetic-7008x4672-{bits}bit.png"));
        std::fs::write(&p, encode_png(&img, bits)).unwrap();
        println!("wrote {}", p.display());
    }
}

fn t<T>(name: &str, f: impl FnOnce() -> T) -> T {
    let s = Instant::now();
    let r = f();
    println!("{name:<44} {:>9.1} ms", s.elapsed().as_secs_f64() * 1000.0);
    r
}

fn params(img: &Image, fit: Fit, crop: Crop) -> Params {
    Params { paper_mm: (101.6, 152.4), landscape: img.w > img.h, borderless: true, margins: Margins::default(), dpi: 300.0, fit, img: (img.w, img.h), crop }
}

/// The same actions the app performs, timed one by one (see `PRINTCRAFT_TIMING` for the live app).
pub fn run(path: &Path) {
    let img = t("load (decode)", || imgio::load(path).unwrap());
    let proxy = t("proxy build (lcms + resample)", || color::Proxy::new(&img).unwrap());
    let printer = color::rgb_profile_bytes(REC709, Curve::Gamma(2.2)).unwrap();
    t("gamut check", || color::clipped_share(&proxy, &printer).unwrap());
    let disp = t("display picture (first preview)", || color::render_display(&proxy, None, None).unwrap());
    t("display picture, soft proof (background)", || color::render_display(&proxy, None, Some((printer.as_slice(), lcms2::Intent::RelativeColorimetric))).unwrap());
    t("texture bytes -> egui ColorImage (upload)", || eframe::egui::ColorImage::from_rgba_unmultiplied([disp.w, disp.h], &disp.rgba));
    // Per-frame work of the app: layout maths for the preview page and the UV rectangle.
    let frame = |fit: Fit, crop: Crop| {
        let mut p = params(&img, fit, crop);
        let full = layout::layout(&p);
        p.dpi *= 1100.0 / full.page_px.0.max(full.page_px.1) as f64;
        layout::layout(&p).src
    };
    t("Fit/Fill/Border/paper change (layout only)", || (frame(Fit::Fit, Crop::default()), frame(Fit::Border, Crop::default()), frame(Fit::Fill, Crop::default())));
    t("crop drag / zoom frame (layout only)", || frame(Fit::Fill, Crop { zoom: 2.0, cx: 0.4, cy: 0.5 }));
    t("rotate (crop state + UV only)", || Crop { zoom: 2.0, cx: 1.0 - 0.5, cy: 0.4 });
    let lay = layout::layout(&params(&img, Fit::Fill, Crop::default()));
    t("print: rotate full image (when rotated)", || img.rotate_cw());
    let page = t("print: render page 1800x1200", || color::render_page(&img, &lay, Some(&printer), lcms2::Intent::RelativeColorimetric).unwrap());
    println!("page bytes {}", page.len());
}
