//! Headless screenshots: `PRINTCRAFT_SCREENSHOT=out.png printcraft [photo]` runs the real UI without any window, display
//! server or GPU. egui is driven by hand and its triangles are rasterized on the CPU, so a screenshot can never open a
//! window on anyone's screen. `PRINTCRAFT_WINDOW=WxH` is the logical size, `PRINTCRAFT_SCALE` the pixels per point.

use crate::app::App;
use eframe::egui::{self, epaint, Color32};
use std::collections::HashMap;
use std::time::{Duration, Instant};

struct Tex {
    size: [usize; 2],
    px: Vec<Color32>,
}

fn sample(t: &Tex, u: f32, v: f32) -> [f32; 4] {
    let (w, h) = (t.size[0] as i32, t.size[1] as i32);
    let (x, y) = (u * w as f32 - 0.5, v * h as f32 - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let at = |xi: i32, yi: i32| {
        let c = t.px[(yi.clamp(0, h - 1) * w + xi.clamp(0, w - 1)) as usize];
        [c.r() as f32, c.g() as f32, c.b() as f32, c.a() as f32]
    };
    let (a, b, c, d) = (at(x0 as i32, y0 as i32), at(x0 as i32 + 1, y0 as i32), at(x0 as i32, y0 as i32 + 1), at(x0 as i32 + 1, y0 as i32 + 1));
    std::array::from_fn(|i| (a[i] * (1.0 - fx) + b[i] * fx) * (1.0 - fy) + (c[i] * (1.0 - fx) + d[i] * fx) * fy)
}

fn paint(img: &mut [[f32; 4]], (w, h): (usize, usize), prims: &[epaint::ClippedPrimitive], texs: &HashMap<egui::TextureId, Tex>, ppp: f32) {
    for cp in prims {
        let epaint::Primitive::Mesh(m) = &cp.primitive else { continue };
        let Some(t) = texs.get(&m.texture_id) else { continue };
        let clip = (cp.clip_rect.min.x * ppp, cp.clip_rect.min.y * ppp, cp.clip_rect.max.x * ppp, cp.clip_rect.max.y * ppp);
        for tri in m.indices.chunks_exact(3) {
            let v = [&m.vertices[tri[0] as usize], &m.vertices[tri[1] as usize], &m.vertices[tri[2] as usize]];
            let p: Vec<(f32, f32)> = v.iter().map(|v| (v.pos.x * ppp, v.pos.y * ppp)).collect();
            let area = (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
            if area.abs() < 1e-6 {
                continue;
            }
            let (minx, maxx) = (p.iter().map(|q| q.0).fold(f32::MAX, f32::min).max(clip.0).max(0.0), p.iter().map(|q| q.0).fold(f32::MIN, f32::max).min(clip.2).min(w as f32));
            let (miny, maxy) = (p.iter().map(|q| q.1).fold(f32::MAX, f32::min).max(clip.1).max(0.0), p.iter().map(|q| q.1).fold(f32::MIN, f32::max).min(clip.3).min(h as f32));
            for y in miny.floor() as usize..(maxy.ceil() as usize).min(h) {
                for x in minx.floor() as usize..(maxx.ceil() as usize).min(w) {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    if px < clip.0 || px >= clip.2 || py < clip.1 || py >= clip.3 {
                        continue;
                    }
                    let l0 = ((p[1].0 - px) * (p[2].1 - py) - (p[2].0 - px) * (p[1].1 - py)) / area;
                    let l1 = ((p[2].0 - px) * (p[0].1 - py) - (p[0].0 - px) * (p[2].1 - py)) / area;
                    let l2 = 1.0 - l0 - l1;
                    if l0 < -1e-4 || l1 < -1e-4 || l2 < -1e-4 {
                        continue;
                    }
                    let u = l0 * v[0].uv.x + l1 * v[1].uv.x + l2 * v[2].uv.x;
                    let vv = l0 * v[0].uv.y + l1 * v[1].uv.y + l2 * v[2].uv.y;
                    let s = sample(t, u, vv);
                    let col = |i: usize| {
                        let c = |k: usize| [v[k].color.r(), v[k].color.g(), v[k].color.b(), v[k].color.a()][i] as f32;
                        l0 * c(0) + l1 * c(1) + l2 * c(2)
                    };
                    // premultiplied, blended in gamma space like egui's own renderers
                    let src: [f32; 4] = std::array::from_fn(|i| s[i] * col(i) / 255.0);
                    let d = &mut img[y * w + x];
                    let ia = 1.0 - src[3] / 255.0;
                    for i in 0..4 {
                        d[i] = src[i] + d[i] * ia;
                    }
                }
            }
        }
    }
}

/// Runs the app until a photo and printer are ready (or the empty state has settled), then writes the PNG and returns.
pub fn screenshot(path: &str, arg: Option<std::path::PathBuf>) -> Result<(), String> {
    let (ww, wh) = std::env::var("PRINTCRAFT_WINDOW").ok().and_then(|v| v.split_once('x').and_then(|(a, b)| Some((a.parse::<f32>().ok()?, b.parse::<f32>().ok()?)))).unwrap_or((1280.0, 860.0));
    let ppp: f32 = std::env::var("PRINTCRAFT_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1.0);
    let ctx = egui::Context::default();
    ctx.set_pixels_per_point(ppp);
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = App::new(&cc, arg);
    app.headless();
    let mut frame = eframe::Frame::_new_kittest();
    let mut texs: HashMap<egui::TextureId, Tex> = HashMap::new();
    let (start, mut settled) = (Instant::now(), 0);
    let size = ((ww * ppp).round() as usize, (wh * ppp).round() as usize);
    let mut img = vec![[0.0f32; 4]; size.0 * size.1];
    loop {
        let mut raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(ww, wh))), time: Some(start.elapsed().as_secs_f64()), focused: true, ..Default::default() };
        raw.viewports.insert(egui::ViewportId::ROOT, egui::ViewportInfo { native_pixels_per_point: Some(ppp), inner_rect: raw.screen_rect, ..Default::default() });
        let out = ctx.run_ui(raw, |ui| eframe::App::ui(&mut app, ui, &mut frame));
        for (id, deltas) in &out.textures_delta.set {
            for d in deltas.iter() {
                let epaint::ImageData::Color(c) = &d.image;
                match d.pos {
                    None => {
                        texs.insert(*id, Tex { size: c.size, px: c.pixels.clone() });
                    }
                    Some([x0, y0]) => {
                        if let Some(t) = texs.get_mut(id) {
                            for y in 0..c.size[1] {
                                for x in 0..c.size[0] {
                                    t.px[(y0 + y) * t.size[0] + x0 + x] = c.pixels[y * c.size[0] + x];
                                }
                            }
                        }
                    }
                }
            }
        }
        for id in &out.textures_delta.free {
            texs.remove(id);
        }
        if app.shot_ready() {
            settled += 1;
        }
        if settled >= 30 || start.elapsed() > Duration::from_secs(60) {
            // Start from the window's clear colour, as a GPU frame does, so anti-aliased panel edges blend with it.
            let bg = ctx.global_style().visuals.panel_fill;
            img.iter_mut().for_each(|p| *p = [bg.r() as f32, bg.g() as f32, bg.b() as f32, 255.0]);
            let prims = ctx.tessellate(out.shapes, ppp);
            paint(&mut img, size, &prims, &texs, ppp);
            break;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    let bytes: Vec<u8> = img.iter().flat_map(|p| [p[0].round().clamp(0.0, 255.0) as u8, p[1].round().clamp(0.0, 255.0) as u8, p[2].round().clamp(0.0, 255.0) as u8, 255]).collect();
    let mut out = Vec::new();
    let mut enc = png::Encoder::new(&mut out, size.0 as u32, size.1 as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(|e| e.to_string())?;
    w.write_image_data(&bytes).map_err(|e| e.to_string())?;
    w.finish().map_err(|e| e.to_string())?;
    std::fs::write(path, out).map_err(|e| e.to_string())
}
