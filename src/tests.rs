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
    let mut base = Vec::new();
    jpeg_encoder::Encoder::new(&mut base, 98).encode(&px, w as u16, h as u16, jpeg_encoder::ColorType::Rgb).unwrap();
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
    let tagged = Image { w, h, rgb: px.clone(), icc: Some(icc.clone()), note: None };
    let untagged = Image { w, h, rgb: px.clone(), icc: None, note: None };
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
    let out = render(&Image { w, h, rgb, icc: None, note: None });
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
    let flat = Image { w: 64, h: 64, rgb: vec![(128.5 / 255.0 * 65535.0) as u16; 64 * 64 * 3], icc: None, note: None };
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
fn gamut_check_reports_clipping() {
    // A tiny printer "gamut": sRGB-primaries profile (so saturated AdobeRGB-ish pixels fall outside).
    let printer = rgb_profile_bytes(REC709, Curve::Srgb).unwrap();
    let inside = Proxy { w: 8, h: 8, data: vec![0.2; 8 * 8 * 3], scale: 1.0, sample: vec![] };
    assert_eq!(clipped_share(&inside, &printer).unwrap(), 0.0);
    // linear ProPhoto saturated green is far outside sRGB
    let outside = Proxy { w: 8, h: 8, data: [0.0, 0.5, 0.0].repeat(64), scale: 1.0, sample: vec![] };
    assert_eq!(clipped_share(&outside, &printer).unwrap(), 1.0);
    assert!(clipped_share(&outside, b"invalid").is_err());
}

// ---------------------------------------------------------------- printer profile: intent and soft proof

const CP1200: &[u8] = include_bytes!("../tests/fixtures/Canon_Selphy_CP1200_srgb.icc");
const PROPHOTO_FOR_TEST: Primaries = (((0.7347, 0.2653), (0.1596, 0.8404), (0.0366, 0.0001)), (0.3457, 0.3585));

/// Linear working-space pixels of 8-bit values in the given RGB space.
fn proxy_of(rgb8: &[[u8; 3]], space: Primaries, curve: Curve) -> Proxy {
    let ctx = lcms2::ThreadContext::new();
    let icc = rgb_profile_bytes(space, curve).unwrap();
    let src = Profile::new_icc_context(&ctx, &icc).unwrap();
    let work = rgb_profile_bytes(PROPHOTO_FOR_TEST, Curve::Linear).unwrap();
    let work = Profile::new_icc_context(&ctx, &work).unwrap();
    let tr: Transform<[u8; 3], [f32; 3], _> = Transform::new_flags_context(ctx.clone(), &src, PixelFormat::RGB_8, &work, PixelFormat::RGB_FLT, Intent::RelativeColorimetric, Flags::default()).unwrap();
    let mut out = vec![[0f32; 3]; rgb8.len()];
    tr.transform_pixels(rgb8, &mut out);
    Proxy { w: rgb8.len(), h: 1, data: out.into_iter().flatten().collect(), scale: 1.0, sample: vec![] }
}

/// A dark, mostly olive photo like the owner's DSC09605: a quarter of the pixels are darker than the printer's own
/// black, the rest are dark to middle tones with modest color. Deterministic.
fn dark_photo() -> Vec<[u8; 3]> {
    (0..4000u32)
        .map(|i| {
            let t = (i.wrapping_mul(2654435761) >> 8) % 1000;
            let f = t as f64 / 1000.0;
            if i % 4 == 0 {
                [(f * 22.0) as u8, (f * 24.0) as u8, (f * 14.0) as u8] // shadows, darker than the printer's black
            } else {
                [(25.0 + f * 110.0) as u8, (30.0 + f * 120.0) as u8, (12.0 + f * 60.0) as u8]
            }
        })
        .collect()
}

#[test]
fn dark_photo_is_not_called_out_of_gamut_for_being_dark() {
    assert!(clipped_share(&proxy_of(&dark_photo(), REC709, Curve::Srgb), CP1200).unwrap() <= 0.05);
}

#[test]
fn saturated_primaries_are_reported() {
    // fully saturated Display-P3 primaries and secondaries
    let sat: Vec<[u8; 3]> = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0], [0, 255, 255], [255, 0, 255]].repeat(100);
    assert!(clipped_share(&proxy_of(&sat, P3, Curve::Srgb), CP1200).unwrap() > 0.05);
}

fn srgb_lab(rgb: &[u8]) -> Vec<lcms2::CIELab> {
    let ctx = lcms2::ThreadContext::new();
    let lab = Profile::new_lab4_context(&ctx, &lcms2::CIExyY { x: 0.3457, y: 0.3585, Y: 1.0 }).unwrap();
    let tr: Transform<[u8; 3], [f64; 3], _> = Transform::new_flags_context(ctx.clone(), &Profile::new_srgb_context(&ctx), PixelFormat::RGB_8, &lab, PixelFormat::Lab_DBL, Intent::RelativeColorimetric, Flags::default()).unwrap();
    let px: Vec<[u8; 3]> = rgb.chunks_exact(3).map(|c| [c[0], c[1], c[2]]).collect();
    let mut out = vec![[0f64; 3]; px.len()];
    tr.transform_pixels(&px, &mut out);
    out.into_iter().map(|v| lcms2::CIELab { L: v[0], a: v[1], b: v[2] }).collect()
}

#[test]
fn soft_proof_shows_the_printers_black_and_real_color_changes() {
    use lcms2::CIELabExt;
    let mut px = dark_photo();
    px.extend([[0, 0, 0], [255, 255, 255]]);
    let proxy = proxy_of(&px, REC709, Curve::Srgb);
    let rgb = |d: &Display| d.rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect::<Vec<u8>>();
    let plain = srgb_lab(&rgb(&render_display(&proxy, None, None).unwrap()));
    let proofed = srgb_lab(&rgb(&render_display(&proxy, None, Some((CP1200, Intent::Perceptual))).unwrap()));
    let mean = plain.iter().zip(&proofed).map(|(a, b)| a.cie2000_delta_e(b, 1.0, 1.0, 1.0)).sum::<f64>() / plain.len() as f64;
    assert!(mean > 3.0, "mean DeltaE2000 proof vs plain {mean}");
    let (black, white) = (proofed[proofed.len() - 2], proofed[proofed.len() - 1]);
    assert!(black.L >= 12.0, "proofed black L* {}", black.L);
    assert!(white.L > 97.0, "paper white shows as screen white, L* {}", white.L);
}

