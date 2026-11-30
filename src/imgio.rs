//! Image decoding (PNG, TIFF, JPEG) to 16-bit RGB plus the embedded ICC profile.

use std::io::Cursor;
use std::path::Path;

pub struct Image {
    pub w: usize,
    pub h: usize,
    /// Interleaved RGB, 16 bit.
    pub rgb: Vec<u16>,
    /// Embedded ICC profile bytes; `None` means untagged (treated as sRGB).
    pub icc: Option<Vec<u8>>,
}

impl Image {
    pub fn rotate_cw(&self) -> Image {
        use rayon::prelude::*;
        let (w, h) = (self.w, self.h);
        let mut rgb = vec![0u16; self.rgb.len()];
        rgb.par_chunks_mut(h * 3).enumerate().for_each(|(y, row)| {
            for (x, d) in row.chunks_exact_mut(3).enumerate() {
                let s = ((h - 1 - x) * w + y) * 3;
                d.copy_from_slice(&self.rgb[s..s + 3]);
            }
        });
        Image { w: h, h: w, rgb, icc: self.icc.clone() }
    }
}

impl Image {
    fn flip_h(&self) -> Image {
        let mut rgb = Vec::with_capacity(self.rgb.len());
        for row in self.rgb.chunks_exact(self.w * 3) {
            for px in row.chunks_exact(3).rev() {
                rgb.extend_from_slice(px);
            }
        }
        Image { w: self.w, h: self.h, rgb, icc: self.icc.clone() }
    }

    fn rotate_180(&self) -> Image {
        let mut rgb = Vec::with_capacity(self.rgb.len());
        for px in self.rgb.chunks_exact(3).rev() {
            rgb.extend_from_slice(px);
        }
        Image { w: self.w, h: self.h, rgb, icc: self.icc.clone() }
    }

    fn transpose(&self) -> Image {
        let (w, h) = (self.w, self.h);
        let mut rgb = vec![0u16; self.rgb.len()];
        for y in 0..h {
            for x in 0..w {
                let (s, d) = ((y * w + x) * 3, (x * h + y) * 3);
                rgb[d..d + 3].copy_from_slice(&self.rgb[s..s + 3]);
            }
        }
        Image { w: h, h: w, rgb, icc: self.icc.clone() }
    }

    /// Apply an EXIF Orientation value (1-8) so the result is upright.
    pub fn oriented(self, o: u16) -> Image {
        match o {
            2 => self.flip_h(),
            3 => self.rotate_180(),
            4 => self.rotate_180().flip_h(),
            5 => self.transpose(),
            6 => self.rotate_cw(),
            7 => self.transpose().rotate_180(),
            8 => self.rotate_cw().rotate_180(),
            _ => self,
        }
    }
}

/// EXIF Orientation (1-8, default 1) from a JPEG APP1, a PNG eXIf chunk, or a TIFF's own IFD0.
pub fn exif_orientation(data: &[u8]) -> u16 {
    let tiff = if data.starts_with(&[0xFF, 0xD8]) {
        jpeg_exif(data)
    } else if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        png_exif(data)
    } else {
        Some(data)
    };
    tiff.and_then(tiff_orientation).filter(|o| (1..=8).contains(o)).unwrap_or(1)
}

fn jpeg_exif(d: &[u8]) -> Option<&[u8]> {
    let mut i = 2;
    while i + 4 <= d.len() && d[i] == 0xFF {
        let m = d[i + 1];
        if m == 0xDA || m == 0xD9 {
            break;
        }
        let len = u16::from_be_bytes([d[i + 2], d[i + 3]]) as usize;
        let body = d.get(i + 4..i + 2 + len)?;
        if m == 0xE1 && body.starts_with(b"Exif\0\0") {
            return Some(&body[6..]);
        }
        i += 2 + len;
    }
    None
}

