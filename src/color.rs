//! Color pipeline: embedded profile -> linear working space (resample here) -> printer/sRGB -> dither.

use crate::imgio::Image;
use crate::layout::{Layout, Rect};
use rayon::prelude::*;
use lcms2::{CIExyY, CIExyYTRIPLE, Flags, Intent, PixelFormat, Profile, ThreadContext, ToneCurve, Transform};

const PROXY_EDGE: usize = 1600;

type Prof = Profile<ThreadContext>;
type PrimXy = ((f64, f64), (f64, f64), (f64, f64));
pub type Primaries = (PrimXy, (f64, f64));

pub const REC709: Primaries = (((0.64, 0.33), (0.30, 0.60), (0.15, 0.06)), (0.3127, 0.3290));
pub const ADOBE_RGB: Primaries = (((0.64, 0.33), (0.21, 0.71), (0.15, 0.06)), (0.3127, 0.3290));
pub const BT2020: Primaries = (((0.708, 0.292), (0.170, 0.797), (0.131, 0.046)), (0.3127, 0.3290));
pub const P3: Primaries = (((0.680, 0.320), (0.265, 0.690), (0.150, 0.060)), (0.3127, 0.3290));
pub const PROPHOTO: Primaries = (((0.7347, 0.2653), (0.1596, 0.8404), (0.0366, 0.0001)), (0.3457, 0.3585));

#[derive(Clone, Copy)]
pub enum Curve {
    Srgb,
    Gamma(f64),
    Linear,
    /// Inverse of the ITU-R BT.709 OETF (H.273 transfers 1, 6, 14, 15).
    Bt709,
    /// Inverse of the SMPTE 240M OETF (H.273 transfer 7).
    Smpte240,
}

fn tone(c: Curve) -> Option<ToneCurve> {
    match c {
        Curve::Linear => Some(ToneCurve::new(1.0)),
        Curve::Gamma(g) => Some(ToneCurve::new(g)),
        // IEC 61966-2.1 parametric type 4
        // V = 1.099 L^0.45 - 0.099 (L >= 0.018), 4.5 L below; decoded: L = ((V + 0.099) / 1.099)^(1/0.45), V / 4.5 below 0.081
        Curve::Bt709 => ToneCurve::new_parametric(4, &[1.0 / 0.45, 1.0 / 1.099, 0.099 / 1.099, 1.0 / 4.5, 0.081]).ok(),
        // V = 1.1115 L^0.45 - 0.1115 (L >= 0.0228), 4 L below
        Curve::Smpte240 => ToneCurve::new_parametric(4, &[1.0 / 0.45, 1.0 / 1.1115, 0.1115 / 1.1115, 0.25, 0.0913]).ok(),
        Curve::Srgb => ToneCurve::new_parametric(4, &[2.4, 1.0 / 1.055, 0.055 / 1.055, 1.0 / 12.92, 0.04045]).ok(),
    }
}

fn rgb_profile(ctx: &ThreadContext, p: Primaries, c: Curve) -> Option<Prof> {
    let ((r, g, b), w) = p;
    let xy = |v: (f64, f64)| CIExyY { x: v.0, y: v.1, Y: 1.0 };
    let prim = CIExyYTRIPLE { Red: xy(r), Green: xy(g), Blue: xy(b) };
    let t = tone(c)?;
    Profile::new_rgb_context(ctx, &xy(w), &prim, &[&t, &t, &t]).ok()
}

pub fn rgb_profile_bytes(p: Primaries, c: Curve) -> Option<Vec<u8>> {
    rgb_profile(&ThreadContext::new(), p, c)?.icc().ok()
}

/// Display name of an ICC profile, if it has one.
pub fn profile_description(icc: &[u8]) -> Option<String> {
    let p = Profile::new_icc(icc).ok()?;
    p.info(lcms2::InfoType::Description, lcms2::Locale::none())
}

pub fn is_rgb(icc: &[u8]) -> bool {
    Profile::new_icc(icc).is_ok_and(|p| p.color_space() == lcms2::ColorSpaceSignature::RgbData)
}

/// An immutable photo and output route. Preview and print always use the same transform.
#[derive(Clone)]
pub struct Plan {
    pub image: std::sync::Arc<Image>,
    pub media: crate::cups::Media,
    pub printer: Option<std::sync::Arc<[u8]>>,
    pub intent: Intent,
}

impl Plan {
    pub fn new(image: std::sync::Arc<Image>, media: &crate::cups::Media, printer: Option<Vec<u8>>, perceptual: bool) -> Result<Self, String> {
        if let Some(icc) = &printer {
            if !media.raw_color_option || media.canvas_pt.is_none() {
                return Err("Cannot disable printer color correction. Choose standard sRGB.".into());
            }
            crate::profiles::validate(icc)?;
        }
        let intent = if perceptual && printer.is_some() { Intent::Perceptual } else { Intent::RelativeColorimetric };
        Ok(Self { image, media: media.clone(), printer: printer.map(Into::into), intent })
    }
}

