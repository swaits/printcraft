use crate::color::*;
use crate::cups;
use crate::imgio::{self, Image};
use crate::layout::{Layout, Rect};
use lcms2::{Flags, Intent, PixelFormat, Profile, Transform};
use std::borrow::Cow;
use std::io::Cursor;

fn adobe_icc() -> Vec<u8> {
    rgb_profile_bytes((((0.64, 0.33), (0.21, 0.71), (0.15, 0.06)), (0.3127, 0.3290)), Curve::Gamma(2.19921875)).unwrap()
}

fn identity_layout(w: usize, h: usize) -> Layout {
    Layout { page_px: (w, h), dest: (0, 0, w, h), src: Rect { x: 0.0, y: 0.0, w: w as f64, h: h as f64 }, printable: (0, 0, w, h) }
}

/// Saturated-but-reproducible test pattern, 16 bit.
fn pattern(w: usize, h: usize) -> Vec<u16> {
    let mut v = Vec::new();
    for y in 0..h {
        for x in 0..w {
            // saturated colors, many outside sRGB
            v.push((8000 + x * 49000 / (w - 1)) as u16);
            v.push((8000 + y * 49000 / (h - 1)) as u16);
            v.push((20000 + (x * 7 + y * 13) % 64 * 400) as u16);
        }
    }
    v
}

fn png_bytes(rgb: &[u16], w: usize, h: usize, icc: Option<&[u8]>) -> Vec<u8> {
    let mut info = png::Info::with_size(w as u32, h as u32);
    info.color_type = png::ColorType::Rgb;
    info.bit_depth = png::BitDepth::Sixteen;
    info.icc_profile = icc.map(|i| Cow::Owned(i.to_vec()));
    let mut out = Vec::new();
    let enc = png::Encoder::with_info(&mut out, info).unwrap();
    let mut wr = enc.write_header().unwrap();
    let bytes: Vec<u8> = rgb.iter().flat_map(|v| v.to_be_bytes()).collect();
    wr.write_image_data(&bytes).unwrap();
    wr.finish().unwrap();
    out
}

fn tiff_bytes(rgb: &[u16], w: usize, h: usize, icc: &[u8]) -> Vec<u8> {
    use tiff::encoder::{colortype, TiffEncoder};
    let mut cur = Cursor::new(Vec::new());
    let mut enc = TiffEncoder::new(&mut cur).unwrap();
    let mut img = enc.new_image::<colortype::RGB16>(w as u32, h as u32).unwrap();
    img.encoder().write_tag(tiff::tags::Tag::Unknown(34675), icc).unwrap();
    img.write_data(rgb).unwrap();
    cur.into_inner()
}

/// JPEG whose ICC profile is split over several APP2 segments.
fn jpeg_bytes(rgb: &[u16], w: usize, h: usize, icc: &[u8]) -> Vec<u8> {
    let px: Vec<u8> = rgb.iter().map(|v| (v >> 8) as u8).collect();
    let base = crate::raster::jpeg(&px, w, h).unwrap();
    let chunks: Vec<&[u8]> = icc.chunks(400).collect();
    assert!(chunks.len() >= 2, "profile must need several segments");
    let mut out = base[..2].to_vec();
    for (i, c) in chunks.iter().enumerate() {
        out.extend_from_slice(&[0xFF, 0xE2]);
        out.extend_from_slice(&((c.len() + 16) as u16).to_be_bytes());
        out.extend_from_slice(b"ICC_PROFILE\0");
        out.extend_from_slice(&[(i + 1) as u8, chunks.len() as u8]);
        out.extend_from_slice(c);
    }
    out.extend_from_slice(&base[2..]);
    out
}

fn render(img: &Image) -> Vec<u8> {
    render_page(img, &identity_layout(img.w, img.h), None, Intent::RelativeColorimetric).unwrap()
}

