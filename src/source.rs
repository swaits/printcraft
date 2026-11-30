//! Where a photo's source color is decided. Decoders hand over the profile the file carries or implies (ICC bytes,
//! cICP/nclx code points, an EXIF tag); this module turns that into one of: untagged (sRGB), a usable RGB profile, or
//! pixels already converted (gray, CMYK). A broken profile never aborts a load: it becomes sRGB plus a plain note.

use crate::color::{self, Curve, BT2020, P3, PROPHOTO, REC709};
use crate::imgio::Image;
use lcms2::{ColorSpaceSignature, Flags, Intent, PixelFormat, Profile, ThreadContext, Transform};
use rayon::prelude::*;

pub const DAMAGED: &str = "This photo's color information is damaged; treating it as standard sRGB.";
pub const HDR: &str = "This is an HDR photo; PrintCraft can't print HDR photos yet.";

/// Profile implied by ITU-T H.273 code points (PNG cICP, HEIF/AVIF nclx). `None` means sRGB. HDR transfers are refused.
pub fn cicp_profile(primaries: u8, transfer: u8) -> Result<Option<Vec<u8>>, String> {
    if matches!(transfer, 16 | 18) {
        return Err(HDR.into());
    }
    let curve = match transfer {
        8 => Curve::Linear,
        1 | 6 | 14 | 15 => Curve::Bt709,
        4 => Curve::Gamma(2.2),
        5 => Curve::Gamma(2.8),
        7 => Curve::Smpte240,
        _ => Curve::Srgb,
    };
    Ok(match primaries {
        1 if matches!(curve, Curve::Srgb) => None, // BT.709 primaries with an sRGB-like transfer
        1 => color::rgb_profile_bytes(REC709, curve),
        12 => color::rgb_profile_bytes(P3, curve),
        9 => color::rgb_profile_bytes(BT2020, curve),
        _ => None,
    })
}

/// Gray image (R=G=B) with a gray profile -> sRGB pixels.
fn gray_to_srgb(icc: &[u8], rgb: &[u16]) -> Option<Vec<u16>> {
    let mut out = vec![0u16; rgb.len()];
    let n = rgb.len() / 3;
    let band = n.div_ceil(rayon::current_num_threads() * 2).max(1);
    out.par_chunks_mut(band * 3).zip(rgb.par_chunks(band * 3)).try_for_each(|(o, i)| {
        let ctx = ThreadContext::new();
        let src = Profile::new_icc_context(&ctx, icc).ok()?;
        let tr: Transform<u16, [u16; 3], ThreadContext> =
            Transform::new_context(ctx.clone(), &src, PixelFormat::GRAY_16, &Profile::new_srgb_context(&ctx), PixelFormat::RGB_16, Intent::RelativeColorimetric).ok()?;
        let g: Vec<u16> = i.chunks_exact(3).map(|p| p[0]).collect();
        let o3: &mut [[u16; 3]] = unsafe { std::slice::from_raw_parts_mut(o.as_mut_ptr().cast(), o.len() / 3) };
        tr.transform_pixels(&g, o3);
        Some(())
    })?;
    Some(out)
}

/// CMYK ink amounts (0 = no ink), 16 bit, through the CMYK profile into a wide RGB space; returns pixels and its profile.
pub fn cmyk_to_rgb(icc: &[u8], cmyk: &[u16]) -> Option<(Vec<u16>, Vec<u8>)> {
    let wide = color::rgb_profile_bytes(PROPHOTO, Curve::Gamma(1.8))?;
    let mut out = vec![0u16; cmyk.len() / 4 * 3];
    let band = (cmyk.len() / 4).div_ceil(rayon::current_num_threads() * 2).max(1);
    out.par_chunks_mut(band * 3).zip(cmyk.par_chunks(band * 4)).try_for_each(|(o, i)| {
        let ctx = ThreadContext::new();
        let src = Profile::new_icc_context(&ctx, icc).ok().filter(|p| p.color_space() == ColorSpaceSignature::CmykData)?;
        let dst = Profile::new_icc_context(&ctx, &wide).ok()?;
        let tr: Transform<[u16; 4], [u16; 3], ThreadContext> =
            Transform::new_flags_context(ctx.clone(), &src, PixelFormat::CMYK_16, &dst, PixelFormat::RGB_16, Intent::Perceptual, Flags::default()).ok()?;
        let i4: &[[u16; 4]] = unsafe { std::slice::from_raw_parts(i.as_ptr().cast(), i.len() / 4) };
        let o3: &mut [[u16; 3]] = unsafe { std::slice::from_raw_parts_mut(o.as_mut_ptr().cast(), o.len() / 3) };
        tr.transform_pixels(i4, o3);
        Some(())
    })?;
    Some((out, wide))
}

/// Plain conversion for CMYK without a profile.
pub fn cmyk_naive(cmyk: &[u16]) -> Vec<u16> {
    let mut out = Vec::with_capacity(cmyk.len() / 4 * 3);
    for p in cmyk.chunks_exact(4) {
        let k = 65535 - p[3] as u32;
        for c in &p[..3] {
            out.push(((65535 - *c as u32) * k / 65535) as u16);
        }
    }
    out
}