fn load_or_srgb(ctx: &ThreadContext, icc: Option<&[u8]>) -> Prof {
    icc.filter(|d| is_rgb(d))
        .and_then(|d| Profile::new_icc_context(ctx, d).ok())
        .unwrap_or_else(|| Profile::new_srgb_context(ctx))
}

/// An RGB profile that parses and builds the source -> working-space transform (so loading can never fail later).
pub fn usable_source(icc: &[u8]) -> bool {
    let ctx = ThreadContext::new();
    let Ok(p) = Profile::new_icc_context(&ctx, icc) else { return false };
    p.color_space() == lcms2::ColorSpaceSignature::RgbData
        && Transform::<[u16; 3], [f32; 3], ThreadContext>::new_flags_context(ctx.clone(), &p, PixelFormat::RGB_16, &working(&ctx), PixelFormat::RGB_FLT, Intent::RelativeColorimetric, Flags::default()).is_ok()
}

/// Can the working space be converted into this profile for printing (both intents the print path may choose)?
pub fn usable_destination(icc: &[u8]) -> bool {
    let ctx = ThreadContext::new();
    let Ok(p) = Profile::new_icc_context(&ctx, icc) else { return false };
    [Intent::RelativeColorimetric, Intent::Perceptual].into_iter().all(|intent| {
        Transform::<[f32; 3], [u16; 3], ThreadContext>::new_flags_context(ctx.clone(), &working(&ctx), PixelFormat::RGB_FLT, &p, PixelFormat::RGB_16, intent, Flags::BLACKPOINT_COMPENSATION)
            .map(|t| {
                let mut out = [[0u16; 3]];
                t.transform_pixels(&[[0.2f32, 0.3, 0.4]], &mut out);
                true
            })
            .unwrap_or(false)
    })
}

fn working(ctx: &ThreadContext) -> Prof {
    rgb_profile(ctx, PROPHOTO, Curve::Linear).expect("working profile")
}

// ---------------------------------------------------------------- resampling

fn lanczos3(x: f64) -> f64 {
    if x.abs() >= 3.0 {
        0.0
    } else if x.abs() < 1e-9 {
        1.0
    } else {
        let px = std::f64::consts::PI * x;
        3.0 * px.sin() * (px / 3.0).sin() / (px * px)
    }
}

/// For each output index: first source index and normalized weights.
fn weights(start: f64, len: f64, dst: usize, src: usize) -> Vec<(usize, Vec<f32>)> {
    let scale = len / dst as f64;
    let f = scale.max(1.0);
    (0..dst)
        .map(|d| {
            let c = start + (d as f64 + 0.5) * scale;
            let lo = ((c - 3.0 * f - 0.5).ceil().max(0.0)) as usize;
            let hi = (((c + 3.0 * f - 0.5).floor()) as isize).min(src as isize - 1).max(lo as isize) as usize;
            let mut w: Vec<f64> = (lo..=hi).map(|i| lanczos3((i as f64 + 0.5 - c) / f)).collect();
            let s: f64 = w.iter().sum();
            if s.abs() < 1e-12 {
                w = vec![0.0; w.len()];
                w[(c as usize).saturating_sub(lo).min(hi - lo)] = 1.0;
            } else {
                w.iter_mut().for_each(|v| *v /= s);
            }
            (lo, w.into_iter().map(|v| v as f32).collect())
        })
        .collect()
}

/// Horizontal pass for one source row.
fn hpass(row: &[f32], wx: &[(usize, Vec<f32>)], o: &mut [f32]) {
    for (x, (lo, w)) in wx.iter().enumerate() {
        let mut acc = [0f32; 3];
        for (k, wk) in w.iter().enumerate() {
            let p = &row[(lo + k) * 3..][..3];
            acc[0] += p[0] * wk;
            acc[1] += p[1] * wk;
            acc[2] += p[2] * wk;
        }
        o[x * 3..x * 3 + 3].copy_from_slice(&acc);
    }
}

/// Vertical pass for one output row.
fn vpass(y: usize, wy: &[(usize, Vec<f32>)], mid: &[f32], y0: usize, dw: usize, o: &mut [f32]) {
    let (lo, w) = &wy[y];
    for (k, wk) in w.iter().enumerate() {
        let r = &mid[(lo + k - y0) * dw * 3..][..dw * 3];
        for (a, b) in o.iter_mut().zip(r) {
            *a += b * wk;
        }
    }
}

fn row_span(wy: &[(usize, Vec<f32>)]) -> (usize, usize) {
    (wy.iter().map(|(lo, _)| *lo).min().unwrap_or(0), wy.iter().map(|(lo, w)| lo + w.len()).max().unwrap_or(0))
}