/// The owner's X-Rite profile is not redistributable, so it is read from his profile folder and the test is skipped without it.
#[test]
fn xrite_profile_with_its_tinted_black_still_gets_relative_colorimetric() {
    let Some(icc) = std::env::var_os("HOME").and_then(|h| std::fs::read(std::path::Path::new(&h).join(".local/share/printcraft/profiles/ICC-Profile165-CP1500.icc")).ok()) else {
        eprintln!("skipped: ICC-Profile165-CP1500.icc is not installed");
        return;
    };
    assert!(clipped_share(&proxy_of(&dark_photo(), REC709, Curve::Srgb), &icc).unwrap() <= 0.05);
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
        // Ask first, so the server unregisters from DNS-SD/Avahi cleanly;
        // a SIGKILL leaves that registration to time out and the next
        // server's startup then races the stale entry.
        let _ = std::process::Command::new("kill").args(["-TERM", &self.child.id().to_string()]).status();
        for _ in 0..20 {
            if self.child.try_wait().is_ok_and(|s| s.is_some()) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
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
    e2e("pwg");
}

#[test]
fn end_to_end_jpeg_to_ippeveprinter() {
    e2e("jpeg");
}

fn e2e(short: &str) {
    use crate::{discover, job, layout};
    // The two e2e tests (and any concurrent test process) share the machine's
    // ports, mDNS and CPU: run them one at a time so a port picked here cannot
    // be taken by the sibling test before ippeveprinter binds it, and so the
    // two servers do not starve each other at startup.
    static E2E_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _serial = E2E_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    if std::process::Command::new("ippeveprinter").arg("--version").output().is_err() {
        eprintln!("E2E NOT RUN: ippeveprinter not installed");
        return;
    }
    let conf = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/selphy.conf");
    // ippeveprinter cannot run without DNS-SD (CUPS 2.4.20: `-r` is a subtype
    // list, and with no D-Bus it exits "Unable to initialize DNS-SD"), and it
    // intermittently aborts inside Avahi's D-Bus glue (request_dispatch
    // assertion, SIGABRT) before answering. So start a fresh server (new port,
    // dir and name) when one exits before it is ready, up to 5 times. Each
    // attempt waits on a wall-clock deadline, not a poll count.
    let (mut guard, dir, name, direct) = 'attempt: {
        let mut last_log = String::new();
        for _ in 0..5 {
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            let uniq = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let dir = std::env::temp_dir().join(format!("pc-e2e-{short}-{}-{uniq}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let name = format!("PrintCraft E2E {short} {} {uniq}", std::process::id());
            let log_path = dir.join("ippeveprinter.log");
            let child = std::process::Command::new("prlimit")
                .args(["--core=1:1", "--", "ippeveprinter", "-k", "-d"])
                .arg(&dir)
                .args(["-p", &port.to_string(), "-a", conf, &name])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::from(std::fs::File::create(&log_path).unwrap()))
                .spawn()
                .unwrap();
            let mut guard = Spawned { child, dir: dir.clone() };
            let direct = format!("http://127.0.0.1:{port}/ipp/print");
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
            while std::time::Instant::now() < deadline {
                if cups::get_caps(&direct).is_ok() {
                    break 'attempt (guard, dir, name, direct);
                }
                if guard.child.try_wait().unwrap().is_some() {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            last_log = std::fs::read_to_string(&log_path).unwrap_or_default();
        }
        panic!("ippeveprinter did not become ready in 5 attempts: {last_log}");
    };
    let _guard = &mut guard;
    let found = discover::browse_mdns(std::time::Duration::from_secs(4));
    let via_mdns = found.iter().find(|p| p.name.contains(&name));
    eprintln!("E2E discovery: {}", if via_mdns.is_some() { "mDNS found the printer" } else { "mDNS did not find it; using direct URI" });
    let uri = via_mdns.map(|p| p.uri.clone()).unwrap_or(direct);
    eprintln!("E2E printer uri: {uri}");

    let caps = cups::get_caps(&uri).unwrap();
    let media = caps.media.iter().find(|m| m.name.starts_with("na_index-4x6")).unwrap().clone();
    assert!(media.borderless);
    let (w, h) = (300, 200);
    let img = Image { w, h, rgb: pattern(w, h), icc: Some(adobe_icc()), note: None };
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
    let format = cups::pick_format_with(&caps, Some(short)).unwrap();
    assert_eq!(Some(format), cups::format_of(short));
    let doc = job::make_document(&page, 1800, 1200, true, dpi, &media, format).unwrap();
    let id = cups::print_with(cups::Job { printer_uri: &uri, caps: &caps, media: &media, borderless: true, copies: 1, dpi, format, data: doc, name: "e2e" }, None).unwrap();
    eprintln!("E2E job id {id}, format {format}");
    // The job is filed under the login name, and its real state can be read back and ends the watch.
    let mut last = None;
    let done = cups::watch_job(|| cups::job_info(&uri, id).inspect(|i| last = Some(i.clone())), |m| eprintln!("E2E job status: {m}"), std::time::Duration::from_millis(300), 100);
    let info = last.expect("job state readable");
    assert_eq!(info.user, cups::login_name(), "{info:?}");
    assert!(done, "watch ended on a finished job: {info:?}");
    assert!([7, 8, 9].contains(&info.state), "{info:?}");

    let mut got = None;
    let spool_deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while std::time::Instant::now() < spool_deadline {
        if let Some(f) = files_in(&dir).into_iter().find(|f| f.extension().is_none_or(|e| e != "log") && std::fs::metadata(f).map(|m| m.len() > 1000).unwrap_or(false)) {
            std::thread::sleep(std::time::Duration::from_millis(200));
            got = Some(std::fs::read(f).unwrap());
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let got = got.expect("no document reached the printer spool");
    let expect = layout::rotate_cw(&page, 1800, 1200);
    let (rw, rh, px) = if short == "jpeg" {
        let info = crate::raster::jpeg_info(&got).unwrap();
        assert_eq!((info.w, info.h, info.density), (1200, 1800, Some((300, 300, 1))));
        let mut d = jpeg_decoder::Decoder::new(&got[..]);
        let px = d.decode().unwrap();
        let md = d.info().unwrap();
        let err = px.iter().zip(&expect).map(|(a, b)| (*a as i32 - *b as i32).unsigned_abs() as u64).sum::<u64>() as f64 / px.len() as f64;
        assert!(err < 3.0, "mean JPEG error {err}");
        (md.width as usize, md.height as usize, expect.clone())
    } else {
        crate::raster::decode_raster(&got).unwrap()
    };
    assert_eq!((rw, rh), (1200, 1800), "printer received the device-native portrait page");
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
    let jpg = crate::raster::jpeg(&px, 3, 2, 300).unwrap();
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
    assert_eq!(m(&ji(4)), ("Waiting: this job is on hold".into(), false));
    assert_eq!(m(&ji(3)), ("Waiting for the printer…".into(), false));
    assert_eq!(
        m(&cups::JobInfo { state: 3, ahead: Some(cups::AheadJob { id: 12, state: 3, reasons: vec![] }), ..Default::default() }),
        ("Waiting: job 12 is ahead of this one".into(), false)
    );
    assert_eq!(
        m(&cups::JobInfo { state: 3, ahead: Some(cups::AheadJob { id: 12, state: 4, reasons: vec![] }), ..Default::default() }),
        ("Waiting: job 12 is paused/stuck ahead of this one".into(), false)
    );
    let stopped = "The printer stopped — check its screen (paper, ink, or a jam)";
    assert_eq!(m(&ji(6)), (stopped.into(), false));
    assert_eq!(m(&cups::JobInfo { state: 5, reasons: vec!["printer-stopped".into()], ..Default::default() }), (stopped.into(), false));
    assert_eq!(
        m(&cups::JobInfo { state: 3, printer_state: 5, printer_reasons: vec!["paused".into()], ..Default::default() }),
        ("Printer queue is paused".into(), false)
    );
    assert_eq!(
        m(&cups::JobInfo { state: 3, printer_state: 5, printer_reasons: vec!["paused".into(), "media-empty".into()], printer_message: "No paper".into(), ..Default::default() }),
        ("Printer stopped: No paper".into(), false)
    );
    let conn = "The printer isn't responding. Check its screen, or turn it off and on.";
    assert_eq!(m(&cups::JobInfo { state: 3, silent: true, ahead: Some(cups::AheadJob { id: 12, state: 3, reasons: vec![] }), ..Default::default() }), (conn.into(), false));
    for r in ["connecting-to-device", "connecting-to-printer", "timed-out", "unreachable", "offline-report"] {
        assert_eq!(m(&cups::JobInfo { state: 3, reasons: vec![r.into()], ..Default::default() }), (conn.into(), false), "{r}");
        assert_eq!(m(&cups::JobInfo { state: 3, printer_reasons: vec![r.into()], ..Default::default() }), (conn.into(), false), "printer {r}");
    }
    // nothing here ever claims "Sent"
    for s in 0..12 {
        assert!(!cups::job_message(&ji(s)).0.contains("Sent"));
    }
}

#[test]
fn job_state_x_printer_state_x_ahead_job_matrix() {
    let job_states = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11];
    let job_reason_sets: [&[&str]; 3] = [&["none"], &["printer-stopped"], &["connecting-to-device"]];
    let printer_states = [0u32, 3, 4, 5, 6, 99];
    let printer_reason_sets: [&[&str]; 14] = [
        &[],
        &["none"],
        &["paused"],
        &["media-empty"],
        &["marker-supply-empty"],
        &["media-jam"],
        &["door-open"],
        &["cover-open"],
        &["offline"],
        &["error"],
        &["connecting-to-device"],
        &["timed-out"],
        &["unreachable"],
        &["media-low-warning"],
    ];
    let printer_messages = ["", "Paper Feed (No Paper?) (02)"];
    let ahead_options: [Option<cups::AheadJob>; 5] = [
        None,
        Some(cups::AheadJob { id: 43, state: 3, reasons: vec![] }),
        Some(cups::AheadJob { id: 43, state: 4, reasons: vec![] }),
        Some(cups::AheadJob { id: 43, state: 5, reasons: vec![] }),
        Some(cups::AheadJob { id: 43, state: 6, reasons: vec!["printer-stopped".into()] }),
    ];
    let silents = [false, true];
    let mut combos = 0usize;

    for &js in &job_states {
        for &jrs in &job_reason_sets {
            for &ps in &printer_states {
                for &prs in &printer_reason_sets {
                    for &pmsg in &printer_messages {
                        for ahead in &ahead_options {
                            for &silent in &silents {
                                combos += 1;
                                let info = cups::JobInfo {
                                    state: js,
                                    reasons: jrs.iter().map(|s| (*s).into()).collect(),
                                    message: if js == 8 { "aborted".into() } else { String::new() },
                                    ahead: ahead.clone(),
                                    silent,
                                    user: "alice".into(),
                                    printer_state: ps,
                                    printer_reasons: prs.iter().map(|s| (*s).into()).collect(),
                                    printer_message: pmsg.into(),
                                };
                                let (msg, done) = cups::job_message(&info);
                                assert!(!msg.is_empty(), "empty message for {info:?}");
                                assert!(!msg.contains("Sent"), "must never say Sent: {msg}");
                                if js == 9 {
                                    assert_eq!((msg.as_str(), done), ("Printed", true));
                                } else {
                                    assert!(!msg.contains("Printed"), "false-positive Printed for {info:?}: {msg}");
                                    assert_eq!(done, js == 7 || js == 8, "done mismatch for {info:?}: {msg}");
                                }
                                let is_conn = jrs.contains(&"connecting-to-device")
                                    || prs.iter().any(|r| matches!(*r, "connecting-to-device" | "timed-out" | "unreachable"));
                                let has_blocker = js == 6
                                    || jrs.contains(&"printer-stopped")
                                    || ps == 5
                                    || prs.iter().any(|r| {
                                        matches!(
                                            *r,
                                            "paused" | "media-empty" | "marker-supply-empty" | "media-jam" | "door-open" | "cover-open" | "offline" | "error"
                                        )
                                    });
                                if silent || js != 3 || has_blocker || is_conn {
                                    assert!(!msg.contains("ahead"), "false-positive ahead for {info:?}: {msg}");
                                } else if let Some(a) = ahead {
                                    assert!(msg.contains("ahead") && msg.contains(&a.id.to_string()), "expected ahead job {} in {msg}", a.id);
                                }
                                if !matches!(js, 7..=9) && !silent && has_blocker && !pmsg.is_empty() {
                                    assert!(msg.contains(pmsg), "expected printer_message '{pmsg}' in '{msg}' for {info:?}");
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    assert_eq!(combos, 12 * 3 * 6 * 14 * 2 * 5 * 2);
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

// ------------------------------------------------------------ quiet printing, job audit, JPEG

fn push_ipp_attr(buf: &mut Vec<u8>, tag: u8, name: &str, vals: &[&[u8]]) {
    for (idx, val) in vals.iter().enumerate() {
        buf.push(tag);
        if idx == 0 {
            buf.extend_from_slice(&(name.len() as u16).to_be_bytes());
            buf.extend_from_slice(name.as_bytes());
        } else {
            buf.extend_from_slice(&0u16.to_be_bytes());
        }
        buf.extend_from_slice(&(val.len() as u16).to_be_bytes());
        buf.extend_from_slice(val);
    }
}

#[derive(Clone)]
struct FakeJob {
    id: i32,
    state: i32,
    reasons: Vec<String>,
    user: String,
}

#[derive(Clone)]
struct FakePrinter {
    printer_state: i32,
    printer_reasons: Vec<String>,
    printer_message: String,
    printer_attr_error: bool,
    jobs: Vec<FakeJob>,
}

impl Default for FakePrinter {
    fn default() -> Self {
        Self { printer_state: 3, printer_reasons: vec!["none".into()], printer_message: String::new(), printer_attr_error: false, jobs: Vec::new() }
    }
}

fn parse_req_job_id(body: &[u8]) -> Option<i32> {
    let mut i = 8usize;
    while i < body.len() {
        let tag = body[i];
        i += 1;
        if tag == 3 {
            break;
        }
        if tag <= 0x0f {
            continue;
        }
        if i + 2 > body.len() {
            break;
        }
        let nlen = u16::from_be_bytes([body[i], body[i + 1]]) as usize;
        i += 2;
        if i + nlen + 2 > body.len() {
            break;
        }
        let name = &body[i..i + nlen];
        i += nlen;
        let vlen = u16::from_be_bytes([body[i], body[i + 1]]) as usize;
        i += 2;
        if i + vlen > body.len() {
            break;
        }
        let val = &body[i..i + vlen];
        i += vlen;
        if name == b"job-id" && val.len() == 4 {
            return Some(i32::from_be_bytes(val.try_into().unwrap()));
        }
    }
    None
}

fn ipp_reply_with(op: u16, reqid: [u8; 4], body: &[u8], st: &FakePrinter) -> Vec<u8> {
    let mut status = [0u8, 0u8];
    let mut attrs = Vec::new();
    match op {
        2 => {
            attrs.push(2);
            push_ipp_attr(&mut attrs, 0x21, "job-id", &[&7i32.to_be_bytes()]);
        }
        9 => {
            let want = parse_req_job_id(body);
            if let Some(j) = st.jobs.iter().find(|j| want.is_none_or(|id| j.id == id)) {
                attrs.push(2);
                push_ipp_attr(&mut attrs, 0x21, "job-id", &[&j.id.to_be_bytes()]);
                push_ipp_attr(&mut attrs, 0x23, "job-state", &[&j.state.to_be_bytes()]);
                let rs: Vec<&[u8]> = j.reasons.iter().map(|s| s.as_bytes()).collect();
                if !rs.is_empty() {
                    push_ipp_attr(&mut attrs, 0x44, "job-state-reasons", &rs);
                }
                if !j.user.is_empty() {
                    push_ipp_attr(&mut attrs, 0x42, "job-originating-user-name", &[j.user.as_bytes()]);
                }
            } else {
                status = [0x04, 0x06]; // client-error-not-found
            }
        }
        10 => {
            for j in &st.jobs {
                if j.state >= 7 {
                    continue;
                }
                attrs.push(2);
                push_ipp_attr(&mut attrs, 0x21, "job-id", &[&j.id.to_be_bytes()]);
                push_ipp_attr(&mut attrs, 0x23, "job-state", &[&j.state.to_be_bytes()]);
                let rs: Vec<&[u8]> = j.reasons.iter().map(|s| s.as_bytes()).collect();
                if !rs.is_empty() {
                    push_ipp_attr(&mut attrs, 0x44, "job-state-reasons", &rs);
                }
            }
        }
        _ => {
            if st.printer_attr_error {
                status = [0x05, 0x00]; // server-error-internal-error
            } else {
                attrs.push(4);
                push_ipp_attr(&mut attrs, 0x23, "printer-state", &[&st.printer_state.to_be_bytes()]);
                let rs: Vec<&[u8]> = st.printer_reasons.iter().map(|s| s.as_bytes()).collect();
                if !rs.is_empty() {
                    push_ipp_attr(&mut attrs, 0x44, "printer-state-reasons", &rs);
                }
                if !st.printer_message.is_empty() {
                    push_ipp_attr(&mut attrs, 0x41, "printer-state-message", &[st.printer_message.as_bytes()]);
                }
            }
        }
    }
    let mut r = vec![1, 1, status[0], status[1]];
    r.extend_from_slice(&reqid);
    r.push(1);
    push_ipp_attr(&mut r, 0x47, "attributes-charset", &[b"utf-8"]);
    push_ipp_attr(&mut r, 0x48, "attributes-natural-language", &[b"en"]);
    r.extend_from_slice(&attrs);
    r.push(3);
    r
}

/// Fake printer: answers every IPP request, records (when, operation) of each.
type ReqLog = std::sync::Arc<std::sync::Mutex<Vec<(std::time::Instant, u16)>>>;

fn fake_printer() -> (u16, ReqLog) {
    let (port, log, _) = fake_printer_with(FakePrinter::default());
    (port, log)
}

fn fake_printer_with(initial: FakePrinter) -> (u16, ReqLog, std::sync::Arc<std::sync::Mutex<FakePrinter>>) {
    use std::io::{BufRead, BufReader, Read, Write};
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let log = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let state = std::sync::Arc::new(std::sync::Mutex::new(initial));
    let (lg, st) = (log.clone(), state.clone());
    std::thread::spawn(move || {
        for conn in l.incoming().flatten() {
            let (lg, st) = (lg.clone(), st.clone());
            std::thread::spawn(move || {
                let mut rd = BufReader::new(conn.try_clone().unwrap());
                let mut conn = conn;
                loop {
                    let (mut len, mut chunked, mut line) = (0usize, false, String::new());
                    let mut first = true;
                    loop {
                        line.clear();
                        if rd.read_line(&mut line).unwrap_or(0) == 0 {
                            return;
                        }
                        if first {
                            first = false;
                            continue;
                        }
                        let l = line.to_lowercase();
                        if let Some(v) = l.strip_prefix("content-length:") {
                            len = v.trim().parse().unwrap_or(0);
                        }
                        chunked |= l.starts_with("transfer-encoding:") && l.contains("chunked");
                        if line == "\r\n" {
                            break;
                        }
                    }
                    let mut body = Vec::new();
                    if chunked {
                        loop {
                            line.clear();
                            rd.read_line(&mut line).unwrap();
                            let n = usize::from_str_radix(line.trim(), 16).unwrap_or(0);
                            let mut c = vec![0; n + 2];
                            rd.read_exact(&mut c).unwrap();
                            body.extend_from_slice(&c[..n]);
                            if n == 0 {
                                break;
                            }
                        }
                    } else {
                        body = vec![0; len];
                        rd.read_exact(&mut body).unwrap();
                    }
                    let op = u16::from_be_bytes([body[2], body[3]]);
                    lg.lock().unwrap().push((std::time::Instant::now(), op));
                    let snap = st.lock().unwrap().clone();
                    let r = ipp_reply_with(op, body[4..8].try_into().unwrap(), &body, &snap);
                    let _ = write!(conn, "HTTP/1.1 200 OK\r\nContent-Type: application/ipp\r\nContent-Length: {}\r\n\r\n", r.len());
                    let _ = conn.write_all(&r);
                }
            });
        }
    });
    (port, log, state)
}

#[test]
fn selphy_stopped_printer_with_ahead_zombie_job_reports_printer_error() {
    let fp = FakePrinter {
        printer_state: 5,
        printer_reasons: vec!["paused".into(), "media-empty".into()],
        printer_message: "Printer error: Paper Feed (No Paper?) (02)".into(),
        jobs: vec![
            FakeJob { id: 43, state: 3, reasons: vec!["printer-stopped".into()], user: "alice".into() },
            FakeJob { id: 47, state: 3, reasons: vec!["none".into()], user: "alice".into() },
        ],
        ..Default::default()
    };
    let (port, _log, state) = fake_printer_with(fp);
    // Use port 631-style non-quiet URL or test job_info directly (127.0.0.1 is only quiet if quiet::start was called)
    let uri = format!("http://127.0.0.1:{port}/ipp/print");
    let info = cups::job_info(&uri, 47).unwrap();
    let (msg, done) = cups::job_message(&info);
    assert!(!done);
    assert!(!msg.contains("ahead"), "must not blame another job ahead when printer is stopped: {msg}");
    assert!(msg.contains("Paper Feed (No Paper?) (02)"), "must surface printer-state-message: {msg}");

    // Queue paused without error message or media error
    {
        let mut s = state.lock().unwrap();
        s.printer_reasons = vec!["paused".into()];
        s.printer_message.clear();
    }
    let (msg, done) = cups::job_message(&cups::job_info(&uri, 47).unwrap());
    assert!(!done);
    assert!(!msg.contains("ahead"), "{msg}");
    assert!(msg.to_lowercase().contains("paused"), "{msg}");

    // Printer stopped with media-empty and no message
    {
        let mut s = state.lock().unwrap();
        s.printer_reasons = vec!["media-empty".into()];
        s.printer_message.clear();
    }
    let (msg, done) = cups::job_message(&cups::job_info(&uri, 47).unwrap());
    assert!(!done);
    assert!(!msg.contains("ahead"), "{msg}");
    assert!(msg.to_lowercase().contains("stopped"), "{msg}");

    // Printer idle, ahead job 43 is held (4)
    {
        let mut s = state.lock().unwrap();
        s.printer_state = 3;
        s.printer_reasons = vec!["none".into()];
        s.jobs[0].state = 4;
        s.jobs[0].reasons = vec!["job-hold-until-specified".into()];
    }
    let (msg, done) = cups::job_message(&cups::job_info(&uri, 47).unwrap());
    assert!(!done);
    assert!(msg.contains("43"), "should name blocking job id 43: {msg}");
    assert!(msg.contains("paused") || msg.contains("stuck"), "should indicate ahead job 43 is paused/stuck: {msg}");

    // Printer processing, ahead job 43 is actively processing (5)
    {
        let mut s = state.lock().unwrap();
        s.printer_state = 4;
        s.jobs[0].state = 5;
        s.jobs[0].reasons = vec!["job-printing".into()];
    }
    let (msg, done) = cups::job_message(&cups::job_info(&uri, 47).unwrap());
    assert!(!done);
    assert!(msg.contains("43") && msg.contains("ahead"), "should name active ahead job 43: {msg}");
}

#[test]
fn job_info_picks_lowest_ahead_job_and_survives_printer_query_error() {
    let fp = FakePrinter {
        printer_state: 3,
        printer_reasons: vec!["none".into()],
        printer_message: String::new(),
        jobs: vec![
            FakeJob { id: 49, state: 3, reasons: vec!["none".into()], user: "alice".into() },
            FakeJob { id: 43, state: 3, reasons: vec!["none".into()], user: "alice".into() },
            FakeJob { id: 41, state: 4, reasons: vec!["job-hold-until-specified".into()], user: "bob".into() },
            FakeJob { id: 47, state: 3, reasons: vec!["none".into()], user: "alice".into() },
        ],
        ..Default::default()
    };
    let (port, _log, state) = fake_printer_with(fp);
    let uri = format!("http://127.0.0.1:{port}/ipp/print");
    let info = cups::job_info(&uri, 47).unwrap();
    assert_eq!(info.ahead.as_ref().map(|a| a.id), Some(41));
    let (msg, done) = cups::job_message(&info);
    assert!(!done && msg.contains("41") && msg.contains("paused/stuck"), "{msg}");

    // NotFound from Get-Job-Attributes still maps to Printed (PreserveJobHistory No)
    assert_eq!(cups::job_info(&uri, 999).unwrap().state, 9);

    // Best-effort printer query: even if Get-Printer-Attributes fails with an IPP error, job_info succeeds
    {
        let mut s = state.lock().unwrap();
        s.printer_attr_error = true;
        s.jobs.retain(|j| j.id != 41);
    }
    let info = cups::job_info(&uri, 47).unwrap();
    assert_eq!(info.ahead.as_ref().map(|a| a.id), Some(43));
    assert_eq!(info.printer_state, 0);
}

#[test]
fn confirm_quiet_unknown_printer_state_never_claims_printed() {
    for unknown_state in [0, 1, 2, 6, 99] {
        let (port, _log, _st) = fake_printer_with(FakePrinter { printer_state: unknown_state, ..Default::default() });
        let uri = format!("http://127.0.0.1:{port}/ipp/print");
        let mut said = Vec::new();
        cups::confirm_quiet_with(&uri, std::time::Duration::from_millis(10), |m| said.push(m));
        let last = said.last().expect("status reported");
        assert!(!last.contains("Printed"), "unknown printer-state {unknown_state} must not claim Printed, got: {last}");
    }
}

fn selphy_caps() -> (cups::Caps, cups::Media) {
    let media = cups::Media { name: "jpn_hagaki_100x148mm".into(), label: "4x6".into(), w: 10000, h: 14800, borderless: true, margins: [370, 250, 250, 370], source: Some("photo".into()), media_type: Some("photographic".into()), canvas_pt: None, borderless_option: false, raw_color_option: false };
    let caps = cups::Caps {
        media: vec![media.clone()],
        dpi_supported: vec![300],
        formats: ["image/urf", "application/octet-stream", "image/jpeg", "image/pwg-raster"].map(String::from).to_vec(),
        quality_high: true,
        color_mode_color: true,
        scaling_none: true,
        media_col: true,
        orientation: true,
        ..Default::default()
    };
    (caps, media)
}

#[test]
fn nothing_is_sent_during_the_quiet_period() {
    use std::time::{Duration, Instant};
    let (port, log) = fake_printer();
    let uri = format!("http://127.0.0.1:{port}/ipp/print");
    let (caps, media) = selphy_caps();
    let quiet = Duration::from_millis(900);
    let t0 = Instant::now();
    let doc = vec![0u8; 100];
    let id = cups::print_with(cups::Job { printer_uri: &uri, caps: &caps, media: &media, borderless: true, copies: 1, dpi: 300, format: "image/pwg-raster", data: doc, name: "t" }, Some(quiet)).unwrap();
    assert_eq!(id, 7);
    assert_eq!(log.lock().unwrap().len(), 1, "exactly one request: the Print-Job");
    // every way the program talks to a printer is refused without sending anything
    assert!(cups::fetch_attributes(&uri).is_err());
    assert!(cups::get_caps(&uri).is_err());
    assert!(cups::probe(&uri).is_none());
    assert!(cups::job_info(&uri, id).is_err());
    assert!(cups::printer_state(&uri).is_err());
    assert!(cups::print_with(cups::Job { printer_uri: &uri, caps: &caps, media: &media, borderless: true, copies: 1, dpi: 300, format: "image/pwg-raster", data: vec![0; 10], name: "second" }, None).is_err(), "no second job either");
    assert!(crate::discover::probe_port(port, Duration::from_millis(300), Duration::from_secs(2)).is_none());
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(log.lock().unwrap().len(), 1, "still nothing sent");
    let mut said = Vec::new();
    cups::confirm_quiet_with(&uri, Duration::from_millis(200), |m| said.push(m));
    assert_eq!(said, [cups::QUIET_WORDS, cups::QUIET_DONE]);
    let l = log.lock().unwrap();
    assert_eq!(l.iter().map(|x| x.1).collect::<Vec<_>>(), [2, 0x0B], "one Print-Job, then one Get-Printer-Attributes");
    assert!(l[1].0.duration_since(t0) >= quiet, "the status request came only after the quiet period");
    drop(l);
    assert!(cups::printer_state(&uri).is_ok(), "after the quiet period the printer is reachable again");
}

#[test]
fn print_job_attribute_snapshot_4x6_borderless() {
    let (caps, media) = selphy_caps();
    let j = cups::Job { printer_uri: "http://127.0.0.1:60000/ipp/print", caps: &caps, media: &media, borderless: true, copies: 1, dpi: 300, format: "image/pwg-raster", data: vec![0; 5], name: "photo.jpg" };
    let attrs = cups::job_attributes(&j).unwrap();
    let text = cups::describe_request(&j, &attrs).replace(&cups::login_name(), "USER");
    let expect = "operation attributes:
  attributes-charset = utf-8
  attributes-natural-language = en
  printer-uri = http://127.0.0.1:60000/ipp/print
  requesting-user-name = USER
  job-name = photo.jpg
  document-format = image/pwg-raster
job template attributes:
  copies = 1
  media-col = {media-bottom-margin=0, media-left-margin=0, media-right-margin=0, media-size={x-dimension=10000, y-dimension=14800}, media-source=photo, media-top-margin=0, media-type=photographic}
  orientation-requested = 3
  print-scaling = none
  print-quality = 5
  print-color-mode = color
  printer-resolution = 300x300in
document: 5 bytes
";
    assert_eq!(text, expect);
}

#[test]
fn pwg_header_fields_follow_pwg_5102_4() {
    let (w, h) = (1181usize, 1748usize);
    let pwg = crate::raster::pwg_raster(&vec![255; w * h * 3], w, h, 300, (283, 420), "jpn_hagaki_100x148mm", "photographic");
    let hd = &pwg[4..];
    let u = |o: usize| u32::from_be_bytes(hd[o..o + 4].try_into().unwrap());
    assert!(hd.starts_with(b"PwgRaster\0"));
    assert_eq!((u(276), u(280), u(352), u(356), u(372), u(376)), (300, 300, 283, 420, 1181, 1748));
    assert_eq!((u(384), u(388), u(392), u(396), u(400), u(420)), (8, 24, 3543, 0, 19, 3));
    assert_eq!((u(464), u(468), u(472), u(476)), (0, 0, 1181, 1748), "image box is the whole page");
    assert_eq!(&hd[128..140], b"photographic");
    let text = crate::raster::describe_document("image/pwg-raster", &pwg);
    assert!(text.contains("HWResolution=300x300") && text.contains("cupsWidth=1181 cupsHeight=1748 (99.99 x 148.00 mm at 300 dpi)"), "{text}");
}

#[test]
fn jpeg_for_a_printer_is_exact_lossless_ish_and_tagged() {
    let (w, h) = (1181usize, 1748usize);
    let px: Vec<u8> = (0..w * h * 3).map(|i| ((i / 3 % w) * 255 / w) as u8 ^ (i % 3 * 40) as u8).collect();
    let jpg = crate::raster::jpeg(&px, w, h, 300).unwrap();
    let i = crate::raster::jpeg_info(&jpg).unwrap();
    assert_eq!((i.w, i.h), (1181, 1748));
    assert!(i.baseline, "baseline, not progressive");
    assert_eq!(i.sampling, vec![(1, 1), (1, 1), (1, 1)], "4:4:4");
    assert_eq!(i.max_quant, 1, "quality 100");
    assert_eq!(i.density, Some((300, 300, 1)), "300 pixels per inch");
    assert!(i.icc && i.exif_srgb, "sRGB profile and Exif ColorSpace");
    let mut d = jpeg_decoder::Decoder::new(&jpg[..]);
    let back = d.decode().unwrap();
    assert_eq!(back.len(), px.len());
}

// ---- Calibrated canvas queue: the final raster the Print button would send, measured in pixels.

mod calibrated_selphy {
    use crate::job;
    use crate::settings::{Calibration, PrinterPrefs};

    const URI: &str = "http://localhost:631/printers/Canon_SELPHY_CP1500";
    /// mm to device pixels at 300 dpi.
    const PX: f64 = 300.0 / 25.4;

    fn caps() -> crate::cups::Caps {
        let ppd = String::from_utf8_lossy(include_bytes!("../tests/fixtures/canon_selphy_cp1500_gutenprint.ppd")).into_owned();
        crate::canvas::caps_from_ppd(&ppd).unwrap()
    }

    /// The owner's saved readings (printers.toml, 2026-11-30) and remembered choices.
    fn prefs(size: &str) -> PrinterPrefs {
        let mut p = PrinterPrefs { paper: Some("10000x14800".into()), size: Some(size.into()), fit: Some("fill".into()), border: Some("none".into()), ..Default::default() };
        p.calibration.insert("10000x14800".into(), Calibration::new([-0.5, 0.0, 1.0, -0.5], 0.5, "2026-11-30".into()));
        p
    }

    /// Mid-grey photo with a 1-px red frame.
    fn photo(w: usize, h: usize) -> crate::imgio::Image {
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for x in 0..w {
                let edge = x == 0 || y == 0 || x == w - 1 || y == h - 1;
                rgb.extend_from_slice(&if edge { [65535, 0, 0] } else { [32768, 32768, 32768] });
            }
        }
        crate::imgio::Image { w, h, rgb, icc: None, note: None }
    }

    /// Edges (top, bottom, left, right) of the printed area in the device raster, measured along its middle
    /// column and row: first and one past the last non-white pixel.
    fn edges(r: &[u8], w: usize, h: usize) -> (usize, usize, usize, usize) {
        let ink = |x: usize, y: usize| r[(y * w + x) * 3..(y * w + x) * 3 + 3].iter().any(|&v| v < 250);
        let col: Vec<usize> = (0..h).filter(|&y| ink(w / 2, y)).collect();
        let row: Vec<usize> = (0..w).filter(|&x| ink(x, h / 2)).collect();
        (col[0], col[col.len() - 1] + 1, row[0], row[row.len() - 1] + 1)
    }

    /// The calibrated card in the portrait canvas, mm from the canvas's top and left: (top, bottom, left, right).
    fn card() -> (f64, f64, f64, f64) {
        let (cw, ch) = (299.52 * crate::canvas::PT_MM, 449.28 * crate::canvas::PT_MM);
        let (ox, oy) = ((cw - 100.0) / 2.0, (ch - 148.0) / 2.0);
        let [a, b, c, d] = [-0.5, 0.0, 1.0, -0.5];
        (oy + a, ch - (oy + c), ox + d, cw - (ox + b))
    }

    fn near(got: usize, mm: f64, what: &str) {
        assert!((got as f64 - mm * PX).abs() <= 1.0, "{what}: {got} px, expected {:.2} px ({mm:.3} mm)", mm * PX);
    }

    fn run(img: (usize, usize), size: &str) -> job::DryRun {
        job::dry_run(photo(img.0, img.1), URI, &caps(), &prefs(size), None, None, "t").unwrap()
    }

    /// Whole sheet: the photo covers the calibrated card plus the bleed at all four edges, for either photo shape.
    #[test]
    fn whole_sheet_reaches_each_calibrated_edge_plus_the_bleed() {
        let (t, b, l, r) = card();
        for (img, land) in [((1800, 1200), true), ((1200, 1800), false)] {
            let d = run(img, "full");
            assert_eq!((d.w, d.h, d.landscape), (1248, 1872, land), "{img:?}");
            let e = edges(&d.raster, d.w, d.h);
            near(e.0, t - 0.5, "top (A)");
            near(e.1, b + 0.5, "bottom (C)");
            near(e.2, l - 0.5, "left (D)");
            near(e.3, r + 0.5, "right (B)");
        }
        // the owner's numbers: top 50 px, bottom 1804 px, left 22 px, right 1220 px
        let d = run((1800, 1200), "full");
        let e = edges(&d.raster, d.w, d.h);
        assert!(e.0.abs_diff(50) <= 1 && e.1.abs_diff(1804) <= 1 && e.2.abs_diff(22) <= 1 && e.3.abs_diff(1220) <= 1, "{e:?}");
    }

    /// The remembered "original" (photo's own shape): its long ends reach the calibrated top and bottom plus the bleed
    /// and it is centred across the calibrated card.
    #[test]
    fn photos_own_shape_reaches_the_calibrated_ends_and_is_centred_on_the_card() {
        let (t, b, l, r) = card();
        for img in [(1800, 1200), (1200, 1800)] {
            let d = run(img, "original");
            let e = edges(&d.raster, d.w, d.h);
            near(e.0, t - 0.5, "top (A)");
            near(e.1, b + 0.5, "bottom (C)");
            let mid = (e.2 + e.3) as f64 / 2.0;
            assert!((mid - (l + r) / 2.0 * PX).abs() <= 1.0, "centre across: {mid} px, expected {:.2} px", (l + r) / 2.0 * PX);
            assert!(e.2 as f64 >= (l - 0.5) * PX - 1.0 && e.3 as f64 <= (r + 0.5) * PX + 1.0, "{e:?}");
        }
    }

    /// The calibration sheet and a photo go out the same way: same attributes, a 1248 x 1872 portrait raster, the
    /// PWG header's orientation, and canvas row 0 is the end the sheet calls A.
    #[test]
    fn chart_and_photo_jobs_put_the_canvas_top_at_the_same_end() {
        let caps = caps();
        let m = &caps.media[0];
        let paper = crate::canvas::CanvasPaper::from_media(m).unwrap();
        let (rgb, w, h) = crate::chart::canvas_page(300, "Canon_SELPHY_CP1500", &m.label, &paper);
        assert_eq!((w, h), (1248, 1872));
        let chart_doc = job::make_document(&rgb, w, h, false, 300, m, "image/pwg-raster").unwrap();
        let attrs = |data: Vec<u8>, name: &str| -> (Vec<String>, String) {
            let j = crate::cups::Job { printer_uri: URI, caps: &caps, media: m, borderless: true, copies: 1, dpi: 300, format: "image/pwg-raster", data, name };
            let a = crate::cups::job_attributes(&j).unwrap().iter().map(|a| format!("{}={}", a.name(), a.value())).filter(|a| !a.starts_with("job-name")).collect();
            (a, crate::raster::describe_document("image/pwg-raster", &j.data))
        };
        let (ca, ch) = attrs(chart_doc.clone(), "chart");
        for img in [(1800, 1200), (1200, 1800)] {
            let d = run(img, "full");
            let doc = job::make_document(&d.raster, d.w, d.h, false, 300, m, "image/pwg-raster").unwrap();
            let (pa, ph) = attrs(doc, "photo");
            assert_eq!(ca, pa, "same job attributes");
            assert!(pa.iter().all(|a| !a.starts_with("orientation")), "{pa:?}");
            assert_eq!(ch, ph, "same PWG header (size, orientation)");
        }
        // the chart is sent unturned: its raster rows are the document's rows
        assert_eq!(&chart_doc[chart_doc.len() - 16..], &crate::raster::pwg_raster(&rgb, w, h, 300, m.page_pts(), &m.name, "photographic")[chart_doc.len() - 16..]);
        // the A label is printed in the top half of the canvas, C in the bottom half: the chart's dark ink near
        // the card's top-centre ruler shows A's bars start at canvas row 62 (the assumed card top)
        let dark = |x: usize, y: usize| rgb[(y * w + x) * 3] < 128;
        let top_rows: Vec<usize> = (0..h / 2).filter(|&y| (w / 3..2 * w / 3).any(|x| dark(x, y))).collect();
        assert!(!top_rows.is_empty() && top_rows[0] < 62 + 24, "A's ruler sits at the canvas top: {:?}", top_rows.first());
    }

    /// Old remembered size words still resolve to the entries offered now (calibrated card included).
    #[test]
    fn old_remembered_size_words_resolve() {
        use crate::sheet::Size;
        for (k, want) in [("original", Size::Full), ("full", Size::Full), ("square", Size::Square)] {
            for img in [(1800, 1200), (1200, 1800)] {
                let (_, c) = job::restore(&caps(), &prefs(k), img, None).unwrap();
                assert_eq!(c.size, want, "{k} {img:?}");
            }
        }
    }

    /// A remembered "photo's own shape" shows as the whole sheet when they are the same size, and stays otherwise.
    #[test]
    fn remembered_own_shape_follows_the_whole_sheet_through_restore() {
        use crate::sheet::Size;
        let (_, c) = job::restore(&caps(), &prefs("original"), (1800, 1200), None).unwrap();
        assert_eq!(c.size, Size::Full, "3:2 on the calibrated card");
        let (_, c) = job::restore(&caps(), &prefs("original"), (1600, 1200), None).unwrap();
        assert_eq!(c.size, Size::Original, "4:3 keeps its own shape");
        let (_, c) = job::restore(&caps(), &prefs("original"), (1800, 1200), Some("original")).unwrap();
        assert_eq!(c.size, Size::Full, "an explicit own shape resolves too");
    }
}

// ---------------------------------------------------------------- source color detection

fn insert_segment(jpeg: &[u8], marker: u8, body: &[u8]) -> Vec<u8> {
    let mut out = jpeg[..2].to_vec();
    out.extend_from_slice(&[0xFF, marker]);
    out.extend_from_slice(&((body.len() + 2) as u16).to_be_bytes());
    out.extend_from_slice(body);
    out.extend_from_slice(&jpeg[2..]);
    out
}

/// EXIF APP1 body: ColorSpace tag, optionally the Interoperability index.
fn exif_color_app1(space: u16, interop: Option<&[u8; 4]>) -> Vec<u8> {
    let mut t = b"II*\0".to_vec();
    t.extend_from_slice(&8u32.to_le_bytes());
    // IFD0 at 8: one entry, Exif IFD pointer -> 26
    t.extend_from_slice(&1u16.to_le_bytes());
    t.extend_from_slice(&[0x69, 0x87, 4, 0, 1, 0, 0, 0]);
    t.extend_from_slice(&26u32.to_le_bytes());
    t.extend_from_slice(&0u32.to_le_bytes());
    // Exif IFD at 26: ColorSpace, Interop pointer -> 56
    let n = if interop.is_some() { 2u16 } else { 1 };
    t.extend_from_slice(&n.to_le_bytes());
    t.extend_from_slice(&[0x01, 0xA0, 3, 0, 1, 0, 0, 0]);
    t.extend_from_slice(&(space as u32).to_le_bytes());
    if interop.is_some() {
        t.extend_from_slice(&[0x05, 0xA0, 4, 0, 1, 0, 0, 0]);
        t.extend_from_slice(&56u32.to_le_bytes());
    }
    t.extend_from_slice(&0u32.to_le_bytes());
    if let Some(i) = interop {
        assert_eq!(t.len(), 56);
        t.extend_from_slice(&1u16.to_le_bytes());
        t.extend_from_slice(&[0x01, 0x00, 2, 0, 4, 0, 0, 0]);
        t.extend_from_slice(i);
        t.extend_from_slice(&0u32.to_le_bytes());
    }
    let mut b = b"Exif\0\0".to_vec();
    b.extend(t);
    b
}

fn flat_jpeg(rgb: [u8; 3]) -> Vec<u8> {
    let px: Vec<u8> = (0..16 * 16).flat_map(|_| rgb).collect();
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 100).encode(&px, 16, 16, jpeg_encoder::ColorType::Rgb).unwrap();
    out
}

fn center_srgb(img: &Image) -> [u8; 3] {
    let out = render(img);
    let i = (img.h / 2 * img.w + img.w / 2) * 3;
    [out[i], out[i + 1], out[i + 2]]
}

#[test]
fn icc_v2_and_v4_profiles_are_read_from_png_tiff_jpeg() {
    let v4 = adobe_icc();
    let mut p = Profile::new_icc(&v4).unwrap();
    p.set_version(2.1);
    let v2 = p.icc().unwrap();
    assert_ne!(v2[8], v4[8], "v2 and v4 differ in the version byte");
    let (w, h) = (48, 32);
    let px = pattern(w, h);
    for icc in [v2, v4] {
        assert_eq!(imgio::decode(&png_bytes(&px, w, h, Some(&icc))).unwrap().icc.as_deref(), Some(&icc[..]));
        assert_eq!(imgio::decode(&tiff_bytes(&px, w, h, &icc)).unwrap().icc.as_deref(), Some(&icc[..]));
        assert_eq!(imgio::decode(&jpeg_bytes(&px, w, h, &icc)).unwrap().icc.as_deref(), Some(&icc[..]));
    }
}

#[test]
fn exif_r03_jpeg_is_adobe_rgb_and_prints_more_saturated() {
    let green = [90, 190, 90];
    let plain = flat_jpeg(green);
    let r03 = insert_segment(&plain, 0xE1, &exif_color_app1(0xFFFF, Some(b"R03\0")));
    let srgb_tag = insert_segment(&plain, 0xE1, &exif_color_app1(1, Some(b"R98\0")));
    let uncal_no_interop = insert_segment(&plain, 0xE1, &exif_color_app1(0xFFFF, None));
    let a = imgio::decode(&r03).unwrap();
    assert!(a.icc.as_deref().is_some_and(is_rgb), "R03 -> Adobe RGB profile");
    assert!(a.note.as_deref().unwrap().contains("Adobe RGB"));
    for (name, j) in [("untagged", &plain), ("EXIF sRGB", &srgb_tag), ("uncalibrated without R03", &uncal_no_interop)] {
        let s = imgio::decode(j).unwrap();
        assert!(s.icc.is_none() && s.note.is_none(), "{name} stays sRGB");
    }
    let (pa, ps) = (center_srgb(&a), center_srgb(&imgio::decode(&plain).unwrap()));
    assert!(pa[0] + 40 < ps[0] && pa[1] + 5 >= ps[1], "Adobe RGB green is more saturated than sRGB green: {pa:?} vs {ps:?}");
    // a real ICC profile beats the EXIF tag
    let both = jpeg_bytes(&pattern(16, 16), 16, 16, &adobe_icc());
    let both = insert_segment(&both, 0xE1, &exif_color_app1(1, None));
    assert!(imgio::decode(&both).unwrap().icc.is_some(), "embedded ICC wins over EXIF sRGB");
}

#[test]
fn untagged_16_bit_png_stays_16_bit_and_srgb() {
    let px = pattern(24, 16);
    let img = imgio::decode(&png_bytes(&px, 24, 16, None)).unwrap();
    assert!(img.icc.is_none() && img.note.is_none());
    assert_eq!(img.rgb, px);
    assert!(img.rgb.iter().any(|v| v & 0xFF != 0 && (v >> 8) != (v & 0xFF)), "values really are 16 bit");
}

fn gray_icc() -> Vec<u8> {
    let w = lcms2::CIExyY { x: 0.3457, y: 0.3585, Y: 1.0 };
    Profile::new_gray(&w, &lcms2::ToneCurve::new(1.0)).unwrap().icc().unwrap()
}

fn gray_png(v: u16, icc: Option<&[u8]>) -> Vec<u8> {
    let mut info = png::Info::with_size(8, 8);
    info.color_type = png::ColorType::Grayscale;
    info.bit_depth = png::BitDepth::Sixteen;
    info.icc_profile = icc.map(|i| Cow::Owned(i.to_vec()));
    let mut out = Vec::new();
    let mut wr = png::Encoder::with_info(&mut out, info).unwrap().write_header().unwrap();
    wr.write_image_data(&(0..64).flat_map(|_| v.to_be_bytes()).collect::<Vec<u8>>()).unwrap();
    wr.finish().unwrap();
    out
}

#[test]
fn gray_icc_is_honoured_and_untagged_gray_is_srgb_gray() {
    // A linear-gamma gray profile: code 32768 is half the light, about sRGB 0.735 (48000 of 65535).
    let img = imgio::decode(&gray_png(32768, Some(&gray_icc()))).unwrap();
    assert!(img.icc.is_none() && img.note.as_deref().unwrap().contains("gray"));
    let g = img.rgb[0];
    assert!((46000..50000).contains(&g) && img.rgb[1] == g && img.rgb[2] == g, "linear gray 0.5 -> sRGB gray, got {g}");
    let plain = imgio::decode(&gray_png(32768, None)).unwrap();
    assert!(plain.icc.is_none() && plain.note.is_none());
    assert_eq!(plain.rgb[..3], [32768; 3], "untagged gray is sRGB gray: values unchanged");
}

/// A tiny CMYK printer profile (lut8, 2 grid points) in which cyan prints magenta, so the profile's use is visible.
fn cmyk_icc() -> Vec<u8> {
    fn lab(rgb: [f64; 3]) -> [u8; 3] {
        let lin = |c: f64| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        let [r, g, b] = rgb.map(lin);
        let x = 0.4360747 * r + 0.3850649 * g + 0.1430804 * b;
        let y = 0.2225045 * r + 0.7168786 * g + 0.0606169 * b;
        let z = 0.0139322 * r + 0.0971045 * g + 0.7141733 * b;
        let f = |t: f64| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
        let (fx, fy, fz) = (f(x / 0.9642), f(y), f(z / 0.8249));
        let (l, a, bb) = (116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz));
        [(l * 2.55).round().clamp(0.0, 255.0) as u8, (a + 128.0).round().clamp(0.0, 255.0) as u8, (bb + 128.0).round().clamp(0.0, 255.0) as u8]
    }
    let s15 = |v: f64| ((v * 65536.0).round() as i32).to_be_bytes();
    let mut lut = b"mft1\0\0\0\0".to_vec();
    lut.extend_from_slice(&[4, 3, 2, 0]);
    for v in [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0] {
        lut.extend_from_slice(&s15(v));
    }
    for _ in 0..4 {
        lut.extend(0..=255u8);
    }
    for i in 0..16 {
        let (c, m, y, k) = ((i >> 3) & 1, (i >> 2) & 1, (i >> 1) & 1, i & 1);
        let naive = if k == 1 { [0.0; 3] } else { [1.0 - c as f64, 1.0 - m as f64, 1.0 - y as f64] };
        lut.extend_from_slice(&lab([naive[1], naive[0], naive[2]])); // red and green swapped
    }
    for _ in 0..3 {
        lut.extend(0..=255u8);
    }
    let mut p = vec![0u8; 128];
    p[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    p[12..24].copy_from_slice(b"prtrCMYKLab ");
    p[36..40].copy_from_slice(b"acsp");
    for (o, v) in [(68, 0.9642), (72, 1.0), (76, 0.8249)] {
        p[o..o + 4].copy_from_slice(&s15(v));
    }
    let a2b0_at = 128 + 4 + 24;
    p.extend_from_slice(&2u32.to_be_bytes());
    p.extend_from_slice(b"A2B0");
    p.extend_from_slice(&(a2b0_at as u32).to_be_bytes());
    p.extend_from_slice(&(lut.len() as u32).to_be_bytes());
    p.extend_from_slice(b"wtpt");
    p.extend_from_slice(&((a2b0_at + lut.len()) as u32).to_be_bytes());
    p.extend_from_slice(&20u32.to_be_bytes());
    p.extend(lut);
    p.extend_from_slice(b"XYZ \0\0\0\0");
    for v in [0.9642, 1.0, 0.8249] {
        p.extend_from_slice(&s15(v));
    }
    let n = p.len() as u32;
    p[..4].copy_from_slice(&n.to_be_bytes());
    p
}

fn cmyk_jpeg(ink: [u8; 4]) -> Vec<u8> {
    let px: Vec<u8> = (0..16 * 16).flat_map(|_| ink).collect();
    let mut out = Vec::new();
    jpeg_encoder::Encoder::new(&mut out, 100).encode(&px, 16, 16, jpeg_encoder::ColorType::Cmyk).unwrap();
    out
}

fn strip_adobe(jpeg: &[u8]) -> Vec<u8> {
    let i = jpeg.windows(6).position(|w| w == [0xFF, 0xEE, 0, 14, b'A', b'd']).expect("encoder writes APP14");
    [&jpeg[..i], &jpeg[i + 16..]].concat()
}

#[test]
fn cmyk_jpeg_naive_inverted_and_profiled() {
    let cyan = cmyk_jpeg([255, 0, 0, 0]);
    // Adobe APP14 (inverted ink): cyan ink, converted plainly, is cyan: no red.
    let a = imgio::decode(&cyan).unwrap();
    assert!(a.icc.is_none() && a.note.as_deref().unwrap().contains("approximate"));
    let p = &a.rgb[..3];
    assert!(p[0] < 4000 && p[1] > 61000 && p[2] > 61000, "naive cyan {p:?}");
    // Without APP14 the stored bytes are the ink itself, so the same file reads as black.
    let b = imgio::decode(&strip_adobe(&cyan)).unwrap();
    assert!(b.rgb[..3].iter().all(|&v| v < 4000), "no APP14: stored 0/255/255/255 is black, got {:?}", &b.rgb[..3]);
    // With a CMYK profile: converted through it (this one prints cyan as magenta), result tagged as a wide RGB profile.
    let icc = cmyk_icc();
    assert!(Profile::new_icc(&icc).unwrap().color_space() == lcms2::ColorSpaceSignature::CmykData);
    let with = insert_segment(&cyan, 0xE2, &[b"ICC_PROFILE\0\x01\x01".as_slice(), &icc].concat());
    let c = imgio::decode(&with).unwrap();
    assert!(c.icc.as_deref().is_some_and(is_rgb), "converted pixels carry a wide RGB profile");
    assert!(c.note.as_deref().unwrap().contains("CMYK"));
    let out = render(&c);
    let i = (c.h / 2 * c.w + c.w / 2) * 3;
    assert!(out[i] > 200 && out[i + 1] < 90 && out[i + 2] > 200, "profile used (cyan -> magenta): {:?}", &out[i..i + 3]);
}

#[test]
fn png_cicp_beats_iccp_bt2020_works_and_hdr_is_refused() {
    let adobe = adobe_icc();
    let base = png_bytes(&pattern(8, 8), 8, 8, Some(&adobe));
    let srgb = imgio::decode(&with_chunk(&base, b"cICP", &[1, 13, 0, 1])).unwrap();
    assert!(srgb.icc.is_none(), "cICP sRGB overrides the iCCP Adobe RGB profile");
    let p3 = imgio::decode(&with_chunk(&base, b"cICP", &[12, 13, 0, 1])).unwrap();
    assert!(p3.icc.as_deref().is_some_and(|i| is_rgb(i) && i != &adobe[..]), "cICP P3 overrides iCCP");
    let bt2020 = imgio::decode(&with_chunk(&base, b"cICP", &[9, 1, 0, 1])).unwrap();
    assert!(bt2020.icc.as_deref().is_some_and(|i| is_rgb(i) && i != &adobe[..]), "BT.2020 SDR gets a profile");
    for tf in [16u8, 18] {
        let e = imgio::decode(&with_chunk(&base, b"cICP", &[9, tf, 0, 1])).err().expect("HDR refused");
        assert_eq!(e, "This is an HDR photo; PrintCraft can't print HDR photos yet.");
    }
}

#[test]
fn broken_icc_falls_back_to_srgb_with_a_note_instead_of_failing() {
    let note = "This photo's color information is damaged; treating it as standard sRGB.";
    let px = pattern(16, 16);
    let garbage = png_bytes(&px, 16, 16, Some(&[7u8; 300]));
    let a = imgio::decode(&garbage).unwrap();
    assert!(a.icc.is_none() && a.note.as_deref() == Some(note), "unparsable profile");
    assert_eq!(a.rgb, px);
    // parses, but is the wrong kind for an RGB photo
    let wrong = png_bytes(&px, 16, 16, Some(&gray_icc()));
    let b = imgio::decode(&wrong).unwrap();
    assert!(b.icc.is_none() && b.note.as_deref() == Some(note), "gray profile on an RGB photo");
    let cmyk = jpeg_bytes(&px, 16, 16, &cmyk_icc());
    assert_eq!(imgio::decode(&cmyk).unwrap().note.as_deref(), Some(note), "CMYK profile on an RGB photo");
    assert!(crate::color::Proxy::new(&a).is_ok(), "the fallback image loads and converts");
}

// HEIC / AVIF: fixtures are encoded with the system libheif (x265 / AV1 encoders).

enum HeifTag {
    Icc(Vec<u8>),
    NclxP3,
}

fn heif_bytes(w: u32, h: u32, fmt: libheif_rs::CompressionFormat, tag: Option<HeifTag>, orient: libheif_rs::ImageOrientation) -> Vec<u8> {
    use libheif_rs::*;
    let mut img = Image::new(w, h, ColorSpace::Rgb(RgbChroma::Rgb)).unwrap();
    img.create_plane(Channel::Interleaved, w, h, 24).unwrap();
    let pl = img.planes_mut().interleaved.unwrap();
    let stride = pl.stride;
    for y in 0..h as usize {
        for x in 0..w as usize {
            // left half saturated red, right half saturated blue
            let c = if x < w as usize / 2 { [220, 30, 30] } else { [30, 30, 220] };
            pl.data[y * stride + x * 3..][..3].copy_from_slice(&c);
        }
    }
    match tag {
        Some(HeifTag::Icc(d)) => img.set_color_profile_raw(&ColorProfileRaw::new(color_profile_types::PROF, d)).unwrap(),
        Some(HeifTag::NclxP3) => {
            let mut n = ColorProfileNCLX::new().unwrap();
            n.set_color_primaries(ColorPrimaries::SMPTE_EG_432_1);
            img.set_color_profile_nclx(&n).unwrap();
        }
        None => {}
    }
    let lib = LibHeif::new();
    let mut ctx = HeifContext::new().unwrap();
    let mut enc = lib.encoder_for_format(fmt).unwrap();
    enc.set_quality(EncoderQuality::LossLess).unwrap();
    let mut opts = EncodingOptions::default();
    opts.set_image_orientation(orient);
    ctx.encode_image(&img, &mut enc, Some(opts)).unwrap();
    ctx.write_to_bytes().unwrap()
}

#[test]
fn heic_with_p3_icc_and_with_nclx_and_untagged() {
    use libheif_rs::{CompressionFormat::Hevc, ImageOrientation::Normal};
    let p3 = rgb_profile_bytes(P3, Curve::Srgb).unwrap();
    let a = imgio::decode(&heif_bytes(64, 48, Hevc, Some(HeifTag::Icc(p3.clone())), Normal)).unwrap();
    assert_eq!((a.w, a.h), (64, 48));
    assert_eq!(a.icc.as_deref(), Some(&p3[..]), "HEIC embedded ICC");
    let n = imgio::decode(&heif_bytes(64, 48, Hevc, Some(HeifTag::NclxP3), Normal)).unwrap();
    assert!(n.icc.as_deref().is_some_and(is_rgb) && n.note.as_deref().unwrap().contains("P3"), "HEIC nclx P3");
    let u = imgio::decode(&heif_bytes(64, 48, Hevc, None, Normal)).unwrap();
    assert!(u.icc.is_none(), "untagged HEIC is sRGB");
    let c = &u.rgb[(24 * 64 + 8) * 3..][..3];
    assert!(c[0] > 50000 && c[2] < 20000, "left half is red, got {c:?}");
}

#[test]
fn avif_decodes_with_its_color_tag() {
    use libheif_rs::{CompressionFormat::Av1, ImageOrientation::Normal};
    let n = imgio::decode(&heif_bytes(64, 48, Av1, Some(HeifTag::NclxP3), Normal)).unwrap();
    assert_eq!((n.w, n.h), (64, 48));
    assert!(n.icc.as_deref().is_some_and(is_rgb), "AVIF nclx P3");
    let p3 = rgb_profile_bytes(P3, Curve::Srgb).unwrap();
    assert_eq!(imgio::decode(&heif_bytes(64, 48, Av1, Some(HeifTag::Icc(p3.clone())), Normal)).unwrap().icc.as_deref(), Some(&p3[..]));
}

#[test]
fn heic_rotation_is_applied_exactly_once() {
    use libheif_rs::{CompressionFormat::Hevc, ImageOrientation::Rotate90Cw};
    let r = imgio::decode(&heif_bytes(64, 48, Hevc, None, Rotate90Cw)).unwrap();
    assert_eq!((r.w, r.h), (48, 64), "quarter turn swaps the sides");
    // left half red turned clockwise is the top half; a second turn would put it at the bottom
    let top = &r.rgb[(8 * 48 + 24) * 3..][..3];
    let bottom = &r.rgb[(56 * 48 + 24) * 3..][..3];
    assert!(top[0] > 50000 && bottom[2] > 50000, "top {top:?} bottom {bottom:?}");
}

// ---------------------------------------------------------------- color review fixes

fn flat_png16(v: u16, w: usize, h: usize) -> Vec<u8> {
    png_bytes(&vec![v; w * h * 3], w, h, None)
}

/// Linear working-space luminance of the first proxy pixel.
fn first_linear(img: &Image) -> f32 {
    let p = Proxy::new(img).unwrap();
    assert!((p.data[0] - p.data[1]).abs() < 0.003 && (p.data[1] - p.data[2]).abs() < 0.003, "neutral stays neutral: {:?}", &p.data[..3]);
    p.data[1]
}

#[test]
fn cicp_transfers_decode_with_their_own_curves() {
    let mid = 32896u16; // 0.502
    let base = flat_png16(mid, 8, 8);
    let lin = |p: u8, t: u8| first_linear(&imgio::decode(&with_chunk(&base, b"cICP", &[p, t, 0, 1])).unwrap());
    // BT.2020 SDR (transfer 14) and BT.709 (1): ((0.502 + 0.099) / 1.099)^(1/0.45) = 0.262, not gamma 2.4's 0.191
    for t in [1u8, 6, 14, 15] {
        let l = lin(9, t);
        assert!((l - 0.2613).abs() < 0.004, "transfer {t}: {l}");
    }
    assert!((lin(1, 1) - 0.2613).abs() < 0.004, "BT.709 primaries with the BT.709 curve are no longer treated as sRGB");
    assert!((lin(9, 4) - 0.502f32.powf(2.2)).abs() < 0.004, "gamma 2.2");
    assert!((lin(9, 5) - 0.502f32.powf(2.8)).abs() < 0.004, "gamma 2.8");
    assert!((lin(9, 13) - 0.2159).abs() < 0.004, "sRGB curve unchanged");
    // SMPTE 240M: ((0.502 + 0.1115) / 1.1115)^(1/0.45)
    let l240 = lin(9, 7);
    assert!((l240 - ((0.502f32 + 0.1115) / 1.1115).powf(1.0 / 0.45)).abs() < 0.004, "240M {l240}");
}

#[test]
fn proxy_averages_in_linear_light() {
    // black/white columns, shrunk 2:1 by the proxy: half the light is 0.5 linear (gamma-code averaging gave 0.21)
    let (w, h) = (3200usize, 4usize);
    let rgb: Vec<u16> = (0..w * h).flat_map(|i| if (i % w) % 2 == 0 { [0u16; 3] } else { [65535u16; 3] }).collect();
    let img = Image { w, h, rgb, icc: None, note: None };
    let p = Proxy::new(&img).unwrap();
    assert_eq!((p.w, p.h), (1600, 2));
    for px in p.data.chunks_exact(3) {
        assert!((px[1] - 0.5).abs() < 0.01, "got {}", px[1]);
    }
}

#[test]
fn fine_saturated_detail_is_judged_like_a_flat_field() {
    // 1-pixel columns alternating Display P3 red and green; averaged, they land on an in-gamut olive
    let p3 = rgb_profile_bytes(P3, Curve::Srgb).unwrap();
    let (w, h) = (3200usize, 4usize);
    let stripes: Vec<u16> = (0..w * h).flat_map(|i| if (i % w) % 2 == 0 { [65535u16, 0, 0] } else { [0u16, 65535, 0] }).collect();
    let flat: Vec<u16> = (0..w * h).flat_map(|i| if (i / w) % 2 == 0 { [65535u16, 0, 0] } else { [0u16, 65535, 0] }).collect();
    let mk = |rgb| Image { w, h, rgb, icc: Some(p3.clone()), note: None };
    for pixels in [stripes, flat] {
        assert!(clipped_share(&Proxy::new(&mk(pixels)).unwrap(), CP1200).unwrap() > 0.05);
    }
}

/// Exif IFD (ColorSpace and/or Interoperability index) and its interop IFD, to be placed at absolute offset `base` of a TIFF.
fn exif_ifd_at(base: u32, space: Option<u16>, interop: Option<&[u8; 4]>) -> Vec<u8> {
    let n = space.is_some() as u16 + interop.is_some() as u16;
    let interop_at = base + 2 + n as u32 * 12 + 4;
    let mut t = n.to_le_bytes().to_vec();
    if let Some(s) = space {
        t.extend_from_slice(&[0x01, 0xA0, 3, 0, 1, 0, 0, 0]);
        t.extend_from_slice(&(s as u32).to_le_bytes());
    }
    if interop.is_some() {
        t.extend_from_slice(&[0x05, 0xA0, 4, 0, 1, 0, 0, 0]);
        t.extend_from_slice(&interop_at.to_le_bytes());
    }
    t.extend_from_slice(&0u32.to_le_bytes());
    if let Some(i) = interop {
        t.extend_from_slice(&1u16.to_le_bytes());
        t.extend_from_slice(&[0x01, 0x00, 2, 0, 4, 0, 0, 0]);
        t.extend_from_slice(i);
        t.extend_from_slice(&0u32.to_le_bytes());
    }
    t
}

/// Standalone TIFF structure (as in an eXIf chunk) carrying that Exif IFD.
fn exif_tiff_body(space: Option<u16>, interop: Option<&[u8; 4]>) -> Vec<u8> {
    let mut t = b"II*\0".to_vec();
    t.extend_from_slice(&8u32.to_le_bytes());
    t.extend_from_slice(&1u16.to_le_bytes());
    t.extend_from_slice(&[0x69, 0x87, 4, 0, 1, 0, 0, 0]);
    t.extend_from_slice(&26u32.to_le_bytes());
    t.extend_from_slice(&0u32.to_le_bytes());
    t.extend(exif_ifd_at(26, space, interop));
    t
}

/// A TIFF photo (no ICC) whose IFD0 points at an Exif IFD appended to the file.
fn tiff_with_exif(space: Option<u16>, interop: Option<&[u8; 4]>) -> Vec<u8> {
    use tiff::encoder::{colortype, TiffEncoder};
    let px = pattern(16, 16);
    let build = |ptr: u32| {
        let mut cur = Cursor::new(Vec::new());
        let mut enc = TiffEncoder::new(&mut cur).unwrap();
        let mut img = enc.new_image::<colortype::RGB16>(16, 16).unwrap();
        img.encoder().write_tag(tiff::tags::Tag::Unknown(0x8769), ptr).unwrap();
        img.write_data(&px).unwrap();
        cur.into_inner()
    };
    let len = build(0).len() as u32;
    let mut out = build(len);
    out.extend(exif_ifd_at(len, space, interop));
    out
}

#[test]
fn adobe_rgb_from_exif_needs_colorspace_ffff_and_r03_in_jpeg_png_and_tiff() {
    let plain = flat_jpeg([90, 190, 90]);
    // R03 without ColorSpace 0xFFFF is not enough
    let j = insert_segment(&plain, 0xE1, &exif_color_app1(2, Some(b"R03\0")));
    assert!(imgio::decode(&j).unwrap().icc.is_none(), "JPEG R03 with ColorSpace 2");
    let base = png_bytes(&pattern(16, 16), 16, 16, None);
    let is_adobe = |img: Image| img.icc.is_some() && img.note.as_deref().is_some_and(|n| n.contains("Adobe RGB"));
    // PNG eXIf
    assert!(is_adobe(imgio::decode(&with_chunk(&base, b"eXIf", &exif_tiff_body(Some(0xFFFF), Some(b"R03\0")))).unwrap()), "PNG eXIf Adobe RGB");
    assert!(imgio::decode(&with_chunk(&base, b"eXIf", &exif_tiff_body(None, Some(b"R03\0")))).unwrap().icc.is_none(), "PNG R03 alone");
    assert!(imgio::decode(&with_chunk(&base, b"eXIf", &exif_tiff_body(Some(1), Some(b"R98\0")))).unwrap().icc.is_none(), "PNG sRGB");
    // an explicit sRGB chunk beats EXIF
    let tagged = with_chunk(&with_chunk(&base, b"sRGB", &[0]), b"eXIf", &exif_tiff_body(Some(0xFFFF), Some(b"R03\0")));
    assert!(imgio::decode(&tagged).unwrap().icc.is_none(), "PNG sRGB chunk wins over EXIF");
    // TIFF
    assert!(is_adobe(imgio::decode(&tiff_with_exif(Some(0xFFFF), Some(b"R03\0"))).unwrap()), "TIFF Adobe RGB");
    assert!(imgio::decode(&tiff_with_exif(None, Some(b"R03\0"))).unwrap().icc.is_none(), "TIFF R03 alone");
    assert!(imgio::decode(&tiff_with_exif(Some(1), None)).unwrap().icc.is_none(), "TIFF sRGB");
}

/// A LUT-only RGB profile (A2B0, XYZ PCS, no colorant tags) that behaves like the given matrix space.
fn lut_profile(space: Primaries, class: lcms2::ProfileClassSignature) -> Vec<u8> {
    use lcms2::{ColorSpaceSignature as Cs, Pipeline, Stage, Tag, TagSignature, ToneCurve};
    // columns of the matrix: pure linear R, G, B through the space to XYZ (D50)
    let ctx = lcms2::ThreadContext::new();
    let lin = Profile::new_icc_context(&ctx, &rgb_profile_bytes(space, Curve::Linear).unwrap()).unwrap();
    let t: Transform<[f64; 3], [f64; 3], _> = Transform::new_context(ctx.clone(), &lin, PixelFormat::RGB_DBL, &Profile::new_xyz_context(&ctx), PixelFormat::XYZ_DBL, Intent::RelativeColorimetric).unwrap();
    let mut cols = [[0f64; 3]; 3];
    t.transform_pixels(&[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], &mut cols);
    let k = 1.0 / (1.0 + 32767.0 / 32768.0); // XYZ encoding inside ICC pipelines
    let m: Vec<f64> = (0..3).flat_map(|r| (0..3).map(move |c| (r, c))).map(|(r, c)| cols[c][r] * k).collect();
    let g = ToneCurve::new(2.2);
    let pipe = Pipeline::new(3, 3).unwrap();
    let id = ToneCurve::new(1.0);
    // M curves, matrix, B curves: the order an ICC mAB tag stores
    let stages = [Stage::new_tone_curves(&[&g, &g, &g]).unwrap(), Stage::new_matrix(&m, 3, 3, None).unwrap(), Stage::new_tone_curves(&[&id, &id, &id]).unwrap()];
    for s in stages {
        // SAFETY: `Stage` is a single owning pointer; the pipeline takes ownership of it, so it is forgotten here.
        let raw: *mut lcms2_sys::Stage = unsafe { std::mem::transmute_copy(&s) };
        std::mem::forget(s);
        let pp: *mut lcms2_sys::Pipeline = unsafe { std::mem::transmute_copy(&pipe) };
        assert!(unsafe { lcms2_sys::cmsPipelineInsertStage(pp, lcms2_sys::StageLoc::AT_END, raw) } != 0);
    }
    let mut p = Profile::new_placeholder();
    p.set_version(4.3);
    p.set_device_class(class);
    p.set_color_space(Cs::RgbData);
    p.set_pcs(Cs::XYZData);
    assert!(p.write_tag(TagSignature::AToB0Tag, Tag::Pipeline(&pipe)));
    p.icc().unwrap()
}

#[test]
fn lut_based_profile_family_choice_uses_its_real_primaries() {
    use crate::profiles::Space::{self, *};
    let all = [Srgb, AdobeRgb, DisplayP3];
    let pick = |sp: Primaries| -> Space {
        let icc = lut_profile(sp, lcms2::ProfileClassSignature::DisplayClass);
        assert!(!Profile::new_icc(&icc).unwrap().has_tag(lcms2::TagSignature::RedColorantTag), "no matrix colorants");
        crate::source::best_space(Some(&icc), &all)
    };
    assert_eq!(pick(ADOBE_RGB), AdobeRgb, "LUT profile of Adobe RGB (was treated as sRGB)");
    assert_eq!(pick(P3), DisplayP3);
    assert_eq!(pick(REC709), Srgb);
}

#[test]
fn a_profile_that_cannot_be_a_destination_is_refused_in_plain_words() {
    use lcms2::ProfileClassSignature::OutputClass;
    // A2B0 only: it can read device colors but has no table or matrix to go the other way
    let lut_only = lut_profile(REC709, OutputClass);
    let e = crate::profiles::validate(&lut_only).expect_err("no way into this profile");
    assert!(e.contains("cannot be used for printing"), "{e}");
    // a real printer profile and a matrix output profile (lcms inverts the matrix) are accepted
    assert!(crate::profiles::validate(CP1200).is_ok());
    let mut m = Profile::new_icc(&rgb_profile_bytes(REC709, Curve::Srgb).unwrap()).unwrap();
    m.set_device_class(OutputClass);
    assert!(crate::profiles::validate(&m.icc().unwrap()).is_ok(), "matrix output profile is usable");
}

#[test]
fn display_preview_is_plain_relative_colorimetric_without_black_point_compensation() {
    // a display whose black is raised (curve value 0.02 at zero): black point compensation would remap the shadows
    let ctx = lcms2::ThreadContext::new();
    let curve = lcms2::ToneCurve::new_parametric(6, &[2.2, 1.0, 0.0, 0.02]).unwrap();
    let xy = |v: (f64, f64)| lcms2::CIExyY { x: v.0, y: v.1, Y: 1.0 };
    let ((r, g, b), w) = REC709;
    let prim = lcms2::CIExyYTRIPLE { Red: xy(r), Green: xy(g), Blue: xy(b) };
    let disp = Profile::new_rgb_context(&ctx, &xy(w), &prim, &[&curve, &curve, &curve]).unwrap().icc().unwrap();
    let px = [0.02f32, 0.03, 0.05];
    let proxy = Proxy { w: 1, h: 1, data: px.to_vec(), scale: 1.0, sample: vec![] };
    let got = render_display(&proxy, Some(&disp), None).unwrap().rgba;
    let work = Profile::new_icc_context(&ctx, &rgb_profile_bytes(PROPHOTO_FOR_TEST, Curve::Linear).unwrap()).unwrap();
    let d = Profile::new_icc_context(&ctx, &disp).unwrap();
    let tr: Transform<[f32; 3], [u8; 3], _> = Transform::new_flags_context(ctx.clone(), &work, PixelFormat::RGB_FLT, &d, PixelFormat::RGB_8, Intent::RelativeColorimetric, Flags::default()).unwrap();
    let mut want = [[0u8; 3]];
    tr.transform_pixels(&[px], &mut want);
    assert_eq!(&got[..3], &want[0], "plain conversion, no black point compensation");
}

fn heif_alpha_bytes(fmt: libheif_rs::CompressionFormat) -> Vec<u8> {
    use libheif_rs::*;
    let (w, h) = (64u32, 48u32);
    let mut img = Image::new(w, h, ColorSpace::Rgb(RgbChroma::Rgba)).unwrap();
    img.create_plane(Channel::Interleaved, w, h, 32).unwrap();
    let pl = img.planes_mut().interleaved.unwrap();
    let stride = pl.stride;
    for y in 0..h as usize {
        for x in 0..w as usize {
            // left half opaque red, right half fully transparent black
            let c = if x < w as usize / 2 { [220, 30, 30, 255] } else { [0, 0, 0, 0] };
            pl.data[y * stride + x * 4..][..4].copy_from_slice(&c);
        }
    }
    let lib = LibHeif::new();
    let mut ctx = HeifContext::new().unwrap();
    let mut enc = lib.encoder_for_format(fmt).unwrap();
    enc.set_quality(EncoderQuality::LossLess).unwrap();
    ctx.encode_image(&img, &mut enc, None).unwrap();
    ctx.write_to_bytes().unwrap()
}

#[test]
fn heic_and_avif_transparency_is_composited_on_white() {
    use libheif_rs::CompressionFormat::{Av1, Hevc};
    for (name, fmt) in [("HEIC", Hevc), ("AVIF", Av1)] {
        let img = imgio::decode(&heif_alpha_bytes(fmt)).unwrap();
        let (red, clear) = (&img.rgb[(24 * 64 + 8) * 3..][..3], &img.rgb[(24 * 64 + 56) * 3..][..3]);
        assert!(red[0] > 50000 && red[2] < 20000, "{name} opaque red {red:?}");
        assert!(clear.iter().all(|&v| v > 64000), "{name} transparent area is white, got {clear:?}");
    }
}

// ---------------------------------------------------------------- transparency on white, in linear light

/// 8-bit PNG of `w`x1 pixels in the given color type (Rgba or GrayscaleAlpha), optionally with a cICP chunk.
fn png_alpha(px: &[u8], ct: png::ColorType, w: u32, cicp: Option<[u8; 4]>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, w, 1);
    enc.set_color(ct);
    enc.set_depth(png::BitDepth::Eight);
    let mut wr = enc.write_header().unwrap();
    wr.write_image_data(px).unwrap();
    wr.finish().unwrap();
    match cicp {
        Some(c) => with_chunk(&out, b"cICP", &c),
        None => out,
    }
}

fn tiff_rgba(px: &[u8], w: u32, premultiplied: bool) -> Vec<u8> {
    use tiff::encoder::{colortype, TiffEncoder};
    let mut cur = Cursor::new(Vec::new());
    let mut enc = TiffEncoder::new(&mut cur).unwrap();
    let mut img = enc.new_image::<colortype::RGBA8>(w, 1).unwrap();
    img.encoder().write_tag(tiff::tags::Tag::ExtraSamples, &[if premultiplied { 1u16 } else { 2 }][..]).unwrap();
    img.write_data(px).unwrap();
    cur.into_inner()
}

fn heif_rgba(fmt: libheif_rs::CompressionFormat, c: [u8; 4], premultiplied: bool) -> Vec<u8> {
    use libheif_rs::*;
    let (w, h) = (16u32, 16u32);
    let mut img = Image::new(w, h, ColorSpace::Rgb(RgbChroma::Rgba)).unwrap();
    img.create_plane(Channel::Interleaved, w, h, 32).unwrap();
    img.set_premultiplied_alpha(premultiplied);
    let pl = img.planes_mut().interleaved.unwrap();
    let stride = pl.stride;
    for y in 0..h as usize {
        for x in 0..w as usize {
            pl.data[y * stride + x * 4..][..4].copy_from_slice(&c);
        }
    }
    let lib = LibHeif::new();
    let mut ctx = HeifContext::new().unwrap();
    let mut enc = lib.encoder_for_format(fmt).unwrap();
    enc.set_quality(EncoderQuality::LossLess).unwrap();
    ctx.encode_image(&img, &mut enc, None).unwrap();
    ctx.write_to_bytes().unwrap()
}

fn code8(v: u16) -> f64 {
    v as f64 / 257.0
}

#[test]
fn half_transparent_black_over_white_is_mixed_in_linear_light() {
    // 0.502 of black over white leaves 0.498 of the light: sRGB code 187, not the 127 of mixing coded values
    let near = |v: u16, want: f64, what: &str| assert!((code8(v) - want).abs() < 1.0, "{what}: {} want {want}", code8(v));
    let png = imgio::decode(&png_alpha(&[0, 0, 0, 128, 10, 20, 30, 255, 0, 0, 0, 0], png::ColorType::Rgba, 3, None)).unwrap();
    near(png.rgb[0], 187.0, "PNG RGBA");
    assert_eq!(&png.rgb[3..6], &[10 * 257, 20 * 257, 30 * 257], "opaque pixels untouched");
    assert_eq!(&png.rgb[6..9], &[65535; 3], "fully clear is paper white");
    let gray = imgio::decode(&png_alpha(&[0, 128], png::ColorType::GrayscaleAlpha, 1, None)).unwrap();
    near(gray.rgb[0], 187.0, "PNG gray+alpha");
    for pre in [false, true] {
        let t = imgio::decode(&tiff_rgba(&[0, 0, 0, 128], 1, pre)).unwrap();
        near(t.rgb[0], 187.0, &format!("TIFF premultiplied={pre}"));
    }
    // premultiplied red at half cover is stored as 128; unpremultiplied it is full red, the same as straight 255
    let straight = imgio::decode(&tiff_rgba(&[255, 0, 0, 128], 1, false)).unwrap();
    let pre = imgio::decode(&tiff_rgba(&[128, 0, 0, 128], 1, true)).unwrap();
    assert!(straight.rgb.iter().zip(&pre.rgb).all(|(a, b)| (*a as i32 - *b as i32).abs() < 300), "{:?} vs {:?}", straight.rgb, pre.rgb);
    assert_eq!(straight.rgb[0], 65535);
    near(straight.rgb[1], 187.0, "red over white: green is half light");
    use libheif_rs::CompressionFormat::{Av1, Hevc};
    for (name, fmt) in [("HEIC", Hevc), ("AVIF", Av1)] {
        let img = imgio::decode(&heif_rgba(fmt, [0, 0, 0, 128], false)).unwrap();
        let mid = &img.rgb[(8 * 16 + 8) * 3..][..3];
        mid.iter().for_each(|&v| assert!((code8(v) - 187.0).abs() < 2.0, "{name}: {mid:?}"));
    }
}

#[test]
fn transparency_is_mixed_through_the_photos_own_profile() {
    // linear transfer (cICP 9/8): half the light is code 0.498, where sRGB would be 0.733
    let lin = imgio::decode(&png_alpha(&[0, 0, 0, 128], png::ColorType::Rgba, 1, Some([9, 8, 0, 1]))).unwrap();
    assert!(lin.icc.is_some());
    assert!((lin.rgb[0] as f64 / 65535.0 - 0.498).abs() < 0.004, "linear profile: {:?}", lin.rgb);
    // gamma 2.2 (Adobe RGB style, gAMA 1/2.2): 0.498^(1/2.2) = 0.729
    let g = with_chunk(&png_alpha(&[0, 0, 0, 128], png::ColorType::Rgba, 1, None), b"gAMA", &45455u32.to_be_bytes());
    let g = imgio::decode(&g).unwrap();
    assert!((g.rgb[0] as f64 / 65535.0 - 0.498f64.powf(1.0 / 2.2)).abs() < 0.003, "gamma 2.2: {:?}", g.rgb);
}

#[test]
fn color_code_points_are_named_right_and_unknown_ones_are_not_guessed() {
    use crate::source::{cicp, Cicp};
    assert_eq!(cicp(1, 13), Ok(Cicp::Srgb));
    assert!(matches!(cicp(1, 1), Ok(Cicp::Profile(_, "BT.709"))));
    assert!(matches!(cicp(12, 13), Ok(Cicp::Profile(_, "Display P3"))));
    assert!(matches!(cicp(9, 14), Ok(Cicp::Profile(_, "BT.2020"))));
    for (p, t) in [(2, 2), (22, 13), (5, 13), (12, 2), (12, 99), (1, 0)] {
        assert_eq!(cicp(p, t), Ok(Cicp::Unknown), "({p}, {t})");
    }
    // PNG: a cICP we cannot read leaves the iCCP profile in charge
    let adobe = adobe_icc();
    let base = png_bytes(&pattern(8, 8), 8, 8, Some(&adobe));
    assert_eq!(imgio::decode(&with_chunk(&base, b"cICP", &[22, 13, 0, 1])).unwrap().icc.as_deref(), Some(&adobe[..]));
    // HEIC: BT.709 primaries with the BT.709 curve are labelled BT.709, never Display P3
    use libheif_rs::*;
    // the nclx box is written as Display P3 (12, 13) and its code points are then patched in the file
    let heif = |p: u16, t: u16| {
        let mut img = Image::new(16, 16, ColorSpace::Rgb(RgbChroma::Rgb)).unwrap();
        img.create_plane(Channel::Interleaved, 16, 16, 24).unwrap();
        let mut n = ColorProfileNCLX::new().unwrap();
        n.set_color_primaries(ColorPrimaries::SMPTE_EG_432_1);
        img.set_color_profile_nclx(&n).unwrap();
        let lib = LibHeif::new();
        let mut ctx = HeifContext::new().unwrap();
        let mut enc = lib.encoder_for_format(CompressionFormat::Hevc).unwrap();
        enc.set_quality(EncoderQuality::LossLess).unwrap();
        ctx.encode_image(&img, &mut enc, Some(EncodingOptions::default())).unwrap();
        let mut d = ctx.write_to_bytes().unwrap();
        let at = d.windows(4).position(|w| w == b"nclx").expect("nclx box") + 4;
        assert_eq!(&d[at..at + 4], &[0, 12, 0, 13]);
        d[at..at + 2].copy_from_slice(&p.to_be_bytes());
        d[at + 2..at + 4].copy_from_slice(&t.to_be_bytes());
        imgio::decode(&d).unwrap()
    };
    let bt709 = heif(1, 1);
    assert!(bt709.icc.is_some() && bt709.note.as_deref() == Some("Photo: BT.709 (from the file's color code)"), "{:?}", bt709.note);
    // (libheif itself drops an nclx box with out-of-range values, so only defined-but-unsupported ones reach us)
    for (p, t) in [(10, 13), (22, 13), (12, 17), (12, 2)] {
        let odd = heif(p, t);
        assert!(odd.icc.is_none() && odd.note.as_deref().is_some_and(|n| n.contains("not supported")), "({p}, {t}): {:?}", odd.note);
    }
    let unspecified = heif(2, 2);
    assert!(unspecified.icc.is_none() && unspecified.note.is_none(), "no color information is plain sRGB");
}

// ---------------------------------------------------------------- Wayland DnD & file pickers

#[test]
fn uri_list_parses_real_drop_path_comments_localhost_and_rejects_bad_uris() {
    use crate::wayland_dnd::parse_uri_list;
    use std::path::PathBuf;

    let payload = concat!(
        "# comment line should be ignored\r\n",
        "\r\n",
        "file:///home/swaits/Pictures/River%27s%20Traditions%20Presentation/ACBF144E-BBEF-439F-9970-9F527CE4C5D9.JPG\r\n",
        "file://localhost/tmp/photo+1%20%2525%231.JPEG\n",
        "FILE://LOCALHOST/tmp/UPPER%20SCHEME.PNG\r\n",
        "file://otherhost/share/remote.jpg\r\n",
        "http://example.com/photo.jpg\r\n",
        "https://example.com/photo.png\r\n",
        "file:///tmp/bad%ZZescape.jpg\r\n",
        "file:///tmp/truncated%2\r\n",
        "file:///tmp/nul%00byte.jpg\r\n",
        "file://no-slash-only-host\r\n",
    );
    let paths = parse_uri_list(payload.as_bytes());
    assert_eq!(
        paths,
        vec![
            PathBuf::from("/home/swaits/Pictures/River's Traditions Presentation/ACBF144E-BBEF-439F-9970-9F527CE4C5D9.JPG"),
            PathBuf::from("/tmp/photo+1 %25#1.JPEG"),
            PathBuf::from("/tmp/UPPER SCHEME.PNG"),
        ]
    );

    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        // Non-UTF-8 raw byte %FF in path must decode losslessly on Unix without panicking.
        let raw = parse_uri_list(b"file:///tmp/non_utf8_%FF_%FE.JPG\r\n");
        assert_eq!(raw, vec![PathBuf::from(OsString::from_vec(b"/tmp/non_utf8_\xff_\xfe.JPG".to_vec()))]);
    }
}

#[test]
fn uri_list_property_test_special_chars_encodings_and_comments() {
    use crate::wayland_dnd::parse_uri_list;
    use std::path::PathBuf;

    fn percent_encode_path(bytes: &[u8], lower_hex: bool) -> Vec<u8> {
        let mut out = b"file://".to_vec();
        for &b in bytes {
            if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
                out.push(b);
            } else if lower_hex {
                out.extend_from_slice(format!("%{b:02x}").as_bytes());
            } else {
                out.extend_from_slice(format!("%{b:02X}").as_bytes());
            }
        }
        out
    }

    // 1. Round-trip every valid non-NUL byte (1..=255) in a path (255 cases) + mixed-case hex digits.
    let mut tested = 0usize;
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        for byte in 1u8..=255 {
            let mut expected = b"/dir/sub_".to_vec();
            expected.push(byte);
            expected.extend_from_slice(b"_file.JPG");
            let uri = percent_encode_path(&expected, byte.is_multiple_of(2));
            let mut payload = b"# generated case\r\n".to_vec();
            payload.extend_from_slice(&uri);
            payload.extend_from_slice(b"\r\n");
            let got = parse_uri_list(&payload);
            assert_eq!(got, vec![PathBuf::from(OsString::from_vec(expected))], "byte 0x{byte:02x}");
            tested += 1;
        }
    }

    // 2. Deterministic pseudo-random fuzzing over 256 multi-segment special-char, Unicode, comment, and CRLF/LF combinations.
    let specials = [
        "River's Traditions Presentation",
        "café & naïve (2026) [final]",
        "100% + 50% = #1?yes",
        "日本語の写真_🌸",
        "trailing space ",
        " leading space",
        "semi;colon=val&k=v",
        "a,b@c!d$e(f)g*h'i",
    ];
    let mut seed = 0x5EED_CAFE_1234_5678u64;
    let mut next = || -> u64 {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for case in 0..256 {
        let mut payload = Vec::new();
        let mut expected = Vec::new();
        let n_lines = (next() % 5) + 1;
        for _ in 0..n_lines {
            match next() % 6 {
                0 => payload.extend_from_slice(b"# comment with file:///ignored.jpg\r\n"),
                1 => payload.extend_from_slice(b"\r\n"),
                2 => payload.extend_from_slice(b"http://not-a-file/a.jpg\n"),
                3 => payload.extend_from_slice(b"file://remotehost/a.jpg\r\n"),
                _ => {
                    let s1 = specials[(next() as usize) % specials.len()];
                    let s2 = specials[(next() as usize) % specials.len()];
                    let p = format!("/home/{s1}/{s2}/IMG_{case:04}.JPG");
                    let use_localhost = next().is_multiple_of(2);
                    let mut uri = percent_encode_path(p.as_bytes(), next().is_multiple_of(2));
                    if use_localhost {
                        uri.splice(7..7, b"localhost".iter().copied());
                    }
                    payload.extend_from_slice(&uri);
                    payload.extend_from_slice(if next().is_multiple_of(2) { b"\r\n" } else { b"\n" });
                    expected.push(PathBuf::from(p));
                }
            }
        }
        if case % 7 == 0 {
            payload.push(0); // trailing NUL emitted by some legacy toolkits
        }
        assert_eq!(parse_uri_list(&payload), expected, "fuzz case {case}");
        tested += 1;
    }
    assert!(tested >= 500, "expected 500+ property cases, ran {tested}");
}

#[cfg(unix)]
#[test]
fn pipe_read_handles_eof_timeout_and_size_cap() {
    use crate::wayland_dnd::{read_uri_list_from_fd, ReadError};
    use std::io::Write;
    use std::os::unix::io::{AsFd, FromRawFd, OwnedFd};
    use std::time::Duration;

    fn mk_pipe() -> (OwnedFd, OwnedFd) {
        let mut fds = [0i32; 2];
        assert_eq!(unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC) }, 0);
        let r = unsafe { OwnedFd::from_raw_fd(fds[0]) };
        let w = unsafe { OwnedFd::from_raw_fd(fds[1]) };
        let flags = unsafe { libc::fcntl(fds[0], libc::F_GETFL) };
        assert!(flags >= 0);
        assert_eq!(unsafe { libc::fcntl(fds[0], libc::F_SETFL, flags | libc::O_NONBLOCK) }, 0);
        (r, w)
    }

    // 1. Normal write + immediate close (POLLIN | POLLHUP race case).
    let (r, w) = mk_pipe();
    let msg = b"file:///home/swaits/Pictures/River%27s%20Traditions%20Presentation/ACBF144E-BBEF-439F-9970-9F527CE4C5D9.JPG\r\n";
    let mut wf = std::fs::File::from(w);
    wf.write_all(msg).unwrap();
    drop(wf);
    let got = read_uri_list_from_fd(r.as_fd(), None, 4096, Duration::from_secs(1)).unwrap();
    assert_eq!(got, msg);

    // 2. Timeout when writer stalls and never closes.
    let (r, _w_held) = mk_pipe();
    let err = read_uri_list_from_fd(r.as_fd(), None, 4096, Duration::from_millis(40)).unwrap_err();
    assert!(matches!(err, ReadError::Timeout), "expected Timeout, got {err:?}");

    // 3. Size cap rejects oversized payload without OOM.
    let (r, w) = mk_pipe();
    let mut wf = std::fs::File::from(w);
    wf.write_all(&vec![b'a'; 256]).unwrap();
    drop(wf);
    let err = read_uri_list_from_fd(r.as_fd(), None, 64, Duration::from_secs(1)).unwrap_err();
    assert!(matches!(err, ReadError::TooLarge), "expected TooLarge, got {err:?}");

    // 4. Wake pipe interrupts a stalled read immediately.
    let (r, _w_held) = mk_pipe();
    let (wake_r, wake_w) = mk_pipe();
    let mut wf = std::fs::File::from(wake_w);
    wf.write_all(&[1]).unwrap();
    let err = read_uri_list_from_fd(r.as_fd(), Some(wake_r.as_fd()), 4096, Duration::from_secs(5)).unwrap_err();
    assert!(matches!(err, ReadError::Interrupted), "expected Interrupted, got {err:?}");
}

#[test]
fn file_picker_filters_include_uppercase_extensions() {
    use crate::app::{PHOTO_EXTENSIONS, PROFILE_EXTENSIONS};

    for ext in ["jpg", "JPG", "jpeg", "JPEG", "png", "PNG", "tif", "TIF", "tiff", "TIFF", "heic", "HEIC", "heif", "HEIF", "avif", "AVIF"] {
        assert!(PHOTO_EXTENSIONS.contains(&ext), "PHOTO_EXTENSIONS missing {ext:?}: {PHOTO_EXTENSIONS:?}");
    }
    for ext in ["icc", "ICC", "icm", "ICM"] {
        assert!(PROFILE_EXTENSIONS.contains(&ext), "PROFILE_EXTENSIONS missing {ext:?}: {PROFILE_EXTENSIONS:?}");
    }
}

#[test]
fn app_opens_photo_from_raw_dropped_files_and_wayland_dnd_channel() {
    use crate::app::App;
    use eframe::egui;
    use std::sync::mpsc::channel;
    use std::time::{Duration, Instant};

    // Write a real tiny JPEG under the exact reported directory/file naming pattern.
    let uniq = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
    let dir = std::env::temp_dir().join(format!("pc-dnd-{}-{uniq}/River's Traditions Presentation", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let photo_path = dir.join("ACBF144E-BBEF-439F-9970-9F527CE4C5D9.JPG");
    std::fs::write(&photo_path, flat_jpeg([120, 180, 90])).unwrap();

    let run_until_loaded = |use_wayland_channel: bool| {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(&cc, None);
        app.headless();
        let (tx, rx) = channel();
        app.set_dnd_receiver(rx);
        let mut frame = eframe::Frame::_new_kittest();

        if use_wayland_channel {
            tx.send(photo_path.clone()).unwrap();
        }

        let deadline = Instant::now() + Duration::from_secs(5);
        let mut i = 0usize;
        let mut saw_busy = false;
        while Instant::now() < deadline {
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1000.0, 700.0))),
                time: Some(i as f64 * 0.05),
                focused: true,
                ..Default::default()
            };
            if !use_wayland_channel && i == 0 {
                #[derive(Debug)]
                struct TestDrop(std::path::PathBuf);
                impl egui::DroppedFile for TestDrop {
                    fn path(&self) -> &std::path::Path {
                        &self.0
                    }
                    fn bytes(&self) -> Result<Vec<u8>, String> {
                        std::fs::read(&self.0).map_err(|e| e.to_string())
                    }
                }
                raw.dropped_files.push(std::sync::Arc::new(TestDrop(photo_path.clone())));
            }
            let mut out = ctx.run_ui(raw, |ui| eframe::App::ui(&mut app, ui, &mut frame));
            out.textures_delta.clear();
            if app.busy_text().is_some_and(|b| b.contains("ACBF144E-BBEF-439F-9970-9F527CE4C5D9.JPG")) {
                saw_busy = true;
            }
            if app.loaded_path() == Some(photo_path.as_path()) {
                break;
            }
            i += 1;
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(saw_busy || app.loaded_path() == Some(photo_path.as_path()), "open() was not triggered (wayland_channel={use_wayland_channel})");
        assert_eq!(app.loaded_path(), Some(photo_path.as_path()), "photo did not load (wayland_channel={use_wayland_channel})");
    };

    run_until_loaded(false);
    run_until_loaded(true);
    let _ = std::fs::remove_dir_all(dir.parent().unwrap());
}

#[cfg(target_os = "linux")]
#[test]
fn wayland_dnd_in_process_mock_server_delivers_drop_without_races_or_fd_leaks() {
    use crate::wayland_dnd::WaylandDnd;
    use std::collections::VecDeque;
    use std::io::Write;
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::net::UnixStream;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use wayland_client::protocol::{wl_compositor, wl_registry, wl_surface};
    use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};

    fn open_pipe_fd_count() -> usize {
        std::fs::read_dir("/proc/self/fd")
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| std::fs::read_link(e.path()).ok().and_then(|p| p.to_str().map(|s| s.starts_with("pipe:["))).unwrap_or(false))
            .count()
    }

    // Minimal Wayland wire-protocol helpers for the mock server thread.
    fn push_str(buf: &mut Vec<u8>, s: &str) {
        let len = (s.len() + 1) as u32;
        buf.extend_from_slice(&len.to_ne_bytes());
        buf.extend_from_slice(s.as_bytes());
        buf.push(0);
        while !buf.len().is_multiple_of(4) {
            buf.push(0);
        }
    }
    fn build_msg(obj: u32, opcode: u16, body: &[u8]) -> Vec<u8> {
        let size = (8 + body.len()) as u32;
        let mut msg = Vec::with_capacity(size as usize);
        msg.extend_from_slice(&obj.to_ne_bytes());
        msg.extend_from_slice(&((size << 16) | opcode as u32).to_ne_bytes());
        msg.extend_from_slice(body);
        msg
    }
    fn send_msg(sock: &UnixStream, msg: &[u8]) {
        let mut sent = 0;
        while sent < msg.len() {
            let n = unsafe { libc::send(sock.as_raw_fd(), msg[sent..].as_ptr().cast(), msg.len() - sent, libc::MSG_NOSIGNAL) };
            assert!(n > 0, "mock server send failed: {}", std::io::Error::last_os_error());
            sent += n as usize;
        }
    }
    fn recv_chunk(sock: &UnixStream, out: &mut Vec<u8>, fds: &mut VecDeque<OwnedFd>) -> bool {
        let mut pfd = libc::pollfd { fd: sock.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        let pr = unsafe { libc::poll(&mut pfd, 1, 50) };
        if pr <= 0 {
            return false;
        }
        let mut data = [0u8; 4096];
        let mut iov = libc::iovec { iov_base: data.as_mut_ptr().cast(), iov_len: data.len() };
        let mut cbuf = [0u8; 256];
        let mut hdr: libc::msghdr = unsafe { std::mem::zeroed() };
        hdr.msg_iov = &mut iov;
        hdr.msg_iovlen = 1;
        hdr.msg_control = cbuf.as_mut_ptr().cast();
        hdr.msg_controllen = cbuf.len();
        let n = unsafe { libc::recvmsg(sock.as_raw_fd(), &mut hdr, libc::MSG_CMSG_CLOEXEC) };
        if n <= 0 {
            return false;
        }
        out.extend_from_slice(&data[..n as usize]);
        unsafe {
            let mut cmsg = libc::CMSG_FIRSTHDR(&hdr);
            while !cmsg.is_null() {
                if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                    let count = ((*cmsg).cmsg_len - libc::CMSG_LEN(0) as usize) / std::mem::size_of::<RawFd>();
                    let ptr = libc::CMSG_DATA(cmsg) as *const RawFd;
                    for i in 0..count {
                        let fd = std::ptr::read_unaligned(ptr.add(i));
                        fds.push_back(OwnedFd::from_raw_fd(fd));
                    }
                }
                cmsg = libc::CMSG_NXTHDR(&hdr, cmsg);
            }
        }
        true
    }
    fn read_u32(b: &[u8], off: usize) -> u32 {
        u32::from_ne_bytes(b[off..off + 4].try_into().unwrap())
    }
    fn read_str(b: &[u8], off: usize) -> (String, usize) {
        let len = read_u32(b, off) as usize;
        if len == 0 {
            return (String::new(), off + 4);
        }
        let s = String::from_utf8_lossy(&b[off + 4..off + 4 + len - 1]).into_owned();
        let padded = (len + 3) & !3;
        (s, off + 4 + padded)
    }

    let (client_sock, server_sock) = UnixStream::pair().unwrap();
    let stop_server = Arc::new(AtomicBool::new(false));
    let stop_srv = stop_server.clone();
    let finishes = Arc::new(AtomicUsize::new(0));
    let finishes_srv = finishes.clone();
    let destroys = Arc::new(AtomicUsize::new(0));
    let destroys_srv = destroys.clone();

    let server_thread = std::thread::spawn(move || {
        let mut buf = Vec::new();
        let mut fds = VecDeque::new();
        let mut compositor_id = 0u32;
        let mut target_surface_id = 0u32;
        let mut other_surface_id = 0u32;
        let mut ddm_id = 0u32;
        let mut data_device_id = 0u32;
        let mut next_server_id = 0xFF00_0000u32;
        let mut sent_scenario = false;
        let mut stage = 0usize; // 50 valid drops and one unusable URI
        let mut active_offer_id = 0u32;
        let mut pending_payload = String::new();

        let send_offer_enter = |sock: &UnixStream, dd: u32, oid: u32, surface: u32, serial: u32, include_uri: bool| {
            // wl_data_device.data_offer(oid)
            send_msg(sock, &build_msg(dd, 0, &oid.to_ne_bytes()));
            // wl_data_offer.offer(...)
            if include_uri {
                let mut b = Vec::new();
                push_str(&mut b, "text/plain");
                send_msg(sock, &build_msg(oid, 0, &b));
                b.clear();
                push_str(&mut b, "text/uri-list");
                send_msg(sock, &build_msg(oid, 0, &b));
            } else {
                let mut b = Vec::new();
                push_str(&mut b, "text/plain");
                send_msg(sock, &build_msg(oid, 0, &b));
            }
            // wl_data_offer.source_actions(Copy | Move = 3)
            send_msg(sock, &build_msg(oid, 1, &3u32.to_ne_bytes()));
            // wl_data_device.enter(serial, surface, x, y, offer)
            let mut b = Vec::new();
            b.extend_from_slice(&serial.to_ne_bytes());
            b.extend_from_slice(&surface.to_ne_bytes());
            b.extend_from_slice(&0i32.to_ne_bytes());
            b.extend_from_slice(&0i32.to_ne_bytes());
            b.extend_from_slice(&oid.to_ne_bytes());
            send_msg(sock, &build_msg(dd, 1, &b));
        };

        while !stop_srv.load(Ordering::Relaxed) {
            if data_device_id != 0 && target_surface_id != 0 && other_surface_id != 0 && !sent_scenario {
                sent_scenario = true;
                // 1. Send 25 clipboard Selection offers (must be destroyed immediately, zero leak).
                for _ in 0..25 {
                    let oid = next_server_id;
                    next_server_id += 1;
                    send_msg(&server_sock, &build_msg(data_device_id, 0, &oid.to_ne_bytes()));
                    send_msg(&server_sock, &build_msg(data_device_id, 5, &oid.to_ne_bytes()));
                }
                // 2. Enter + Leave on the OTHER surface 10 times (must be ignored & destroyed on leave).
                for k in 0..10u32 {
                    let other_oid = next_server_id;
                    next_server_id += 1;
                    send_offer_enter(&server_sock, data_device_id, other_oid, other_surface_id, 10 + k, true);
                    send_msg(&server_sock, &build_msg(data_device_id, 2, &[])); // leave
                }

                // 3. Kick off first real drop on target_surface.
                active_offer_id = next_server_id;
                next_server_id += 1;
                pending_payload = "file:///home/swaits/Pictures/River%27s%20Traditions%20Presentation/ACBF144E-BBEF-439F-9970-9F527CE4C5D9.JPG\r\n".into();
                send_offer_enter(&server_sock, data_device_id, active_offer_id, target_surface_id, 100, true);
            }

            if !recv_chunk(&server_sock, &mut buf, &mut fds) {
                continue;
            }
            while buf.len() >= 8 {
                let obj = read_u32(&buf, 0);
                let word1 = read_u32(&buf, 4);
                let size = (word1 >> 16) as usize;
                let opcode = (word1 & 0xFFFF) as u16;
                if size < 8 || buf.len() < size {
                    break;
                }
                let body = buf[8..size].to_vec();
                buf.drain(..size);

                if obj == 1 && opcode == 0 {
                    // wl_display.sync(cb) -> wl_callback.done(0) + wl_display.delete_id(cb)
                    let cb = read_u32(&body, 0);
                    send_msg(&server_sock, &build_msg(cb, 0, &0u32.to_ne_bytes()));
                    send_msg(&server_sock, &build_msg(1, 1, &cb.to_ne_bytes()));
                } else if obj == 1 && opcode == 1 {
                    // wl_display.get_registry(reg_id) -> advertise compositor, ddm v3, seat v5
                    let reg = read_u32(&body, 0);
                    for (name, iface, ver) in [(1u32, "wl_compositor", 4u32), (2, "wl_data_device_manager", 3), (3, "wl_seat", 5)] {
                        let mut b = Vec::new();
                        b.extend_from_slice(&name.to_ne_bytes());
                        push_str(&mut b, iface);
                        b.extend_from_slice(&ver.to_ne_bytes());
                        send_msg(&server_sock, &build_msg(reg, 0, &b));
                    }
                } else if opcode == 0 && body.len() >= 16 && obj != active_offer_id && obj != compositor_id {
                    // wl_registry.bind(name, iface, ver, new_id)
                    let (iface, next_off) = read_str(&body, 4);
                    if next_off + 8 <= body.len() {
                        let new_id = read_u32(&body, next_off + 4);
                        match iface.as_str() {
                            "wl_compositor" => compositor_id = new_id,
                            "wl_data_device_manager" => ddm_id = new_id,
                            _ => {}
                        }
                    }
                } else if obj == compositor_id && opcode == 0 {
                    // wl_compositor.create_surface(id)
                    let sid = read_u32(&body, 0);
                    if target_surface_id == 0 {
                        target_surface_id = sid;
                    } else {
                        other_surface_id = sid;
                    }
                } else if obj == ddm_id && opcode == 1 {
                    // wl_data_device_manager.get_data_device(id, seat)
                    data_device_id = read_u32(&body, 0);
                } else if obj == active_offer_id && opcode == 4 {
                    // wl_data_offer.set_actions(dnd_actions, preferred) -> send action(Copy) then drop!
                    let dnd_actions = read_u32(&body, 0);
                    let preferred = read_u32(&body, 4);
                    assert_eq!(dnd_actions, 1, "must only accept Copy (never Move!)");
                    assert_eq!(preferred, 1, "preferred action must be Copy");
                    send_msg(&server_sock, &build_msg(active_offer_id, 2, &1u32.to_ne_bytes())); // action(Copy)
                    send_msg(&server_sock, &build_msg(data_device_id, 4, &[])); // wl_data_device.drop
                } else if obj == active_offer_id && opcode == 1 {
                    // wl_data_offer.receive(mime, fd)
                    let (mime, _) = read_str(&body, 0);
                    assert_eq!(mime, "text/uri-list");
                    let write_fd = fds.pop_front().expect("receive must pass pipe fd");
                    let mut wf = std::fs::File::from(write_fd);
                    wf.write_all(pending_payload.as_bytes()).unwrap();
                    drop(wf);
                } else if obj >= 0xFF00_0000 && opcode == 3 {
                    // wl_data_offer.finish
                    finishes_srv.fetch_add(1, Ordering::Relaxed);
                } else if obj >= 0xFF00_0000 && opcode == 2 {
                    // wl_data_offer.destroy
                    destroys_srv.fetch_add(1, Ordering::Relaxed);
                    if obj == active_offer_id {
                        stage += 1;
                        if stage < 51 {
                            active_offer_id = next_server_id;
                            next_server_id += 1;
                            pending_payload = if stage == 25 { "file://remote/not-local.JPG\r\n".into() } else { format!("file:///tmp/batch_{stage:02}%20photo.JPG\r\n") };
                            send_offer_enter(&server_sock, data_device_id, active_offer_id, target_surface_id, 100 + stage as u32, true);
                        }
                    }
                }
            }
        }
    });

    // Host ("winit") side on the same wl_display: binds wl_compositor and creates two wl_surfaces.
    struct HostState {
        compositor: Option<wl_compositor::WlCompositor>,
    }
    impl Dispatch<wl_registry::WlRegistry, ()> for HostState {
        fn event(state: &mut Self, reg: &wl_registry::WlRegistry, ev: wl_registry::Event, _: &(), _: &Connection, qh: &QueueHandle<Self>) {
            if let wl_registry::Event::Global { name, interface, version } = ev
                && interface == "wl_compositor"
            {
                state.compositor = Some(reg.bind::<wl_compositor::WlCompositor, _, _>(name, version.min(4), qh, ()));
            }
        }
    }
    impl Dispatch<wl_compositor::WlCompositor, ()> for HostState {
        fn event(_: &mut Self, _: &wl_compositor::WlCompositor, _: wl_compositor::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    }
    impl Dispatch<wl_surface::WlSurface, ()> for HostState {
        fn event(_: &mut Self, _: &wl_surface::WlSurface, _: wl_surface::Event, _: &(), _: &Connection, _: &QueueHandle<Self>) {}
    }

    let main_conn = Connection::from_socket(client_sock).unwrap();
    let mut main_eq = main_conn.new_event_queue::<HostState>();
    let main_qh = main_eq.handle();
    let _reg = main_conn.display().get_registry(&main_qh, ());
    let mut host_state = HostState { compositor: None };
    main_eq.roundtrip(&mut host_state).unwrap();
    let comp = host_state.compositor.as_ref().expect("mock compositor bound");
    let target_surface = comp.create_surface(&main_qh, ());
    let other_surface = comp.create_surface(&main_qh, ());
    main_conn.flush().unwrap();

    // Baseline pipe FD count before launching WaylandDnd + 50 drops (150 pipe fds total).
    let pipes_before = open_pipe_fd_count();

    // Simulate winit's concurrent main-thread prepare_read + poll + read loop on the SAME wl_display!
    let stop_host = Arc::new(AtomicBool::new(false));
    let stop_h = stop_host.clone();
    let host_thread = std::thread::spawn(move || {
        while !stop_h.load(Ordering::Relaxed) {
            let _ = main_eq.flush();
            let _ = main_eq.dispatch_pending(&mut host_state);
            if let Some(guard) = main_eq.prepare_read() {
                let mut pfd = libc::pollfd { fd: guard.connection_fd().as_raw_fd(), events: libc::POLLIN, revents: 0 };
                let r = unsafe { libc::poll(&mut pfd, 1, 20) };
                if r > 0 && (pfd.revents & libc::POLLIN) != 0 {
                    let _ = guard.read();
                    let _ = main_eq.dispatch_pending(&mut host_state);
                } else {
                    drop(guard);
                }
            }
        }
    });

    let repaints = Arc::new(AtomicUsize::new(0));
    let repaints_cb = repaints.clone();
    let mut dnd = unsafe {
        WaylandDnd::start_raw(
            main_conn.backend().display_ptr().cast(),
            target_surface.id().as_ptr().cast(),
            Box::new(move || {
                repaints_cb.fetch_add(1, Ordering::Relaxed);
            }),
        )
    };

    let mut received = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(5);
    while received.len() < 50 && Instant::now() < deadline {
        if let Some(p) = dnd.try_recv() {
            received.push(p);
        } else {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    // Stop DnD BEFORE stopping host/display (same lifecycle order as App::on_exit).
    dnd.stop();
    drop(dnd);
    stop_host.store(true, Ordering::Relaxed);
    host_thread.join().unwrap();
    stop_server.store(true, Ordering::Relaxed);
    server_thread.join().unwrap();

    // Keep surfaces & main_conn alive until after dnd + host_thread joined!
    drop(other_surface);
    drop(target_surface);
    drop(main_conn);

    assert_eq!(received.len(), 50, "expected 50 drops delivered via mock Wayland server, got {}", received.len());
    assert_eq!(received[0], PathBuf::from("/home/swaits/Pictures/River's Traditions Presentation/ACBF144E-BBEF-439F-9970-9F527CE4C5D9.JPG"));
    assert_eq!(received[49], PathBuf::from("/tmp/batch_50 photo.JPG"));
    assert!(repaints.load(Ordering::Relaxed) >= 50, "expected repaint callback on every drop");
    assert_eq!(finishes.load(Ordering::Relaxed), 50, "only a delivered v3 drop must call wl_data_offer.finish");
    assert!(destroys.load(Ordering::Relaxed) >= 86, "all 25 selection + 10 other-surface + 51 drop offers must be destroyed");

    // 50 drops allocate 150 pipe FDs (+2 wake pipe FDs); even a 1-FD/drop leak adds >=50 FDs.
    let pipes_after = open_pipe_fd_count();
    assert!(pipes_after <= pipes_before + 6, "pipe FD leak detected across 50 drops: before={pipes_before}, after={pipes_after}");
}

#[test]
fn printer_profile_must_also_support_proofing() {
    let mut bytes = CP1200.to_vec();
    for i in 0..u32::from_be_bytes(bytes[128..132].try_into().unwrap()) as usize {
        let at = 132 + 12 * i;
        if &bytes[at..at+3] == b"A2B" { bytes[at] = b'X'; }
    }
    assert!(usable_destination(&bytes));
    assert!(crate::profiles::validate(&bytes).is_err());
}

#[test]
fn hidden_green_does_not_switch_intent() {
    let mut media = crate::canvas::caps_from_ppd(&String::from_utf8_lossy(include_bytes!("../tests/fixtures/canon_selphy_cp1500_gutenprint.ppd"))).unwrap().media.remove(0);
    let mut previous = None;
    for n in [5, 6] {
        let img = Image { w: 100, h: 100, rgb: (0..10000).flat_map(|i| if i % 100 < n { [0,65535,0] } else { [32*257;3] }).collect(), icc: None, note: None };
        let plan = Plan::new(img.into(), &media, Some(CP1200.to_vec()), false).unwrap();
        assert_eq!(plan.intent, Intent::RelativeColorimetric);
        let mut lay = identity_layout(50, 50);
        lay.src.x = 25.0;
        lay.src.y = 25.0;
        let crop = proof_crop(&Proxy::new(&plan.image).unwrap(), &plan.image, 0, &lay, true);
        assert_eq!(clipped_share(&crop, CP1200).unwrap(), 0.0);
        let proof = proof_display(&crop, None, CP1200, plan.intent, false).unwrap();
        assert_eq!(proof.paper, None);
        let paper = proof_display(&crop, None, CP1200, plan.intent, true).unwrap();
        assert!(paper.paper.is_some());
        let bytes = render_page(&plan.image, &lay, plan.printer.as_deref(), plan.intent).unwrap();
        let back: Transform<[u8;3], [u8;3]> = Transform::new(&Profile::new_icc(CP1200).unwrap(), PixelFormat::RGB_8, &Profile::new_srgb(), PixelFormat::RGB_8, Intent::RelativeColorimetric).unwrap();
        let mut expected = vec![[0;3]; 2500];
        back.transform_pixels(bytes.as_chunks::<3>().0, &mut expected);
        assert!(proof.rgba.chunks_exact(4).zip(expected).all(|(p,q)| p[..3] == q));
        if let Some(old) = previous.replace(bytes.clone()) { assert_eq!(bytes, old); }
        assert_eq!(Plan::new(plan.image.clone(), &media, Some(CP1200.to_vec()), true).unwrap().intent, Intent::Perceptual);
        media.raw_color_option = false;
        assert!(Plan::new(plan.image.clone(), &media, Some(CP1200.to_vec()), false).is_err());
        media.raw_color_option = true;
    }
}
fn media_col(w: i32, h: i32, src: &str, ty: &str) -> ipp::value::IppValue {
    use ipp::value::IppValue;
    let k = |s: &str| s.parse().unwrap();
    let mut size = std::collections::BTreeMap::new();
    size.insert(k("x-dimension"), IppValue::new_integer(w));
    size.insert(k("y-dimension"), IppValue::new_integer(h));
    let mut m = std::collections::BTreeMap::new();
    m.insert(k("media-size"), IppValue::Collection(size));
    m.insert(k("media-source"), IppValue::new_keyword(src).unwrap());
    m.insert(k("media-type"), IppValue::new_keyword(ty).unwrap());
    IppValue::Collection(m)
}

fn caps_with(db: Vec<ipp::value::IppValue>, ready: Vec<ipp::value::IppValue>) -> cups::Caps {
    use ipp::{attribute::*, model::DelimiterTag, value::IppValue};
    let mut a = IppAttributes::new();
    a.add(DelimiterTag::PrinterAttributes, IppAttribute::with_name("media-col-database", IppValue::Array(db)).unwrap());
    if !ready.is_empty() {
        a.add(DelimiterTag::PrinterAttributes, IppAttribute::with_name("media-col-ready", IppValue::Array(ready)).unwrap());
    }
    cups::parse_caps(&a)
}

/// Same size listed with different sources and types: one size in the dropdown, and its source and type always come
/// from one record (the loaded one when it matches), never a mix of two.
#[test]
fn same_size_records_are_never_merged_into_a_hybrid() {
    let db = || vec![media_col(10160, 15240, "main", "stationery"), media_col(10160, 15240, "photo", "photographic-glossy"), media_col(10160, 15240, "main", "photographic-matte"), media_col(21000, 29700, "main", "stationery")];
    let st = |c: &cups::Caps, i: usize| (c.media[i].source.clone().unwrap(), c.media[i].media_type.clone().unwrap());
    // nothing loaded: the first record, intact
    let c = caps_with(db(), vec![]);
    assert_eq!(c.media.len(), 2, "size dedup kept");
    assert_eq!(st(&c, 0), ("main".into(), "stationery".into()));
    for (rs, rt, want) in [("photo", "photographic-glossy", ("photo", "photographic-glossy")), ("main", "photographic-matte", ("main", "photographic-matte")), ("main", "stationery", ("main", "stationery")), ("rear", "photographic-matte", ("main", "photographic-matte"))] {
        let c = caps_with(db(), vec![media_col(10160, 15240, rs, rt)]);
        assert_eq!((c.ready, c.ready_type.as_deref(), c.ready_source.as_deref()), (Some((10160, 15240)), Some(rt), Some(rs)), "ready size, type and source from one record");
        assert_eq!(st(&c, 0), (want.0.into(), want.1.into()), "loaded {rs}/{rt}");
        assert_eq!(st(&c, 1), ("main".into(), "stationery".into()), "other size untouched");
    }
    // loaded paper of another size leaves 4x6 on its first record
    let c = caps_with(db(), vec![media_col(21000, 29700, "main", "stationery")]);
    assert_eq!(st(&c, 0), ("main".into(), "stationery".into()));
    // a loaded type no record of the size offers: first record, never the loaded type grafted on
    let c = caps_with(db(), vec![media_col(10160, 15240, "photo", "labels")]);
    assert_eq!(st(&c, 0), ("main".into(), "stationery".into()));
}

#[test]
fn raw_color_needs_every_value_in_the_ppd() {
    let ppd = String::from_utf8_lossy(&std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/canon_selphy_cp1500_gutenprint.ppd")).unwrap()).into_owned();
    assert!(crate::canvas::has_raw_color_options(&ppd));
    for gone in ["*StpColorCorrection Raw/Raw: \"\"", "*StpLegacyDyesubGamma False/No: \"\"", "*ColorModel RGB/RGB Color:"] {
        let cut: String = ppd.lines().filter(|l| !l.starts_with(gone)).map(|l| format!("{l}\n")).collect();
        assert_ne!(cut.len(), ppd.len(), "{gone} present in fixture");
        assert!(!crate::canvas::has_raw_color_options(&cut), "without {gone}");
    }
}

#[test]
fn substituted_job_attributes_are_named() {
    use ipp::{attribute::*, model::*, value::IppValue};
    let sent = vec![IppAttribute::with_name("media", IppValue::new_keyword("na_index-4x6_4x6in").unwrap()).unwrap(), IppAttribute::with_name("copies", IppValue::new_integer(1)).unwrap()];
    let mut r = ipp::request::IppRequestResponse::new_response(IppVersion::v1_1(), StatusCode::SuccessfulOkIgnoredOrSubstitutedAttributes, 1).unwrap();
    r.attributes_mut().add(DelimiterTag::UnsupportedAttributes, IppAttribute::with_name("media", IppValue::new_keyword("iso_a4_210x297mm").unwrap()).unwrap());
    assert_eq!(cups::substituted(&r, &sent), ["media"]);
    let ok = ipp::request::IppRequestResponse::new_response(IppVersion::v1_1(), StatusCode::SuccessfulOk, 1).unwrap();
    assert!(cups::substituted(&ok, &sent).is_empty());
}
