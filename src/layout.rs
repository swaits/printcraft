//! Page layout and crop math. All lengths in mm unless named `_px`.

pub const BORDER_MM: f64 = 6.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[allow(clippy::enum_variant_names)]
pub enum Fit {
    Fit,
    #[default]
    Fill,
    Border,
}

/// Unprintable margins in mm of the device-native (portrait) sheet.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Margins {
    pub l: f64,
    pub r: f64,
    pub t: f64,
    pub b: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Clone, Copy, Debug)]
pub struct Crop {
    pub zoom: f64,
    /// Crop centre in normalized image coordinates.
    pub cx: f64,
    pub cy: f64,
}

impl Default for Crop {
    fn default() -> Self {
        Crop { zoom: 1.0, cx: 0.5, cy: 0.5 }
    }
}

pub struct Params {
    /// Device-native sheet size (portrait, w < h).
    pub paper_mm: (f64, f64),
    pub landscape: bool,
    pub borderless: bool,
    pub margins: Margins,
    pub dpi: f64,
    pub fit: Fit,
    pub img: (usize, usize),
    pub crop: Crop,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    pub page_px: (usize, usize),
    /// Integer destination rectangle of the image on the page.
    pub dest: (usize, usize, usize, usize),
    /// Source rectangle (pixels, fractional) shown in `dest`.
    pub src: Rect,
    /// Margin-less printable rectangle in page px (the crop frame in Fill mode).
    pub printable: (usize, usize, usize, usize),
}

pub fn mm_to_px(mm: f64, dpi: f64) -> usize {
    (mm / 25.4 * dpi).round() as usize
}

/// Margins as seen on the (possibly landscape) page. A landscape page is turned clockwise (`rotate_cw`) onto the
/// portrait sheet, so the page's left edge becomes the sheet's top, its top the sheet's right, its right the sheet's
/// bottom and its bottom the sheet's left.
pub fn page_margins(m: Margins, landscape: bool) -> Margins {
    if landscape { Margins { l: m.t, t: m.r, r: m.b, b: m.l } } else { m }
}

pub fn layout(p: &Params) -> Layout {
    let (pw_mm, ph_mm) = if p.landscape { (p.paper_mm.1, p.paper_mm.0) } else { p.paper_mm };
    let (pw, ph) = (mm_to_px(pw_mm, p.dpi), mm_to_px(ph_mm, p.dpi));
    let m = if p.borderless { Margins::default() } else { page_margins(p.margins, p.landscape) };
    let (ml, mr, mt, mb) = (mm_to_px(m.l, p.dpi), mm_to_px(m.r, p.dpi), mm_to_px(m.t, p.dpi), mm_to_px(m.b, p.dpi));
    let printable = (ml, mt, pw.saturating_sub(ml + mr).max(1), ph.saturating_sub(mt + mb).max(1));
    let (iw, ih) = (p.img.0 as f64, p.img.1 as f64);
    let full = Rect { x: 0.0, y: 0.0, w: iw, h: ih };
    let (dest, src) = match p.fit {
        Fit::Fill => (printable, crop_rect(iw, ih, printable.2 as f64 / printable.3 as f64, p.crop)),
        Fit::Border => {
            let b = mm_to_px(BORDER_MM, p.dpi).min(printable.2 / 4).min(printable.3 / 4);
            let area = (printable.0 + b, printable.1 + b, printable.2 - 2 * b, printable.3 - 2 * b);
            (area, crop_rect(iw, ih, area.2 as f64 / area.3 as f64, p.crop))
        }
        Fit::Fit => {
            let area = printable;
            let s = (area.2 as f64 / iw).min(area.3 as f64 / ih);
            let (w, h) = (((iw * s).round() as usize).clamp(1, area.2), ((ih * s).round() as usize).clamp(1, area.3));
            ((area.0 + (area.2 - w) / 2, area.1 + (area.3 - h) / 2, w, h), full)
        }
    };
    Layout { page_px: (pw, ph), dest, src, printable }
}

/// Largest rect of aspect `ta` inside the image, divided by zoom, centred on `crop`, kept inside.
pub fn crop_rect(iw: f64, ih: f64, ta: f64, crop: Crop) -> Rect {
    let (mut w, mut h) = if iw / ih > ta { (ih * ta, ih) } else { (iw, iw / ta) };
    let z = crop.zoom.max(1.0);
    w /= z;
    h /= z;
    let x = (crop.cx * iw - w / 2.0).clamp(0.0, iw - w);
    let y = (crop.cy * ih - h / 2.0).clamp(0.0, ih - h);
    Rect { x, y, w, h }
}

/// Effective resolution of the image on the page.
pub fn effective_ppi(l: &Layout, dpi: f64) -> f64 {
    l.src.w / (l.dest.2 as f64 / dpi)
}