/// Lanczos3 resample of region `src` of a linear-light RGB f32 image supplied row by row.
pub fn resample(get_row: &mut dyn FnMut(usize, &mut [f32]), sw: usize, sh: usize, src: Rect, dw: usize, dh: usize) -> Vec<f32> {
    let (wx, wy) = (weights(src.x, src.w, dw, sw), weights(src.y, src.h, dh, sh));
    let (y0, y1) = row_span(&wy);
    let mut mid = vec![0f32; (y1 - y0) * dw * 3];
    let mut row = vec![0f32; sw * 3];
    for y in y0..y1 {
        get_row(y, &mut row);
        hpass(&row, &wx, &mut mid[(y - y0) * dw * 3..][..dw * 3]);
    }
    let mut out = vec![0f32; dw * dh * 3];
    for (y, o) in out.chunks_exact_mut(dw * 3).enumerate() {
        vpass(y, &wy, &mid, y0, dw, o);
    }
    out
}

/// Creates a per-task row reader (each owns its own lcms transform).
pub type RowMaker<'a> = dyn Fn() -> Result<RowFn<'a>, String> + Sync + 'a;
pub type RowFn<'a> = Box<dyn FnMut(usize, &mut [f32]) + 'a>;

fn bands(n: usize) -> usize {
    n.div_ceil(rayon::current_num_threads() * 2).max(1)
}

/// Same result as [`resample`] (bit for bit), with both passes spread over all cores. `make_rows` is called once
/// per band of rows, so each task gets its own color transform.
pub fn resample_par(make_rows: &RowMaker, sw: usize, sh: usize, src: Rect, dw: usize, dh: usize) -> Result<Vec<f32>, String> {
    let (wx, wy) = (weights(src.x, src.w, dw, sw), weights(src.y, src.h, dh, sh));
    let (y0, y1) = row_span(&wy);
    let mut mid = vec![0f32; (y1 - y0) * dw * 3];
    let band = bands(y1 - y0);
    mid.par_chunks_mut(band * dw * 3).enumerate().try_for_each(|(b, chunk)| -> Result<(), String> {
        let mut rows = make_rows()?;
        let mut row = vec![0f32; sw * 3];
        for (i, o) in chunk.chunks_exact_mut(dw * 3).enumerate() {
            rows(y0 + b * band + i, &mut row);
            hpass(&row, &wx, o);
        }
        Ok(())
    })?;
    let mut out = vec![0f32; dw * dh * 3];
    let band = bands(dh);
    out.par_chunks_mut(band * dw * 3).enumerate().for_each(|(b, chunk)| {
        for (i, o) in chunk.chunks_exact_mut(dw * 3).enumerate() {
            vpass(b * band + i, &wy, &mid, y0, dw, o);
        }
    });
    Ok(out)
}

// ------------------------------------------------------------------ pipeline

/// Image downsampled in linear working space, for previews and the gamut check.
pub struct Proxy {
    pub w: usize,
    pub h: usize,
    pub data: Vec<f32>,
    pub scale: f64,
    /// About 100 000 unaveraged converted pixels spread over the whole photo; the gamut check reads these so fine
    /// saturated detail is not averaged away. Empty: the gamut check samples `data`.
    pub sample: Vec<[f32; 3]>,
}

fn source_rows<'a>(img: &'a Image, ctx: &ThreadContext) -> Result<RowFn<'a>, String> {
    let src = load_or_srgb(ctx, img.icc.as_deref());
    let tr: Transform<[u16; 3], [f32; 3], ThreadContext> =
        Transform::new_flags_context(ctx.clone(), &src, PixelFormat::RGB_16, &working(ctx), PixelFormat::RGB_FLT, Intent::RelativeColorimetric, Flags::default())
            .map_err(|e| e.to_string())?;
    let w = img.w;
    Ok(Box::new(move |y: usize, out: &mut [f32]| {
        let inp: &[[u16; 3]] = bytemuck_cast(&img.rgb[y * w * 3..(y + 1) * w * 3]);
        let out: &mut [[f32; 3]] = bytemuck_cast_mut(out);
        tr.transform_pixels(inp, out);
    }))
}

fn bytemuck_cast<T, const N: usize>(s: &[T]) -> &[[T; N]] {
    assert!(s.len().is_multiple_of(N));
    // SAFETY: [T; N] has the same layout as N consecutive T.
    unsafe { std::slice::from_raw_parts(s.as_ptr().cast(), s.len() / N) }
}

fn bytemuck_cast_mut<T, const N: usize>(s: &mut [T]) -> &mut [[T; N]] {
    assert!(s.len().is_multiple_of(N));
    // SAFETY: as above.
    unsafe { std::slice::from_raw_parts_mut(s.as_mut_ptr().cast(), s.len() / N) }
}

/// Source -> working split as per-channel tone tables then one 3x3 matrix (matrix/TRC profiles), so averaging can
/// happen in linear source light before any color conversion: working = m * (lut(code) - lut(0)) + off.
struct Shaper {
    lut: [Vec<f32>; 3],
    m: [[f32; 3]; 3],
    off: [f32; 3],
}