/// Final check of the profile a decoder found. `gray`: the pixels came from a one-channel image.
pub fn settle(mut img: Image, gray: bool) -> Image {
    let Some(icc) = img.icc.take() else { return img };
    let space = Profile::new_icc(&icc).ok().map(|p| p.color_space());
    if space == Some(ColorSpaceSignature::GrayData) && gray {
        if let Some(rgb) = gray_to_srgb(&icc, &img.rgb) {
            img.rgb = rgb;
            img.note = Some("Photo: gray, from its gray profile".into());
            return img;
        }
    } else if space == Some(ColorSpaceSignature::RgbData) && color::usable_source(&icc) {
        img.icc = Some(icc);
        return img;
    }
    img.note = Some(DAMAGED.into());
    img
}


type Tri = [(f64, f64); 3];

/// Red, green and blue primaries of a matrix profile as xy chromaticities (D50-adapted, the same way for every profile).
fn primaries_xy(icc: &[u8]) -> Option<Tri> {
    use lcms2::{Tag, TagSignature::*};
    let p = Profile::new_icc(icc).ok()?;
    let xy = |t| match p.read_tag(t) {
        Tag::CIEXYZ(v) => Some((v.X / (v.X + v.Y + v.Z), v.Y / (v.X + v.Y + v.Z))),
        _ => None,
    };
    Some([xy(RedColorantTag)?, xy(GreenColorantTag)?, xy(BlueColorantTag)?])
}

/// Primaries of any RGB profile: its matrix colorants when it has them, else (a LUT-based profile) pure R, G and B
/// sent through it to XYZ, relative colorimetric, which is the same D50-adapted measure.
fn effective_primaries(icc: &[u8]) -> Option<Tri> {
    primaries_xy(icc).or_else(|| {
        let ctx = ThreadContext::new();
        let src = Profile::new_icc_context(&ctx, icc).ok().filter(|p| p.color_space() == ColorSpaceSignature::RgbData)?;
        let tr: Transform<[f64; 3], [f64; 3], ThreadContext> =
            Transform::new_context(ctx.clone(), &src, PixelFormat::RGB_DBL, &Profile::new_xyz_context(&ctx), PixelFormat::XYZ_DBL, Intent::RelativeColorimetric).ok()?;
        let mut xyz = [[0f64; 3]; 3];
        tr.transform_pixels(&[[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], &mut xyz);
        let xy = |v: [f64; 3]| {
            let s = v[0] + v[1] + v[2];
            (s > 1e-9).then(|| (v[0] / s, v[1] / s))
        };
        Some([xy(xyz[0])?, xy(xyz[1])?, xy(xyz[2])?])
    })
}

fn area(t: &Tri) -> f64 {
    ((t[1].0 - t[0].0) * (t[2].1 - t[0].1) - (t[2].0 - t[0].0) * (t[1].1 - t[0].1)) / 2.0
}

/// Distance of `p` inside edge a->b of a counter-clockwise triangle (negative = outside).
fn side(a: (f64, f64), b: (f64, f64), p: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    (dx * (p.1 - a.1) - dy * (p.0 - a.0)) / dx.hypot(dy)
}

/// Area of the overlap of two triangles (Sutherland-Hodgman clip of `s` by `c`).
fn overlap(s: &Tri, c: &Tri) -> f64 {
    let mut poly: Vec<(f64, f64)> = s.to_vec();
    for k in 0..3 {
        let (a, b) = (c[k], c[(k + 1) % 3]);
        let input = std::mem::take(&mut poly);
        for j in 0..input.len() {
            let (p, q) = (input[j], input[(j + 1) % input.len()]);
            let (sp, sq) = (side(a, b, p), side(a, b, q));
            if sp >= 0.0 {
                poly.push(p);
            }
            if (sp >= 0.0) != (sq >= 0.0) {
                let t = sp / (sp - sq);
                poly.push((p.0 + t * (q.0 - p.0), p.1 + t * (q.1 - p.1)));
            }
        }
    }
    (0..poly.len()).map(|i| (poly[i].0 * poly[(i + 1) % poly.len()].1 - poly[(i + 1) % poly.len()].0 * poly[i].1) / 2.0).sum::<f64>().abs()
}

/// Which of the source spaces `have` a photo should use. The photo's primaries (none = sRGB; a profile without matrix colorants is measured through its tables) are compared with each
/// space's: the smallest space that still contains them wins (sRGB photo -> sRGB, Adobe RGB photo -> Adobe RGB, P3 ->
/// P3); when none contains them (BT.2020, ProPhoto, a profile without matrix colorants is treated as sRGB) the space
/// that overlaps the photo's gamut most wins, which among Adobe RGB and P3 is the one losing the least of it.
pub fn best_space(photo_icc: Option<&[u8]>, have: &[crate::profiles::Space]) -> crate::profiles::Space {
    use crate::profiles::Space::*;
    let tri = |p| color::rgb_profile_bytes(p, Curve::Srgb).and_then(|b| primaries_xy(&b)).expect("reference primaries");
    let src = photo_icc.and_then(effective_primaries).unwrap_or_else(|| tri(REC709));
    let cand = |s| tri(match s { Srgb => REC709, AdobeRgb => color::ADOBE_RGB, DisplayP3 => P3 });
    let contains = |c: &Tri| src.iter().all(|&p| (0..3).all(|k| side(c[k], c[(k + 1) % 3], p) >= -0.006));
    let scored: Vec<_> = have.iter().map(|&s| (s, cand(s))).collect();
    if let Some((s, _)) = scored.iter().filter(|(_, c)| contains(c)).min_by(|a, b| area(&a.1).abs().total_cmp(&area(&b.1).abs())) {
        return *s;
    }
    scored.iter().max_by(|a, b| overlap(&src, &a.1).total_cmp(&overlap(&src, &b.1))).map(|x| x.0).unwrap_or(Srgb)
}