#[test]
fn png_tiff_jpeg_embedded_profiles_are_read() {
    let icc = adobe_icc();
    let (w, h) = (48, 32);
    let px = pattern(w, h);
    let p = imgio::decode(&png_bytes(&px, w, h, Some(&icc))).unwrap();
    assert_eq!(p.icc.as_deref(), Some(&icc[..]), "PNG iCCP");
    assert_eq!(p.rgb, px, "16-bit PNG samples preserved");
    let t = imgio::decode(&tiff_bytes(&px, w, h, &icc)).unwrap();
    assert_eq!(t.icc.as_deref(), Some(&icc[..]), "TIFF tag 34675");
    assert_eq!(t.rgb, px, "16-bit TIFF samples preserved");
    let j = imgio::decode(&jpeg_bytes(&px, w, h, &icc)).unwrap();
    assert_eq!(j.icc.as_deref(), Some(&icc[..]), "JPEG multi-segment APP2");
    assert!(imgio::decode(&png_bytes(&px, w, h, None)).unwrap().icc.is_none(), "untagged stays untagged");
}

fn crc32(data: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in data {
        c ^= b as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
        }
    }
    !c
}

/// Insert a chunk right after IHDR.
fn with_chunk(png: &[u8], kind: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let mut chunk = (body.len() as u32).to_be_bytes().to_vec();
    let mut tc = kind.to_vec();
    tc.extend_from_slice(body);
    chunk.extend_from_slice(&tc);
    chunk.extend_from_slice(&crc32(&tc).to_be_bytes());
    let mut out = png[..33].to_vec();
    out.extend(chunk);
    out.extend_from_slice(&png[33..]);
    out
}

#[test]
fn png_cicp_p3_gets_a_profile_and_iccp_wins_over_gama() {
    let base = png_bytes(&pattern(8, 8), 8, 8, None);
    let p3 = with_chunk(&base, b"cICP", &[12, 13, 0, 1]);
    let img = imgio::decode(&p3).unwrap();
    assert!(img.icc.is_some_and(|i| is_rgb(&i)), "cICP P3 -> profile");
    // gAMA alone gives a gamma profile; with iCCP present the embedded profile is used untouched
    let g = with_chunk(&base, b"gAMA", &45455u32.to_be_bytes());
    assert!(imgio::decode(&g).unwrap().icc.is_some(), "gAMA without iCCP");
    let adobe = adobe_icc();
    let both = with_chunk(&png_bytes(&pattern(8, 8), 8, 8, Some(&adobe)), b"gAMA", &45455u32.to_be_bytes());
    assert_eq!(imgio::decode(&both).unwrap().icc.as_deref(), Some(&adobe[..]));
}

#[test]
fn adobergb_tag_changes_output_and_matches_lcms_reference() {
    let icc = adobe_icc();
    let (w, h) = (64, 48);
    let px = pattern(w, h);
    let tagged = Image { w, h, rgb: px.clone(), icc: Some(icc.clone()) };
    let untagged = Image { w, h, rgb: px.clone(), icc: None };
    let a = render(&tagged);
    let b = render(&untagged);
    let maxdiff = a.iter().zip(&b).map(|(x, y)| (*x as i32 - *y as i32).abs()).max().unwrap();
    assert!(maxdiff > 10, "tagged and untagged must differ, max diff {maxdiff}");

    // reference: one direct lcms transform AdobeRGB -> sRGB, double precision
    let src = Profile::new_icc(&icc).unwrap();
    let tr: Transform<[u16; 3], [f64; 3]> =
        Transform::new_flags(&src, PixelFormat::RGB_16, &Profile::new_srgb(), PixelFormat::RGB_DBL, Intent::RelativeColorimetric, Flags::BLACKPOINT_COMPENSATION).unwrap();
    let inp: Vec<[u16; 3]> = px.chunks(3).map(|c| [c[0], c[1], c[2]]).collect();
    let mut refd = vec![[0f64; 3]; inp.len()];
    tr.transform_pixels(&inp, &mut refd);
    let mut worst = 0;
    for (i, r) in refd.iter().enumerate() {
        for c in 0..3 {
            let want = (r[c] * 255.0).round().clamp(0.0, 255.0) as i32;
            let d = (a[i * 3 + c] as i32 - want).abs();
            worst = worst.max(d);
        }
    }
    assert!(worst <= 1, "worst deviation from lcms reference: {worst} code values");
}