fn full_transform(ctx: &ThreadContext, src: &Prof) -> Result<Transform<[u16; 3], [f32; 3], ThreadContext>, String> {
    Transform::new_flags_context(ctx.clone(), src, PixelFormat::RGB_16, &working(ctx), PixelFormat::RGB_FLT, Intent::RelativeColorimetric, Flags::default()).map_err(|e| e.to_string())
}

impl Shaper {
    /// `None` unless the profile is matrix/TRC and the split reproduces lcms's own conversion on a probe set.
    fn new(ctx: &ThreadContext, src: &Prof) -> Option<Shaper> {
        use lcms2::{Tag, TagSignature as T};
        if !src.is_matrix_shaper() {
            return None;
        }
        let lut = [T::RedTRCTag, T::GreenTRCTag, T::BlueTRCTag].map(|t| match src.read_tag(t) {
            Tag::ToneCurve(c) => Some((0..=65535u32).map(|v| c.eval(v as f32 / 65535.0)).collect::<Vec<f32>>()),
            _ => None,
        });
        let [Some(r), Some(g), Some(b)] = lut else { return None };
        let lut = [r, g, b];
        let tr = full_transform(ctx, src).ok()?;
        let run = |px: &[[u16; 3]]| {
            let mut o = vec![[0f32; 3]; px.len()];
            tr.transform_pixels(px, &mut o);
            o
        };
        let base = run(&[[0, 0, 0], [65535, 0, 0], [0, 65535, 0], [0, 0, 65535]]);
        let mut m = [[0f32; 3]; 3];
        for j in 0..3 {
            let d = lut[j][65535] - lut[j][0];
            if d.abs() < 1e-6 {
                return None;
            }
            for i in 0..3 {
                m[i][j] = (base[j + 1][i] - base[0][i]) / d;
            }
        }
        let sh = Shaper { lut, m, off: base[0] };
        // verify against lcms on ramps, primaries mixes and pseudo-random codes
        let mut probe: Vec<[u16; 3]> = (0..=64u32).map(|i| [(i * 1023).min(65535) as u16; 3]).collect();
        let mut x = 0x9e37_79b9u32;
        probe.extend((0..512).map(|_| {
            let mut c = [0u16; 3];
            for v in &mut c {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                *v = (x >> 16) as u16;
            }
            c
        }));
        let want = run(&probe);
        let ok = probe.iter().zip(&want).all(|(p, w)| {
            let g = sh.apply(&sh.decode(p));
            (0..3).all(|c| (g[c] - w[c]).abs() <= 2e-3 * w[c].abs().max(0.05))
        });
        ok.then_some(sh)
    }

    fn decode(&self, p: &[u16; 3]) -> [f32; 3] {
        [self.lut[0][p[0] as usize], self.lut[1][p[1] as usize], self.lut[2][p[2] as usize]]
    }

    /// Matrix applied to linear source light (an average of decoded values is still linear source light).
    fn apply(&self, l: &[f32; 3]) -> [f32; 3] {
        let d = [l[0] - self.lut[0][0], l[1] - self.lut[1][0], l[2] - self.lut[2][0]];
        let m = &self.m;
        [0, 1, 2].map(|i| m[i][0] * d[0] + m[i][1] * d[1] + m[i][2] * d[2] + self.off[i])
    }
}

/// Box-average `img` down to `w`x`h`, reading source rows already in some linear-light RGB.
fn box_average(img: &Image, w: usize, h: usize, make_rows: &RowMaker) -> Result<Vec<f32>, String> {
    let mut data = vec![0f32; w * h * 3];
    let xs: Vec<(usize, usize)> = (0..w).map(|x| (x * img.w / w, ((x + 1) * img.w / w).max(x * img.w / w + 1).min(img.w))).collect();
    let band = h.div_ceil(rayon::current_num_threads() * 2).max(1);
    data.par_chunks_mut(band * w * 3).enumerate().try_for_each(|(b, chunk)| -> Result<(), String> {
        let mut rows = make_rows()?;
        let mut lin = vec![0f32; img.w * 3];
        let mut acc = vec![0f32; w * 3];
        for (i, orow) in chunk.chunks_exact_mut(w * 3).enumerate() {
            let y = b * band + i;
            let (y0, y1) = (y * img.h / h, ((y + 1) * img.h / h).max(y * img.h / h + 1).min(img.h));
            acc.fill(0.0);
            for yy in y0..y1 {
                rows(yy, &mut lin);
                for (x, &(x0, x1)) in xs.iter().enumerate() {
                    for px in lin[x0 * 3..x1 * 3].chunks_exact(3) {
                        acc[x * 3] += px[0];
                        acc[x * 3 + 1] += px[1];
                        acc[x * 3 + 2] += px[2];
                    }
                }
            }
            for (x, &(x0, x1)) in xs.iter().enumerate() {
                let n = ((x1 - x0) * (y1 - y0)) as f32;
                for c in 0..3 {
                    orow[x * 3 + c] = acc[x * 3 + c] / n;
                }
            }
        }
        Ok(())
    })?;
    Ok(data)
}

