//! The egui application: state, sidebar, preview canvas.

use crate::bench::Tm;
use crate::color::{self, Display, Plan, Proxy};
use crate::cups::{self, Caps, Printer};
use crate::imgio::{self, Image};
use crate::layout::{self, Crop, Fit, Layout, Margins, Params};
use crate::{discover, job, theme};
use eframe::egui::{self, Align2, Color32, RichText, Sense, Stroke, StrokeKind};
use lcms2::Intent;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

const SIDEBAR: f32 = 320.0;
const PREVIEW_EDGE: f64 = 1100.0; // page layout resolution only; the picture itself is the display proxy
const LOW_PPI: f64 = 200.0;

type Loaded = (Arc<Image>, Arc<Proxy>, Arc<Display>, PathBuf);

enum Msg {
    Printers(Vec<Printer>),
    Caps(String, Result<Caps, String>),
    Loaded(Result<Loaded, String>),
    /// Result of a colour job: the gamut plan and/or a new display picture (dropped when superseded).
    Color { seq: u64, plan: Option<Plan>, disp: Option<(Arc<Display>, bool)> },
    Printed(Result<(i32, f64), String>),
}

#[derive(PartialEq, Clone, Copy)]
enum Choice {
    Auto,
    None,
    File(usize),
}

pub struct App {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    accent: Color32,
    /// Full-resolution photo as decoded; never touched until Print.
    img: Option<Arc<Image>>,
    /// Quarter turns clockwise applied on top of `img` (preview and layout use it; Print rotates the pixels).
    rot: u8,
    proxy: Option<Arc<Proxy>>,
    path: Option<PathBuf>,
    color_gen: u64,
    plan_dirty: bool,
    disp_dirty: bool,
    shown_proof: bool,
    printers: Vec<Printer>,
    searching: bool,
    usb_hint: Option<String>,
    sel: Option<usize>,
    caps: Option<Result<Caps, String>>,
    media_idx: usize,
    borderless: bool,
    fit: Fit,
    copies: i32,
    crop: Crop,
    profiles: Vec<(String, PathBuf)>,
    choice: Choice,
    printer_icc: Option<(String, Vec<u8>)>,
    plan: Option<Plan>,
    soft_proof: bool,
    display_icc: Option<Vec<u8>>,
    tex: Option<egui::TextureHandle>,
    busy: Option<String>,
    status: String,
    shot: Option<(String, u32)>,
    usb_seen: usize,
    usb_poll: std::time::Instant,
}

/// Left-aligned widget in a box of fixed height, so panels never change height as text changes.
fn fixed(ui: &mut egui::Ui, h: f32, w: impl egui::Widget) {
    ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), h), egui::Layout::top_down(egui::Align::Min), |ui| {
        ui.set_min_height(h);
        ui.add(w);
    });
}

pub fn profile_dir() -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    home.join(".local/share/printcraft/profiles")
}

fn norm(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase()
}

pub fn scan_profiles(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut v: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_lowercase().as_str(), "icc" | "icm")))
        .map(|p| (p.file_stem().unwrap_or_default().to_string_lossy().to_string(), p))
        .collect();
    v.sort();
    v
}

