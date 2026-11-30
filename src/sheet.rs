//! The exact sheet that comes out: print size, N-up grid, border and cut marks. Lengths in mm unless named `_px`.

use crate::layout::{crop_rect, mm_to_px, Crop, Layout, Rect};

/// Standard print sizes in inches (portrait) and their labels.
pub const STD: [(&str, f64, f64, &str); 9] = [
    ("2.5x3.5", 2.5, 3.5, "2.5 × 3.5 in (wallet)"),
    ("2x3", 2.0, 3.0, "2 × 3 in"),
    ("3.5x5", 3.5, 5.0, "3.5 × 5 in"),
    ("4x6", 4.0, 6.0, "4 × 6 in"),
    ("5x7", 5.0, 7.0, "5 × 7 in"),
    ("8x10", 8.0, 10.0, "8 × 10 in"),
    ("8.5x11", 8.5, 11.0, "8.5 × 11 in"),
    ("8x12", 8.0, 12.0, "8 × 12 in"),
    ("11x14", 11.0, 14.0, "11 × 14 in"),
];

/// Whether a standard size is offered in the list. 2 × 3 and 8.5 × 11 are kept so that an old remembered choice still reads.
fn offered(idx: usize) -> bool {
    !matches!(STD[idx].0, "2x3" | "8.5x11")
}

/// Photo shape and print shape differ by more than this (as a ratio) and the owner is asked how to fit the photo.
pub const ASPECT_TOL: f64 = 0.02;
/// A paper counts as a standard photo size when each side is within this many inches of it.
const STD_PAPER_TOL_IN: f64 = 0.2;

pub const MARK_LEN: f64 = 3.0;
pub const MARK_W: f64 = 0.25;
const MARK_OFF: f64 = 0.5;
/// A borderless page is printed slightly past the paper: this much at every borderless edge is trimmed off.
/// Tune after the next real print.
pub const BORDERLESS_TRIM_MM: f64 = 2.0;
const EDGE_KEEP: f64 = BORDERLESS_TRIM_MM;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size {
    Original,
    Full,
    Square,
    Std(usize),
}