fn sample_index(i: usize, step: usize, total: usize) -> usize {
    (i * step + (i.wrapping_mul(2654435761) >> 7) % step).min(total - 1)
}

impl Proxy {
    /// Preview/gamut proxy: box-average the source down to about the canvas size in linear light (as a lens or a
    /// print would blend it), converting color only on the small result where the profile allows (matrix/TRC: tone
    /// tables decode, then average, then one matrix). LUT profiles sample one point per cell. The print path never
    /// uses this.
    pub fn new(img: &Image) -> Result<Proxy, String> {
        Self::build(img, true)
    }

    fn build(img: &Image, fast: bool) -> Result<Proxy, String> {
        let s = (PROXY_EDGE as f64 / img.w.max(img.h) as f64).min(1.0);
        let (w, h) = (((img.w as f64 * s).round() as usize).max(1), ((img.h as f64 * s).round() as usize).max(1));
        let ctx = ThreadContext::new();
        let src = load_or_srgb(&ctx, img.icc.as_deref());
        let shaper = if fast && s < 1.0 { Shaper::new(&ctx, &src) } else { None };
        let data = match &shaper {
            Some(sh) => {
                let make = || -> Result<RowFn<'_>, String> {
                    Ok(Box::new(move |y: usize, out: &mut [f32]| {
                        let inp: &[[u16; 3]] = bytemuck_cast(&img.rgb[y * img.w * 3..(y + 1) * img.w * 3]);
                        for (o, p) in bytemuck_cast_mut::<f32, 3>(out).iter_mut().zip(inp) {
                            *o = sh.decode(p);
                        }
                    }))
                };
                let mut d = box_average(img, w, h, &make)?;
                d.par_chunks_exact_mut(3).for_each(|px| {
                    let o = sh.apply(&[px[0], px[1], px[2]]);
                    px.copy_from_slice(&o);
                });
                d
            }
            None if fast && s < 1.0 => {
                // A general LUT cannot be split into curves and a matrix. Stratify
                // the sample to avoid locking onto one phase of a repeated pattern.
                let mut pixels = Vec::with_capacity(w * h);
                for y in 0..h {
                    for x in 0..w {
                        let hash = (y * w + x).wrapping_mul(2654435761);
                        let pick = |i: usize, n: usize, full: usize, bits: usize| {
                            let start = i * full / n;
                            start + bits % ((i + 1) * full / n - start)
                        };
                        let ix = pick(x, w, img.w, hash >> 8);
                        let iy = pick(y, h, img.h, hash >> 16);
                        let at = (iy * img.w + ix) * 3;
                        pixels.push([img.rgb[at], img.rgb[at + 1], img.rgb[at + 2]]);
                    }
                }
                let mut data = vec![0.0; w * h * 3];
                full_transform(&ctx, &src)?.transform_pixels(&pixels, bytemuck_cast_mut(&mut data));
                data
            }
            None => box_average(img, w, h, &|| source_rows(img, &ThreadContext::new()))?,
        };
        // unaveraged sample, one pixel per cell of a jittered stride (so stripes cannot hide between the samples)
        let total = img.w * img.h;
        let step = (total / 100_000).max(1);
        let picks: Vec<usize> = (0..total.div_ceil(step)).map(|i| sample_index(i, step, total)).collect();
        let px: Vec<[u16; 3]> = picks.iter().map(|&p| [img.rgb[p * 3], img.rgb[p * 3 + 1], img.rgb[p * 3 + 2]]).collect();
        let mut sample = vec![[0f32; 3]; px.len()];
        full_transform(&ctx, &src)?.transform_pixels(&px, &mut sample);
        Ok(Proxy { w, h, data, scale: w as f64 / img.w as f64, sample })
    }
}

/// A pixel counts as clipped when the printer cannot reproduce its color closer than this (CIEDE2000), after
/// black point compensation has moved the whole tone range into the printer's.
pub const CLIP_DE: f64 = 6.0;

