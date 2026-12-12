//! The egui application: state, sidebar, preview canvas.

use crate::bench::Tm;
use crate::color::{self, Display, Plan, Proxy};
use crate::cups::{self, Caps, Printer};
use crate::imgio::{self, Image};
use crate::layout::{self, Crop};
use crate::settings::{self, Store};
use crate::sheet::{self, Border, Size};
use crate::{canvas, chart, discover, job, profiles, quiet, style};
use eframe::egui::{self, Align2, Color32, RichText, Sense, Stroke, StrokeKind};

use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

const PREVIEW_EDGE: f64 = 1100.0; // page layout resolution only; the picture itself is the display proxy
const LOW_PPI: f64 = 200.0;

pub const PHOTO_EXTENSIONS: &[&str] = &[
    "png", "PNG", "tif", "TIF", "tiff", "TIFF", "jpg", "JPG", "jpeg", "JPEG", "heic", "HEIC", "heif", "HEIF", "avif", "AVIF",
];
pub const PROFILE_EXTENSIONS: &[&str] = &["icc", "ICC", "icm", "ICM"];

type Loaded = (Arc<Image>, Arc<Proxy>, Arc<Display>, PathBuf);

#[derive(Clone, Copy, Default, PartialEq)]
enum Proof {
    #[default]
    Off,
    Normal,
    Paper,
}

struct Preview {
    gamut: String,
    proof: Option<Display>,
}

enum Msg {
    Printers(Vec<Printer>),
    Caps(String, Result<Caps, String>),
    Loaded(u64, Result<Loaded, String>),
    Color(u64, Result<Preview, String>),
    Printed(Result<(i32, f64), String>, String),
    /// Live wording for the submitted job (id, text).
    JobStatus(i32, String),
    /// Status wording shown as it is (a quiet printer).
    StatusText(String),
    ProfileAdded(Result<PathBuf, String>),
}

pub struct App {
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    /// Where the paper was drawn last frame (the sidebar and this must never overlap).
    page_rect: egui::Rect,
    /// Full-resolution photo as decoded; never touched until Print.
    img: Option<Arc<Image>>,
    /// Quarter turns clockwise applied on top of `img` (preview and layout use it; Print rotates the pixels).
    rot: u8,
    proxy: Option<Arc<Proxy>>,
    path: Option<PathBuf>,
    load_gen: u64,
    color_gen: u64,
    color_running: bool,
    color_layout: Option<(u8, layout::Layout, Proof)>,
    proof_tex: Option<egui::TextureHandle>,
    paper_color: Color32,
    gamut: String,
    proof_error: Option<String>,
    printers: Vec<Printer>,
    searching: bool,
    usb_hint: Option<String>,
    sel: Option<usize>,
    caps: Option<Result<Caps, String>>,
    media_idx: usize,
    size: Size,
    /// Show the whole photo inside the print (white space) instead of cropping to fill; only matters when the shapes differ.
    whole: bool,
    per_sheet: Option<usize>,
    border: Border,
    marks: Option<bool>,
    copies: i32,
    crop: Crop,
    profiles: Vec<(String, PathBuf)>,
    prof_desc: Vec<String>,
    /// Family part of each profile (see `profiles::group`) and the profile in use for the current photo.
    fams: Vec<Option<(String, profiles::Space)>>,
    member: Option<usize>,
    /// Index into `profiles`; `None` sends standard sRGB colors.
    profile: Option<usize>,
    store: Store,
    store_path: PathBuf,
    prefs_dirty: bool,
    /// The owner picked the printer by hand (the automatic choice must not override that).
    user_picked: bool,
    calib_open: bool,
    calib_edit: [f64; 4],
    calib_bleed: f64,
    shot_calib: bool,
    missing_profile: Option<String>,
    profile_error: Option<String>,
    plan: Option<Plan>,
    perceptual: bool,
    proof: Proof,
    display: crate::display::Decision,
    settings_error: Option<String>,
    read_only: bool,
    tex: Option<egui::TextureHandle>,
    busy: Option<String>,
    printing: bool,
    status: String,
    shot: Option<(String, u32)>,
    usb_seen: usize,
    usb_poll: std::time::Instant,
    dnd: crate::wayland_dnd::WaylandDnd,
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

/// Index of the printer that was used last, by its key or, when the key changed between lists, by its name.
pub fn last_printer_index(printers: &[Printer], store: &Store) -> Option<usize> {
    let key = store.last_printer.as_deref()?;
    printers.iter().position(|p| settings::printer_key(p.uuid.as_deref(), &p.name) == key).or_else(|| {
        let name = store.last_printer_name.as_deref()?;
        printers.iter().position(|p| p.name == name || settings::printer_key(None, &p.name) == key)
    })
}

/// Which printer to select automatically when a list arrives: the one used last (also when it only shows up in a later
/// list than the first one, as long as the owner has not picked another by hand), else the first. `None`: leave it.
pub fn auto_choice(printers: &[Printer], sel: Option<usize>, user_picked: bool, store: &Store) -> Option<usize> {
    if printers.is_empty() {
        return None;
    }
    let last = last_printer_index(printers, store);
    match sel {
        None => Some(last.unwrap_or(0)),
        Some(i) if !user_picked && last.is_some_and(|l| l != i) => last,
        Some(_) => None,
    }
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, arg: Option<PathBuf>) -> App {
        style::install(&cc.egui_ctx);
        let (tx, rx) = channel();
        let display = crate::display::resolve();
        let store_path = settings::default_path();
        let (store, settings_error) = match Store::try_load(&store_path) {
            Ok(store) => (store, None),
            Err(e) => (Store::default(), Some(format!("Settings unreadable. Changes will not be saved. {e}"))),
        };
        let mut app = App {
            tx, rx, page_rect: egui::Rect::NOTHING, img: None, rot: 0, proxy: None, path: None, load_gen: 0, color_gen: 0, color_running: false, color_layout: None, proof_tex: None, paper_color: style::PAPER, gamut: String::new(), proof_error: None, printers: vec![], searching: false, usb_hint: None, sel: None, caps: None, media_idx: 0,
            size: Size::Full, whole: false, per_sheet: None, border: Border::None, marks: None, copies: 1, crop: Crop::default(), profiles: vec![], prof_desc: vec![], fams: vec![], member: None, profile: None, store, store_path, read_only: cfg!(test) || settings_error.is_some(), settings_error, prefs_dirty: false, user_picked: false, calib_open: false, calib_edit: [0.0; 4], calib_bleed: settings::Calibration::BLEED_MM, shot_calib: std::env::var_os("PRINTCRAFT_SHOT_CALIB").is_some(), missing_profile: None, profile_error: None, plan: None, perceptual: false,
            proof: Proof::Off, display, tex: None, busy: None, printing: false, status: String::new(),
            usb_seen: 0,
            usb_poll: std::time::Instant::now(),
            shot: std::env::var("PRINTCRAFT_SCREENSHOT").ok().map(|p| (p, 0)),
            dnd: crate::wayland_dnd::WaylandDnd::try_start(cc),
        };
        app.rescan_profiles();
        if !cfg!(test) { app.refresh_printers(&cc.egui_ctx); }
        if let Some(p) = arg {
            app.open(&cc.egui_ctx, Some(p));
        }
        app
    }

    /// Offscreen screenshots draw the frame themselves: turn off the window-screenshot path.
    pub fn headless(&mut self) {
        self.shot = None;
        self.read_only = true;
    }

    /// True once the photo (or, in the empty state, the printer) is loaded.
    pub fn shot_ready(&self) -> bool {
        (self.tex.is_some() || std::env::var_os("PRINTCRAFT_SHOT_EMPTY").is_some()) && self.caps_ref().is_some()
    }

    #[cfg(test)]
    pub fn set_dnd_receiver(&mut self, rx: Receiver<PathBuf>) {
        self.dnd.stop();
        self.dnd = crate::wayland_dnd::WaylandDnd::from_receiver(rx);
    }

    #[cfg(test)]
    pub fn loaded_path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    #[cfg(test)]
    pub fn busy_text(&self) -> Option<&str> {
        self.busy.as_deref()
    }