/// A profile file matches a printer when its normalized name equals, or (if long enough) is contained in,
/// the queue name or the make-and-model; or the other way round for queue names.
pub fn match_profile(profiles: &[(String, PathBuf)], p: &Printer) -> Option<usize> {
    let (name, model) = (norm(&p.name), norm(&p.make_model));
    let score = |stem: &str| -> u8 {
        let s = norm(stem);
        if s.is_empty() { 0 } else if s == name || s == model { 3 } else if s.len() >= 4 && (model.contains(&s) || name.contains(&s)) { 2 } else { 0 }
    };
    profiles.iter().enumerate().map(|(i, (stem, _))| (score(stem), i)).filter(|(s, _)| *s > 0).max_by_key(|(s, i)| (*s, std::cmp::Reverse(*i))).map(|(_, i)| i)
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, arg: Option<PathBuf>) -> App {
        let (bg, accent) = theme::apply(&cc.egui_ctx, &theme::load());
        let _ = bg;
        let (tx, rx) = channel();
        let display_icc = std::env::var_os("HOME").and_then(|h| std::fs::read(Path::new(&h).join(".config/printcraft/display.icc")).ok()).filter(|d| color::is_rgb(d));
        let mut app = App {
            tx, rx, accent, img: None, rot: 0, proxy: None, path: None, color_gen: 0, plan_dirty: false, disp_dirty: false, shown_proof: false, printers: vec![], searching: false, usb_hint: None, sel: None, caps: None, media_idx: 0,
            borderless: true, fit: Fit::Fill, copies: 1, crop: Crop::default(), profiles: scan_profiles(&profile_dir()), choice: Choice::Auto, printer_icc: None, plan: None,
            soft_proof: false, display_icc, tex: None, busy: None, status: String::new(),
            usb_seen: 0,
            usb_poll: std::time::Instant::now(),
            shot: std::env::var("PRINTCRAFT_SCREENSHOT").ok().map(|p| (p, 0)),
        };
        app.refresh_printers(&cc.egui_ctx);
        if let Some(p) = arg {
            app.open(&cc.egui_ctx, Some(p));
        }
        app
    }

    fn refresh_printers(&mut self, ctx: &egui::Context) {
        self.searching = true;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let queues = cups::list_cups_queues().unwrap_or_default();
            let _ = tx.send(Msg::Printers(queues.clone()));
            ctx.request_repaint();
            let mut found = discover::probe_loopback();
            found.extend(discover::browse_mdns(std::time::Duration::from_millis(2500)));
            let all = discover::merge(queues, found);
            let _ = tx.send(Msg::Printers(all));
            ctx.request_repaint();
        });
    }

    /// Decode on a background thread, build the proxy and its first display picture; `None` asks with a file dialog.
    fn open(&mut self, ctx: &egui::Context, path: Option<PathBuf>) {
        self.busy = Some(match &path {
            Some(p) => format!("Opening {}", p.file_name().unwrap_or_default().to_string_lossy()),
            None => "Opening".into(),
        });
        let (tx, ctx, dicc) = (self.tx.clone(), ctx.clone(), self.display_icc.clone());
        std::thread::spawn(move || {
            let path = match path.or_else(|| rfd::FileDialog::new().add_filter("Images", &["png", "tif", "tiff", "jpg", "jpeg"]).pick_file()) {
                Some(p) => p,
                None => {
                    let _ = tx.send(Msg::Loaded(Err(String::new())));
                    ctx.request_repaint();
                    return;
                }
            };
            let t = Tm::start("load");
            let r = imgio::load(&path).and_then(|i| {
                t.lap("  decode");
                let p = Proxy::new(&i)?;
                t.lap("  proxy (colour convert + resample)");
                let d = color::render_display(&p, dicc.as_deref(), None)?;
                t.lap("  display picture");
                Ok((Arc::new(i), Arc::new(p), Arc::new(d), path))
            });
            t.done();
            let _ = tx.send(Msg::Loaded(r));
            ctx.request_repaint();
        });
    }

    /// Rotation is a change of texture coordinates and crop state; the pixels are rotated only for Print.
    fn rotate(&mut self) {
        let t = Tm::start("rotate");
        self.rot = (self.rot + 1) % 4;
        let c = self.crop;
        self.crop = Crop { zoom: c.zoom, cx: 1.0 - c.cy, cy: c.cx };
        t.done();
    }

    /// Plan and display picture on a background thread; the old picture stays up until the new one arrives.
    fn refresh_color(&mut self, ctx: &egui::Context, replan: bool, redisp: bool) {
        let Some(proxy) = self.proxy.clone() else { return };
        let proof_now = self.soft_proof && self.printer_icc.is_some();
        self.plan_dirty |= replan;
        self.disp_dirty |= redisp || (replan && (proof_now || self.shown_proof));
        if !self.plan_dirty && !self.disp_dirty {
            return;
        }
        self.color_gen += 1;
        let (seq, do_plan, do_disp) = (self.color_gen, self.plan_dirty, self.disp_dirty);
        let (icc, dicc, old) = (self.printer_icc.as_ref().map(|(_, d)| d.clone()), self.display_icc.clone(), self.plan.clone());
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let t = Tm::start("colour job");
            let plan = do_plan.then(|| color::plan(&proxy, icc.as_deref()));
            t.lap("  plan (gamut check)");
            let intent = plan.as_ref().or(old.as_ref()).map(|p| p.intent).unwrap_or(Intent::RelativeColorimetric);
            let proof = proof_now.then(|| icc.as_deref().map(|d| (d, intent))).flatten();
            let disp = do_disp.then(|| color::render_display(&proxy, dicc.as_deref(), proof).map(|d| (Arc::new(d), proof.is_some())));
            t.lap("  display picture");
            t.done();
            match disp.transpose() {
                Ok(disp) => {
                    let _ = tx.send(Msg::Color { seq, plan, disp });
                }
                Err(e) => {
                    let _ = tx.send(Msg::Loaded(Err(e)));
                }
            }
            ctx.request_repaint();
        });
    }

    /// Plugging a USB printer in while the app is open: look again when the USB state changes, and keep
    /// looking every few seconds while a USB printer is present but not yet served.
    fn watch_usb(&mut self, ctx: &egui::Context) {
        ctx.request_repaint_after(std::time::Duration::from_secs(3));
        if self.usb_poll.elapsed() < std::time::Duration::from_secs(3) {
            return;
        }
        self.usb_poll = std::time::Instant::now();
        let n = discover::usb_ipp_devices(&discover::default_sysfs()).len();
        if (n != self.usb_seen || self.usb_hint.is_some()) && !self.searching {
            self.refresh_printers(ctx);
        }
        self.usb_seen = n;
    }

    fn select_printer(&mut self, ctx: &egui::Context, i: usize) {
        self.sel = Some(i);
        self.caps = None;
        self.media_idx = 0;
        let p = self.printers[i].clone();
        if self.choice == Choice::Auto {
            self.load_profile(ctx, match_profile(&self.profiles, &p).map(Choice::File).unwrap_or(Choice::None));
        }
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Caps(p.uri.clone(), cups::get_caps(&p.uri)));
            ctx.request_repaint();
        });
    }

    fn load_profile(&mut self, ctx: &egui::Context, c: Choice) {
        self.printer_icc = match c {
            Choice::File(i) => self.profiles.get(i).and_then(|(n, p)| std::fs::read(p).ok().map(|d| (n.clone(), d))).filter(|(_, d)| color::is_rgb(d)),
            _ => None,
        };
        self.refresh_color(ctx, true, false);
    }

    fn upload(&mut self, ctx: &egui::Context, d: &Display) {
        let t = Tm::start("texture upload");
        let ci = egui::ColorImage::from_rgba_unmultiplied([d.w, d.h], &d.rgba);
        self.tex = Some(ctx.load_texture("photo", ci, egui::TextureOptions::LINEAR.with_mipmap_mode(Some(egui::TextureFilter::Linear))));
        t.done();
    }

    fn pump(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Printers(list) => {
                    let keep = self.sel.and_then(|i| self.printers.get(i)).map(|p| p.uri.clone());
                    self.printers = list;
                    self.searching = false;
                    let usb = discover::usb_ipp_devices(&discover::default_sysfs());
                    self.usb_hint = discover::usb_hint(&usb, &self.printers);
                    match keep.and_then(|u| self.printers.iter().position(|p| p.uri == u)) {
                        Some(i) => self.sel = Some(i),
                        None if !self.printers.is_empty() && self.sel.is_none() => {
                            let want = std::env::var("PRINTCRAFT_PRINTER").unwrap_or_default().to_lowercase();
                            match self.printers.iter().position(|p| !want.is_empty() && p.name.to_lowercase().contains(&want)) {
                                Some(i) => self.select_printer(ctx, i),
                                None if want.is_empty() => self.select_printer(ctx, 0),
                                None => {}
                            }
                        }
                        None => {}
                    }
                }
                Msg::Caps(uri, r) => {
                    if self.sel.and_then(|i| self.printers.get(i)).is_some_and(|p| p.uri == uri) {
                        if let Ok(c) = &r {
                            self.media_idx = c.media.iter().position(|m| m.name.contains("4x6")).unwrap_or(0);
                        }
                        self.caps = Some(r);
                    }
                }
                Msg::Loaded(r) => {
                    self.busy = None;
                    match r {
                        Ok((i, p, d, path)) => {
                            self.img = Some(i);
                            self.proxy = Some(p);
                            self.path = Some(path);
                            self.rot = 0;
                            self.crop = Crop::default();
                            self.plan = None;
                            self.shown_proof = false;
                            self.upload(ctx, &d);
                            self.color_gen += 1; // drop jobs for the previous photo
                            self.refresh_color(ctx, true, false);
                            self.status.clear();
                        }
                        Err(e) if e.is_empty() => {}
                        Err(e) => self.status = e,
                    }
                }
                Msg::Color { seq, plan, disp } => {
                    if seq == self.color_gen {
                        if let Some(p) = plan {
                            self.plan = Some(p);
                            self.plan_dirty = false;
                        }
                        if let Some((d, proof)) = disp {
                            self.upload(ctx, &d);
                            self.shown_proof = proof;
                            self.disp_dirty = false;
                        }
                    }
                }
                Msg::Printed(r) => {
                    self.busy = None;
                    self.status = match r {
                        Ok((id, secs)) => format!("Sent to the printer (job {id}); prepared in {secs:.1} s"),
                        Err(e) => format!("Print failed: {e}"),
                    };
                }
            }
        }
    }

    fn caps_ref(&self) -> Option<&Caps> {
        self.caps.as_ref().and_then(|c| c.as_ref().ok())
    }

    fn media(&self) -> Option<&cups::Media> {
        self.caps_ref().and_then(|c| c.media.get(self.media_idx))
    }

    fn is_borderless(&self) -> bool {
        self.borderless && self.media().is_some_and(|m| m.borderless)
    }

    fn dpi(&self) -> f64 {
        self.caps_ref().map(cups::pick_dpi).unwrap_or(300) as f64
    }

    /// Photo size as shown (after rotation).
    fn dims(&self) -> Option<(usize, usize)> {
        let i = self.img.as_ref()?;
        Some(if self.rot % 2 == 1 { (i.h, i.w) } else { (i.w, i.h) })
    }

    fn params(&self, dpi: f64) -> Option<Params> {
        let (m, img) = (self.media()?, self.dims()?);
        let mm = |v: i32| v as f64 / 100.0;
        Some(Params {
            paper_mm: (mm(m.w), mm(m.h)),
            landscape: img.0 > img.1,
            borderless: self.is_borderless(),
            margins: Margins { l: mm(m.margins[0]), r: mm(m.margins[1]), t: mm(m.margins[2]), b: mm(m.margins[3]) },
            dpi,
            fit: self.fit,
            img,
            crop: self.crop,
        })
    }

    fn intent(&self) -> Intent {
        self.plan.as_ref().map(|p| p.intent).unwrap_or(Intent::RelativeColorimetric)
    }

    fn print(&mut self, ctx: &egui::Context) {
        let (Some(img), Some(pr), Some(caps), Some(media), Some(params)) =
            (self.img.clone(), self.sel.and_then(|i| self.printers.get(i)).cloned(), self.caps_ref().cloned(), self.media().cloned(), self.params(self.dpi()))
        else {
            return;
        };
        let Some(format) = cups::pick_format(&caps) else {
            self.status = "This printer accepts none of PWG raster, URF or JPEG.".into();
            return;
        };
        let (icc, intent, borderless, copies, dpi) = (self.printer_icc.as_ref().map(|(_, d)| d.clone()), self.intent(), self.is_borderless(), self.copies, params.dpi as u32);
        let name = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "photo".into());
        self.busy = Some("Preparing print…".into());
        let rot = self.rot;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let t = Tm::start("print");
            let lay = layout::layout(&params);
            let mut img = img;
            for _ in 0..rot {
                img = Arc::new(img.rotate_cw());
            }
            t.lap("  rotate full image");
            let started = std::time::Instant::now();
            let r = color::render_page(&img, &lay, icc.as_deref(), intent)
                .and_then(|page| {
                    t.lap("  render page (colour, resample, dither)");
                    job::make_document(&page, lay.page_px.0, lay.page_px.1, params.landscape, dpi, &media, format)
                })
                .and_then(|data| {
                    t.lap("  encode document");
                    let secs = started.elapsed().as_secs_f64();
                    cups::print(cups::Job { printer_uri: &pr.uri, caps: &caps, media: &media, borderless, copies, dpi, format, data, name: &name }).map(|id| (id, secs))
                });
            t.done();
            let _ = tx.send(Msg::Printed(r));
            ctx.request_repaint();
        });
    }

    fn preview_layout(&self) -> Option<Layout> {
        let full = layout::layout(&self.params(self.dpi())?);
        let s = PREVIEW_EDGE / full.page_px.0.max(full.page_px.1) as f64;
        Some(layout::layout(&self.params(self.dpi() * s)?))
    }

    // ---------------------------------------------------------------- UI

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        egui::Panel::bottom("printbar").frame(egui::Frame::new().inner_margin(egui::Margin::symmetric(0, 8))).show(ui, |ui| {
            let ready = self.img.is_some() && self.caps_ref().is_some() && self.media().is_some() && self.busy.is_none() && !self.plan_dirty;
            let b = egui::Button::new(RichText::new("Print").size(20.0).strong()).fill(self.accent).min_size(egui::vec2(ui.available_width(), 46.0));
            if ui.vertical_centered_justified(|ui| ui.add_enabled(ready, b)).inner.clicked() {
                self.print(&ctx);
            }
            let line = self.busy.clone().unwrap_or_else(|| self.status.clone());
            fixed(ui, 36.0, egui::Label::new(RichText::new(line).weak().small()).wrap());
        });
        egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = 8.0;
            self.section_photo(ui, &ctx);
            self.section_printer(ui, &ctx);
            self.section_page(ui, &ctx);
            self.section_color(ui);
        });
    }

    fn section_photo(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.heading("PrintCraft");
        ui.horizontal(|ui| {
            if ui.button("Open photo…").clicked() {
                self.open(ctx, None);
            }
            if ui.add_enabled(self.img.is_some(), egui::Button::new("Rotate 90°")).clicked() {
                self.rotate();
            }
        });
        let name = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Drop a PNG, TIFF or JPEG here".into());
        ui.add(egui::Label::new(RichText::new(name).weak()).truncate());
    }

    fn section_printer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        ui.separator();
        ui.label(RichText::new("Printer").strong());
        let cur = self.sel.and_then(|i| self.printers.get(i)).map(|p| p.name.clone()).unwrap_or_else(|| if self.searching { "Looking for printers…".into() } else { "No printer found".into() });
        let mut pick = None;
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("printer").width(SIDEBAR - 90.0).selected_text(cur).show_ui(ui, |ui| {
                for (i, p) in self.printers.iter().enumerate() {
                    if ui.selectable_label(self.sel == Some(i), &p.name).clicked() {
                        pick = Some(i);
                    }
                }
            });
            if ui.button("Refresh").clicked() {
                self.refresh_printers(ctx);
            }
        });
        if let Some(i) = pick {
            self.select_printer(ctx, i);
        }
        if let Some(h) = &self.usb_hint {
            ui.label(RichText::new(h).small().color(Color32::from_rgb(230, 180, 80)));
        }
        if let Some(Err(e)) = &self.caps {
            ui.colored_label(Color32::from_rgb(230, 110, 100), format!("Could not read printer: {e}"));
        }
    }

    fn section_page(&mut self, ui: &mut egui::Ui, _ctx: &egui::Context) {
        ui.separator();
        ui.label(RichText::new("Page").strong());
        let names: Vec<(String, bool)> = self.caps_ref().map(|c| c.media.iter().map(|m| (cups::paper_label(&m.name, m.w, m.h), m.borderless)).collect()).unwrap_or_default();
        let cur = names.get(self.media_idx).map(|n| n.0.clone()).unwrap_or_else(|| "–".into());
        egui::ComboBox::from_id_salt("media").width(SIDEBAR - 24.0).selected_text(cur).show_ui(ui, |ui| {
            for (i, (n, _)) in names.iter().enumerate() {
                ui.selectable_value(&mut self.media_idx, i, n);
            }
        });
        let can = self.media().is_some_and(|m| m.borderless);
        let label = if can || self.media().is_none() { "Borderless" } else { "Borderless (not offered for this paper)" };
        ui.add_enabled(can, egui::Checkbox::new(&mut self.borderless, label));
        ui.horizontal(|ui| {
            for (f, n) in [(Fit::Fit, "Fit"), (Fit::Fill, "Fill"), (Fit::Border, "Border")] {
                ui.selectable_value(&mut self.fit, f, n);
            }
        });
        ui.horizontal(|ui| {
            ui.label("Copies");
            ui.add(egui::DragValue::new(&mut self.copies).range(1..=99));
            ui.add_enabled_ui(self.fit != Fit::Fit, |ui| {
                ui.label("Zoom");
                ui.add(egui::Slider::new(&mut self.crop.zoom, 1.0..=8.0).logarithmic(true).show_value(false));
                if ui.button("Reset").clicked() {
                    self.crop = Crop::default();
                }
            });
        });
        let ppi = self.params(self.dpi()).map(|p| layout::effective_ppi(&layout::layout(&p), p.dpi));
        let (txt, col) = match ppi {
            Some(p) if p < LOW_PPI => (format!("{p:.0} ppi at this size: low, the print may look soft"), Color32::from_rgb(230, 150, 70)),
            Some(p) => (format!("{p:.0} ppi at this size"), ui.visuals().text_color()),
            None => ("Resolution: open a photo and pick a printer".into(), ui.visuals().weak_text_color()),
        };
        fixed(ui, 18.0, egui::Label::new(RichText::new(txt).color(col)).truncate());
    }

    fn section_color(&mut self, ui: &mut egui::Ui) {
        ui.separator();
        ui.label(RichText::new("Color").strong());
        let sel_name = match self.choice {
            Choice::Auto => format!("Automatic ({})", self.printer_icc.as_ref().map(|(n, _)| n.as_str()).unwrap_or("none matched")),
            Choice::None => "No profile (driver color)".into(),
            Choice::File(i) => self.profiles.get(i).map(|p| p.0.clone()).unwrap_or_default(),
        };
        let before = self.choice;
        egui::ComboBox::from_id_salt("profile").width(SIDEBAR - 24.0).selected_text(sel_name).show_ui(ui, |ui| {
            ui.selectable_value(&mut self.choice, Choice::Auto, "Automatic");
            ui.selectable_value(&mut self.choice, Choice::None, "No profile (driver color)");
            for (i, (n, _)) in self.profiles.iter().enumerate() {
                ui.selectable_value(&mut self.choice, Choice::File(i), n);
            }
        });
        if self.choice != before {
            let c = match self.choice {
                Choice::Auto => self.sel.and_then(|i| self.printers.get(i)).and_then(|p| match_profile(&self.profiles, p)).map(Choice::File).unwrap_or(Choice::None),
                c => c,
            };
            self.load_profile(&ui.ctx().clone(), c);
        }
        let src = match self.img.as_ref().and_then(|i| i.icc.as_ref()) {
            Some(d) => format!("Photo: {}", color::profile_description(d).unwrap_or_else(|| "embedded profile".into())),
            None if self.img.is_some() => "Photo: untagged, treated as sRGB".into(),
            None => "Photo: –".into(),
        };
        let status = match &self.plan {
            Some(p) if p.driver_color => p.reason.clone(),
            Some(p) => format!("{}: {}", self.printer_icc.as_ref().map(|(n, _)| n.as_str()).unwrap_or(""), p.reason),
            None => "Open a photo to see the color plan".into(),
        };
        fixed(ui, 18.0, egui::Label::new(RichText::new(src).weak()).truncate());
        fixed(ui, 56.0, egui::Label::new(status).wrap());
        let has = self.printer_icc.is_some();
        if self.caps_ref().and_then(cups::pick_format) == Some("image/jpeg") {
            ui.label(RichText::new("This printer only accepts JPEG; sending quality 98.").small().weak());
        }
        if ui.add_enabled(has, egui::Checkbox::new(&mut self.soft_proof, "Soft proof (preview through printer profile)")).changed() {
            self.refresh_color(&ui.ctx().clone(), false, true);
        }
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let avail = ui.available_rect_before_wrap();
        let ctx = ui.ctx().clone();
        let Some(lay) = self.preview_layout() else {
            if self.busy.is_some() {
                egui::Spinner::new().size(28.0).paint_at(ui, egui::Rect::from_center_size(avail.center() - egui::vec2(0.0, 30.0), egui::vec2(28.0, 28.0)));
                ui.ctx().request_repaint();
            }
            ui.painter().text(avail.center(), Align2::CENTER_CENTER, if self.busy.is_some() { "Working…" } else { "Open a photo (or drop one here) and choose a printer" }, egui::FontId::proportional(16.0), ui.visuals().weak_text_color());
            return;
        };
        let frame_t = Tm::start("frame");
        let (pw, ph) = (lay.page_px.0 as f32, lay.page_px.1 as f32);
        let s = ((avail.width() - 48.0) / pw).min((avail.height() - 48.0) / ph).max(0.05);
        let page = egui::Rect::from_center_size(avail.center(), egui::vec2(pw * s, ph * s));
        let resp = ui.interact(page, ui.make_persistent_id("page"), Sense::click_and_drag());
        let p = ui.painter_at(avail);
        p.rect_filled(page.translate(egui::vec2(0.0, 4.0)).expand(2.0), 4.0, Color32::from_black_alpha(90));
        p.rect_filled(page, 0.0, Color32::WHITE);
        let to_screen = |x: usize, y: usize, w: usize, h: usize| egui::Rect::from_min_size(page.min + egui::vec2(x as f32, y as f32) * s, egui::vec2(w as f32, h as f32) * s);
        let (px, py, pwid, phei) = lay.printable;
        if !self.is_borderless() {
            p.rect_stroke(to_screen(px, py, pwid, phei), 0.0, Stroke::new(1.0, Color32::from_gray(150)), StrokeKind::Inside);
        }
        let (dx, dy, dw, dh) = lay.dest;
        let frame = to_screen(dx, dy, dw, dh);
        if let (Some(t), Some((iw, ih))) = (&self.tex, self.dims()) {
            // The photo is the cached display picture; crop, zoom and rotation are only texture coordinates.
            let s = lay.src;
            let (u0, v0, u1, v1) = ((s.x / iw as f64) as f32, (s.y / ih as f64) as f32, ((s.x + s.w) / iw as f64) as f32, ((s.y + s.h) / ih as f64) as f32);
            let mut mesh = egui::Mesh::with_texture(t.id());
            for (pos, (u, v)) in [(frame.left_top(), (u0, v0)), (frame.right_top(), (u1, v0)), (frame.right_bottom(), (u1, v1)), (frame.left_bottom(), (u0, v1))] {
                let (u, v) = (0..self.rot).fold((u, v), |(u, v), _| (v, 1.0 - u));
                mesh.vertices.push(egui::epaint::Vertex { pos, uv: egui::pos2(u, v), color: Color32::WHITE });
            }
            mesh.indices.extend([0, 1, 2, 0, 2, 3]);
            p.add(egui::Shape::mesh(mesh));
        }
        p.rect_stroke(frame, 0.0, Stroke::new(2.0, self.accent), StrokeKind::Inside);
        if self.fit != Fit::Fit && resp.dragged() {
            for k in 1..3 {
                let f = k as f32 / 3.0;
                let c = Color32::from_white_alpha(70);
                p.line_segment([egui::pos2(frame.left() + frame.width() * f, frame.top()), egui::pos2(frame.left() + frame.width() * f, frame.bottom())], Stroke::new(1.0, c));
                p.line_segment([egui::pos2(frame.left(), frame.top() + frame.height() * f), egui::pos2(frame.right(), frame.top() + frame.height() * f)], Stroke::new(1.0, c));
            }
        }
        if self.fit != Fit::Fit {
            let img = self.dims().map(|(w, h)| (w as f64, h as f64)).unwrap_or((1.0, 1.0));
            let k = lay.src.w / dw as f64 / s as f64; // source px per screen px
            if resp.dragged() {
                let d = resp.drag_delta();
                self.crop.cx = (self.crop.cx - d.x as f64 * k / img.0).clamp(0.0, 1.0);
                self.crop.cy = (self.crop.cy - d.y as f64 * k / img.1).clamp(0.0, 1.0);
            }
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if resp.hovered() && scroll != 0.0 {
                let (u, v) = resp.hover_pos().map(|h| (((h.x - frame.left()) / frame.width()).clamp(0.0, 1.0) as f64, ((h.y - frame.top()) / frame.height()).clamp(0.0, 1.0) as f64)).unwrap_or((0.5, 0.5));
                let old = lay.src;
                let old_zoom = self.crop.zoom;
                let z2 = (old_zoom * (scroll as f64 * 0.003).exp()).clamp(1.0, 8.0);
                let (new_w, new_h) = (old.w * old_zoom / z2, old.h * old_zoom / z2);
                let (ax, ay) = (old.x + u * old.w, old.y + v * old.h); // keep the point under the cursor fixed
                self.crop.zoom = z2;
                self.crop.cx = ((ax - u * new_w + new_w / 2.0) / img.0).clamp(0.0, 1.0);
                self.crop.cy = ((ay - v * new_h + new_h / 2.0) / img.1).clamp(0.0, 1.0);
            }
            if resp.hovered() {
                ctx.set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
            }
        }
        if self.busy.is_some() {
            egui::Spinner::new().paint_at(ui, egui::Rect::from_min_size(avail.left_top() + egui::vec2(12.0, 12.0), egui::vec2(20.0, 20.0)));
            ctx.request_repaint();
        }
        if resp.dragged() || ui.input(|i| i.smooth_scroll_delta.y != 0.0) {
            frame_t.done();
        }
    }
}