#[test]
fn sixteen_bit_gradient_has_no_step_over_one_after_dithering() {
    let (w, h) = (1800, 24);
    let mut rgb = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let v = ((x as f64 + y as f64 * 0.37) / (w as f64) * 65535.0).min(65535.0) as u16;
            rgb.extend_from_slice(&[v, v, v]);
        }
    }
    let out = render(&Image { w, h, rgb, icc: None });
    let mut worst = 0;
    for y in 0..h {
        for x in 0..w {
            for c in 0..3 {
                let v = out[(y * w + x) * 3 + c] as i32;
                if x + 1 < w {
                    worst = worst.max((out[(y * w + x + 1) * 3 + c] as i32 - v).abs());
                }
                if y + 1 < h {
                    worst = worst.max((out[((y + 1) * w + x) * 3 + c] as i32 - v).abs());
                }
            }
        }
    }
    assert!(worst <= 1, "largest neighbouring step {worst}");
    // and it really is dithered: a flat 16-bit value between two codes yields both codes
    let flat = Image { w: 64, h: 64, rgb: vec![(128.5 / 255.0 * 65535.0) as u16; 64 * 64 * 3], icc: None };
    let o = render(&flat);
    assert!(o.iter().any(|&v| v == o.iter().copied().min().unwrap()) && o.iter().max() != o.iter().min());
}

#[test]
fn resample_is_identity_at_scale_one_and_keeps_mean_when_downscaling() {
    let (w, h) = (20, 10);
    let data: Vec<f32> = (0..w * h * 3).map(|i| (i % 17) as f32 / 17.0).collect();
    let mut rows = |y: usize, o: &mut [f32]| o.copy_from_slice(&data[y * w * 3..(y + 1) * w * 3]);
    let same = resample(&mut rows, w, h, Rect { x: 0.0, y: 0.0, w: w as f64, h: h as f64 }, w, h);
    assert!(same.iter().zip(&data).all(|(a, b)| (a - b).abs() < 1e-5));
    let flat = vec![0.4f32; 100 * 100 * 3];
    let mut rows = |y: usize, o: &mut [f32]| o.copy_from_slice(&flat[y * 300..(y + 1) * 300]);
    let small = resample(&mut rows, 100, 100, Rect { x: 0.0, y: 0.0, w: 100.0, h: 100.0 }, 13, 7);
    assert!(small.iter().all(|v| (v - 0.4).abs() < 1e-4));
}

#[test]
fn gamut_check_switches_intent() {
    // A tiny printer "gamut": sRGB-primaries profile (so saturated AdobeRGB-ish pixels fall outside).
    let printer = rgb_profile_bytes(REC709, Curve::Srgb).unwrap();
    let inside = Proxy { w: 8, h: 8, data: vec![0.2; 8 * 8 * 3], scale: 1.0 };
    assert_eq!(plan(&inside, Some(&printer)).intent, Intent::RelativeColorimetric);
    // linear ProPhoto saturated green is far outside sRGB
    let outside = Proxy { w: 8, h: 8, data: [0.0, 0.5, 0.0].repeat(64), scale: 1.0 };
    let p = plan(&outside, Some(&printer));
    assert_eq!(p.intent, Intent::Perceptual, "{p:?}");
    assert!(plan(&outside, None).driver_color);
}

// ---------------------------------------------------------------- IPP

fn fixture_caps() -> cups::Caps {
    use ipp::parser::IppParser;
    use ipp::reader::IppReader;
    let bytes = include_bytes!("../tests/fixtures/selphy.ipp");
    let resp = IppParser::new(IppReader::new(Cursor::new(bytes.to_vec()))).parse().unwrap();
    cups::parse_caps(resp.attributes())
}