/// Share of pixels the printer cannot reproduce. Each pixel is sent through the printer profile (relative
/// colorimetric + black point compensation, as printed) and read back through the profile's own table; it counts as
/// clipped when that differs by more than [`CLIP_DE`] (CIEDE2000) from the original after the original has been
/// given the same black point compensation (a linear XYZ scale onto the printer's black). Merely dark pixels are
/// therefore not counted; only colors outside what the inks can make are.
pub fn clipped_share(proxy: &Proxy, printer_icc: &[u8]) -> Result<f64, String> {
    use lcms2::{CIELabExt, CIEXYZ, CIEXYZExt};
    const D50: CIEXYZ = CIEXYZ { X: 0.9642, Y: 1.0, Z: 0.8249 };
    let ctx = ThreadContext::new();
    let sample: Vec<[f32; 3]> = if proxy.sample.is_empty() {
        let all: &[[f32; 3]] = bytemuck_cast(&proxy.data);
        all.iter().step_by((all.len() / 100_000).max(1)).copied().collect()
    } else {
        proxy.sample.clone()
    };
    if sample.is_empty() {
        return Ok(0.0);
    }
    let xyz = Profile::new_xyz_context(&ctx);
    let printer = Profile::new_icc_context(&ctx, printer_icc).map_err(|e| e.to_string())?;
    let rel = Intent::RelativeColorimetric;
    let to_xyz: Transform<[f32; 3], [f64; 3], ThreadContext> = Transform::new_flags_context(ctx.clone(), &working(&ctx), PixelFormat::RGB_FLT, &xyz, PixelFormat::XYZ_DBL, rel, Flags::default()).map_err(|e| e.to_string())?;
    let to_dev: Transform<[f32; 3], [u16; 3], ThreadContext> = Transform::new_flags_context(ctx.clone(), &working(&ctx), PixelFormat::RGB_FLT, &printer, PixelFormat::RGB_16, rel, Flags::BLACKPOINT_COMPENSATION).map_err(|e| e.to_string())?;
    let back: Transform<[u16; 3], [f64; 3], ThreadContext> = Transform::new_flags_context(ctx.clone(), &printer, PixelFormat::RGB_16, &xyz, PixelFormat::XYZ_DBL, rel, Flags::default()).map_err(|e| e.to_string())?;
    let (mut want, mut dev, mut got) = (vec![[0f64; 3]; sample.len()], vec![[0u16; 3]; sample.len()], vec![[0f64; 3]; sample.len()]);
    to_xyz.transform_pixels(&sample, &mut want);
    to_dev.transform_pixels(&sample, &mut dev);
    back.transform_pixels(&dev, &mut got);
    // the black lcms itself compensates to; the device's (0,0,0) is not always the darkest thing the profile can make
    let k = printer.detect_destination_black_point(rel).map(|b| [b.X, b.Y, b.Z]).unwrap_or_default();
    let white = [D50.X, D50.Y, D50.Z];
    let lab = |v: [f64; 3]| CIEXYZ { X: v[0], Y: v[1], Z: v[2] }.to_lab(&D50);
    let n = want
        .iter()
        .zip(&got)
        .filter(|(w, g)| {
            let mapped = [0, 1, 2].map(|c| k[c] + w[c] * (white[c] - k[c]) / white[c]);
            lab(mapped).cie2000_delta_e(&lab(**g), 1.0, 1.0, 1.0) > CLIP_DE
        })
        .count();
    Ok(n as f64 / sample.len() as f64)
}

/// Floyd-Steinberg (serpentine) quantization of 0..1 floats to 8 bit.
pub fn dither_u8(data: &[f32], w: usize, h: usize) -> Vec<u8> {
    let mut out = vec![0u8; data.len()];
    let mut err = vec![0f32; (w + 2) * 3 * 2];
    let stride = (w + 2) * 3;
    for y in 0..h {
        let (cur, next) = if y % 2 == 0 { (0, 1) } else { (1, 0) };
        let (cur_o, next_o) = (cur * stride, next * stride);
        err[next_o..next_o + stride].fill(0.0);
        let ltr = y % 2 == 0;
        for i in 0..w {
            let x = if ltr { i } else { w - 1 - i };
            let dir: isize = if ltr { 1 } else { -1 };
            for c in 0..3 {
                let e_idx = (x + 1) * 3 + c;
                let v = data[(y * w + x) * 3 + c] * 255.0 + err[cur_o + e_idx];
                let q = v.round().clamp(0.0, 255.0);
                out[(y * w + x) * 3 + c] = q as u8;
                let e = v - q;
                let at = |o: usize, dx: isize| (o as isize + ((x as isize + 1 + dx) * 3) + c as isize) as usize;
                err[at(cur_o, dir)] += e * 7.0 / 16.0;
                err[at(next_o, -dir)] += e * 3.0 / 16.0;
                err[at(next_o, 0)] += e * 5.0 / 16.0;
                err[at(next_o, dir)] += e * 1.0 / 16.0;
            }
        }
    }
    out
}

/// Render the final page: RGB8, sRGB-declared, exactly `layout.page_px`, paper white outside the image.
pub fn render_page(img: &Image, lay: &Layout, printer: Option<&[u8]>, intent: Intent) -> Result<Vec<u8>, String> {
    let (dx, dy, dw, dh) = lay.dest;
    let make = || source_rows(img, &ThreadContext::new());
    let lin = resample_par(&make, img.w, img.h, lay.src, dw, dh)?;
    let dev = to_device(&lin, printer, intent)?;
    let dev8 = dither_u8(&dev, dw, dh);
    let (pw, ph) = lay.page_px;
    let mut page = vec![255u8; pw * ph * 3];
    for y in 0..dh {
        page[((dy + y) * pw + dx) * 3..][..dw * 3].copy_from_slice(&dev8[y * dw * 3..][..dw * 3]);
    }
    Ok(page)
}