fn png_exif(d: &[u8]) -> Option<&[u8]> {
    let mut i = 8;
    while i + 8 <= d.len() {
        let len = u32::from_be_bytes(d[i..i + 4].try_into().ok()?) as usize;
        let kind = &d[i + 4..i + 8];
        if kind == b"eXIf" {
            return d.get(i + 8..i + 8 + len);
        }
        if kind == b"IDAT" {
            break;
        }
        i += 12 + len;
    }
    None
}

fn tiff_orientation(t: &[u8]) -> Option<u16> {
    let le = match t.get(..4)? {
        b"II*\0" => true,
        b"MM\0*" => false,
        _ => return None,
    };
    let u16_at = |o: usize| t.get(o..o + 2).map(|b| if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) });
    let u32_at = |o: usize| t.get(o..o + 4).map(|b| if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) });
    let ifd = u32_at(4)? as usize;
    for n in 0..u16_at(ifd)? as usize {
        let e = ifd + 2 + n * 12;
        if u16_at(e)? == 0x0112 {
            return u16_at(e + 8);
        }
    }
    None
}

pub fn load(path: &Path) -> Result<Image, String> {
    let data = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    decode(&data)
}

pub fn decode(data: &[u8]) -> Result<Image, String> {
    let img = decode_raw(data)?;
    Ok(img.oriented(exif_orientation(data)))
}

fn decode_raw(data: &[u8]) -> Result<Image, String> {
    if data.starts_with(&[0x89, b'P', b'N', b'G']) {
        decode_png(data)
    } else if data.starts_with(&[0xFF, 0xD8]) {
        decode_jpeg(data)
    } else if data.starts_with(b"II*\0") || data.starts_with(b"MM\0*") {
        decode_tiff(data)
    } else {
        Err("unsupported file type (need PNG, TIFF or JPEG)".into())
    }
}

/// Expand samples of any channel layout to RGB16, dropping alpha by compositing on white.
fn to_rgb16(samples: &[u16], channels: usize, max: u32) -> Vec<u16> {
    let scale = |v: u16| (v as u32 * 65535 / max) as u16;
    let mut out = Vec::with_capacity(samples.len() / channels * 3);
    for px in samples.chunks_exact(channels) {
        let (rgb, a) = match channels {
            1 => ([px[0]; 3], None),
            2 => ([px[0]; 3], Some(px[1])),
            3 => ([px[0], px[1], px[2]], None),
            _ => ([px[0], px[1], px[2]], Some(px[3])),
        };
        for c in rgb {
            let c = scale(c) as u32;
            out.push(match a {
                Some(a) => {
                    let a = scale(a) as u32;
                    ((c * a + 65535 * (65535 - a)) / 65535) as u16
                }
                None => c as u16,
            });
        }
    }
    out
}

fn decode_png(data: &[u8]) -> Result<Image, String> {
    let mut dec = png::Decoder::new(Cursor::new(data));
    dec.set_transformations(png::Transformations::EXPAND);
    let mut reader = dec.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; reader.output_buffer_size().ok_or("image too large")?];
    let fr = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let info = reader.info();
    let icc = info.icc_profile.as_ref().map(|c| c.to_vec()).or_else(|| png_implicit_profile(info));
    let ch = fr.color_type.samples();
    if ch == 3 {
        // Opaque RGB (the common export): widen straight to 16 bit in parallel, same values as `to_rgb16`.
        use rayon::prelude::*;
        let raw = &buf[..fr.buffer_size()];
        let rgb: Vec<u16> = match fr.bit_depth {
            png::BitDepth::Sixteen => raw.par_chunks(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect(),
            _ => raw.par_iter().map(|&v| v as u16 * 257).collect(),
        };
        return Ok(Image { w: fr.width as usize, h: fr.height as usize, rgb, icc });
    }
    let (samples, max): (Vec<u16>, u32) = match fr.bit_depth {
        png::BitDepth::Sixteen => (buf[..fr.buffer_size()].chunks_exact(2).map(|b| u16::from_be_bytes([b[0], b[1]])).collect(), 65535),
        _ => (buf[..fr.buffer_size()].iter().map(|&v| v as u16).collect(), 255),
    };
    Ok(Image { w: fr.width as usize, h: fr.height as usize, rgb: to_rgb16(&samples, ch, max), icc })
}

