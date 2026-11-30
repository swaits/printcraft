//! Lossless document encoders for IPP printers: PWG raster and Apple URF (both sRGB, 8 bit), plus JPEG as a last resort.

const SYNC_PWG: &[u8; 4] = b"RaS2";

/// Pixel-run compression shared by PWG raster and URF (chunked RGB, one byte per component).
fn compress_rows(rgb: &[u8], w: usize, h: usize, out: &mut Vec<u8>) {
    let row = |y: usize| &rgb[y * w * 3..(y + 1) * w * 3];
    let mut y = 0;
    while y < h {
        let mut rep = 1;
        while y + rep < h && rep < 256 && row(y + rep) == row(y) {
            rep += 1;
        }
        out.push((rep - 1) as u8);
        let px: Vec<&[u8]> = row(y).chunks_exact(3).collect();
        let mut i = 0;
        while i < w {
            let mut r = 1;
            while i + r < w && r < 128 && px[i + r] == px[i] {
                r += 1;
            }
            if r >= 2 {
                out.push((r - 1) as u8);
                out.extend_from_slice(px[i]);
                i += r;
                continue;
            }
            let start = i;
            while i < w && i - start < 128 && !(i + 1 < w && px[i + 1] == px[i]) {
                i += 1;
            }
            let n = i - start;
            if n == 1 {
                out.push(0);
            } else {
                out.push((257 - n) as u8);
            }
            for p in &px[start..i] {
                out.extend_from_slice(p);
            }
        }
        y += rep;
    }
}

fn put_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_be_bytes());
}

fn put_str(buf: &mut [u8], off: usize, s: &str) {
    buf[off..off + s.len()].copy_from_slice(s.as_bytes());
}

/// One-page PWG raster (image/pwg-raster), sRGB 8 bit. `page_pts` is the sheet size in points.
pub fn pwg_raster(rgb: &[u8], w: usize, h: usize, dpi: u32, page_pts: (u32, u32), media: &str) -> Vec<u8> {
    let mut hd = vec![0u8; 1796];
    put_u32(&mut hd, 276, dpi);
    put_u32(&mut hd, 280, dpi);
    put_u32(&mut hd, 340, 1);
    put_u32(&mut hd, 352, page_pts.0);
    put_u32(&mut hd, 356, page_pts.1);
    put_u32(&mut hd, 372, w as u32);
    put_u32(&mut hd, 376, h as u32);
    put_u32(&mut hd, 384, 8);
    put_u32(&mut hd, 388, 24);
    put_u32(&mut hd, 392, (w * 3) as u32);
    put_u32(&mut hd, 396, 0);
    put_u32(&mut hd, 400, 19); // sRGB
    put_u32(&mut hd, 420, 3);
    put_u32(&mut hd, 452, 1); // total page count
    put_str(&mut hd, 1732, media);
    let mut out = SYNC_PWG.to_vec();
    out.extend_from_slice(&hd);
    compress_rows(rgb, w, h, &mut out);
    out
}

/// One-page Apple URF (image/urf), sRGB 8 bit.
pub fn urf(rgb: &[u8], w: usize, h: usize, dpi: u32) -> Vec<u8> {
    let mut out = b"UNIRAST\0".to_vec();
    out.extend_from_slice(&1u32.to_be_bytes());
    let mut hd = [0u8; 32];
    hd[0] = 24;
    hd[1] = 1; // sRGB
    hd[2] = 1; // one sided
    hd[3] = 4; // normal quality
    put_u32(&mut hd, 12, w as u32);
    put_u32(&mut hd, 16, h as u32);
    put_u32(&mut hd, 20, dpi);
    out.extend_from_slice(&hd);
    compress_rows(rgb, w, h, &mut out);
    out
}

/// Baseline JPEG, 4:4:4, quality 98, sRGB declared via the absence of a profile.
pub fn jpeg(rgb: &[u8], w: usize, h: usize) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    let mut enc = jpeg_encoder::Encoder::new(&mut out, 98);
    enc.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_4_4);
    enc.encode(rgb, w as u16, h as u16, jpeg_encoder::ColorType::Rgb).map_err(|e| e.to_string())?;
    Ok(out)
}

#[cfg(test)]
/// Decode a one-page PWG raster or URF stream (used by tests to verify what a printer received).
pub fn decode_raster(data: &[u8]) -> Result<(usize, usize, Vec<u8>), String> {
    let (w, h, body) = if data.starts_with(SYNC_PWG) {
        let rd = |o: usize| u32::from_be_bytes(data[4 + o..8 + o].try_into().unwrap()) as usize;
        (rd(372), rd(376), &data[4 + 1796..])
    } else if data.starts_with(b"UNIRAST\0") {
        let rd = |o: usize| u32::from_be_bytes(data[12 + o..16 + o].try_into().unwrap()) as usize;
        (rd(12), rd(16), &data[12 + 32..])
    } else {
        return Err("not a raster stream".into());
    };
    let mut out = Vec::with_capacity(w * h * 3);
    let mut p = 0;
    while out.len() < w * h * 3 {
        let rep = body[p] as usize + 1;
        p += 1;
        let mut line = Vec::with_capacity(w * 3);
        while line.len() < w * 3 {
            let n = body[p];
            p += 1;
            if n < 128 {
                let px = &body[p..p + 3];
                p += 3;
                for _ in 0..=n {
                    line.extend_from_slice(px);
                }
            } else if n == 128 {
                line.resize(w * 3, 255);
            } else {
                let c = 257 - n as usize;
                line.extend_from_slice(&body[p..p + c * 3]);
                p += c * 3;
            }
        }
        for _ in 0..rep {
            out.extend_from_slice(&line);
        }
    }
    Ok((w, h, out))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(w: usize, h: usize) -> Vec<u8> {
        (0..w * h * 3).map(|i| if (i / 3) % 7 < 3 { 10 } else { (i * 31 % 251) as u8 }).collect()
    }

    #[test]
    fn pwg_roundtrip() {
        let (w, h) = (300, 40);
        let img = sample(w, h);
        let enc = pwg_raster(&img, w, h, 300, (432, 288), "na_index-4x6_4x6in");
        assert_eq!(decode_raster(&enc).unwrap(), (w, h, img));
    }

    #[test]
    fn urf_roundtrip_with_repeated_rows() {
        let (w, h) = (130, 9);
        let mut img = sample(w, 1);
        img = img.repeat(h);
        let enc = urf(&img, w, h, 300);
        assert_eq!(decode_raster(&enc).unwrap(), (w, h, img));
    }
}