impl Size {
    pub fn key(self) -> String {
        match self {
            Size::Original => "original".into(),
            Size::Full => "full".into(),
            Size::Square => "square".into(),
            Size::Std(i) => STD[i].0.into(),
        }
    }
    pub fn from_key(k: &str) -> Option<Size> {
        match k {
            "original" => Some(Size::Original),
            "full" => Some(Size::Full),
            "square" => Some(Size::Square),
            _ => STD.iter().position(|s| s.0 == k).map(Size::Std),
        }
    }
    pub fn fixed(self) -> bool {
        matches!(self, Size::Std(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Border {
    #[default]
    None,
    Thin,
    Wide,
}

impl Border {
    pub fn mm(self) -> f64 {
        match self {
            Border::None => 0.0,
            Border::Thin => 3.0,
            Border::Wide => 8.0,
        }
    }
    pub fn key(self) -> &'static str {
        match self {
            Border::None => "none",
            Border::Thin => "thin",
            Border::Wide => "wide",
        }
    }
    pub fn from_key(k: &str) -> Border {
        match k {
            "thin" => Border::Thin,
            "wide" => Border::Wide,
            _ => Border::None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct Input {
    /// Sheet as laid out (width, height), already turned to match the photo.
    pub sheet: (f64, f64),
    /// Unprintable margins l, r, t, b of that sheet (all 0 when borderless).
    pub margins: [f64; 4],
    pub border: Border,
    pub size: Size,
    pub img: (usize, usize),
    /// Prints per sheet; `None` is as many as fit.
    pub count: Option<usize>,
    /// Cut marks; `None` is automatic (on when more than one print).
    pub marks: Option<bool>,
    /// Driver queue on a canvas larger than the card: `sheet` is the canvas, `margins` put the card in it, and a
    /// single print that reaches a card edge is printed this many mm past it (the part torn off). 0 for other printers.
    pub bleed: f64,
}

#[derive(Clone, Debug)]
pub struct Sheet {
    pub size: Size,
    pub sheet: (f64, f64),
    pub printable: Rect,
    pub cells: Vec<Rect>,
    /// What is rendered for each print: `cells` extended past the card edge by the bleed (equal to `cells` without bleed).
    pub ext: Vec<Rect>,
    pub max_n: usize,
    /// Cut marks that fit, as axis-aligned lines (x0, y0, x1, y1); empty when off.
    pub marks: Vec<[f64; 4]>,
    pub marks_on: bool,
    /// Whether any cut mark fits at all.
    pub marks_fit: bool,
    /// Strips that are printed past the paper and trimmed off: just inside the borderless edges of a driverless
    /// printer's page, or the bleed beyond the card of a canvas queue.
    pub trim: Vec<Rect>,
}

/// A print that reaches the card edge, extended past it by `bleed` mm (never off the sheet). A print that keeps its shape
/// (`uniform`) grows evenly instead, so the photo is not cropped.
fn bleed_rect(c: Rect, pr: &Rect, sheet: (f64, f64), bleed: f64, uniform: bool) -> Rect {
    let t = 0.01;
    let (l, r, u, d) = ((c.x - pr.x).abs() < t, (pr.x + pr.w - c.x - c.w).abs() < t, (c.y - pr.y).abs() < t, (pr.y + pr.h - c.y - c.h).abs() < t);
    let e = if uniform {
        let k = [(l && r).then(|| (c.w + 2.0 * bleed) / c.w), (u && d).then(|| (c.h + 2.0 * bleed) / c.h)].into_iter().flatten().fold(1.0, f64::max);
        Rect { x: c.x + c.w / 2.0 - c.w * k / 2.0, y: c.y + c.h / 2.0 - c.h * k / 2.0, w: c.w * k, h: c.h * k }
    } else {
        let (x0, y0) = (c.x - if l { bleed } else { 0.0 }, c.y - if u { bleed } else { 0.0 });
        Rect { x: x0, y: y0, w: c.x + c.w + if r { bleed } else { 0.0 } - x0, h: c.y + c.h + if d { bleed } else { 0.0 } - y0 }
    };
    let (x0, y0, x1, y1) = (e.x.max(0.0), e.y.max(0.0), (e.x + e.w).min(sheet.0), (e.y + e.h).min(sheet.1));
    Rect { x: x0, y: y0, w: x1 - x0, h: y1 - y0 }
}

/// The strips between a print and its bleed-extended rectangle.
fn bleed_strips(c: Rect, e: Rect) -> Vec<Rect> {
    let mut v = Vec::new();
    let mut add = |r: Rect| {
        if r.w > 1e-9 && r.h > 1e-9 {
            v.push(r);
        }
    };
    add(Rect { x: e.x, y: e.y, w: e.w, h: c.y - e.y });
    add(Rect { x: e.x, y: c.y + c.h, w: e.w, h: e.y + e.h - c.y - c.h });
    add(Rect { x: e.x, y: c.y, w: c.x - e.x, h: c.h });
    add(Rect { x: c.x + c.w, y: c.y, w: e.x + e.w - c.x - c.w, h: c.h });
    v
}

/// The dimmed strips: one on each edge that has no unprintable margin (a borderless edge).
pub fn trim_bands(sheet: (f64, f64), m: [f64; 4]) -> Vec<Rect> {
    let t = BORDERLESS_TRIM_MM;
    let (w, h) = sheet;
    let mut v = Vec::new();
    if m[0] == 0.0 {
        v.push(Rect { x: 0.0, y: 0.0, w: t, h });
    }
    if m[1] == 0.0 {
        v.push(Rect { x: w - t, y: 0.0, w: t, h });
    }
    if m[2] == 0.0 {
        v.push(Rect { x: 0.0, y: 0.0, w, h: t });
    }
    if m[3] == 0.0 {
        v.push(Rect { x: 0.0, y: h - t, w, h: t });
    }
    v
}

/// Whole prints of exactly cw x ch that fit in the area: (cols, rows). Never shrunk.
fn grid_for(area: &Rect, cw: f64, ch: f64) -> (usize, usize) {
    ((area.w / cw + 1e-9).floor() as usize, (area.h / ch + 1e-9).floor() as usize)
}

/// Cell (width, height) in mm for a standard size: it takes the photo's orientation (square photos keep the size as listed).
pub fn cell_for(std_w_in: f64, std_h_in: f64, img: (usize, usize)) -> (f64, f64) {
    let (a, b) = (std_w_in * 25.4, std_h_in * 25.4);
    if img.0 > img.1 { (b, a) } else { (a, b) }
}

/// Grid for a standard size, cells in the photo's orientation: (cols, rows, cell width, cell height).
fn best_grid(area: &Rect, w: f64, h: f64, photo_landscape: bool) -> Option<(usize, usize, f64, f64)> {
    let (cw, ch) = if photo_landscape { (h, w) } else { (w, h) };
    let (c, r) = grid_for(area, cw, ch);
    (c * r > 0).then_some((c, r, cw, ch))
}

fn inset(r: Rect, d: f64) -> Rect {
    let d = d.min(r.w / 4.0).min(r.h / 4.0);
    Rect { x: r.x + d, y: r.y + d, w: r.w - 2.0 * d, h: r.h - 2.0 * d }
}

fn printable(i: &Input) -> Rect {
    let m = i.margins;
    Rect { x: m[0], y: m[2], w: (i.sheet.0 - m[0] - m[1]).max(1.0), h: (i.sheet.1 - m[2] - m[3]).max(1.0) }
}

fn is_redundant(area: &Rect, cw: f64, ch: f64, n: usize) -> bool {
    n == 1 && cw >= area.w * 0.96 && ch >= area.h * 0.96
}

/// One way to lay the paper: the sheet size and its unprintable margins (l, r, t, b) in mm.
pub type Paper = ((f64, f64), [f64; 4]);

fn std_fit(p: &Paper, idx: usize, img: (usize, usize)) -> Option<usize> {
    let i = Input { sheet: p.0, margins: p.1, border: Border::None, size: Size::Full, img, count: None, marks: None, bleed: 0.0 };
    let area = printable(&i);
    let (c, r, cw, ch) = best_grid(&area, STD[idx].1 * 25.4, STD[idx].2 * 25.4, img.0 > img.1)?;
    (!is_redundant(&area, cw, ch, c * r)).then_some(c * r)
}

/// Which way to lay the paper for a size: `papers[0]` is the one turned to suit the photo. A fixed size uses whichever
/// way holds more prints (ties go to the first), since its cells follow the photo either way.
pub fn pick_paper(papers: &[Paper], size: Size, img: (usize, usize)) -> usize {
    let Size::Std(idx) = size else { return 0 };
    let mut best = (0, 0);
    for (k, p) in papers.iter().enumerate() {
        let n = std_fit(p, idx, img).unwrap_or(0);
        if n > best.1 {
            best = (k, n);
        }
    }
    best.0
}

/// The standard photo size this paper is (either way round), if it is one. Judged by the printable part of the
/// sheet, so a driver canvas with the card inside it counts as the card.
pub fn standard_paper(p: &Paper) -> Option<usize> {
    let sheet = (p.0 .0 - p.1[0] - p.1[1], p.0 .1 - p.1[2] - p.1[3]);
    let (a, b) = (sheet.0.min(sheet.1) / 25.4, sheet.0.max(sheet.1) / 25.4);
    (0..STD.len()).filter(|&i| offered(i)).find(|&i| (STD[i].1 - a).abs() <= STD_PAPER_TOL_IN && (STD[i].2 - b).abs() <= STD_PAPER_TOL_IN)
}

/// Sizes in the list for this paper, each with how many fit: the whole sheet (when the paper is itself a standard photo
/// size, or nothing else fits), the photo's own shape, square, then the standard sizes that fit.
pub fn available_in(papers: &[Paper], img: (usize, usize)) -> Vec<(Size, usize)> {
    let std: Vec<(Size, usize)> = (0..STD.len()).filter(|&i| offered(i)).filter_map(|idx| papers.iter().filter_map(|p| std_fit(p, idx, img)).max().map(|n| (Size::Std(idx), n))).collect();
    let mut v = Vec::new();
    if standard_paper(&papers[0]).is_some() || std.is_empty() {
        v.push((Size::Full, 1));
    }
    v.push((Size::Original, 1));
    v.push((Size::Square, 1));
    v.extend(std);
    if own_shape_twin(&v, papers, img).is_some() {
        v.retain(|a| a.0 != Size::Original);
    }
    v
}

/// Two entries are "the same size" when each dimension is within this share of the other. (The owner asked for 2%,
/// but a 3:2 photo on the Selphy's calibrated card is 2.2% short of the sheet's height and must count as the sheet.)
const SAME_SIZE_TOL: f64 = 0.03;

/// The print (width, height) in mm that `s` comes out as on this paper.
fn cell_mm(s: Size, papers: &[Paper], img: (usize, usize)) -> (f64, f64) {
    let p = papers[pick_paper(papers, s, img)];
    let c = plan(&Input { sheet: p.0, margins: p.1, border: Border::None, size: s, img, count: None, marks: None, bleed: 0.0 }).cells[0];
    (c.w, c.h)
}

/// The whole-sheet (else square) entry in `offered` that the photo's own shape comes out the same size as, if any:
/// then "photo's own shape" would only repeat it.
fn own_shape_twin(offered: &[(Size, usize)], papers: &[Paper], img: (usize, usize)) -> Option<Size> {
    let o = cell_mm(Size::Original, papers, img);
    let same = |s: Size| {
        let c = cell_mm(s, papers, img);
        (c.0 / o.0 - 1.0).abs() <= SAME_SIZE_TOL && (c.1 / o.1 - 1.0).abs() <= SAME_SIZE_TOL
    };
    [Size::Full, Size::Square].into_iter().find(|&s| offered.iter().any(|a| a.0 == s) && same(s))
}

/// A remembered size as it is offered now: itself when listed, the whole-sheet (or square) entry when it is a
/// remembered "photo's own shape" that duplicates that entry, otherwise `None`.
pub fn resolve_size(want: Size, papers: &[Paper], img: (usize, usize)) -> Option<Size> {
    let avail = available_in(papers, img);
    if avail.iter().any(|a| a.0 == want) {
        return Some(want);
    }
    if want == Size::Original {
        return own_shape_twin(&avail, papers, img);
    }
    None
}

/// What is chosen when nothing is remembered: the whole sheet when the paper is a standard photo size, else the
/// largest standard size that fits.
pub fn default_size(papers: &[Paper], img: (usize, usize)) -> Size {
    if standard_paper(&papers[0]).is_some() {
        return Size::Full;
    }
    let best = (0..STD.len()).filter(|&i| offered(i) && papers.iter().any(|p| std_fit(p, i, img).is_some())).max_by(|&a, &b| (STD[a].1 * STD[a].2).total_cmp(&(STD[b].1 * STD[b].2)));
    best.map(Size::Std).unwrap_or(Size::Full)
}

/// "Your photo is wider/taller than this print." when the photo's shape differs from a print of `cell` mm by more than
/// `ASPECT_TOL`; `None` when they match.
pub fn mismatch(img: (usize, usize), cell: (f64, f64)) -> Option<&'static str> {
    let r = (img.0 as f64 / img.1 as f64) / (cell.0 / cell.1);
    if r > 1.0 + ASPECT_TOL {
        Some("Your photo is wider than this print.")
    } else if r < 1.0 / (1.0 + ASPECT_TOL) {
        Some("Your photo is taller than this print.")
    } else {
        None
    }
}

pub fn available(sheet: (f64, f64), margins: [f64; 4], img: (usize, usize)) -> Vec<(Size, usize)> {
    available_in(&[(sheet, margins)], img)
}

fn inches(v_mm: f64) -> String {
    let t = format!("{:.1}", v_mm / 25.4);
    t.strip_suffix(".0").map(str::to_string).unwrap_or(t)
}

/// Menu text: always a real size in inches. A fixed size is written in the photo's orientation ("3 × 2 in" for a
/// landscape photo); the others use the size they really come out at on this paper.
pub fn label(s: Size, n: usize, papers: &[Paper], img: (usize, usize)) -> String {
    let land = img.0 > img.1;
    let p = papers[pick_paper(papers, s, img)];
    let probe = plan(&Input { sheet: p.0, margins: p.1, border: Border::None, size: s, img, count: None, marks: None, bleed: 0.0 });
    let c = probe.cells[0];
    let base = match s {
        Size::Original => format!("{} × {} in · photo's own shape", inches(c.w), inches(c.h)),
        Size::Square => format!("{} × {} in · square", inches(c.w), inches(c.h)),
        Size::Full => match standard_paper(&p) {
            Some(i) => {
                let (a, b) = (STD[i].1, STD[i].2);
                let (w, h) = if p.0 .0 > p.0 .1 { (b, a) } else { (a, b) };
                format!("{w} × {h} in · whole sheet")
            }
            None => format!("{} × {} in · whole sheet", inches(c.w), inches(c.h)),
        },
        Size::Std(i) => {
            let l = STD[i].3;
            match (land, l.split_once(" × ")) {
                (true, Some((a, rest))) => {
                    let (b, tail) = rest.split_once(" in").unwrap_or((rest, ""));
                    format!("{b} × {a} in{tail}")
                }
                _ => l.to_string(),
            }
        }
    };
    if n > 1 { format!("{base} · {n} per sheet") } else { base }
}

pub fn plan(i: &Input) -> Sheet {
    let pr = printable(i);
    let area = inset(pr, i.border.mm());
    let (iw, ih) = (i.img.0 as f64, i.img.1 as f64);
    let centered = |w: f64, h: f64| Rect { x: area.x + (area.w - w) / 2.0, y: area.y + (area.h - h) / 2.0, w, h };
    let mut size = i.size;
    let mut grid = None;
    if let Size::Std(idx) = size {
        let pr_area = pr;
        match best_grid(&pr_area, STD[idx].1 * 25.4, STD[idx].2 * 25.4, iw > ih) {
            Some(g) => grid = Some(g),
            None => size = Size::Full,
        }
    }
    let (cells, max_n) = match (size, grid) {
        (Size::Std(_), Some((cols, rows, cw, ch))) => {
            let max_n = cols * rows;
            let n = i.count.unwrap_or(max_n).clamp(1, max_n);
            // fewest rows/columns that still hold n prints
            let (c, r) = (1..=cols).flat_map(|c| (1..=rows).map(move |r| (c, r))).filter(|(c, r)| c * r >= n).min_by_key(|(c, r)| (c * r, rows - r, *c)).unwrap();
            let gy = (pr.h - r as f64 * ch) / (r as f64 + 1.0);
            let mut cells = Vec::new();
            for row in 0..r {
                let m = (n - row * c).min(c);
                let gx = (pr.w - m as f64 * cw) / (m as f64 + 1.0);
                for col in 0..m {
                    cells.push(Rect { x: pr.x + gx + col as f64 * (cw + gx), y: pr.y + gy + row as f64 * (ch + gy), w: cw, h: ch });
                }
            }
            (cells, max_n)
        }
        (Size::Original, _) => {
            let s = (area.w / iw).min(area.h / ih);
            (vec![centered(iw * s, ih * s)], 1)
        }
        (Size::Square, _) => {
            let e = area.w.min(area.h);
            (vec![centered(e, e)], 1)
        }
        _ => (vec![area], 1),
    };
    let ext: Vec<Rect> = if i.bleed > 0.0 && cells.len() == 1 { vec![bleed_rect(cells[0], &pr, i.sheet, i.bleed, size == Size::Original)] } else { cells.clone() };
    let trim = if i.bleed > 0.0 { bleed_strips(cells[0], ext[0]) } else { trim_bands(i.sheet, i.margins) };
    let all = marks_for(&cells, &pr, i.sheet);
    let marks_fit = !all.is_empty();
    let marks_on = i.marks.unwrap_or(cells.len() > 1) && marks_fit;
    Sheet { size, sheet: i.sheet, printable: pr, trim, ext, cells, max_n, marks: if marks_on { all } else { vec![] }, marks_on, marks_fit }
}

/// Short corner lines in the gaps outside each print's corners; none touches a photo or enters the outer 2 mm.
fn marks_for(cells: &[Rect], pr: &Rect, sheet: (f64, f64)) -> Vec<[f64; 4]> {
    let hw = MARK_W / 2.0;
    // Marks stay inside the printable area, and out of the outer 2 mm of the sheet.
    let lim = Rect { x: pr.x.max(EDGE_KEEP), y: pr.y.max(EDGE_KEEP), w: 0.0, h: 0.0 };
    let (lx1, ly1) = ((pr.x + pr.w).min(sheet.0 - EDGE_KEEP), (pr.y + pr.h).min(sheet.1 - EDGE_KEEP));
    let mut out = Vec::new();
    for (ci, c) in cells.iter().enumerate() {
        for (cx, sx) in [(c.x, -1.0), (c.x + c.w, 1.0)] {
            for (cy, sy) in [(c.y, -1.0), (c.y + c.h, 1.0)] {
                // horizontal mark, along the print's top or bottom edge line, going outward in x
                let neighbour = cells.iter().enumerate().filter(|(j, o)| *j != ci && o.y - hw < cy + hw && cy - hw < o.y + o.h).filter_map(|(_, o)| if sx > 0.0 { (o.x >= cx - 1e-9).then_some(o.x - cx) } else { (o.x + o.w <= cx + 1e-9).then_some(cx - (o.x + o.w)) }).min_by(f64::total_cmp);
                let edge_gap = if sx > 0.0 { sheet.0 - cx } else { cx };
                let share = match neighbour {
                    Some(g) => (g >= 3.0).then_some((g - 2.0 * MARK_OFF) / 2.0),
                    None => (edge_gap >= 3.0).then_some(if sx > 0.0 { lx1 - cx } else { cx - lim.x } - MARK_OFF),
                };
                if let Some(l) = share.map(|l| l.min(MARK_LEN)).filter(|l| *l >= 1.0) {
                    out.push([cx + sx * MARK_OFF, cy, cx + sx * (MARK_OFF + l), cy]);
                }
                // vertical mark, along the left or right edge line, going outward in y
                let neighbour = cells.iter().enumerate().filter(|(j, o)| *j != ci && o.x - hw < cx + hw && cx - hw < o.x + o.w).filter_map(|(_, o)| if sy > 0.0 { (o.y >= cy - 1e-9).then_some(o.y - cy) } else { (o.y + o.h <= cy + 1e-9).then_some(cy - (o.y + o.h)) }).min_by(f64::total_cmp);
                let edge_gap = if sy > 0.0 { sheet.1 - cy } else { cy };
                let share = match neighbour {
                    Some(g) => (g >= 3.0).then_some((g - 2.0 * MARK_OFF) / 2.0),
                    None => (edge_gap >= 3.0).then_some(if sy > 0.0 { ly1 - cy } else { cy - lim.y } - MARK_OFF),
                };
                if let Some(l) = share.map(|l| l.min(MARK_LEN)).filter(|l| *l >= 1.0) {
                    out.push([cx, cy + sy * MARK_OFF, cx, cy + sy * (MARK_OFF + l)]);
                }
            }
        }
    }
    out
}

/// Everything in page pixels at `dpi`, ready to render or to draw.
pub struct PxSheet {
    pub layout: Layout,
    /// Identical-size rectangles that are rendered (a canvas queue's prints include the bleed); `layout.dest` is the first.
    pub cells: Vec<(usize, usize, usize, usize)>,
    /// Where the photo lies in each cell: the whole cell, or smaller when the whole photo is shown with white space.
    pub photos: Vec<(usize, usize, usize, usize)>,
    /// The prints themselves (the card edge, the crop frame): equal to `cells` unless there is a bleed.
    pub frames: Vec<(usize, usize, usize, usize)>,
    /// Cut marks as filled rectangles (x, y, w, h).
    pub marks: Vec<(usize, usize, usize, usize)>,
    pub trim: Vec<(usize, usize, usize, usize)>,
    /// The trim strips are bleed beyond the card, not part of the printed page's inside.
    pub bleed: bool,
}

/// `whole`: show the whole photo inside each print (white space around it) instead of cropping to fill.
pub fn to_px(s: &Sheet, dpi: f64, img: (usize, usize), crop: Crop, whole: bool) -> PxSheet {
    let (pw, ph) = (mm_to_px(s.sheet.0, dpi), mm_to_px(s.sheet.1, dpi));
    let p = &s.printable;
    let printable = (mm_to_px(p.x, dpi), mm_to_px(p.y, dpi), mm_to_px(p.w, dpi).max(1), mm_to_px(p.h, dpi).max(1));
    let rects = |list: &[Rect]| -> Vec<(usize, usize, usize, usize)> {
        let (cw, ch) = (mm_to_px(list[0].w, dpi).clamp(1, pw), mm_to_px(list[0].h, dpi).clamp(1, ph));
        list.iter().map(|c| (mm_to_px(c.x, dpi).min(pw - cw), mm_to_px(c.y, dpi).min(ph - ch), cw, ch)).collect()
    };
    let (cells, frames) = (rects(&s.ext), rects(&s.cells));
    let (cw, ch) = (cells[0].2, cells[0].3);
    let (iw, ih) = (img.0 as f64, img.1 as f64);
    let whole = whole && s.size != Size::Original;
    let (src, off) = if s.size == Size::Original {
        (Rect { x: 0.0, y: 0.0, w: iw, h: ih }, (0, 0, cw, ch))
    } else if whole {
        let k = (cw as f64 / iw).min(ch as f64 / ih);
        let (w, h) = (((iw * k).round() as usize).clamp(1, cw), ((ih * k).round() as usize).clamp(1, ch));
        (Rect { x: 0.0, y: 0.0, w: iw, h: ih }, ((cw - w) / 2, (ch - h) / 2, w, h))
    } else {
        (crop_rect(iw, ih, cw as f64 / ch as f64, crop), (0, 0, cw, ch))
    };
    let photos: Vec<_> = cells.iter().map(|c| (c.0 + off.0, c.1 + off.1, off.2, off.3)).collect();
    let t = ((MARK_W / 25.4 * dpi).round() as usize).max(1);
    let marks = s
        .marks
        .iter()
        .map(|m| {
            let (x0, y0, x1, y1) = (mm_to_px(m[0].min(m[2]), dpi), mm_to_px(m[1].min(m[3]), dpi), mm_to_px(m[0].max(m[2]), dpi), mm_to_px(m[1].max(m[3]), dpi));
            if m[1] == m[3] { (x0, y0.saturating_sub(t / 2), (x1 - x0).max(1), t) } else { (x0.saturating_sub(t / 2), y0, t, (y1 - y0).max(1)) }
        })
        .collect();
    let trim = s.trim.iter().map(|r| (mm_to_px(r.x, dpi), mm_to_px(r.y, dpi), mm_to_px(r.w, dpi).max(1), mm_to_px(r.h, dpi).max(1))).collect();
    PxSheet { trim, bleed: s.ext != s.cells, layout: Layout { page_px: (pw, ph), dest: photos[0], src, printable }, cells, photos, frames, marks }
}

/// Print path: copy the rendered first print into every other cell, then draw the cut marks in black.
pub fn compose(page: &mut [u8], px: &PxSheet) {
    let (pw, _) = px.layout.page_px;
    let (sx, sy, w, h) = px.cells[0];
    for &(dx, dy, _, _) in px.cells.iter().skip(1) {
        for y in 0..h {
            page.copy_within(((sy + y) * pw + sx) * 3..((sy + y) * pw + sx + w) * 3, ((dy + y) * pw + dx) * 3);
        }
    }
    for &(x, y, w, h) in &px.marks {
        for yy in y..(y + h).min(px.layout.page_px.1) {
            for xx in x..(x + w).min(pw) {
                page[(yy * pw + xx) * 3..][..3].fill(0);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(sheet: (f64, f64), size: Size, img: (usize, usize)) -> Input {
        Input { sheet, margins: [0.0; 4], border: Border::None, size, img, count: None, marks: None, bleed: 0.0 }
    }
    fn n_of(s: Size, sheet: (f64, f64), img: (usize, usize)) -> Option<usize> {
        // as the app does: the paper turned both ways, the photo's way first
        let turned = (sheet.1, sheet.0);
        let papers: [Paper; 2] = if img.0 > img.1 { [(turned, [0.0; 4]), (sheet, [0.0; 4])] } else { [(sheet, [0.0; 4]), (turned, [0.0; 4])] };
        match s {
            Size::Std(i) => papers.iter().filter_map(|p| std_fit(p, i, img)).max(),
            _ => available_in(&papers, img).into_iter().find(|a| a.0 == s).map(|a| a.1),
        }
    }
    /// The paper laid out both ways, the photo's way first, no unprintable margin.
    fn papers_of(sheet: (f64, f64), img: (usize, usize)) -> [Paper; 2] {
        let turned = (sheet.1, sheet.0);
        if img.0 > img.1 { [(turned, [0.0; 4]), (sheet, [0.0; 4])] } else { [(sheet, [0.0; 4]), (turned, [0.0; 4])] }
    }
    const SELPHY: (f64, f64) = (100.0, 148.0);
    const LETTER: (f64, f64) = (215.9, 279.4);
    const A4: (f64, f64) = (210.0, 297.0);
    const IN4X6: (f64, f64) = (101.6, 152.4);
    fn idx(k: &str) -> Size {
        Size::from_key(k).unwrap()
    }

    #[test]
    fn nup_on_selphy_postcard() {
        for img in [(3000, 2000), (2000, 3000)] {
            let sheet = (100.0, 148.0);
            assert_eq!(n_of(idx("2.5x3.5"), sheet, img), Some(2), "wallet {img:?}");
            assert_eq!(n_of(idx("2x3"), sheet, img), Some(2), "2x3 {img:?}");
            assert_eq!(n_of(idx("3.5x5"), sheet, img), Some(1));
            assert_eq!(n_of(idx("5x7"), sheet, img), None, "5x7 does not fit");
            assert_eq!(n_of(idx("4x6"), sheet, img), None, "4x6 equals the full page");
        }
    }

    #[test]
    fn cells_follow_the_photo_orientation() {
        let sheet = (100.0, 148.0);
        for (key, w, h) in [("2.5x3.5", 2.5, 3.5), ("2x3", 2.0, 3.0), ("3.5x5", 3.5, 5.0)] {
            for img in [(3000, 2000), (2000, 3000), (2000, 2000)] {
                let land = img.0 > img.1;
                let s = plan(&input(sheet, idx(key), img));
                if s.size == Size::Full {
                    assert!(land && key == "3.5x5", "{key} {img:?} fell back");
                    continue;
                }
                let (ew, eh) = if land { (h * 25.4, w * 25.4) } else { (w * 25.4, h * 25.4) };
                for c in &s.cells {
                    assert!((c.w - ew).abs() < 1e-9 && (c.h - eh).abs() < 1e-9, "{key} {img:?}: {}x{}", c.w, c.h);
                }
            }
        }
        assert_eq!(plan(&input(sheet, idx("2x3"), (3000, 2000))).cells.len(), 2);
        let pp = papers_of(sheet, (3000, 2000));
        assert_eq!(label(idx("2x3"), 2, &pp, (3000, 2000)), "3 × 2 in · 2 per sheet");
        let pp = papers_of(sheet, (2000, 3000));
        assert_eq!(label(idx("2x3"), 2, &pp, (2000, 3000)), "2 × 3 in · 2 per sheet");
        assert_eq!(label(idx("2.5x3.5"), 2, &papers_of(sheet, (3000, 2000)), (3000, 2000)), "3.5 × 2.5 in (wallet) · 2 per sheet");
        assert_eq!(label(idx("3.5x5"), 1, &papers_of(sheet, (3000, 2000)), (3000, 2000)), "5 × 3.5 in");
    }

    #[test]
    fn rotating_flips_the_cells_and_a_size_that_fits_only_turned_picks_the_turned_sheet() {
        // portrait photo then the same photo rotated 90 degrees (dims swap): cells flip with it
        let portrait = plan(&input((100.0, 148.0), idx("2x3"), (2000, 3000)));
        let rotated = plan(&input((100.0, 148.0), idx("2x3"), (3000, 2000)));
        assert!(portrait.cells[0].h > portrait.cells[0].w && rotated.cells[0].w > rotated.cells[0].h);
        // 3.5 x 5 on a landscape photo: not on the portrait 100 x 148 sheet, but on the sheet turned
        let papers: [Paper; 2] = [((148.0, 100.0), [0.0; 4]), ((100.0, 148.0), [0.0; 4])];
        let img = (3000, 2000);
        assert_eq!(pick_paper(&papers, idx("3.5x5"), img), 0);
        assert!(available_in(&papers, img).contains(&(idx("3.5x5"), 1)));
        // 2 x 3 on a landscape photo: two fit on the portrait sheet, only one on the turned one
        assert_eq!(pick_paper(&papers, idx("2x3"), img), 1);
        assert_eq!(papers.iter().filter_map(|p| std_fit(p, 1, img)).max(), Some(2));
        // Full page follows the photo
        assert_eq!(pick_paper(&papers, Size::Full, img), 0);
    }

    #[test]
    fn every_listed_size_prints_at_exactly_its_nominal_mm() {
        let mm = |v: f64| v * 25.4;
        for (key, w, h, _) in STD.iter().map(|s| (s.0, s.1, s.2, s.3)) {
            for (sheet, img) in [((100.0, 148.0), (2000, 3000)), ((100.0, 148.0), (3000, 2000)), ((148.0, 100.0), (3000, 2000)), ((210.0, 297.0), (2000, 3000)), ((215.9, 279.4), (2000, 3000))] {
                let s = plan(&input(sheet, idx(key), img));
                if s.size == Size::Full {
                    continue; // does not fit: falls back to the full page
                }
                for c in &s.cells {
                    let ok = ((c.w - mm(w)).abs() < 1e-9 && (c.h - mm(h)).abs() < 1e-9) || ((c.w - mm(h)).abs() < 1e-9 && (c.h - mm(w)).abs() < 1e-9);
                    assert!(ok, "{key} on {sheet:?}: cell {}x{} mm", c.w, c.h);
                }
            }
        }
        let s = plan(&input((100.0, 148.0), idx("2x3"), (3000, 2000)));
        assert_eq!(s.cells.len(), 2);
        assert!((s.cells[0].w - 76.2).abs() < 1e-9 && (s.cells[0].h - 50.8).abs() < 1e-9, "{:?}", s.cells[0]);
        let s = plan(&input((100.0, 148.0), idx("2.5x3.5"), (3000, 2000)));
        assert_eq!(s.cells.len(), 2);
        assert!((s.cells[0].w - 88.9).abs() < 1e-9 && (s.cells[0].h - 63.5).abs() < 1e-9);
    }

    #[test]
    fn count_can_be_lowered_and_stays_centered() {
        let mut i = input((100.0, 148.0), idx("2x3"), (3000, 2000));
        i.count = Some(1);
        let s = plan(&i);
        assert_eq!(s.cells.len(), 1);
        assert_eq!(s.max_n, 2);
        let c = s.cells[0];
        assert!((c.x + c.w / 2.0 - 50.0).abs() < 1e-6 && (c.y + c.h / 2.0 - 74.0).abs() < 1e-6, "{c:?}");
    }

    fn overlaps(m: &[f64; 4], c: &Rect) -> bool {
        let hw = MARK_W / 2.0;
        let (x0, x1, y0, y1) = (m[0].min(m[2]) - hw, m[0].max(m[2]) + hw, m[1].min(m[3]) - hw, m[1].max(m[3]) + hw);
        x0 < c.x + c.w && x1 > c.x && y0 < c.y + c.h && y1 > c.y
    }

    #[test]
    fn cut_marks_never_touch_a_photo_or_the_outer_edge() {
        for (sheet, key, img, border) in [((100.0, 148.0), "2.5x3.5", (3000, 2000), Border::None), ((100.0, 148.0), "2x3", (2000, 3000), Border::None), ((210.0, 297.0), "3.5x5", (2000, 3000), Border::None), ((100.0, 148.0), "full", (2000, 3000), Border::Wide), ((100.0, 148.0), "square", (2000, 3000), Border::Thin)] {
            let sheet = if img.0 > img.1 { (sheet.1, sheet.0) } else { sheet };
            let mut i = input(sheet, idx(key), img);
            i.border = border;
            i.marks = Some(true);
            let s = plan(&i);
            for m in &s.marks {
                for c in &s.cells {
                    assert!(!overlaps(m, c), "{key}: mark {m:?} touches {c:?}");
                }
                for (x, y) in [(m[0], m[1]), (m[2], m[3])] {
                    assert!(x >= EDGE_KEEP - 1e-9 && x <= sheet.0 - EDGE_KEEP + 1e-9 && y >= EDGE_KEEP - 1e-9 && y <= sheet.1 - EDGE_KEEP + 1e-9, "{key}: {m:?} in the outer 2 mm");
                }
            }
            if key == "2.5x3.5" {
                assert!(s.marks_on && !s.marks.is_empty(), "{key}: auto-on when N>1");
            }
        }
    }

    #[test]
    fn cut_marks_omitted_when_gap_under_3_mm() {
        // Full page: no gap at all.
        let mut i = input((100.0, 148.0), Size::Full, (2000, 3000));
        i.marks = Some(true);
        assert!(plan(&i).marks.is_empty());
        // 2.5 mm border: gap under 3 mm.
        let cells = [Rect { x: 2.5, y: 2.5, w: 95.0, h: 143.0 }];
        assert!(marks_for(&cells, &Rect { x: 0.0, y: 0.0, w: 100.0, h: 148.0 }, (100.0, 148.0)).is_empty());
        // two prints 2.9 mm apart: no marks between them
        let two = [Rect { x: 10.0, y: 10.0, w: 30.0, h: 40.0 }, Rect { x: 42.9, y: 10.0, w: 30.0, h: 40.0 }];
        let m = marks_for(&two, &Rect { x: 0.0, y: 0.0, w: 100.0, h: 148.0 }, (100.0, 148.0));
        assert!(m.iter().all(|m| !(m[0] > 40.0 && m[2] < 42.9 && m[1] == m[3])), "{m:?}");
    }

    #[test]
    fn trim_band_only_on_borderless_edges() {
        let t = BORDERLESS_TRIM_MM;
        assert_eq!(trim_bands((100.0, 148.0), [0.0; 4]).len(), 4);
        let b = trim_bands((100.0, 148.0), [3.4, 3.4, 0.0, 3.4]);
        assert_eq!(b, vec![Rect { x: 0.0, y: 0.0, w: 100.0, h: t }], "only the top edge is borderless");
        assert!(trim_bands((100.0, 148.0), [3.4; 4]).is_empty());
        // cut marks stay out of the band
        let mut i = input((148.0, 100.0), idx("2.5x3.5"), (3000, 2000));
        i.marks = Some(true);
        let s = plan(&i);
        for m in &s.marks {
            for r in &s.trim {
                assert!(m[0].max(m[2]) <= r.x || m[0].min(m[2]) >= r.x + r.w || m[1].max(m[3]) <= r.y || m[1].min(m[3]) >= r.y + r.h, "{m:?} in band {r:?}");
            }
        }
    }

    #[test]
    fn original_shape_and_fallback_to_full() {
        let s = plan(&input((148.0, 100.0), Size::Original, (3000, 2000)));
        let c = s.cells[0];
        assert!((c.w / c.h - 1.5).abs() < 1e-9 && c.w <= 148.0 + 1e-9 && c.h <= 100.0 + 1e-9);
        let s = plan(&input((100.0, 148.0), idx("8x10"), (2000, 3000)));
        assert_eq!(s.size, Size::Full);
    }

    fn default_of(sheet: (f64, f64), img: (usize, usize)) -> Size {
        default_size(&papers_of(sheet, img), img)
    }

    #[test]
    fn default_is_the_biggest_standard_size_or_the_whole_sheet_when_the_paper_is_one() {
        for img in [(3000, 2000), (2000, 3000), (2000, 2000)] {
            assert_eq!(default_of(SELPHY, img), Size::Full, "Selphy 100 x 148 is a 4 x 6 sheet");
            assert_eq!(default_of(IN4X6, img), Size::Full);
            assert_eq!(default_of((127.0, 178.0), img), Size::Full, "5 x 7 paper");
            assert_eq!(default_of(LETTER, img), idx("8x10"), "Letter");
            assert_eq!(default_of(A4, img), idx("8x10"), "A4");
        }
        // a driver canvas with the card inside it counts as the card
        let canvas: [Paper; 2] = [((120.0, 170.0), [10.0, 10.0, 11.0, 11.0]), ((170.0, 120.0), [11.0, 11.0, 10.0, 10.0])];
        assert_eq!(default_size(&canvas, (2000, 3000)), Size::Full);
        // 8 x 10 on Letter is one print, centred
        let s = plan(&input(LETTER, idx("8x10"), (2000, 3000)));
        let c = s.cells[0];
        assert!((c.w - 203.2).abs() < 1e-9 && (c.h - 254.0).abs() < 1e-9);
        assert!((c.x + c.w / 2.0 - LETTER.0 / 2.0).abs() < 1e-6 && (c.y + c.h / 2.0 - LETTER.1 / 2.0).abs() < 1e-6);
        // a remembered choice is read back as is and is not replaced while it is still offered
        let pp = papers_of(LETTER, (2000, 3000));
        let offered_now = available_in(&pp, (2000, 3000));
        assert!(offered_now.iter().any(|a| a.0 == idx("5x7")) && offered_now.iter().any(|a| a.0 == Size::Original));
        assert!(!offered_now.iter().any(|a| a.0 == Size::Full), "no 'whole sheet' on Letter");
        let remembered = Size::from_key("5x7");
        assert_eq!(remembered.filter(|r| offered_now.iter().any(|a| a.0 == *r)).unwrap_or_else(|| default_size(&pp, (2000, 3000))), idx("5x7"));
        // an old remembered "full" on Letter is not offered: the default takes over
        let old = Size::from_key("full").filter(|r| offered_now.iter().any(|a| a.0 == *r)).unwrap_or_else(|| default_size(&pp, (2000, 3000)));
        assert_eq!(old, idx("8x10"));
    }

    #[test]
    fn labels_are_real_sizes_in_inches() {
        let l = |s: Size, sheet: (f64, f64), img: (usize, usize)| label(s, 1, &papers_of(sheet, img), img);
        // whole sheet only on a paper that is a standard photo size
        assert_eq!(l(Size::Full, SELPHY, (3000, 2000)), "6 × 4 in · whole sheet");
        assert_eq!(l(Size::Full, SELPHY, (2000, 3000)), "4 × 6 in · whole sheet");
        assert_eq!(l(Size::Full, (127.0, 178.0), (2000, 3000)), "5 × 7 in · whole sheet");
        // the photo's own shape: real computed size
        assert_eq!(l(Size::Original, IN4X6, (3000, 2000)), "6 × 4 in · photo's own shape", "3:2 on 4 x 6");
        assert_eq!(l(Size::Original, IN4X6, (2000, 2000)), "4 × 4 in · photo's own shape", "1:1 on 4 x 6");
        assert_eq!(l(Size::Original, LETTER, (3000, 2000)), "11 × 7.3 in · photo's own shape", "3:2 on Letter");
        assert_eq!(l(Size::Original, LETTER, (2000, 3000)), "7.3 × 11 in · photo's own shape");
        assert_eq!(l(Size::Original, LETTER, (2000, 2000)), "8.5 × 8.5 in · photo's own shape", "1:1 on Letter");
        assert_eq!(l(Size::Original, SELPHY, (3000, 2000)), "5.8 × 3.9 in · photo's own shape");
        assert_eq!(l(Size::Square, IN4X6, (3000, 2000)), "4 × 4 in · square");
        assert_eq!(l(Size::Square, LETTER, (2000, 3000)), "8.5 × 8.5 in · square");
        // standard sizes follow the photo and say how many fit; the old wording is gone
        assert_eq!(label(idx("8x10"), 1, &papers_of(LETTER, (2000, 3000)), (2000, 3000)), "8 × 10 in");
        assert_eq!(label(idx("2.5x3.5"), 2, &papers_of(SELPHY, (2000, 3000)), (2000, 3000)), "2.5 × 3.5 in (wallet) · 2 per sheet");
        for (sheet, img) in [(SELPHY, (3000, 2000)), (LETTER, (2000, 3000)), (A4, (2000, 2000))] {
            let pp = papers_of(sheet, img);
            for (s, n) in available_in(&pp, img) {
                let t = label(s, n, &pp, img);
                assert!(t.contains(" in") && t.contains('×'), "{t}");
                assert!(!t.contains("Original shape") && !t.contains("Full page") && !t.starts_with("Square"), "{t}");
            }
        }
        // 8 x 12 and 11 x 14 are standard sizes now; A4 holds 8 x 10 but not 8 x 12
        let a4 = available_in(&papers_of(A4, (2000, 3000)), (2000, 3000));
        assert!(a4.iter().any(|a| a.0 == idx("8x10")) && !a4.iter().any(|a| a.0 == idx("8x12")));
    }

    #[test]
    fn the_shape_question_shows_only_above_two_percent() {
        let sel = (148.0, 100.0);
        assert_eq!(mismatch((3000, 2000), sel), None, "3:2 on a 4 x 6 sheet is within 2%");
        assert_eq!(mismatch((2000, 2000), (101.6, 152.4)), Some("Your photo is wider than this print."));
        assert_eq!(mismatch((2000, 3000), (203.2, 203.2)), Some("Your photo is taller than this print."));
        assert_eq!(mismatch((3000, 2000), (152.4, 101.6)), None);
        // just inside and just outside the 2% line
        assert_eq!(mismatch((1019, 1000), (1.0, 1.0)), None);
        assert_eq!(mismatch((1021, 1000), (1.0, 1.0)), Some("Your photo is wider than this print."));
        assert_eq!(mismatch((1000, 1021), (1.0, 1.0)), Some("Your photo is taller than this print."));
        // the photo's own shape never asks
        let s = plan(&input(LETTER, Size::Original, (3000, 2000)));
        assert_eq!(mismatch((3000, 2000), (s.cells[0].w, s.cells[0].h)), None);
    }

    #[test]
    fn crop_fills_the_print_and_whole_fits_inside_with_white_space() {
        // 1:1 photo on an 8 x 10 print (portrait)
        let img = (2000, 2000);
        let s = plan(&input(LETTER, idx("8x10"), img));
        let fill = to_px(&s, 100.0, img, Crop::default(), false);
        let whole = to_px(&s, 100.0, img, Crop::default(), true);
        let (cx, cy, cw, ch) = whole.cells[0];
        assert_eq!(fill.layout.dest, fill.cells[0], "crop to fill: the photo is the whole print");
        assert!(fill.layout.src.w < 2000.0 || fill.layout.src.h < 2000.0, "and part of the photo is cut off");
        assert_eq!(whole.cells, fill.cells, "the print itself does not move");
        assert_eq!((whole.layout.src.w, whole.layout.src.h), (2000.0, 2000.0), "show the whole photo: nothing cut off");
        let (dx, dy, dw, dh) = whole.layout.dest;
        assert_eq!(dw, dh, "photo keeps its shape");
        assert_eq!(dw, cw, "as large as the print's width allows");
        assert!(dh < ch && dx >= cx && dx + dw <= cx + cw && dy >= cy && dy + dh <= cy + ch, "inside the print");
        assert!((dy - cy) as i64 - ((cy + ch) - (dy + dh)) as i64 <= 1, "centred");
        // several prints per sheet: every one gets the same fitted photo
        let two = plan(&input(SELPHY, idx("2.5x3.5"), (3000, 2000)));
        let w = to_px(&two, 100.0, (2000, 2000), Crop::default(), true);
        assert_eq!(w.photos.len(), 2);
        for (c, p) in w.cells.iter().zip(&w.photos) {
            assert_eq!((p.0 - c.0, p.1 - c.1, p.2, p.3), (w.photos[0].0 - w.cells[0].0, w.photos[0].1 - w.cells[0].1, w.photos[0].2, w.photos[0].3));
        }
        // the photo's own shape ignores the choice
        let o = plan(&input(LETTER, Size::Original, (3000, 2000)));
        assert_eq!(to_px(&o, 100.0, (3000, 2000), Crop::default(), true).layout.dest, to_px(&o, 100.0, (3000, 2000), Crop::default(), false).layout.dest);
    }

    #[test]
    fn compose_copies_cells_and_draws_marks() {
        let i = input((100.0, 148.0), idx("2.5x3.5"), (3000, 2000));
        let s = plan(&i);
        let px = to_px(&s, 300.0, (3000, 2000), Crop::default(), false);
        let (pw, ph) = px.layout.page_px;
        let mut page = vec![255u8; pw * ph * 3];
        let (x, y, w, h) = px.cells[0];
        for yy in y..y + h {
            page[(yy * pw + x) * 3..(yy * pw + x + w) * 3].fill(7);
        }
        compose(&mut page, &px);
        let (x2, y2, _, _) = px.cells[1];
        assert_eq!(page[((y2 + 3) * pw + x2 + 3) * 3], 7);
        assert!(page.chunks(3).any(|p| p == [0, 0, 0]), "marks drawn");
    }

    const CAL_CARD: (f64, f64) = (100.5, 147.5);

    #[test]
    fn own_shape_is_not_offered_when_it_is_the_whole_sheet() {
        for sheet in [SELPHY, CAL_CARD] {
            for img in [(3000, 2000), (2000, 3000)] {
                let a = available_in(&papers_of(sheet, img), img);
                assert!(a.iter().any(|x| x.0 == Size::Full), "{sheet:?}");
                assert!(!a.iter().any(|x| x.0 == Size::Original), "{sheet:?} {img:?}: {a:?}");
            }
        }
        // a different shape keeps it
        let img = (4000, 3000);
        assert!(available_in(&papers_of(SELPHY, img), img).iter().any(|x| x.0 == Size::Original));
        // Letter has no whole-sheet entry, so a 3:2 photo keeps its own shape
        let img = (3000, 2000);
        assert!(available_in(&papers_of(LETTER, img), img).iter().any(|x| x.0 == Size::Original));
    }

    #[test]
    fn square_photo_hides_the_own_shape_duplicate_of_the_square_entry() {
        let img = (2000, 2000);
        let a = available_in(&papers_of(SELPHY, img), img);
        let o = cell_mm(Size::Original, &papers_of(SELPHY, img), img);
        let q = cell_mm(Size::Square, &papers_of(SELPHY, img), img);
        let dup = (o.0 / q.0 - 1.0).abs() <= SAME_SIZE_TOL && (o.1 / q.1 - 1.0).abs() <= SAME_SIZE_TOL;
        assert!(dup, "{o:?} vs {q:?}");
        assert!(!a.iter().any(|x| x.0 == Size::Original), "a square photo's own shape is the square entry");
        assert!(a.iter().any(|x| x.0 == Size::Square));
    }

    #[test]
    fn remembered_own_shape_resolves_to_the_twin_else_stays() {
        let img = (3000, 2000);
        let p = papers_of(CAL_CARD, img);
        assert_eq!(resolve_size(Size::Original, &p, img), Some(Size::Full));
        assert_eq!(resolve_size(Size::Square, &p, img), Some(Size::Square));
        let img = (4000, 3000);
        assert_eq!(resolve_size(Size::Original, &papers_of(SELPHY, img), img), Some(Size::Original));
        assert_eq!(resolve_size(Size::Full, &papers_of(LETTER, img), img), None);
    }
}