fn to_device(lin: &[f32], printer: Option<&[u8]>, intent: Intent) -> Result<Vec<f32>, String> {
    let n = lin.len() / 3;
    let mut out = vec![[0u16; 3]; n];
    let band = n.div_ceil(rayon::current_num_threads() * 2).max(1);
    out.par_chunks_mut(band).zip(lin.par_chunks(band * 3)).try_for_each(|(o, l)| -> Result<(), String> {
        let ctx = ThreadContext::new();
        let (prof, intent) = match printer {
            Some(d) => (Profile::new_icc_context(&ctx, d).map_err(|e| e.to_string())?, intent),
            None => (Profile::new_srgb_context(&ctx), Intent::RelativeColorimetric),
        };
        let tr: Transform<[f32; 3], [u16; 3], ThreadContext> =
            Transform::new_flags_context(ctx.clone(), &working(&ctx), PixelFormat::RGB_FLT, &prof, PixelFormat::RGB_16, intent, Flags::BLACKPOINT_COMPENSATION)
                .map_err(|e| e.to_string())?;
        tr.transform_pixels(bytemuck_cast(l), o);
        Ok(())
    })?;
    Ok(out.iter().flatten().map(|&v| v as f32 / 65535.0).collect())
}

/// Display pixels with the simulated unprinted margin when paper simulation is active.
pub struct Display {
    pub w: usize,
    pub h: usize,
    pub rgba: Vec<u8>,
    pub paper: Option<[u8; 3]>,
}

pub fn render_display(proxy: &Proxy, display_icc: Option<&[u8]>, proof: Option<(&[u8], Intent)>) -> Result<Display, String> {
    if let Some((icc, intent)) = proof {
        return proof_display(proxy, display_icc, icc, intent, false);
    }
    let ctx = ThreadContext::new();
    let display = load_or_srgb(&ctx, display_icc);
    let tr: Transform<[f32; 3], [u8; 3], ThreadContext> =
        Transform::new_context(ctx.clone(), &working(&ctx), PixelFormat::RGB_FLT, &display, PixelFormat::RGB_8, Intent::RelativeColorimetric)
            .map_err(|e| e.to_string())?;
    let mut px = vec![[0; 3]; proxy.w * proxy.h];
    tr.transform_pixels(bytemuck_cast(&proxy.data), &mut px);
    Ok(rgba(proxy, px))
}

fn rgba(proxy: &Proxy, px: Vec<[u8; 3]>) -> Display {
    let rgba = px.into_iter().flat_map(|[r,g,b]| [r,g,b,255]).collect();
    Display { w: proxy.w, h: proxy.h, rgba, paper: None }
}

/// Use the print conversion and quantizer, then predict the appearance of those device bytes.
/// No black point compensation on the return leg. Absolute colorimetry simulates paper white.
pub fn proof_display(proxy: &Proxy, display_icc: Option<&[u8]>, icc: &[u8], intent: Intent, paper: bool) -> Result<Display, String> {
    let ctx = ThreadContext::new();
    let dev = to_device(&proxy.data, Some(icc), intent)?;
    let bytes = dither_u8(&dev, proxy.w, proxy.h);
    let printer = Profile::new_icc_context(&ctx, icc).map_err(|e| e.to_string())?;
    let display = load_or_srgb(&ctx, display_icc);
    let view = if paper { Intent::AbsoluteColorimetric } else { Intent::RelativeColorimetric };
    let tr: Transform<[u8; 3], [u8; 3], ThreadContext> =
        Transform::new_context(ctx.clone(), &printer, PixelFormat::RGB_8, &display, PixelFormat::RGB_8, view)
            .map_err(|_| "This profile cannot simulate the print on this display.".to_string())?;
    let mut px = vec![[0; 3]; proxy.w * proxy.h];
    tr.transform_pixels(bytemuck_cast(&bytes), &mut px);
    let mut result = rgba(proxy, px);
    if paper {
        let mut white = [[0; 3]];
        tr.transform_pixels(&[[255; 3]], &mut white);
        result.paper = Some(white[0]);
    }
    Ok(result)
}