    fn refresh_printers(&mut self, ctx: &egui::Context) {
        self.searching = true;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let mut queues = cups::list_cups_queues().unwrap_or_default();
            queues.extend(std::env::var("PRINTCRAFT_EXTRA_URI").ok().and_then(|u| cups::probe(&u))); // developer aid: a printer at a known address
            let _ = tx.send(Msg::Printers(queues.clone()));
            ctx.request_repaint();
            // The loopback probe runs beside the mDNS browse; queues are already shown, and a printer that was slow gets one more try.
            let probe = std::thread::spawn(discover::probe_loopback);
            let mut found = discover::browse_mdns(std::time::Duration::from_millis(2500));
            let lo = probe.join().unwrap_or_default();
            let retry = lo.is_empty();
            found.extend(lo);
            let _ = tx.send(Msg::Printers(discover::merge(queues.clone(), found.clone())));
            ctx.request_repaint();
            if retry {
                std::thread::sleep(std::time::Duration::from_secs(4));
                let lo = discover::probe_loopback();
                if !lo.is_empty() {
                    found.extend(lo);
                    let _ = tx.send(Msg::Printers(discover::merge(queues, found)));
                    ctx.request_repaint();
                }
            }
        });
    }

    /// Decode on a background thread, build the proxy and its first display picture; `None` asks with a file dialog.
    fn open(&mut self, ctx: &egui::Context, path: Option<PathBuf>) {
        if self.printing { return; }
        self.load_gen += 1;
        let seq = self.load_gen;
        self.busy = Some(match &path {
            Some(p) => format!("Opening {}", p.file_name().unwrap_or_default().to_string_lossy()),
            None => "Opening".into(),
        });
        let (tx, ctx, dicc) = (self.tx.clone(), ctx.clone(), self.display.icc.clone());
        let folder = self.store.last_folder.clone().map(PathBuf::from).filter(|d| d.is_dir());
        std::thread::spawn(move || {
            let dialog = || {
                let d = rfd::FileDialog::new().add_filter("Images", PHOTO_EXTENSIONS);
                folder.clone().map_or(d.clone(), |f| d.set_directory(f)).pick_file()
            };
            let path = match path.or_else(dialog) {
                Some(p) => p,
                None => {
                    let _ = tx.send(Msg::Loaded(seq, Err(String::new())));
                    ctx.request_repaint();
                    return;
                }
            };
            let t = Tm::start("load");
            let r = imgio::load(&path).and_then(|i| {
                t.lap("  decode");
                let p = Proxy::new(&i)?;
                t.lap("  proxy (color convert + resample)");
                let d = color::render_display(&p, dicc.as_deref(), None)?;
                t.lap("  display picture");
                Ok((Arc::new(i), Arc::new(p), Arc::new(d), path))
            });
            t.done();
            let _ = tx.send(Msg::Loaded(seq, r));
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

    fn invalidate_color(&mut self) {
        self.color_gen += 1;
        self.color_layout = None;
        self.proof_tex = None;
        self.paper_color = style::PAPER;
        self.proof_error = None;
        self.gamut.clear();
    }

    // Coalesce rapid changes into one outstanding transform and one latest request.
    fn refresh_color(&mut self, ctx: &egui::Context) {
        let Some(plan) = self.plan.clone().filter(|p| p.printer.is_some()) else { return };
        let Some(proxy) = self.proxy.clone() else { return };
        let Some(px) = self.px_sheet(self.dpi()) else { return };
        let key = (self.rot, px.layout, self.proof);
        if self.color_layout.as_ref() != Some(&key) {
            self.invalidate_color();
            self.color_layout = Some(key.clone());
        }
        if self.color_running || !self.gamut.is_empty() || self.proof_error.is_some() { return; }
        self.color_running = true;
        let (tx, ctx, seq, display) = (self.tx.clone(), ctx.clone(), self.color_gen, self.display.icc.clone());
        std::thread::spawn(move || {
            let (rot, lay, mode) = key;
            let icc = plan.printer.as_deref().unwrap();
            let crop = color::proof_crop(&proxy, &plan.image, rot, &lay, mode != Proof::Off);
            let gamut = match color::clipped_share(&crop, icc) {
                Ok(share) => format!("{:.1}% of this crop outside gamut", share * 100.0),
                Err(_) => "Gamut estimate unavailable".to_string(),
            };
            let proof = (mode != Proof::Off).then(|| color::proof_display(&crop, display.as_deref(), icc, plan.intent, mode == Proof::Paper)).transpose();
            let _ = tx.send(Msg::Color(seq, proof.map(|proof| Preview { gamut, proof })));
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

    /// `by_hand`: the owner chose it, so it becomes the printer to restore next time; an automatic choice never does.
    fn select_printer(&mut self, ctx: &egui::Context, i: usize, by_hand: bool) {
        self.sel = Some(i);
        self.caps = None;
        self.plan = None;
        self.invalidate_color();
        self.media_idx = 0;
        self.calib_open = false;
        let p = self.printers[i].clone();
        if by_hand {
            self.user_picked = true;
            self.store.last_printer = Some(self.key_of(&p));
            self.store.last_printer_name = Some(p.name.clone());
            self.prefs_dirty = true;
        }
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Msg::Caps(p.uri.clone(), cups::get_caps(&p.uri)));
            ctx.request_repaint();
        });
    }

    /// The measured card for the current printer and paper, if it was calibrated (canvas queues only).
    fn cal(&self) -> Option<settings::Calibration> {
        let m = self.media()?;
        m.canvas_pt?;
        let p = self.printers.get(self.sel?)?;
        let paper = format!("{}x{}", m.w, m.h);
        [self.key_of(p), settings::printer_key(None, &p.name)].iter().find_map(|k| self.store.printers.get(k)?.calibration.get(&paper)).cloned()
    }

    fn key_of(&self, p: &Printer) -> String {
        settings::printer_key(p.uuid.as_deref(), &p.name)
    }

    fn cur_key(&self) -> Option<String> {
        self.sel.and_then(|i| self.printers.get(i)).map(|p| self.key_of(p))
    }

    fn rescan_profiles(&mut self) {
        self.profiles = scan_profiles(&profile_dir());
        (self.prof_desc, self.fams) = profiles::describe_all(&self.profiles);
    }

    /// Key under which this paper's profile is remembered (with the paper type when the printer reports one).
    fn paper_key(&self, typed: bool) -> Option<String> {
        let m = self.media()?;
        let k = format!("{}x{}", m.w, m.h);
        Some(match m.media_type.as_ref().filter(|_| typed) {
            Some(t) => format!("{k}|{t}"),
            None => k,
        })
    }

    /// Pick the profile remembered for this printer and paper; first time, the old file-name match as a default.
    fn apply_profile_for_paper(&mut self, ctx: &egui::Context) {
        let prefs = self.cur_key().and_then(|k| self.store.printers.get(&k)).cloned().unwrap_or_default();
        let remembered = [self.paper_key(true), self.paper_key(false)].into_iter().flatten().find_map(|k| prefs.profiles.get(&k).cloned());
        self.missing_profile = None;
        let idx = match remembered {
            Some(f) if f.is_empty() => None,
            Some(f) => match profiles::remembered(&self.profiles, &f) {
                Ok(i) => Some(i),
                Err(e) => { self.missing_profile = Some(e); None }
            },
            None => self.sel.and_then(|i| self.printers.get(i)).and_then(|p| match_profile(&self.profiles, p)),
        };
        self.set_profile(ctx, idx, false);
    }

    fn set_profile(&mut self, ctx: &egui::Context, idx: Option<usize>, remember: bool) {
        if remember { self.missing_profile = None; }
        self.profile = idx;
        self.use_member();
        if remember && let (Some(k), Some(pk)) = (self.cur_key(), self.paper_key(true)) {
            let file = idx.and_then(|i| self.profiles.get(i)).and_then(|(_, p)| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            self.store.printers.entry(k).or_default().profiles.insert(pk, file);
            self.prefs_dirty = true;
        }
        ctx.request_repaint();
    }

    /// Load the profile in use: the selected one, or for a family the member made for this photo's color space.
    fn use_member(&mut self) {
        self.member = self.profile.map(|i| profiles::pick(&self.fams, i, self.img.as_ref().and_then(|i| i.icc.as_deref())));
        self.invalidate_color();
        self.plan = None;
        self.profile_error = self.missing_profile.clone();
        if self.profile_error.is_some() { return; }
        if self.member.is_none() { self.proof = Proof::Off; }
        let (Some(image), Some(media)) = (self.img.clone(), self.media()) else { return };
        let profile = self.member.map(|i| profiles::read(&self.profiles[i].1)).transpose();
        match profile.and_then(|icc| Plan::new(image, media, icc, self.perceptual)) {
            Ok(p) => self.plan = Some(p),
            Err(e) => self.profile_error = Some(e),
        }
    }

    /// Everything about the sheet except the profile, remembered for this printer.
    fn remember(&mut self) {
        let (Some(k), Some(m)) = (self.cur_key(), self.media().map(|m| format!("{}x{}", m.w, m.h))) else { return };
        let e = self.store.printers.entry(k).or_default();
        e.perceptual = self.perceptual;
        e.paper = Some(m);
        e.size = Some(self.size.key());
        e.fit = Some(if self.whole { "whole" } else { "fill" }.into());
        e.per_sheet = self.per_sheet;
        e.border = Some(self.border.key().into());
        e.marks = self.marks;
    }

    /// Apply remembered choices once the printer's paper list is known; the loaded paper wins.
    fn apply_caps(&mut self, ctx: &egui::Context) {
        let prefs = self.cur_key().and_then(|k| self.store.printers.get(&k)).cloned().unwrap_or_default();
        let Some(c) = self.caps_ref() else { return };
        let by_size = |s: Option<(i32, i32)>| s.and_then(|s| c.media.iter().position(|m| (m.w, m.h) == s));
        let remembered = prefs.paper.as_deref().and_then(|p| by_size(p.split_once('x').and_then(|(a, b)| Some((a.parse().ok()?, b.parse().ok()?)))));
        let loaded = by_size(c.ready).or(by_size(c.default_size));
        self.media_idx = loaded.or(remembered).or(Some(0)).unwrap_or(0);
        let same = remembered == Some(self.media_idx);
        self.perceptual = prefs.perceptual;
        self.whole = prefs.fit.as_deref() == Some("whole");
        self.size = prefs.size.as_deref().and_then(Size::from_key).and_then(|k| self.resolve(k)).unwrap_or_else(|| self.default_size());
        self.per_sheet = if same { prefs.per_sheet } else { None };
        self.border = prefs.border.as_deref().map(Border::from_key).unwrap_or_default();
        self.marks = prefs.marks;
        if let Some(k) = std::env::var("PRINTCRAFT_SHOT_SIZE").ok().and_then(|k| Size::from_key(&k)) {
            self.size = k; // developer aid for screenshots
        }
        self.fix_size();
        self.apply_profile_for_paper(ctx);
    }

    /// A remembered size as it is offered now (a remembered own shape that repeats the whole sheet becomes it).
    fn resolve(&self, k: Size) -> Option<Size> {
        sheet::resolve_size(k, &self.papers()?, self.dims().unwrap_or((2, 3)))
    }

    /// The print size must be one that still fits this paper and photo; otherwise the default for this paper.
    fn fix_size(&mut self) {
        if !self.avail().iter().any(|a| a.0 == self.size) {
            self.size = self.default_size();
            self.per_sheet = None;
        }
    }

    /// Largest standard photo size that fits the paper; the whole sheet when the paper is itself one.
    fn default_size(&self) -> Size {
        self.papers().map(|p| sheet::default_size(&p, self.dims().unwrap_or((2, 3)))).unwrap_or(Size::Full)
    }

    /// "Your photo is wider than this print." when the photo's shape differs from the print's.
    fn shape_note(&self) -> Option<&'static str> {
        let cell = self.plan_sheet()?.cells.first().map(|c| (c.w, c.h))?;
        sheet::mismatch(self.dims()?, cell)
    }

    /// Whole photo is in effect: chosen, and the shapes differ.
    fn show_whole(&self) -> bool {
        self.whole && self.shape_note().is_some()
    }

    fn avail(&self) -> Vec<(Size, usize)> {
        match self.papers() {
            Some(p) => sheet::available_in(&p, self.dims().unwrap_or((2, 3))),
            None => vec![(Size::Original, 1), (Size::Full, 1), (Size::Square, 1)],
        }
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
                    self.usb_hint = discover::banner(&usb, &self.printers, discover::ipp_usb_installed(), discover::gutenprint_installed());
                    self.sel = keep.and_then(|u| self.printers.iter().position(|p| p.uri == u));
                    let want = std::env::var("PRINTCRAFT_PRINTER").unwrap_or_default().to_lowercase();
                    if self.sel.is_none() && !want.is_empty() {
                        if let Some(i) = self.printers.iter().position(|p| p.name.to_lowercase().contains(&want)) {
                            self.select_printer(ctx, i, false);
                        }
                    } else if want.is_empty() && let Some(i) = auto_choice(&self.printers, self.sel, self.user_picked, &self.store) {
                        self.select_printer(ctx, i, false);
                    }
                }
                Msg::Caps(uri, r) => {
                    if self.sel.and_then(|i| self.printers.get(i)).is_some_and(|p| p.uri == uri) {
                        self.caps = Some(r);
                        self.apply_caps(ctx);
                    }
                }
                Msg::Loaded(seq, r) => {
                    if seq != self.load_gen { continue; }
                    self.busy = None;
                    match r {
                        Ok((i, p, d, path)) => {
                            if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
                                self.store.last_folder = Some(dir.to_string_lossy().into_owned());
                                self.prefs_dirty = true;
                            }
                            self.img = Some(i);
                            self.proxy = Some(p);
                            self.use_member();
                            self.path = Some(path);
                            self.rot = 0;
                            self.crop = Crop::default();
                            self.upload(ctx, &d);
                            self.fix_size();
                            ctx.request_repaint();
                            self.status.clear();
                            if let Some(n) = self.img.as_ref().and_then(|i| i.note.clone()).filter(|n| n == crate::source::DAMAGED) {
                                self.status = n;
                            }
                        }
                        Err(e) if e.is_empty() => {}
                        Err(e) => self.status = e,
                    }
                }
                Msg::Color(seq, result) => {
                    self.color_running = false;
                    if seq != self.color_gen { continue; }
                    match result {
                        Ok(preview) => {
                            self.gamut = preview.gamut;
                            self.proof_tex = preview.proof.map(|d| {
                                if let Some([r,g,b]) = d.paper { self.paper_color = Color32::from_rgb(r,g,b); }
                                let ci = egui::ColorImage::from_rgba_unmultiplied([d.w, d.h], &d.rgba);
                                ctx.load_texture("proof", ci, egui::TextureOptions::LINEAR)
                            });
                        }
                        Err(e) => self.proof_error = Some(format!("Proof failed. Turn it off or change profile. {e}")),
                    }
                }
                Msg::ProfileAdded(r) => match r {
                    Ok(path) => {
                        self.rescan_profiles();
                        let idx = self.profiles.iter().position(|(_, p)| *p == path);
                        self.set_profile(ctx, idx, true);
                        self.status = "Profile added.".into();
                    }
                    Err(e) if e.is_empty() => {}
                    Err(e) => self.status = e,
                },
                Msg::Printed(r, uri) => {
                    self.printing = false;
                    self.busy = None;
                    self.status = match r {
                        Ok((id, secs)) => {
                            self.watch_job(ctx, id, uri.clone());
                            if quiet::applies(&uri) { cups::QUIET_WORDS.to_string() } else { format!("Waiting for the printer… (job {id}; prepared in {secs:.1} s)") }
                        }
                        Err(e) => format!("Print: {e}"),
                    };
                }
                Msg::JobStatus(id, text) => self.status = format!("{text} (job {id})"),
                Msg::StatusText(text) => self.status = text,
            }
        }
    }

    /// Follow a submitted job in the background and show what the printer really says.
    fn watch_job(&self, ctx: &egui::Context, id: i32, uri: String) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        let (tx2, ctx2) = (tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let report = |m: String| {
                let _ = tx.send(Msg::JobStatus(id, m));
                ctx.request_repaint();
            };
            if quiet::applies(&uri) {
                // The printer is left alone: the words are shown as they are, without a job number.
                job::follow(&uri, id, |m| {
                    let _ = tx2.send(Msg::StatusText(m));
                    ctx2.request_repaint();
                });
            } else {
                cups::watch_job(|| cups::job_info(&uri, id), report, std::time::Duration::from_secs(2), 600);
            }
        });
    }

    fn caps_ref(&self) -> Option<&Caps> {
        self.caps.as_ref().and_then(|c| c.as_ref().ok())
    }

    fn media(&self) -> Option<&cups::Media> {
        self.caps_ref().and_then(|c| c.media.get(self.media_idx))
    }

    fn dpi(&self) -> f64 {
        self.caps_ref().map(cups::pick_dpi).unwrap_or(300) as f64
    }

    /// Photo size as shown (after rotation).
    fn dims(&self) -> Option<(usize, usize)> {
        let i = self.img.as_ref()?;
        Some(if self.rot % 2 == 1 { (i.h, i.w) } else { (i.w, i.h) })
    }

    fn landscape(&self) -> bool {
        self.dims().is_some_and(|d| d.0 > d.1)
    }

    /// The paper laid out each way: first turned to suit the photo, then the other way.
    fn papers(&self) -> Option<Vec<sheet::Paper>> {
        Some(job::papers(self.media()?, self.cal().as_ref(), self.landscape()))
    }

    /// The sheet as it will come out: turned to suit the photo (a fixed print size picks the way that holds more prints);
    /// borderless whenever the printer offers it.
    fn sheet_input(&self) -> Option<sheet::Input> {
        Some(job::sheet_input(self.media()?, self.cal().as_ref(), self.dims().unwrap_or((2, 3)), &self.choices()))
    }

    fn choices(&self) -> job::Choices {
        job::Choices { size: self.size, border: self.border, per_sheet: self.per_sheet, marks: self.marks, whole: self.whole, crop: self.crop }
    }

    fn plan_sheet(&self) -> Option<sheet::Sheet> {
        Some(sheet::plan(&self.sheet_input()?))
    }

    fn px_sheet(&self, dpi: f64) -> Option<sheet::PxSheet> {
        Some(job::px_sheet(self.media()?, self.cal().as_ref(), self.dims()?, &self.choices(), dpi))
    }

    fn print(&mut self, ctx: &egui::Context) {
        let (Some(plan), Some(pr), Some(caps), Some(px)) =
            (self.plan.clone(), self.sel.and_then(|i| self.printers.get(i)).cloned(), self.caps_ref().cloned(), self.px_sheet(self.dpi()))
        else {
            return;
        };
        if self.media() != Some(&plan.media) { return; }
        let Some(format) = cups::pick_format(&caps) else {
            self.status = "This printer accepts none of PWG raster, URF or JPEG.".into();
            return;
        };
        let (copies, dpi, landscape) = (self.copies, self.dpi() as u32, job::landscape(&px));
        let name = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "photo".into());
        self.printing = true;
        self.busy = Some("Preparing print…".into());
        let rot = self.rot;
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let t = Tm::start("print");
            let lay = px.layout.clone();
            let started = std::time::Instant::now();
            let r = job::render(&plan, rot, &px)
                .and_then(|page| {
                    t.lap("  render page (rotate, color, resample, dither, compose)");
                    let r = job::submit(&page, lay.page_px.0, lay.page_px.1, landscape, dpi, &pr.uri, &caps, &plan.media, plan.media.borderless, copies, format, &name);
                    t.lap("  encode document and send");
                    r
                })
                .map(|id| (id, started.elapsed().as_secs_f64()));
            t.done();
            let _ = tx.send(Msg::Printed(r, pr.uri.clone()));
            ctx.request_repaint();
        });
    }

    fn preview_sheet(&self) -> Option<sheet::PxSheet> {
        let sh = self.plan_sheet()?;
        let full = (sh.sheet.0.max(sh.sheet.1) / 25.4 * self.dpi()).max(1.0);
        Some(sheet::to_px(&sh, self.dpi() * PREVIEW_EDGE / full, self.dims()?, self.crop, self.show_whole()))
    }

    // ---------------------------------------------------------------- UI

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        let foot = egui::Frame::new().inner_margin(egui::Margin { left: 0, right: style::BAR_GUTTER as i8, top: 16, bottom: 12 });
        egui::Panel::bottom("printbar").frame(foot).show_separator_line(false).show(ui, |ui| {
            let top = ui.max_rect().top() - 16.0;
            ui.painter().hline(ui.max_rect().x_range(), top + 0.5, Stroke::new(1.0, style::LINE));
            let ready = self.plan.is_some() && self.sel.is_some() && self.busy.is_none()
                && (self.proof == Proof::Off || (self.proof_tex.is_some()
                    && self.px_sheet(self.dpi()).is_some_and(|p| self.color_layout == Some((self.rot, p.layout, self.proof)))));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let before = self.copies;
                style::stepper(ui, &mut self.copies, 1..=99).on_hover_text("Copies: how many sheets");
                if self.copies != before {
                    ui.ctx().request_repaint();
                }
                let w = ui.available_width();
                let b = ui.add_enabled_ui(ready, |ui| style::button(ui, egui::vec2(w, 36.0), "Print", style::semibold(14.0), style::PRINT_BG, None, style::PRINT_FG, None)).inner;
                if b.clicked() && ready {
                    self.print(&ctx);
                }
            });
            ui.add_space(-2.0);
            // Two lines at most, always the same height, so the footer never moves.
            let line = self.busy.as_ref().or(self.profile_error.as_ref()).or(self.proof_error.as_ref())
                .or(self.settings_error.as_ref()).unwrap_or(&self.status).clone();
            let (rect, resp) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), Sense::hover());
            if !line.is_empty() {
                let mut job = egui::text::LayoutJob::simple(line.clone(), style::body(12.0), style::LABEL, rect.width() - 14.0);
                job.wrap.max_rows = 2;
                job.halign = egui::Align::Center;
                let g = ui.painter().layout_job(job);
                let one = g.rows.len() == 1;
                let x = rect.center().x + if one { 6.0 } else { 0.0 };
                let gw = g.rows.first().map(|r| r.rect().width()).unwrap_or(0.0);
                if one {
                    ui.painter().circle_filled(egui::pos2(x - gw / 2.0 - 7.0, rect.top() + 7.5), 3.0, style::KNOB_OFF);
                }
                ui.painter().galley(egui::pos2(x, rect.top()), g, style::LABEL);
                if !one {
                    resp.on_hover_text(line);
                }
            }
        });
        // The scrollbar gets its own gutter (solid, not floating), always reserved so nothing shifts
        // when it appears: controls end PAD (the left padding) before the bar, the bar sits in the
        // panel's right padding, and the footer is inset by the same gutter so right edges line up.
        let sc = &mut ui.spacing_mut().scroll;
        *sc = egui::style::ScrollStyle::solid();
        sc.bar_width = style::BAR_W;
        sc.bar_inner_margin = style::PAD;
        // The solid bar takes its colors from the visuals: a quiet grey handle on a slightly lighter track.
        let controls = ui.visuals().clone();
        let v = ui.visuals_mut();
        v.extreme_bg_color = style::LINE;
        v.widgets.inactive.bg_fill = style::BOX_LINE;
        v.widgets.hovered.bg_fill = style::KNOB_OFF;
        v.widgets.active.bg_fill = style::KNOB_OFF;
        egui::ScrollArea::vertical().auto_shrink([false, false]).scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible).show(ui, |ui| {
            *ui.visuals_mut() = controls;
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.y = style::GAP;
            ui.add_space(20.0);
            self.section_photo(ui, &ctx);
            self.section_printer(ui, &ctx);
            self.section_layout(ui, &ctx);
            self.section_color(ui);
        });
    }

    /// Space, the rule and the heading that open a group.
    fn group(ui: &mut egui::Ui, name: &str, note: &str, note_col: Color32) {
        ui.add_space(4.0);
        style::rule(ui);
        ui.add_space(5.0);
        style::heading(ui, name, note, note_col);
        ui.add_space(2.0);
    }

    fn section_photo(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        if ui.add_enabled_ui(!self.printing, |ui| style::button(ui, egui::vec2(ui.available_width(), 34.0), "Open photo…", style::semibold(13.0), style::FIELD, Some(style::FIELD_LINE), style::FG, Some(style::folder))).inner.clicked() {
            self.open(ctx, None);
        }
        ui.add_space(-2.0);
        let name = self.path.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Drop a PNG, TIFF or JPEG here".into());
        let size = self.img.as_ref().map(|i| format!("{} × {}", i.w, i.h)).unwrap_or_default();
        let (rect, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 16.0), Sense::hover());
        let p = ui.painter();
        let g = p.layout_no_wrap(size, style::body(12.0), style::LABEL);
        let sw = g.size().x;
        p.galley(egui::pos2(rect.right() - sw, rect.center().y - g.size().y / 2.0), g, style::LABEL);
        let col = if self.path.is_some() { style::FG } else { style::LABEL };
        let mut job = egui::text::LayoutJob::simple_singleline(name, style::body(13.0), col);
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.width() - sw - 12.0);
        let g = p.layout_job(job);
        p.galley(egui::pos2(rect.left(), rect.center().y - g.size().y / 2.0), g, col);
    }

    fn section_printer(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        Self::group(ui, "Printer", "", style::LABEL);
        let cur = self.sel.and_then(|i| self.printers.get(i)).map(|p| p.label()).unwrap_or_else(|| if self.searching { "Looking for printers…".into() } else { "No printer found".into() });
        let mut pick = None;
        ui.horizontal(|ui| {
            egui::ComboBox::from_id_salt("printer").width(ui.available_width() - style::H - 8.0).truncate().icon(style::chevron_icon).selected_text(cur).show_ui(ui, |ui| {
                for (i, p) in self.printers.iter().enumerate() {
                    if ui.selectable_label(self.sel == Some(i), p.label()).clicked() {
                        pick = Some(i);
                    }
                }
            });
            if style::icon_button(ui, style::refresh).on_hover_text("Refresh the printer list").clicked() {
                self.refresh_printers(ctx);
            }
        });
        if let Some(i) = pick {
            self.select_printer(ctx, i, true);
        }
        let canvas = self.media().is_some_and(|m| m.canvas_pt.is_some());
        let cal = self.cal();
        ui.add_space(-4.0);
        ui.allocate_ui_with_layout(egui::vec2(ui.available_width(), 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            let b = ui
                .add_enabled_ui(canvas && self.busy.is_none(), |ui| style::link(ui, "Calibrate…"))
                .inner
                .on_hover_text("Measure where the card sits in this printer, so photos land exactly on the perforations.")
                .on_disabled_hover_text("Only for printers set up through Gutenprint (such as the Canon SELPHY), where the card sits inside a larger page.");
            if b.clicked() {
                self.open_calibration();
            }
            let t = match (&cal, canvas) {
                (Some(c), _) => format!("Calibrated {}", style::short_date(&c.date)),
                (None, true) => "Not calibrated".into(),
                _ => String::new(),
            };
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(RichText::new(t).size(12.0).color(style::LABEL)).truncate());
            });
        });
        if let Some(h) = &self.usb_hint {
            ui.label(RichText::new(h).size(12.0).color(style::WARN));
        }
        if let Some(Err(e)) = &self.caps {
            ui.label(RichText::new(format!("Could not read printer: {e}")).size(12.0).color(style::ERROR));
        }
    }

    fn open_calibration(&mut self) {
        let c = self.cal();
        self.calib_edit = c.as_ref().map(|c| c.readings()).unwrap_or([0.0; 4]);
        self.calib_bleed = c.map(|c| c.bleed).unwrap_or(settings::Calibration::BLEED_MM);
        self.calib_open = true;
    }

    /// The calibration sheet goes out through the same job code as Print.
    fn print_calibration_sheet(&mut self, ctx: &egui::Context) {
        let (Some(pr), Some(caps), Some(media)) = (self.sel.and_then(|i| self.printers.get(i)).cloned(), self.caps_ref().cloned(), self.media().cloned()) else { return };
        let (Some(format), Some(paper)) = (cups::pick_format(&caps), canvas::CanvasPaper::from_media(&media)) else {
            self.status = "This printer accepts none of PWG raster, URF or JPEG.".into();
            return;
        };
        let dpi = self.dpi() as u32;
        self.printing = true;
        self.busy = Some("Preparing the calibration sheet…".into());
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let (rgb, w, h) = chart::canvas_page(dpi, &pr.name, &media.label, &paper);
            let r = job::submit(&rgb, w, h, false, dpi, &pr.uri, &caps, &media, true, 1, format, "printcraft calibration sheet").map(|id| (id, started.elapsed().as_secs_f64()));
            let _ = tx.send(Msg::Printed(r, pr.uri.clone()));
            ctx.request_repaint();
        });
    }

    fn save_calibration(&mut self, ctx: &egui::Context, cal: Option<settings::Calibration>) {
        let (Some(k), Some(m)) = (self.cur_key(), self.media().map(|m| format!("{}x{}", m.w, m.h))) else { return };
        let e = self.store.printers.entry(k).or_default();
        match cal {
            Some(c) => e.calibration.insert(m, c),
            None => e.calibration.remove(&m),
        };
        self.prefs_dirty = true;
        ctx.request_repaint();
    }

    fn calibration_window(&mut self, ctx: &egui::Context) {
        if !self.calib_open {
            return;
        }
        let name = self.sel.and_then(|i| self.printers.get(i)).map(|p| p.name.clone()).unwrap_or_default();
        let paper = self.media().map(|m| m.label.clone()).unwrap_or_default();
        let (mut save, mut reset, mut cancel, mut print) = (false, false, false, false);
        let calibrated = self.cal().is_some();
        egui::Window::new("Calibrate").collapsible(false).resizable(false).anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0]).fixed_size([440.0, 0.0]).show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            ui.label(RichText::new(format!("{name}, {paper}")).strong());
            ui.label(RichText::new("Do this once. Afterwards photos land exactly on the perforations of this paper.").weak().small());
            ui.separator();
            ui.label(RichText::new("1. Print the calibration sheet").strong());
            if ui.add_enabled(self.busy.is_none(), egui::Button::new("Print calibration sheet")).clicked() {
                print = true;
            }
            ui.label(RichText::new("2. Tear off the tabs. At each edge (A top, B right, C bottom, D left), find the last bar that still touches the edge. Type its number. Hold the sheet the way it came out (tabs top and bottom).").weak().small());
            let help = ["top edge", "right edge", "bottom edge", "left edge"];
            for (i, letter) in ["A", "B", "C", "D"].iter().enumerate() {
                let max = settings::Calibration::RANGE_MM[i];
                ui.horizontal(|ui| {
                    ui.label(RichText::new(*letter).strong().size(18.0));
                    let r = ui.add(egui::DragValue::new(&mut self.calib_edit[i]).range(-max..=max).speed(0.05).fixed_decimals(1).suffix(" mm"));
                    if r.changed() {
                        self.calib_edit[i] = (self.calib_edit[i] * 2.0).round() / 2.0;
                    }
                    ui.label(RichText::new(format!("{}: + is cut into the card, - is paper beyond it", help[i])).weak().small());
                });
            }
            ui.horizontal(|ui| {
                ui.label("Edge bleed");
                ui.add(egui::DragValue::new(&mut self.calib_bleed).range(0.0..=3.0).speed(0.05).fixed_decimals(1).suffix(" mm"));
                ui.label(RichText::new("how far the photo runs past the card edge (0.5 when calibrated, 1.5 when not)").weak().small());
            });
            ui.separator();
            ui.horizontal(|ui| {
                if ui.add(egui::Button::new(RichText::new("Save").strong())).clicked() {
                    save = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
                if ui.add_enabled(calibrated, egui::Button::new("Reset calibration")).clicked() {
                    reset = true;
                }
            });
        });
        if print {
            self.print_calibration_sheet(ctx);
        }
        if save {
            let c = settings::Calibration::new(self.calib_edit, self.calib_bleed, settings::today());
            self.save_calibration(ctx, Some(c));
            self.calib_open = false;
        }
        if reset {
            self.save_calibration(ctx, None);
            self.calib_open = false;
        }
        if cancel {
            self.calib_open = false;
        }
    }

    fn section_layout(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) {
        let kind = match (self.caps_ref(), self.media()) {
            (Some(c), Some(m)) if c.ready == Some((m.w, m.h)) => c.ready_type.clone().map(|t| format!("Paper type: {t}")),
            _ => None,
        };
        let loaded = match (self.caps_ref(), self.media()) {
            (Some(c), Some(m)) if c.ready.is_some() && c.ready != Some((m.w, m.h)) => "Not the paper in the printer now".to_string(),
            _ => kind.unwrap_or_default(),
        };
        Self::group(ui, "Layout", &loaded, style::LABEL);
        // Paper
        let names: Vec<String> = self.caps_ref().map(|c| c.media.iter().map(|m| m.label.clone()).collect()).unwrap_or_default();
        let cur = names.get(self.media_idx).cloned().unwrap_or_else(|| "–".into());
        let before = self.media_idx;
        style::row(ui, "Paper", |ui| {
            egui::ComboBox::from_id_salt("media").width(ui.available_width()).truncate().icon(style::chevron_icon).selected_text(cur).show_ui(ui, |ui| {
                for (i, n) in names.iter().enumerate() {
                    ui.selectable_value(&mut self.media_idx, i, n);
                }
            });
        });
        if self.media_idx != before {
            self.per_sheet = None;
            self.fix_size();
            self.apply_profile_for_paper(ctx);
            self.prefs_dirty = true;
        }
        // Print size
        self.fix_size();
        let avail = self.avail();
        let (papers, img) = (self.papers(), self.dims().unwrap_or((2, 3)));
        let name = |s: Size, n: usize| papers.as_ref().map(|p| sheet::label(s, n, p, img)).unwrap_or_default();
        let cur = avail.iter().find(|a| a.0 == self.size).map(|a| name(a.0, a.1)).unwrap_or_default();
        let before = self.size;
        style::row(ui, "Print size", |ui| {
            egui::ComboBox::from_id_salt("size").width(ui.available_width()).truncate().icon(style::chevron_icon).selected_text(cur).show_ui(ui, |ui| {
                for (s, n) in &avail {
                    ui.selectable_value(&mut self.size, *s, name(*s, *n));
                }
            });
        });
        if self.size != before {
            self.per_sheet = None;
            self.prefs_dirty = true;
        }
        // The shape question: a full-width block of fixed height that is always there (dimmed when the photo already
        // has the print's shape), so the sidebar never jumps.
        let note = self.shape_note();
        let (block, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 74.0), Sense::hover());
        ui.painter().rect_filled(block, 8, style::WELL);
        ui.scope_builder(egui::UiBuilder::new().max_rect(block.shrink(10.0)), |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let txt = note.unwrap_or(if self.img.is_some() { "Your photo already fits this print." } else { "Open a photo to see how it fits this print." });
            ui.add(egui::Label::new(RichText::new(txt).size(12.5).color(if note.is_some() { style::FG } else { style::LABEL })).truncate());
            ui.add_enabled_ui(note.is_some(), |ui| {
                if style::segmented(ui, &mut self.whole, &[(false, "Crop to fill"), (true, "Show the whole photo")]) {
                    self.prefs_dirty = true;
                }
            });
        });
        // Zoom: always there, dimmed when there is nothing to zoom.
        let fill = self.size != Size::Original && !self.show_whole() && self.img.is_some();
        ui.add_enabled_ui(fill, |ui| {
            ui.set_opacity(if fill { 1.0 } else { 0.4 });
            style::row(ui, "Zoom", |ui| {
                let w = ui.available_width() - 38.0 - 12.0;
                style::slider(ui, &mut self.crop.zoom, 1.0..=8.0, w);
                ui.add_space(4.0);
                let pct = format!("{:.0}%", self.crop.zoom * 100.0);
                let r = ui.add_sized([38.0, style::H], egui::Label::new(RichText::new(pct).color(style::FG2)).sense(Sense::click()).halign(egui::Align::Max));
                if r.on_hover_text("Reset the zoom").clicked() {
                    self.crop = Crop::default();
                }
            });
        });
        // Per sheet
        let max_n = self.plan_sheet().map(|s| s.max_n).unwrap_or(1);
        style::row(ui, "Per sheet", |ui| {
            ui.add_enabled_ui(max_n > 1, |ui| {
                let mut n = self.per_sheet.unwrap_or(max_n).clamp(1, max_n);
                let r = egui::ComboBox::from_id_salt("per_sheet").width(ui.available_width()).icon(style::chevron_icon).selected_text(n.to_string()).show_ui(ui, |ui| {
                    let mut changed = false;
                    for k in 1..=max_n {
                        changed |= ui.selectable_value(&mut n, k, k.to_string()).changed();
                    }
                    changed
                });
                let hint = if max_n > 1 { format!("up to {max_n}") } else { "one print".into() };
                let rect = r.response.rect;
                ui.painter().text(egui::pos2(rect.right() - 24.0, rect.center().y), egui::Align2::RIGHT_CENTER, hint, style::body(12.0), style::LABEL.gamma_multiply(if max_n > 1 { 1.0 } else { 0.7 }));
                if r.inner == Some(true) {
                    self.per_sheet = (n < max_n).then_some(n);
                    self.prefs_dirty = true;
                }
            });
        });
        let ppi = self.px_sheet(self.dpi()).map(|p| layout::effective_ppi(&p.layout, self.dpi()));
        let (txt, col) = match ppi {
            Some(p) if p < LOW_PPI => (format!("{p:.0} ppi at this size: low, the print may look soft"), style::WARN),
            Some(p) => (format!("{p:.0} ppi at this size"), style::LABEL),
            None => ("Resolution: needs photo + printer".into(), style::LABEL),
        };
        ui.add_space(-8.0);
        style::note(ui, &txt, col, 16.0, false);
        // Border
        let fixed_size = self.size.fixed();
        style::row(ui, "Border", |ui| {
            ui.add_enabled_ui(!fixed_size, |ui| {
                if style::segmented(ui, &mut self.border, &[(Border::None, "None"), (Border::Thin, "Thin"), (Border::Wide, "Wide")]) {
                    self.prefs_dirty = true;
                }
            });
        });
        // Cut marks
        let s = self.plan_sheet();
        let mut on = s.as_ref().is_some_and(|s| s.marks_on);
        let asked = self.marks.unwrap_or(s.as_ref().is_some_and(|s| s.cells.len() > 1));
        style::row(ui, "", |ui| {
            if style::checkbox(ui, &mut on, "Cut marks").changed() {
                self.marks = Some(on);
                self.prefs_dirty = true;
            }
        });
        // One line, always there, for whichever of the two notes applies.
        let note = if fixed_size {
            "A set print size leaves its own white space."
        } else if asked && s.as_ref().is_some_and(|s| !s.marks_fit) {
            "No room for cut marks at this size."
        } else {
            ""
        };
        ui.add_space(-8.0);
        style::note(ui, note, style::LABEL, 16.0, false);
    }

    fn section_color(&mut self, ui: &mut egui::Ui) {
        Self::group(ui, "Color", "", style::LABEL);
        let none = "None (standard sRGB)";
        let sel_name = if self.missing_profile.is_some() { "Missing profile".into() } else { self.profile.and_then(|i| self.prof_desc.get(i).cloned()).unwrap_or_else(|| none.into()) };
        let mut pick: Option<Option<usize>> = None;
        let mut add = false;
        style::row(ui, "Profile", |ui| {
            egui::ComboBox::from_id_salt("profile").width(ui.available_width()).truncate().icon(style::chevron_icon).selected_text(sel_name).show_ui(ui, |ui| {
                if ui.selectable_label(self.profile.is_none(), none).clicked() {
                    pick = Some(None);
                }
                for (i, d) in self.prof_desc.iter().enumerate() {
                    let same = |j: usize| matches!((&self.fams[i], &self.fams[j]), (Some(a), Some(b)) if a.0.eq_ignore_ascii_case(&b.0));
                    if (0..i).any(same) {
                        continue; // a family is listed once
                    }
                    if ui.selectable_label(self.profile.is_some_and(|j| j == i || same(j)), d).clicked() {
                        pick = Some(Some(i));
                    }
                }
                ui.separator();
                if ui.selectable_label(false, "Add profile…").clicked() {
                    add = true;
                }
            });
        });
        let mismatch = self.profile.and_then(|i| self.prof_desc.get(i)).zip(self.sel.and_then(|i| self.printers.get(i))).and_then(|(d, p)| {
            let stem = self.profile.and_then(|i| self.profiles.get(i)).map(|(s, _)| s.as_str()).unwrap_or("");
            profiles::mismatch_note(&format!("{d} {stem}"), &format!("{} {} {}", p.make_model, p.info, p.name))
        });
        if let Some(m) = &mismatch {
            ui.add_space(-6.0);
            style::note(ui, m, style::WARN, 16.0, false);
        }
        let ctx = ui.ctx().clone();
        if let Some(p) = pick {
            self.set_profile(&ctx, p, true);
        }
        if add {
            let (tx, c2) = (self.tx.clone(), ctx.clone());
            std::thread::spawn(move || {
                let r = match rfd::FileDialog::new().add_filter("Color profiles", PROFILE_EXTENSIONS).pick_file() {
                    Some(f) => profiles::add(&f, &profile_dir()),
                    None => Err(String::new()),
                };
                let _ = tx.send(Msg::ProfileAdded(r));
                c2.request_repaint();
            });
        }
        let version = match (self.member.and_then(|m| self.fams.get(m)), self.img.is_some()) {
            (Some(Some((_, sp))), true) => format!(" · using the {} version", sp.label()),
            _ => String::new(),
        };
        let src = match self.img.as_ref().and_then(|i| i.icc.as_ref()) {
            _ if self.img.as_ref().and_then(|i| i.note.as_deref()) == Some(crate::source::DAMAGED) => "Photo: damaged color information, treated as sRGB".into(),
            _ if self.img.as_ref().is_some_and(|i| i.note.is_some()) => self.img.as_ref().and_then(|i| i.note.clone()).unwrap_or_default(),
            Some(d) => format!("Photo: {}", color::profile_description(d).unwrap_or_else(|| "embedded profile".into())),
            None if self.img.is_some() => "Photo: untagged, treated as sRGB".into(),
            None => "Photo: –".into(),
        };
        let has = self.plan.as_ref().is_some_and(|p| p.printer.is_some());
        let (status, col) = if let Some(e) = self.profile_error.as_deref().or(self.proof_error.as_deref()) {
            (e, style::WARN)
        } else if self.img.is_none() {
            ("Open a photo to check color", style::FG2)
        } else if has {
            if self.gamut.is_empty() { ("Updating color preview…", style::FG2) } else { (self.gamut.as_str(), style::FG2) }
        } else if self.media().is_some_and(|m| !m.raw_color_option) {
            ("Sending sRGB. Printer may adjust color.", style::WARN)
        } else {
            ("Standard sRGB", style::FG2)
        };
        ui.add_space(-6.0);
        ui.spacing_mut().item_spacing.y = 2.0;
        style::note_capped(ui, status, "Estimated with relative colorimetric and black point compensation. This does not change the intent.", col, 30.0);
        style::note(ui, &format!("{src}{version}"), style::LABEL, 16.0, false);
        ui.spacing_mut().item_spacing.y = style::GAP;
        if self.caps_ref().and_then(cups::pick_format) == Some("image/jpeg") {
            style::note(ui, "This printer only accepts JPEG; sending quality 100.", style::LABEL, 16.0, false);
        }
        ui.add_enabled_ui(has, |ui| {
            ui.scope(|ui| style::row(ui, "Intent", |ui| {
                if style::segmented(ui, &mut self.perceptual, &[(false, "Relative"), (true, "Perceptual")]) {
                    self.prefs_dirty = true;
                    self.use_member();
                }
            })).response.on_hover_text("Relative keeps in-gamut colors with black point compensation. Perceptual can shift tones across the photo.");
            ui.scope(|ui| style::row(ui, "Soft proof", |ui| {
                style::segmented(ui, &mut self.proof, &[(Proof::Off, "Off"), (Proof::Normal, "On"), (Proof::Paper, "Paper")]);
            })).response.on_hover_text("On simulates printer black. Paper also simulates the profile’s paper white.");
        });
        style::note_capped(ui, &self.display.why, "Display conversion used for this preview", style::LABEL, 30.0);
    }

    fn canvas(&mut self, ui: &mut egui::Ui) {
        let avail = ui.available_rect_before_wrap();
        let ctx = ui.ctx().clone();
        let Some(px) = self.preview_sheet() else {
            if self.busy.is_some() {
                egui::Spinner::new().size(28.0).paint_at(ui, egui::Rect::from_center_size(avail.center() - egui::vec2(0.0, 30.0), egui::vec2(28.0, 28.0)));
                ui.ctx().request_repaint();
            }
            let msg = if self.busy.is_some() { "Working…" } else if self.img.is_none() { "Drop a photo here, or Open photo…" } else { "Choose a printer" };
            ui.painter().text(avail.center(), Align2::CENTER_CENTER, msg, style::body(15.0), style::FG2);
            return;
        };
        let lay = px.layout.clone();
        let frame_t = Tm::start("frame");
        let (pw, ph) = (lay.page_px.0 as f32, lay.page_px.1 as f32);
        // The sheet and the Rotate button under it are centred together, with a generous surround.
        let under = 28.0 + style::H;
        let s = ((avail.width() * 0.72) / pw).min((avail.height() - 96.0 - under) / ph).max(0.05);
        let page = egui::Rect::from_center_size(avail.center() - egui::vec2(0.0, under / 2.0), egui::vec2(pw * s, ph * s));
        self.page_rect = page;
        let resp = ui.interact(page, ui.make_persistent_id("page"), Sense::click_and_drag());
        let p = ui.painter_at(avail);
        p.add(egui::epaint::Shadow { offset: [0, 2], blur: 10, spread: 0, color: Color32::from_black_alpha(90) }.as_shape(page, 1));
        p.rect_filled(page, 1, self.paper_color);
        let to_screen = |x: usize, y: usize, w: usize, h: usize| egui::Rect::from_min_size(page.min + egui::vec2(x as f32, y as f32) * s, egui::vec2(w as f32, h as f32) * s);
        let (px0, py0, pwid, phei) = lay.printable;
        if px0 > 0 || py0 > 0 || pwid < lay.page_px.0 || phei < lay.page_px.1 {
            // The printer cannot print on the grey edge.
            let grey = Color32::from_rgb(0xe4, 0xe4, 0xe2);
            let pr = to_screen(px0, py0, pwid, phei);
            for r in [egui::Rect::from_min_max(page.min, egui::pos2(page.max.x, pr.top())), egui::Rect::from_min_max(egui::pos2(page.min.x, pr.bottom()), page.max), egui::Rect::from_min_max(egui::pos2(page.min.x, pr.top()), egui::pos2(pr.left(), pr.bottom())), egui::Rect::from_min_max(egui::pos2(pr.right(), pr.top()), egui::pos2(page.max.x, pr.bottom()))] {
                p.rect_filled(r, 0.0, grey);
            }
        }
        let frames: Vec<egui::Rect> = px.frames.iter().map(|&(x, y, w, h)| to_screen(x, y, w, h)).collect();
        let photo: Vec<egui::Rect> = px.photos.iter().map(|&(x, y, w, h)| to_screen(x, y, w, h)).collect();
        if let (Some(t), Some((iw, ih))) = (self.proof_tex.as_ref().or(self.tex.as_ref()), self.dims()) {
            // The photo is the cached display picture; crop, zoom and rotation are only texture coordinates.
            let sr = if self.proof_tex.is_some() {
                layout::Rect { x: 0.0, y: 0.0, w: iw as f64, h: ih as f64 }
            } else { lay.src };
            let (u0, v0, u1, v1) = ((sr.x / iw as f64) as f32, (sr.y / ih as f64) as f32, ((sr.x + sr.w) / iw as f64) as f32, ((sr.y + sr.h) / ih as f64) as f32);
            for frame in &photo {
                let mut mesh = egui::Mesh::with_texture(t.id());
                for (pos, (u, v)) in [(frame.left_top(), (u0, v0)), (frame.right_top(), (u1, v0)), (frame.right_bottom(), (u1, v1)), (frame.left_bottom(), (u0, v1))] {
                    let (u, v) = (0..self.rot).fold((u, v), |(u, v), _| (v, 1.0 - u));
                    mesh.vertices.push(egui::epaint::Vertex { pos, uv: egui::pos2(u, v), color: Color32::WHITE });
                }
                mesh.indices.extend([0, 1, 2, 0, 2, 3]);
                p.add(egui::Shape::mesh(mesh));
            }
        }
        let mut in_band = false;
        for &(x, y, w, h) in &px.trim {
            let r = to_screen(x, y, w, h);
            p.rect_filled(r, 0.0, Color32::from_black_alpha(120));
            in_band |= resp.hover_pos().is_some_and(|h| r.contains(h));
        }
        if in_band {
            resp.clone().on_hover_text(if px.bleed { "A thin strip beyond the paper edge is printed so the photo reaches the edge; it comes off with the tab." } else { "A thin strip at the edge is printed past the paper and trimmed off." });
        }
        for &(x, y, w, h) in &px.marks {
            let r = to_screen(x, y, w, h);
            p.rect_filled(egui::Rect::from_center_size(r.center(), r.size().max(egui::vec2(1.0, 1.0))), 0.0, Color32::BLACK);
        }
        let hover = resp.hover_pos();
        let cell = hover.and_then(|h| frames.iter().position(|f| f.contains(h))).unwrap_or(0);
        let frame = frames[0];
        let dw = lay.dest.2;
        // The trim line: a quiet dash with a faint light outline so it reads on both paper and photo.
        for f in &frames {
            let r = f.shrink(0.5);
            p.rect_stroke(r.expand(1.0), 0.0, Stroke::new(1.0, Color32::from_white_alpha(40)), StrokeKind::Middle);
            let pts = [r.left_top(), r.right_top(), r.right_bottom(), r.left_bottom(), r.left_top()];
            p.add(egui::Shape::dashed_line(&pts, Stroke::new(1.0, Color32::from_black_alpha(56)), 3.0, 2.0));
        }
        let can_crop = self.size != Size::Original && !self.show_whole();
        if can_crop && resp.dragged() {
            for f in &frames {
                for k in 1..3 {
                    let fr = k as f32 / 3.0;
                    let c = Color32::from_white_alpha(70);
                    p.line_segment([egui::pos2(f.left() + f.width() * fr, f.top()), egui::pos2(f.left() + f.width() * fr, f.bottom())], Stroke::new(1.0, c));
                    p.line_segment([egui::pos2(f.left(), f.top() + f.height() * fr), egui::pos2(f.right(), f.top() + f.height() * fr)], Stroke::new(1.0, c));
                }
            }
        }
        if can_crop {
            let img = self.dims().map(|(w, h)| (w as f64, h as f64)).unwrap_or((1.0, 1.0));
            let k = lay.src.w / dw as f64 / s as f64; // source px per screen px
            if resp.dragged() {
                let d = resp.drag_delta();
                self.crop.cx = (self.crop.cx - d.x as f64 * k / img.0).clamp(0.0, 1.0);
                self.crop.cy = (self.crop.cy - d.y as f64 * k / img.1).clamp(0.0, 1.0);
            }
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            if resp.hovered() && scroll != 0.0 {
                let f = photo[cell];
                let (u, v) = resp.hover_pos().map(|h| (((h.x - f.left()) / f.width()).clamp(0.0, 1.0) as f64, ((h.y - f.top()) / f.height()).clamp(0.0, 1.0) as f64)).unwrap_or((0.5, 0.5));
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
        let _ = frame;
        if self.busy.is_some() {
            egui::Spinner::new().paint_at(ui, egui::Rect::from_min_size(avail.right_top() + egui::vec2(-32.0, 12.0), egui::vec2(20.0, 20.0)));
            ctx.request_repaint();
        }
        let narrow = avail.width() < 112.0;
        let rot = egui::Rect::from_center_size(egui::pos2(page.center().x, page.bottom() + 28.0 + style::H / 2.0), egui::vec2(if narrow { style::H } else { 112.0 }, style::H));
        let r = ui.scope_builder(egui::UiBuilder::new().max_rect(rot), |ui| style::button(ui, rot.size(), if narrow { "" } else { "Rotate 90°" }, style::body(13.0), Color32::from_black_alpha(46), None, style::FG2, Some(style::rotate))).inner.on_hover_text("Rotate 90°");
        if r.clicked() {
            self.rotate();
        }
        if resp.dragged() || ui.input(|i| i.smooth_scroll_delta.y != 0.0) {
            frame_t.done();
        }
    }
}

/// Frames to wait before a screenshot (`PRINTCRAFT_SHOT_FRAMES`, so a script can resize the window first).
fn shot_frames() -> u32 {
    std::env::var("PRINTCRAFT_SHOT_FRAMES").ok().and_then(|v| v.parse().ok()).unwrap_or(40)
}

impl App {
    /// Developer aid: `PRINTCRAFT_SCREENSHOT=/path.png` saves the window once it has settled, then exits.
    fn screenshot_if_asked(&mut self, ctx: &egui::Context) {
        let ready = (self.tex.is_some() || std::env::var_os("PRINTCRAFT_SHOT_EMPTY").is_some()) && self.caps_ref().is_some();
        let Some((path, frames)) = &mut self.shot else { return };
        *frames += 1;
        ctx.request_repaint();
        if *frames == shot_frames() && ready {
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
        } else if *frames == shot_frames() {
            *frames = 0;
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.pump(&ctx);
        let native_drop = self.dnd.drain_latest();
        if let Some(f) = ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf())).or(native_drop) {
            self.open(&ctx, Some(f));
        }
        self.screenshot_if_asked(&ctx);
        if !cfg!(test) { self.watch_usb(&ctx); }
        if self.prefs_dirty {
            self.prefs_dirty = false;
            self.remember();
            if !self.read_only {
                self.settings_error = self.store.save(&self.store_path).err().map(|e| format!("Could not save settings. {e}"));
            }
        }
        if self.shot_calib && self.caps_ref().is_some() && self.media().is_some_and(|m| m.canvas_pt.is_some()) {
            self.shot_calib = false; // developer aid: show the calibration panel in the screenshot
            self.calib_edit = [1.0, -0.5, 0.5, 0.0];
            self.calib_open = true;
        }
        self.calibration_window(&ctx);
        let side = egui::Frame::new().fill(style::SIDE).inner_margin(egui::Margin::symmetric(style::PAD as i8, 0)).stroke(Stroke::new(1.0, style::EDGE));
        egui::Panel::right("sidebar").exact_size(style::SIDEBAR).resizable(false).show_separator_line(false).frame(side).show(ui, |ui| self.sidebar(ui));
        self.refresh_color(&ctx);
        egui::CentralPanel::default().frame(egui::Frame::new().fill(style::PREVIEW)).show(ui, |ui| self.canvas(ui));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.dnd.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pr(name: &str, uuid: Option<&str>) -> Printer {
        Printer { name: name.into(), uri: format!("ipp://x/{name}"), uuid: uuid.map(String::from), ..Default::default() }
    }

    #[test]
    fn the_last_printer_is_restored_even_when_it_shows_up_in_a_later_list() {
        let mut store = Store::default();
        // the owner picks the Selphy by hand: its key and name are remembered
        let selphy = pr("Canon_SELPHY_CP1500", Some("urn:uuid:AAAA-1"));
        store.last_printer = Some(settings::printer_key(selphy.uuid.as_deref(), &selphy.name));
        store.last_printer_name = Some(selphy.name.clone());
        // restart: the first list has only the other queue (mDNS is slower), so it is chosen for now ...
        let first = vec![pr("Brother", None)];
        assert_eq!(auto_choice(&first, None, false, &store), Some(0));
        // ... and when the full list arrives the remembered printer replaces it
        let later = vec![pr("Brother", None), selphy.clone()];
        assert_eq!(auto_choice(&later, Some(0), false, &store), Some(1));
        // already on it: nothing to do; picked by hand: never overridden
        assert_eq!(auto_choice(&later, Some(1), false, &store), None);
        assert_eq!(auto_choice(&later, Some(0), true, &store), None);
        // the first list may name it without a uuid: the name still finds it
        let no_uuid = vec![pr("Brother", None), pr("Canon_SELPHY_CP1500", None)];
        assert_eq!(auto_choice(&no_uuid, None, false, &store), Some(1));
        // nothing remembered: the first printer; no printers: nothing
        assert_eq!(auto_choice(&later, None, false, &Store::default()), Some(0));
        assert_eq!(auto_choice(&[], None, false, &store), None);
    }

    #[test]
    fn restored_choice_survives_a_trip_through_the_settings_file() {
        let selphy = pr("Canon_SELPHY_CP1500", Some("urn:uuid:AAAA-1"));
        let s = Store { last_printer: Some(settings::printer_key(selphy.uuid.as_deref(), &selphy.name)), last_printer_name: Some(selphy.name.clone()), last_folder: Some("/photos".into()), ..Default::default() };
        let uniq = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let path = std::env::temp_dir().join(format!("pc-last-{}-{uniq}/printers.toml", std::process::id()));
        s.save(&path).unwrap();
        let back = Store::try_load(&path).unwrap();
        assert_eq!(auto_choice(&[pr("Brother", None), selphy], Some(0), false, &back), Some(1));
        assert_eq!(back.last_folder.as_deref(), Some("/photos"));
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn profiles_match_by_queue_name_or_make_and_model() {
        let profiles = vec![("Other-Printer".to_string(), PathBuf::new()), ("Canon_SELPHY_CP1500".to_string(), PathBuf::new()), ("selphy".to_string(), PathBuf::new())];
        let p = |name: &str, model: &str| Printer { name: name.into(), make_model: model.into(), ..Default::default() };
        assert_eq!(match_profile(&profiles, &p("Canon-SELPHY-CP1500", "Canon SELPHY CP1500")), Some(1), "exact beats contained");
        assert_eq!(match_profile(&profiles, &p("Kitchen", "Canon SELPHY CP1300")), Some(2), "contained in make-and-model");
        assert_eq!(match_profile(&profiles, &p("Kitchen", "Brother HL-L2350DW")), None);
    }

    #[test]
    fn printer_label_prefers_description_then_model_then_spaced_name() {
        let mk = |name: &str, info: &str, model: &str| Printer { name: name.into(), info: info.into(), make_model: model.into(), ..Default::default() };
        assert_eq!(mk("Canon_SELPHY_CP1500", "Canon SELPHY CP1500", "Canon X - Gutenprint").label(), "Canon SELPHY CP1500");
        assert_eq!(mk("Canon_SELPHY_CP1500", "  ", "Canon SELPHY CP1500 model").label(), "Canon SELPHY CP1500 model");
        assert_eq!(mk("Canon_SELPHY_CP1500", "", "").label(), "Canon SELPHY CP1500");
    }

    /// The real SELPHY CP1500 queue: a Gutenprint PPD whose papers are canvases larger than the card.
    fn selphy_caps() -> Caps {
        canvas::caps_from_ppd(&String::from_utf8_lossy(include_bytes!("../tests/fixtures/canon_selphy_cp1500_gutenprint.ppd"))).unwrap()
    }

    #[test]
    fn stale_open_and_proof_results_cannot_change_a_print() {
        let ctx = egui::Context::default();
        let mut app = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()), None);
        (app.tx, app.rx) = channel();
        app.load_gen = 2;
        app.color_gen = 2;
        app.busy = Some("Preparing print…".into());
        app.printing = true;
        app.tx.send(Msg::Loaded(1, Err("old".into()))).unwrap();
        app.tx.send(Msg::Color(1, Err("old".into()))).unwrap();
        app.pump(&ctx);
        assert!(app.status.is_empty() && app.proof_error.is_none());
        app.tx.send(Msg::Color(2, Err("invalid profile".into()))).unwrap();
        app.pump(&ctx);
        assert!(app.proof_error.is_some());
        assert_eq!(app.busy_text(), Some("Preparing print…"));
        assert!(app.printing);
    }

    #[test]
    fn lost_profile_blocks_output_until_an_explicit_choice() {
        let ctx = egui::Context::default();
        let mut app = App::new(&eframe::CreationContext::_new_kittest(ctx.clone()), None);
        (app.tx, app.rx) = channel();
        app.printers = vec![pr("test", None)];
        app.sel = Some(0);
        app.caps = Some(Ok(selphy_caps()));
        app.img = Some(Arc::new(crate::bench::synthetic(10,10)));
        let key = app.paper_key(false).unwrap();
        app.store.printers.entry("name:test".into()).or_default().profiles.insert(key, "missing.icc".into());
        app.apply_profile_for_paper(&ctx);
        assert!(app.profile_error.is_some() && app.plan.is_none());
        app.set_profile(&ctx, None, true);
        assert!(app.profile_error.is_none() && app.plan.unwrap().printer.is_none());
    }

    /// Runs the real UI for a few frames in a window of `win` points. Returns where the paper was drawn and the
    /// rightmost edge of any text drawn in the sidebar.
    fn frame_in_window(per_sheet: Option<usize>, size: &str, img: (usize, usize), win: (f32, f32)) -> (egui::Rect, f32) {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(&cc, None);
        app.headless();
        (app.tx, app.rx) = channel(); // drop what the real CUPS lookup started in `new` may send
        let caps = selphy_caps();
        app.media_idx = caps.media.iter().position(|m| m.label == "4 × 6 in").unwrap();
        app.caps = Some(Ok(caps));
        app.img = Some(Arc::new(Image { w: img.0, h: img.1, rgb: vec![], icc: None, note: None }));
        app.size = Size::from_key(size).unwrap();
        app.per_sheet = per_sheet;
        let mut frame = eframe::Frame::_new_kittest();
        let mut text_right = 0.0f32;
        for i in 0..4 {
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(win.0, win.1))), time: Some(i as f64 * 0.1), focused: true, ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| eframe::App::ui(&mut app, ui, &mut frame));
            out.textures_delta.clear();
            text_right = out.shapes.iter().filter_map(|c| if let egui::epaint::Shape::Text(t) = &c.shape { Some(t.galley.rect.translate(t.pos.to_vec2())) } else { None }).filter(|r| r.min.x >= win.0 - style::SIDEBAR).map(|r| r.max.x).fold(0.0, f32::max);
        }
        (app.page_rect, text_right)
    }

    /// The owner's report: 7036 x 4690 photo, SELPHY 4 x 6, "3.5 x 2.5 in (wallet) . 2 per sheet". The long size name
    /// used to widen its drop-down, which pushed every row of the sidebar off the window's right edge.
    #[test]
    fn wallet_two_per_sheet_keeps_the_sidebar_and_the_page_inside_their_panes() {
        let photo = (7036, 4690);
        for win in [(1280.0, 860.0), (1000.0, 640.0), (760.0, 560.0)] {
            let pane_right = win.0 - style::SIDEBAR;
            for (n, size) in [(None, "full"), (Some(2), "2.5x3.5"), (None, "4x6"), (None, "3.5x5")] {
                let (page, text_right) = frame_in_window(n, size, photo, win);
                assert!(page.max.x <= pane_right && page.min.x >= 0.0 && page.min.y >= 0.0 && page.max.y <= win.1, "{size} at {win:?}: page {page:?} leaves the preview pane");
                assert!(text_right <= win.0 - style::PAD, "{size} at {win:?}: sidebar text reaches x={text_right}, past the window edge {}", win.0 - style::PAD);
            }
        }
    }

    /// Runs the real UI headless and returns every text drawn in the sidebar as (text, rect), plus the sidebar's left edge.
    fn sidebar_texts(size: &str, img: (usize, usize), win: (f32, f32)) -> (Vec<(String, egui::Rect)>, f32) {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = App::new(&cc, None);
        app.headless();
        (app.tx, app.rx) = channel();
        let caps = selphy_caps();
        app.media_idx = caps.media.iter().position(|m| m.label == "4 × 6 in").unwrap();
        app.caps = Some(Ok(caps));
        app.img = Some(Arc::new(Image { w: img.0, h: img.1, rgb: vec![], icc: None, note: None }));
        app.size = Size::from_key(size).unwrap();
        let mut frame = eframe::Frame::_new_kittest();
        let mut texts = vec![];
        for i in 0..4 {
            let raw = egui::RawInput { screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(win.0, win.1))), time: Some(i as f64 * 0.1), focused: true, ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| eframe::App::ui(&mut app, ui, &mut frame));
            out.textures_delta.clear();
            texts = out.shapes.iter().filter_map(|c| if let egui::epaint::Shape::Text(t) = &c.shape { Some((t.galley.text().to_string(), t.galley.rect.translate(t.pos.to_vec2()))) } else { None }).filter(|(_, r)| r.min.x >= win.0 - style::SIDEBAR).collect();
        }
        (texts, win.0 - style::SIDEBAR)
    }

    /// The sidebar's plain-language texts fit untruncated, and the shape note does not change the sidebar's height.
    #[test]
    fn sidebar_notes_are_whole_and_the_shape_note_keeps_the_height() {
        for win in [(1320.0, 825.0), (1600.0, 1000.0)] {
            let (same, left) = sidebar_texts("full", (6000, 4000), win);
            let (diff, _) = sidebar_texts("full", (4000, 4000), win);
            let find = |texts: &[(String, egui::Rect)], pre: &str| texts.iter().find(|(t, _)| t.starts_with(pre)).cloned();
            let (t, r) = find(&same, "Your photo already fits").unwrap_or_else(|| panic!("same-shape note missing at {win:?}: {:?}", same.iter().map(|x| &x.0).collect::<Vec<_>>()));
            assert!(!t.contains('…') && r.min.x >= left && r.max.x <= win.0 - style::PAD, "{t:?} at {win:?}: {r:?}");
            let (t, r) = find(&same, "None (standard sRGB)").unwrap_or_else(|| panic!("no-profile label missing at {win:?}: {:?}", same.iter().map(|x| &x.0).collect::<Vec<_>>()));
            assert!(!t.contains('…') && r.min.x >= left && r.max.x <= win.0 - style::PAD, "{t:?} at {win:?}: {r:?}");
            let bottom = |texts: &[(String, egui::Rect)]| texts.iter().map(|(_, r)| r.max.y).fold(0.0, f32::max);
            assert_eq!(bottom(&same), bottom(&diff), "sidebar height differs between same and different shape at {win:?}");
        }
    }
}