/// Rotate an RGB8 buffer 90 degrees clockwise (landscape page -> device portrait).
pub fn rotate_cw(buf: &[u8], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; buf.len()];
    for y in 0..w {
        for x in 0..h {
            let s = ((h - 1 - x) * w + y) * 3;
            let d = (y * h + x) * 3;
            out[d..d + 3].copy_from_slice(&buf[s..s + 3]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(fit: Fit, landscape: bool, img: (usize, usize)) -> Params {
        Params { paper_mm: (101.6, 152.4), landscape, borderless: true, margins: Margins::default(), dpi: 300.0, fit, img, crop: Crop::default() }
    }

    #[test]
    fn page_size_4x6_300dpi() {
        assert_eq!(layout(&params(Fit::Fill, false, (3000, 2000))).page_px, (1200, 1800));
        assert_eq!(layout(&params(Fit::Fill, true, (3000, 2000))).page_px, (1800, 1200));
    }

    #[test]
    fn fill_covers_page_and_keeps_aspect() {
        let l = layout(&params(Fit::Fill, true, (6000, 3000)));
        assert_eq!(l.dest, (0, 0, 1800, 1200));
        assert!((l.src.w / l.src.h - 1.5).abs() < 1e-9);
        assert_eq!(l.src.h, 3000.0);
        assert!((l.src.x - 750.0).abs() < 1e-9);
    }

    #[test]
    fn fit_letterboxes() {
        let l = layout(&params(Fit::Fit, true, (6000, 3000)));
        assert_eq!(l.dest, (0, 150, 1800, 900));
        assert_eq!(l.src, Rect { x: 0.0, y: 0.0, w: 6000.0, h: 3000.0 });
    }

    #[test]
    fn border_crops_into_the_inset_area() {
        let l = layout(&params(Fit::Border, false, (3000, 2000)));
        let b = mm_to_px(BORDER_MM, 300.0);
        assert_eq!(l.dest, (b, b, 1200 - 2 * b, 1800 - 2 * b));
        assert!((l.src.w / l.src.h - l.dest.2 as f64 / l.dest.3 as f64).abs() < 1e-9, "aspect locked");
        assert_eq!(l.src.h, 2000.0, "photo is cropped, not letterboxed");
        let mut p = params(Fit::Border, false, (3000, 2000));
        p.crop = Crop { zoom: 2.0, cx: 0.0, cy: 0.0 };
        let z = layout(&p);
        assert_eq!((z.src.x, z.src.y), (0.0, 0.0));
        assert!((z.src.h - 1000.0).abs() < 1e-9);
    }

    #[test]
    fn fit_ignores_crop_and_shows_whole_image() {
        let mut p = params(Fit::Fit, false, (3000, 2000));
        p.crop = Crop { zoom: 3.0, cx: 0.1, cy: 0.9 };
        assert_eq!(layout(&p).src, Rect { x: 0.0, y: 0.0, w: 3000.0, h: 2000.0 });
    }

    #[test]
    fn crop_zoom_and_pan_clamped() {
        let mut p = params(Fit::Fill, false, (3000, 3000));
        p.crop = Crop { zoom: 2.0, cx: 0.0, cy: 1.0 };
        let l = layout(&p);
        assert_eq!((l.src.x, l.src.y + l.src.h), (0.0, 3000.0));
        assert!((l.src.w / l.src.h - 1200.0 / 1800.0).abs() < 1e-9);
    }

    #[test]
    fn margins_respected_when_bordered() {
        let mut p = params(Fit::Fill, false, (2000, 3000));
        p.borderless = false;
        p.margins = Margins { l: 3.0, r: 3.0, t: 2.0, b: 5.0 };
        let l = layout(&p);
        assert_eq!(l.printable, (mm_to_px(3.0, 300.0), mm_to_px(2.0, 300.0), 1200 - 2 * mm_to_px(3.0, 300.0), 1800 - mm_to_px(7.0, 300.0)));
    }

    #[test]
    fn landscape_margins_land_on_the_portrait_edges_rotate_cw_turns_them_to() {
        // a 4 x 3 landscape page with one marked pixel in the middle of each edge
        let (w, h) = (4, 3);
        let mut buf = vec![0u8; w * h * 3];
        for (x, y, v) in [(0, 1, 1u8), (w - 1, 1, 2), (1, 0, 3), (1, h - 1, 4)] {
            buf[(y * w + x) * 3] = v; // 1 left, 2 right, 3 top, 4 bottom of the landscape page
        }
        let r = rotate_cw(&buf, w, h); // now 3 x 4 portrait
        let at = |v: u8| r.chunks(3).position(|c| c[0] == v).map(|i| (i % h, i / h)).unwrap();
        let (pw, ph) = (h, w);
        let edge = |(x, y): (usize, usize)| if y == 0 { "t" } else if y == ph - 1 { "b" } else if x == 0 { "l" } else if x == pw - 1 { "r" } else { "?" };
        // the portrait edge each landscape edge ends up on
        let (l, rr, t, b) = (edge(at(1)), edge(at(2)), edge(at(3)), edge(at(4)));
        let m = Margins { l: 1.0, r: 2.0, t: 3.0, b: 4.0 };
        let g = page_margins(m, true);
        let of = |e: &str| match e { "l" => m.l, "r" => m.r, "t" => m.t, "b" => m.b, _ => f64::NAN };
        assert_eq!((g.l, g.r, g.t, g.b), (of(l), of(rr), of(t), of(b)), "landscape l r t b come from portrait {l} {rr} {t} {b}");
        assert_eq!((l, t), ("t", "r"), "the landscape page's left edge is the device's top");
    }

    #[test]
    fn rotate_cw_moves_top_left_to_top_right() {
        let buf: Vec<u8> = (0..6).flat_map(|i| [i as u8; 3]).collect(); // 3x2: row0 = 0,1,2 ; row1 = 3,4,5
        let r = rotate_cw(&buf, 3, 2); // becomes 2x3
        let px: Vec<u8> = r.chunks(3).map(|c| c[0]).collect();
        assert_eq!(px, vec![3, 0, 4, 1, 5, 2]);
    }
}