impl App {
    /// Developer aid: `PRINTCRAFT_SCREENSHOT=/path.png` saves the window once it has settled, then exits.
    fn screenshot_if_asked(&mut self, ctx: &egui::Context) {
        let ready = self.tex.is_some() && self.caps_ref().is_some();
        let Some((path, frames)) = &mut self.shot else { return };
        *frames += 1;
        ctx.request_repaint();
        if *frames == 40 && ready {
            let path = path.clone();
            ctx.request_screenshot(move |img| {
                let mut out = Vec::new();
                let mut enc = png::Encoder::new(&mut out, img.width() as u32, img.height() as u32);
                enc.set_color(png::ColorType::Rgba);
                enc.set_depth(png::BitDepth::Eight);
                let bytes: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
                if let Ok(mut w) = enc.write_header() {
                    let _ = w.write_image_data(&bytes);
                    let _ = w.finish();
                }
                let _ = std::fs::write(&path, out);
                std::process::exit(0);
            });
        } else if *frames == 40 {
            *frames = 0;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.pump(&ctx);
        if let Some(f) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())) {
            self.open(&ctx, Some(f));
        }
        self.screenshot_if_asked(&ctx);
        self.watch_usb(&ctx);
        egui::Panel::right("sidebar").exact_size(SIDEBAR).resizable(false).show(ui, |ui| self.sidebar(ui));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(ui.visuals().extreme_bg_color)).show(ui, |ui| self.canvas(ui));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_match_by_queue_name_or_make_and_model() {
        let profiles = vec![("Other-Printer".to_string(), PathBuf::new()), ("Canon_SELPHY_CP1500".to_string(), PathBuf::new()), ("selphy".to_string(), PathBuf::new())];
        let p = |name: &str, model: &str| Printer { name: name.into(), make_model: model.into(), ..Default::default() };
        assert_eq!(match_profile(&profiles, &p("Canon-SELPHY-CP1500", "Canon SELPHY CP1500")), Some(1), "exact beats contained");
        assert_eq!(match_profile(&profiles, &p("Kitchen", "Canon SELPHY CP1300")), Some(2), "contained in make-and-model");
        assert_eq!(match_profile(&profiles, &p("Kitchen", "Brother HL-L2350DW")), None);
    }
}