#[test]
fn media_and_borderless_come_from_recorded_ipp_attributes() {
    let c = fixture_caps();
    let m: Vec<_> = c.media.iter().map(|m| (m.name.as_str(), m.w, m.h, m.borderless)).collect();
    assert_eq!(m, vec![("na_index-4x6_4x6in", 10160, 15240, true), ("jpn_hagaki_100x148mm", 10000, 14800, true)]);
    assert_eq!(c.media[1].margins, [340; 4], "bordered variant margins kept");
    assert_eq!(cups::pick_dpi(&c), 300);
    assert_eq!(cups::pick_format(&c), Some("image/pwg-raster"));
}

fn caps_from(bytes: &[u8]) -> cups::Caps {
    use ipp::parser::IppParser;
    use ipp::reader::IppReader;
    let resp = IppParser::new(IppReader::new(Cursor::new(bytes.to_vec()))).parse().unwrap();
    cups::parse_caps(resp.attributes())
}

/// The real answer of the owner's CUPS queue (media-col-database sizes carry no names); the same `parse_caps` the Paper dropdown uses.
#[test]
fn cups_queue_paper_dropdown_names() {
    let c = caps_from(include_bytes!("../tests/fixtures/selphy-cups-queue.ipp"));
    let labels: Vec<&str> = c.media.iter().map(|m| m.label.as_str()).collect();
    assert_eq!(labels, ["Credit-card size", "3.5 × 4.7 in", "4 × 6 in"], "{:?}", c.media);
    assert!(c.media.iter().all(|m| m.name.contains("_x") || m.name.starts_with("om_") || m.name.starts_with("jpn_")), "{:?}", c.media.iter().map(|m| &m.name).collect::<Vec<_>>());
    assert!(c.media.iter().all(|m| !m.label.contains("postcard") && !m.label.contains(" mm")));
}

/// Same sizes with no names anywhere (only dimensions) still get the same words.
#[test]
fn nameless_sizes_get_names_by_dimension() {
    for (w, h, want) in [(5400, 8600, "Credit-card size"), (8900, 11900, "3.5 × 4.7 in"), (10000, 14800, "4 × 6 in"), (21000, 29700, "A4"), (21590, 27940, "Letter")] {
        assert_eq!(crate::paper::label(&format!("custom_{w}x{h}"), w, h), want);
    }
}

#[test]
fn media_names_fall_back_when_no_media_col_database() {
    assert_eq!(cups::parse_caps(&ipp::attribute::IppAttributes::new()).media.len(), 0);
}

/// Re-record the fixture: `PRINTCRAFT_RECORD_URI=http://localhost:8631/ipp/print cargo test record_fixture -- --ignored`
#[test]
#[ignore]
fn record_fixture() {
    let resp = cups::fetch_attributes(&std::env::var("PRINTCRAFT_RECORD_URI").unwrap()).unwrap();
    std::fs::write(std::env::var("PRINTCRAFT_RECORD_OUT").unwrap_or("tests/fixtures/selphy.ipp".into()), resp.to_bytes()).unwrap();
}

// ------------------------------------------------------------ end to end

struct Spawned {
    child: std::process::Child,
    dir: std::path::PathBuf,
}

impl Drop for Spawned {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn files_in(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut v = Vec::new();
    if let Ok(rd) = std::fs::read_dir(dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() { v.extend(files_in(&p)) } else { v.push(p) }
        }
    }
    v
}

