//! Proves, without printing, that a 1248 x 1872 px page sent as PWG raster through the Gutenprint CUPS filters for the
//! Canon SELPHY CP1500 reaches the printer's spool unscaled, unshifted and unmirrored. Skipped when `cupsfilter` or the
//! Gutenprint filter is not installed.

use std::process::{Command, Stdio};

const W: usize = 1248;
const H: usize = 1872;
const PPD: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/canon_selphy_cp1500_gutenprint.ppd");

/// White page, 1 px black frame on the outermost pixels, a single coloured pixel in each corner and one inside.
fn marker_page() -> Vec<u8> {
    let mut p = vec![255u8; W * H * 3];
    let mut set = |x: usize, y: usize, c: [u8; 3]| p[(y * W + x) * 3..][..3].copy_from_slice(&c);
    for x in 0..W {
        set(x, 0, [0; 3]);
        set(x, H - 1, [0; 3]);
    }
    for y in 0..H {
        set(0, y, [0; 3]);
        set(W - 1, y, [0; 3]);
    }
    for (x, y, c) in MARKERS {
        set(x, y, c);
    }
    p
}

const MARKERS: [(usize, usize, [u8; 3]); 5] = [(0, 0, [255, 0, 0]), (W - 1, 0, [0, 255, 0]), (0, H - 1, [0, 0, 255]), (W - 1, H - 1, [255, 0, 255]), (300, 500, [255, 255, 0])];

fn have_filter() -> bool {
    let cupsfilter = Command::new("cupsfilter").arg("--help").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok();
    cupsfilter && ["/usr/lib/cups/filter", "/usr/libexec/cups/filter"].iter().any(|d| std::path::Path::new(d).join("rastertogutenprint.5.3").exists())
}

/// Spool bytes `cupsfilter` makes for this document.
fn spool(doc: &[u8], ext: &str, opts: &[&str]) -> Vec<u8> {
    spool_with(PPD, doc, ext, opts)
}