/// Profiles implied by cICP, sRGB, or (only when nothing else is present) gAMA/cHRM.
fn png_implicit_profile(info: &png::Info) -> Option<Vec<u8>> {
    use crate::color::{rgb_profile_bytes, Curve, P3, REC709};
    if let Some(c) = &info.coding_independent_code_points {
        return match (c.color_primaries, c.transfer_function) {
            (1, 13) | (1, 1) | (1, 6) => None, // BT.709 primaries with sRGB-like transfer: sRGB
            (12, 13) => rgb_profile_bytes(P3, Curve::Srgb),
            (12, 1) => rgb_profile_bytes(P3, Curve::Gamma(2.4)),
            _ => None,
        };
    }
    if info.srgb.is_some() {
        return None;
    }
    let gamma = info.gamma().map(|g| g.into_value() as f64);
    let prim = info.chromaticities().map(|c| {
        let f = |p: (png::ScaledFloat, png::ScaledFloat)| (p.0.into_value() as f64, p.1.into_value() as f64);
        ([f(c.red), f(c.green), f(c.blue)], f(c.white))
    });
    if gamma.is_none() && prim.is_none() {
        return None;
    }
    let ((r, g, b), w) = match prim {
        Some(([r, g, b], w)) => ((r, g, b), w),
        None => (REC709.0, REC709.1),
    };
    let curve = match gamma {
        Some(g) if g > 0.0 => Curve::Gamma(1.0 / g),
        _ => Curve::Srgb,
    };
    rgb_profile_bytes(((r, g, b), w), curve)
}

fn decode_jpeg(data: &[u8]) -> Result<Image, String> {
    let mut dec = jpeg_decoder::Decoder::new(Cursor::new(data));
    let px = dec.decode().map_err(|e| e.to_string())?;
    let info = dec.info().ok_or("no jpeg info")?;
    let ch = match info.pixel_format {
        jpeg_decoder::PixelFormat::L8 => 1,
        jpeg_decoder::PixelFormat::RGB24 => 3,
        jpeg_decoder::PixelFormat::L16 => return Err("16-bit gray JPEG unsupported".into()),
        jpeg_decoder::PixelFormat::CMYK32 => return Err("CMYK JPEG unsupported".into()),
    };
    let samples: Vec<u16> = px.iter().map(|&v| v as u16).collect();
    Ok(Image { w: info.width as usize, h: info.height as usize, rgb: to_rgb16(&samples, ch, 255), icc: dec.icc_profile() })
}

fn decode_tiff(data: &[u8]) -> Result<Image, String> {
    use tiff::decoder::{Decoder, DecodingResult};
    use tiff::tags::Tag;
    use tiff::ColorType;
    let mut dec = Decoder::new(Cursor::new(data)).map_err(|e| e.to_string())?;
    let (w, h) = dec.dimensions().map_err(|e| e.to_string())?;
    let icc = dec.get_tag_u8_vec(Tag::Unknown(34675)).ok().filter(|v| !v.is_empty());
    let ct = dec.colortype().map_err(|e| e.to_string())?;
    let ch = match ct {
        ColorType::Gray(_) => 1,
        ColorType::GrayA(_) => 2,
        ColorType::RGB(_) => 3,
        ColorType::RGBA(_) => 4,
        other => return Err(format!("unsupported TIFF layout {other:?}")),
    };
    let (samples, max): (Vec<u16>, u32) = match dec.read_image().map_err(|e| e.to_string())? {
        DecodingResult::U8(v) => (v.into_iter().map(u16::from).collect(), 255),
        DecodingResult::U16(v) => (v, 65535),
        _ => return Err("unsupported TIFF sample format".into()),
    };
    Ok(Image { w: w as usize, h: h as usize, rgb: to_rgb16(&samples, ch, max), icc })
}