/// Fake IPP Everywhere 4x6 printer (CUPS ippeveprinter) -> discovery -> caps -> Print-Job -> compare pixels.
#[test]
fn end_to_end_print_to_ippeveprinter() {
    use crate::{discover, job, layout};
    if std::process::Command::new("ippeveprinter").arg("--version").output().is_err() {
        eprintln!("E2E NOT RUN: ippeveprinter not installed");
        return;
    }
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let dir = std::env::temp_dir().join(format!("pc-e2e-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let name = format!("PrintCraft E2E {}", std::process::id());
    let conf = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/selphy.conf");
    let child = std::process::Command::new("prlimit")
        .args(["--core=1:1", "--", "ippeveprinter", "-k", "-d"])
        .arg(&dir)
        .args(["-p", &port.to_string(), "-a", conf, &name])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let _guard = Spawned { child, dir: dir.clone() };
    let direct = format!("http://127.0.0.1:{port}/ipp/print");
    let mut ready = false;
    for _ in 0..50 {
        if cups::get_caps(&direct).is_ok() {
            ready = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    assert!(ready, "ippeveprinter did not start");
    let found = discover::browse_mdns(std::time::Duration::from_secs(4));
    let via_mdns = found.iter().find(|p| p.name.contains(&name));
    eprintln!("E2E discovery: {}", if via_mdns.is_some() { "mDNS found the printer" } else { "mDNS did not find it; using direct URI" });
    let uri = via_mdns.map(|p| p.uri.clone()).unwrap_or(direct);
    eprintln!("E2E printer uri: {uri}");

    let caps = cups::get_caps(&uri).unwrap();
    let media = caps.media.iter().find(|m| m.name.starts_with("na_index-4x6")).unwrap().clone();
    assert!(media.borderless);
    let (w, h) = (300, 200);
    let img = Image { w, h, rgb: pattern(w, h), icc: Some(adobe_icc()) };
    let dpi = cups::pick_dpi(&caps);
    let lay = layout::layout(&layout::Params {
        paper_mm: (media.w as f64 / 100.0, media.h as f64 / 100.0),
        landscape: true,
        borderless: true,
        margins: Default::default(),
        dpi: dpi as f64,
        fit: layout::Fit::Fill,
        img: (w, h),
        crop: Default::default(),
    });
    assert_eq!(lay.page_px, (1800, 1200));
    let page = render_page(&img, &lay, None, Intent::RelativeColorimetric).unwrap();
    let format = cups::pick_format(&caps).unwrap();
    let doc = job::make_document(&page, 1800, 1200, true, dpi, &media, format).unwrap();
    let id = cups::print(cups::Job { printer_uri: &uri, caps: &caps, media: &media, borderless: true, copies: 1, dpi, format, data: doc, name: "e2e" }).unwrap();
    eprintln!("E2E job id {id}, format {format}");
    // The job is filed under the login name, and its real state can be read back and ends the watch.
    let mut last = None;
    let done = cups::watch_job(|| cups::job_info(&uri, id).inspect(|i| last = Some(i.clone())), |m| eprintln!("E2E job status: {m}"), std::time::Duration::from_millis(300), 100);
    let info = last.expect("job state readable");
    assert_eq!(info.user, cups::login_name(), "{info:?}");
    assert!(done, "watch ended on a finished job: {info:?}");
    assert!([7, 8, 9].contains(&info.state), "{info:?}");

    let mut got = None;
    for _ in 0..100 {
        if let Some(f) = files_in(&dir).into_iter().find(|f| std::fs::metadata(f).map(|m| m.len() > 1000).unwrap_or(false)) {
            std::thread::sleep(std::time::Duration::from_millis(200));
            got = Some(std::fs::read(f).unwrap());
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let got = got.expect("no document reached the printer spool");
    let (rw, rh, px) = crate::raster::decode_raster(&got).unwrap();
    assert_eq!((rw, rh), (1200, 1800), "printer received the device-native portrait raster");
    let expect = layout::rotate_cw(&page, 1800, 1200);
    assert!(px == expect, "received pixels differ from the pipeline output");
    eprintln!("E2E received {rw}x{rh}, {} bytes, pixels identical to the pipeline output", got.len());
}

// ------------------------------------------------------------ EXIF orientation

/// Minimal big-endian TIFF structure holding only Orientation.
fn exif_tiff(o: u16) -> Vec<u8> {
    let mut t = b"MM\0*\0\0\0\x08\0\x01".to_vec();
    t.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1]);
    t.extend_from_slice(&o.to_be_bytes());
    t.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
    t
}

/// 3x2 image whose red channel is 0..5 in raster order.
fn tagged_px() -> Vec<u16> {
    (0..6u16).flat_map(|i| [i * 10000, 0, 0]).collect()
}

fn reds(img: &Image) -> Vec<u16> {
    img.rgb.chunks(3).map(|c| c[0] / 10000).collect()
}

#[test]
fn exif_orientation_applied_to_png_jpeg_and_tiff() {
    // PNG eXIf: all eight values give the expected layout.
    let expect: [(u16, usize, usize, [u16; 6]); 8] = [
        (1, 3, 2, [0, 1, 2, 3, 4, 5]),
        (2, 3, 2, [2, 1, 0, 5, 4, 3]),
        (3, 3, 2, [5, 4, 3, 2, 1, 0]),
        (4, 3, 2, [3, 4, 5, 0, 1, 2]),
        (5, 2, 3, [0, 3, 1, 4, 2, 5]),
        (6, 2, 3, [3, 0, 4, 1, 5, 2]),
        (7, 2, 3, [5, 2, 4, 1, 3, 0]),
        (8, 2, 3, [2, 5, 1, 4, 0, 3]),
    ];
    let base = png_bytes(&tagged_px(), 3, 2, None);
    for (o, w, h, want) in expect {
        let img = imgio::decode(&with_chunk(&base, b"eXIf", &exif_tiff(o))).unwrap();
        assert_eq!((img.w, img.h, reds(&img)), (w, h, want.to_vec()), "PNG orientation {o}");
    }
    assert_eq!(reds(&imgio::decode(&base).unwrap()), vec![0, 1, 2, 3, 4, 5], "untagged stays as is");

    // JPEG APP1 (lossy, so only the shape is checked).
    let px: Vec<u8> = tagged_px().iter().map(|v| (v >> 8) as u8).collect();
    let jpg = crate::raster::jpeg(&px, 3, 2).unwrap();
    let mut seg = b"Exif\0\0".to_vec();
    seg.extend(exif_tiff(6));
    let mut tagged = jpg[..2].to_vec();
    tagged.extend_from_slice(&[0xFF, 0xE1]);
    tagged.extend_from_slice(&((seg.len() + 2) as u16).to_be_bytes());
    tagged.extend(seg);
    tagged.extend_from_slice(&jpg[2..]);
    let j = imgio::decode(&tagged).unwrap();
    assert_eq!((j.w, j.h), (2, 3), "JPEG orientation 6 turns 3x2 into 2x3");
    assert_eq!((imgio::decode(&jpg).unwrap().w, 3), (3, 3));

    // TIFF IFD0 tag.
    use tiff::encoder::{colortype, TiffEncoder};
    let mut cur = Cursor::new(Vec::new());
    let mut enc = TiffEncoder::new(&mut cur).unwrap();
    let mut im = enc.new_image::<colortype::RGB16>(3, 2).unwrap();
    im.encoder().write_tag(tiff::tags::Tag::Orientation, 6u16).unwrap();
    im.write_data(&tagged_px()).unwrap();
    let t = imgio::decode(&cur.into_inner()).unwrap();
    assert_eq!((t.w, t.h, reds(&t)), (2, 3, vec![3, 0, 4, 1, 5, 2]));
}

#[test]
fn paper_labels_are_plain_words() {
    // Replaces the pre-redesign labels (Hagaki 100 × 148 mm etc.) by the owner's plain-words names.
    let l = |n: &str, w: i32, h: i32| crate::paper::label(n, w, h);
    assert_eq!(l("na_index-4x6_4x6in", 10160, 15240), "4 × 6 in");
    assert_eq!(l("na_5x7_5x7in", 12700, 17780), "5 × 7 in");
    assert_eq!(l("na_letter_8.5x11in", 21590, 27940), "Letter");
    assert_eq!(l("iso_a4_210x297mm", 21000, 29700), "A4");
    assert_eq!(l("iso_a6_105x148mm", 10500, 14800), "A6");
    assert_eq!(l("oe_photo-l_3.5x5in", 8890, 12700), "3.5 × 5 in");
    assert_eq!(l("jpn_hagaki_100x148mm", 10000, 14800), "4 × 6 in");
    assert_eq!(l("na_foo_4.25x7.5in", 10795, 19050), "4.25 × 7.5 in");
    assert_eq!(l("iso_b7_88x125mm", 8800, 12500), "88 × 125 mm");
    assert_eq!(l("custom_10160x15240", 10160, 15240), "4 × 6 in");
    assert_eq!(l("custom_5400x8600", 5400, 8600), "Credit-card size");
    assert_eq!(l("custom_8900x11900", 8900, 11900), "3.5 × 4.7 in");
    assert_eq!(l("custom_8800x12500", 8800, 12500), "88 × 125 mm");
    // by dimension alone, within 1 mm, either orientation
    assert_eq!(l("custom_x", 14800, 10050), "4 × 6 in");
    assert_eq!(l("custom_x", 21590, 27940), "Letter");
    assert_eq!(l("custom_x", 21050, 29700), "A4");
}

// ------------------------------------------------------------ job progress words

fn ji(state: i32) -> cups::JobInfo {
    cups::JobInfo { state, ..Default::default() }
}

#[test]
fn job_states_map_to_plain_words() {
    let m = |i: &cups::JobInfo| cups::job_message(i);
    assert_eq!(m(&ji(9)), ("Printed".into(), true));
    assert_eq!(m(&ji(7)), ("Canceled".into(), true));
    assert_eq!(m(&ji(5)), ("Printing…".into(), false));
    assert_eq!(m(&cups::JobInfo { state: 8, message: "Out of ink".into(), ..Default::default() }), ("Failed: Out of ink".into(), true));
    assert_eq!(m(&ji(8)), ("Failed".into(), true));
    assert_eq!(m(&cups::JobInfo { state: 3, ahead: true, ..Default::default() }), ("Waiting: another job is ahead of this one".into(), false));
    assert!(!m(&ji(3)).1);
    let stuck = "The printer isn't responding. Check its screen, or turn it off and on.";
    assert_eq!(m(&ji(6)), (stuck.into(), false));
    assert_eq!(m(&cups::JobInfo { state: 5, reasons: vec!["printer-stopped".into()], ..Default::default() }), (stuck.into(), false));
    assert_eq!(m(&cups::JobInfo { state: 3, silent: true, ahead: true, ..Default::default() }), (stuck.into(), false));
    // nothing here ever claims "Sent"
    for s in 0..12 {
        assert!(!cups::job_message(&ji(s)).0.contains("Sent"));
    }
}

#[test]
fn watching_a_job_stops_on_completion_and_on_cancel() {
    for (end, word) in [(9, "Printed"), (7, "Canceled"), (8, "Failed")] {
        let mut seq = vec![ji(3), ji(5), ji(5), ji(end), ji(5)].into_iter();
        let mut polls = 0;
        let mut said = vec![];
        let done = cups::watch_job(|| { polls += 1; Ok(seq.next().unwrap()) }, |m| said.push(m), std::time::Duration::ZERO, 50);
        assert!(done);
        assert_eq!(polls, 4, "no polling after the end ({word})");
        assert_eq!(said.last().map(String::as_str), Some(word), "{said:?}");
        assert_eq!(said.iter().filter(|m| *m == "Printing…").count(), 1, "unchanged words are not repeated");
    }
}

#[test]
fn watching_reports_a_silent_printer_and_gives_up() {
    let mut said = vec![];
    let done = cups::watch_job(|| Err("timeout".into()), |m| said.push(m), std::time::Duration::ZERO, 5);
    assert!(!done);
    assert_eq!(said, ["The printer isn't responding. Check its screen, or turn it off and on."]);
    // one lost poll alone is not reported
    let mut seq = vec![Err("x".to_string()), Ok(ji(9))].into_iter();
    let mut said = vec![];
    assert!(cups::watch_job(|| seq.next().unwrap(), |m| said.push(m), std::time::Duration::ZERO, 5));
    assert_eq!(said, ["Printed"]);
}