fn spool_with(ppd: &str, doc: &[u8], ext: &str, opts: &[&str]) -> Vec<u8> {
    // one folder per call: tests run in parallel threads of one process
    static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("pc-gp-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = dir.join(format!("page.{ext}"));
    std::fs::write(&f, doc).unwrap();
    let mut c = Command::new("cupsfilter");
    c.args(["-p", ppd, "-m", "printer/foo", "-e"]);
    for o in opts {
        c.args(["-o", o]);
    }
    let out = c.arg(&f).stderr(Stdio::piped()).output().unwrap();
    if std::env::var_os("PRINTCRAFT_KEEP_SPOOL").is_some() {
        std::fs::write(dir.join("out.spool"), &out.stdout).unwrap();
        std::fs::write(dir.join("err.txt"), &out.stderr).unwrap();
    } else {
        let _ = std::fs::remove_dir_all(&dir);
    }
    assert!(out.status.success(), "cupsfilter failed: {}", String::from_utf8_lossy(&out.stderr).lines().rev().take(5).collect::<Vec<_>>().join("\n"));
    out.stdout
}

#[test]
fn pwg_page_reaches_the_spool_one_to_one() {
    if !have_filter() {
        eprintln!("skipped: cupsfilter or the Gutenprint filter is not installed");
        return;
    }
    let doc = printcraft::raster::pwg_raster(&marker_page(), W, H, 300, (300, 449), "Postcard", "photographic");
    let s = spool(&doc, "pwg", &["PageSize=Postcard", "StpBorderless=True", "print-scaling=none"]);
    // 32-byte header, then three planes of W x H bytes
    assert_eq!(s.len(), 32 + 3 * W * H, "spool size");
    assert_eq!(u32::from_le_bytes(s[24..28].try_into().unwrap()) as usize, W, "header width");
    assert_eq!(u32::from_le_bytes(s[28..32].try_into().unwrap()) as usize, H, "header height");
    let plane = |p: usize, x: usize, y: usize| s[32 + p * W * H + y * W + x];
    // CMY: ink is the inverse of the RGB value; find which plane is which from the red marker
    let at = |x: usize, y: usize| [plane(0, x, y), plane(1, x, y), plane(2, x, y)];
    eprintln!("planes at markers: {:?}", MARKERS.map(|(x, y, c)| ((x, y), c, at(x, y))));
    for (x, y, c) in MARKERS {
        let got = at(x, y);
        let mut want = c.map(|v| 255 - v);
        let mut g = got;
        want.sort();
        g.sort();
        assert_eq!(g, want, "marker at ({x},{y}) {c:?} planes {got:?}");
    }
    // the frame lies on the outermost pixels of the planes, and nothing is inked one pixel inside it
    for p in 0..3 {
        assert_eq!((plane(p, W / 2, 0), plane(p, W / 2, H - 1), plane(p, 0, H / 2), plane(p, W - 1, H / 2)), (255, 255, 255, 255), "frame, plane {p}");
        assert_eq!((plane(p, W / 2, 1), plane(p, W / 2, H - 2), plane(p, 1, H / 2), plane(p, W - 2, H / 2)), (0, 0, 0, 0), "inside the frame, plane {p}");
    }
    // exactly the pixels we drew: the frame (corner markers sit on it) plus the interior marker
    let inked = (0..W * H).filter(|i| (0..3).any(|p| s[32 + p * W * H + i] != 0)).count();
    assert_eq!(inked, 2 * W + 2 * (H - 2) + 1, "no other pixel is touched: the frame, plus the one marker that sits inside it");
}

/// The options PrintCraft sends for the real SELPHY queue, as `cupsfilter -o` strings.
fn job_options() -> Vec<String> {
    let ppd = String::from_utf8_lossy(&std::fs::read(PPD).unwrap()).into_owned();
    let caps = printcraft::canvas::caps_from_ppd(&ppd).unwrap();
    let media = &caps.media[0];
    let job = printcraft::cups::Job { printer_uri: "http://localhost:631/printers/Canon_SELPHY_CP1500", caps: &caps, media, borderless: true, copies: 1, dpi: 300, format: "image/pwg-raster", data: vec![], name: "t" };
    let attrs = printcraft::cups::job_attributes(&job).unwrap();
    attrs.iter().filter(|a| a.name().starts_with("Stp") || a.name().as_str() == "ColorModel").map(|a| format!("{}={}", a.name(), a.value())).collect()
}

/// With the options PrintCraft sends, the driver's output is the page's pixels inverted (planes = 255 - RGB): it adds no curve of its own.
#[test]
fn driver_passes_pixels_through_with_the_options_printcraft_sends() {
    passes_through(PPD);
}

/// A queue whose default color model is grayscale still gets all three channels, untouched.
#[test]
fn grayscale_default_queue_still_gets_full_color() {
    let ppd = String::from_utf8_lossy(&std::fs::read(PPD).unwrap()).into_owned();
    assert!(ppd.contains("*DefaultColorModel: RGB"));
    let dir = std::env::temp_dir().join(format!("pc-gp-gray-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let gray = dir.join("gray.ppd");
    std::fs::write(&gray, ppd.replace("*DefaultColorModel: RGB", "*DefaultColorModel: Gray")).unwrap();
    passes_through(gray.to_str().unwrap());
    let _ = std::fs::remove_dir_all(&dir);
}

fn passes_through(ppd: &str) {
    if !have_filter() {
        eprintln!("skipped: cupsfilter or the Gutenprint filter is not installed");
        return;
    }
    let opts = job_options();
    for want in ["StpBorderless=True", "StpColorCorrection=Raw", "StpLegacyDyesubGamma=False", "ColorModel=RGB"] {
        assert!(opts.iter().any(|o| o == want), "{opts:?} lacks {want}");
    }
    let mut page = vec![0u8; W * H * 3];
    for y in 0..H {
        for x in 0..W {
            page[(y * W + x) * 3..][..3].copy_from_slice(&[(x * 255 / (W - 1)) as u8, (y * 255 / (H - 1)) as u8, ((x / 5 + y / 7) % 256) as u8]);
        }
    }
    let doc = printcraft::raster::pwg_raster(&page, W, H, 300, (300, 449), "Postcard", "photographic");
    let mut all: Vec<&str> = opts.iter().map(String::as_str).collect();
    all.extend(["PageSize=Postcard", "print-scaling=none"]);
    let s = spool_with(ppd, &doc, "pwg", &all);
    assert_eq!(s.len(), 32 + 3 * W * H, "three full planes");
    let mut worst = 0i32;
    for i in 0..W * H {
        for c in 0..3 {
            worst = worst.max((s[32 + c * W * H + i] as i32 - (255 - page[i * 3 + c] as i32)).abs());
        }
    }
    assert_eq!(worst, 0, "largest difference between the driver's planes and 255 - RGB, with options {all:?}");
}