/// Map the print crop back to the unrotated proxy. The canvas rotates texture coordinates.
pub fn proof_crop(proxy: &Proxy, img: &Image, rot: u8, lay: &Layout, render: bool) -> Proxy {
    let mut r = lay.src;
    let (_, _, mut w, mut h) = lay.dest;
    for turn in (0..rot).rev() {
        let height = if turn % 2 == 0 { img.h } else { img.w };
        r = Rect { x: r.y, y: height as f64 - r.x - r.w, w: r.h, h: r.w };
        std::mem::swap(&mut w, &mut h);
    }
    let total = img.w * img.h;
    let step = (total / 100_000).max(1);
    let sample: Vec<_> = proxy.sample.iter().enumerate().filter_map(|(i, &px)| {
        let pos = sample_index(i, step, total);
        let x = (pos % img.w) as f64 + 0.5;
        let y = (pos / img.w) as f64 + 0.5;
        (x >= r.x && x < r.x + r.w && y >= r.y && y < r.y + r.h).then_some(px)
    }).collect();
    if !render && !sample.is_empty() {
        return Proxy { w: 0, h: 0, data: vec![], scale: 1.0, sample };
    }
    let sx = proxy.w as f64 / img.w as f64;
    let sy = proxy.h as f64 / img.h as f64;
    let src = Rect { x: r.x * sx, y: r.y * sy, w: r.w * sx, h: r.h * sy };
    let scale = (PROXY_EDGE as f64 / w.max(h) as f64).min(1.0);
    let (w,h) = (((w as f64 * scale).round() as usize).max(1), ((h as f64 * scale).round() as usize).max(1));
    let stride = proxy.w * 3;
    let mut rows = |y: usize, o: &mut [f32]| o.copy_from_slice(&proxy.data[y * stride..][..stride]);
    let data = resample(&mut rows, proxy.w, proxy.h, src, w, h);
    Proxy { w, h, data, scale, sample }
}

#[cfg(test)]
mod proxy_tests {
    use super::*;

    fn img(w: usize, h: usize, icc: Option<Vec<u8>>, f: impl Fn(usize, usize) -> [u16; 3]) -> Image {
        let rgb = (0..h).flat_map(|y| (0..w).map(move |x| (x, y))).flat_map(|(x, y)| f(x, y)).collect();
        Image { w, h, rgb, icc, note: None }
    }

    fn max_err(a: &Proxy, b: &Proxy) -> f32 {
        a.data.iter().zip(&b.data).map(|(x, y)| (x - y).abs() / y.abs().max(0.02)).fold(0.0, f32::max)
    }

    fn noise(x: usize, y: usize, k: usize) -> u16 {
        let mut v = (x as u32).wrapping_mul(73856093) ^ (y as u32).wrapping_mul(19349663) ^ (k as u32).wrapping_mul(83492791);
        v ^= v >> 13;
        v = v.wrapping_mul(0x5bd1e995);
        (v >> 16) as u16
    }

    #[test]
    fn fast_proxy_matches_convert_then_average() {
        let profiles: Vec<Option<Vec<u8>>> = vec![
            None,
            rgb_profile_bytes(ADOBE_RGB, Curve::Gamma(2.2)),
            rgb_profile_bytes(PROPHOTO, Curve::Gamma(1.8)),
            rgb_profile_bytes(P3, Curve::Srgb),
            rgb_profile_bytes(BT2020, Curve::Bt709),
            rgb_profile_bytes(REC709, Curve::Smpte240),
        ];
        for icc in profiles {
            assert!(icc.as_ref().is_none_or(|d| is_rgb(d)));
            let ctx = ThreadContext::new();
            assert!(Shaper::new(&ctx, &load_or_srgb(&ctx, icc.as_deref())).is_some(), "matrix/TRC profile takes the fast path");
            let i = img(3203, 89, icc, |x, y| [noise(x, y, 0), noise(x, y, 1), noise(x, y, 2)]);
            let (fast, slow) = (Proxy::new(&i).unwrap(), Proxy::build(&i, false).unwrap());
            assert_eq!((fast.w, fast.h, fast.data.len()), (slow.w, slow.h, slow.data.len()));
            assert_eq!(fast.sample, slow.sample, "the gamut sample is still converted unaveraged");
            let e = max_err(&fast, &slow);
            assert!(e < 2e-3, "fast proxy deviates {e}");
        }
    }

    #[test]
    fn stripes_blend_in_linear_light() {
        // alternating black/white sRGB columns, 2 columns per proxy pixel: linear mean 0.5, not the gamma mean
        let i = img(3200, 24, None, |x, _| [if x % 2 == 0 { 0 } else { 65535 }; 3]);
        let p = Proxy::new(&i).unwrap();
        let ctx = ThreadContext::new();
        let mut white = [[0f32; 3]];
        full_transform(&ctx, &Profile::new_srgb_context(&ctx)).unwrap().transform_pixels(&[[65535u16; 3]], &mut white);
        for (px, c) in p.data.chunks_exact(3).zip(0..) {
            for k in 0..3 {
                assert!((px[k] - white[0][k] / 2.0).abs() < 1e-3 * white[0][k], "pixel {c} channel {k}: {}", px[k]);
            }
        }
    }

    #[test]
    fn non_matrix_profile_falls_back() {
        let ctx = ThreadContext::new();
        let lab = Profile::new_lab4_context(&ctx, &CIExyY { x: 0.3457, y: 0.3585, Y: 1.0 }).unwrap();
        assert!(Shaper::new(&ctx, &lab).is_none());
    }
}
