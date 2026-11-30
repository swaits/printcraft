//! The look: a neutral "print studio" palette (no color accent, so nothing tinted sits beside the photo), Inter for all
//! text, and the few controls egui does not draw this way (segmented choice, switch, check box, slider, stepper, icons).
//! Pure looks: every control here reports changes the same way egui's own widgets do.

use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2, vec2};
use std::sync::Arc;

const fn grey(v: u8) -> Color32 {
    Color32::from_rgb(v, v, v)
}

pub const SIDE: Color32 = grey(0x26);
pub const PREVIEW: Color32 = grey(0x4a);
pub const EDGE: Color32 = grey(0x1c);
pub const LINE: Color32 = grey(0x33);
pub const FG: Color32 = grey(0xe0);
pub const FG2: Color32 = grey(0xb4);
pub const LABEL: Color32 = grey(0x8a);
pub const FIELD: Color32 = grey(0x32);
pub const FIELD_HOVER: Color32 = grey(0x3a);
pub const FIELD_LINE: Color32 = grey(0x3a);
pub const SEG_BG: Color32 = grey(0x2e);
pub const SEG_ON: Color32 = grey(0x50);
pub const SEG_ON_FG: Color32 = grey(0xf0);
pub const BOX_LINE: Color32 = grey(0x55);
pub const ON: Color32 = grey(0xcf);
pub const ON_FG: Color32 = grey(0x26);
pub const TRACK: Color32 = grey(0x42);
pub const KNOB_OFF: Color32 = grey(0x9a);
pub const PRINT_BG: Color32 = grey(0xe6);
pub const PRINT_FG: Color32 = grey(0x1e);
pub const WELL: Color32 = grey(0x2d);
pub const PAPER: Color32 = Color32::from_rgb(0xf4, 0xf4, 0xf2);
/// Warnings and errors keep a muted color of their own: they are information, not decoration.
pub const WARN: Color32 = Color32::from_rgb(0xd8, 0xa8, 0x6a);
pub const ERROR: Color32 = Color32::from_rgb(0xe0, 0x8a, 0x80);

/// Sidebar width, side padding, label column, control height, gap between rows.
pub const SIDEBAR: f32 = 344.0;
pub const PAD: f32 = 20.0;
/// Sidebar scrollbar: its width, and the gutter it takes (bar + PAD between it and the controls).
pub const BAR_W: f32 = 6.0;
pub const BAR_GUTTER: f32 = BAR_W + PAD;
pub const LABEL_W: f32 = 84.0;
pub const H: f32 = 30.0;
pub const GAP: f32 = 10.0;
const R: u8 = 7;

static INTER: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
static INTER_SEMI: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");

pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}

pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

/// Fonts, colors and spacing for the whole app.
pub fn install(ctx: &egui::Context) {
    let mut f = egui::FontDefinitions::default();
    f.font_data.insert("inter".into(), Arc::new(egui::FontData::from_static(INTER)));
    f.font_data.insert("inter-semibold".into(), Arc::new(egui::FontData::from_static(INTER_SEMI)));
    let rest = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    f.families.insert(FontFamily::Proportional, std::iter::once("inter".to_string()).chain(rest.iter().cloned()).collect());
    f.families.insert(FontFamily::Name("semibold".into()), ["inter-semibold", "inter"].iter().map(|s| s.to_string()).chain(rest).collect());
    ctx.set_fonts(f);

    let mut v = egui::Visuals::dark();
    v.panel_fill = SIDE;
    v.window_fill = grey(0x2a);
    v.window_stroke = Stroke::new(1.0, FIELD_LINE);
    v.extreme_bg_color = FIELD;
    v.faint_bg_color = WELL;
    v.code_bg_color = FIELD;
    v.hyperlink_color = FG;
    v.warn_fg_color = WARN;
    v.error_fg_color = ERROR;
    v.weak_text_color = Some(LABEL);
    v.selection.bg_fill = SEG_ON;
    v.selection.stroke = Stroke::new(1.0, FG);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = SIDE;
    w.noninteractive.weak_bg_fill = SIDE;
    w.noninteractive.bg_stroke = Stroke::new(1.0, LINE);
    w.noninteractive.fg_stroke = Stroke::new(1.0, FG);
    for (s, fill, line) in [(&mut w.inactive, FIELD, FIELD_LINE), (&mut w.hovered, FIELD_HOVER, grey(0x48)), (&mut w.active, grey(0x40), grey(0x50)), (&mut w.open, FIELD, grey(0x48))] {
        s.bg_fill = fill;
        s.weak_bg_fill = fill;
        s.bg_stroke = Stroke::new(1.0, line);
        s.fg_stroke = Stroke::new(1.0, FG);
        s.expansion = 0.0;
    }
    for s in [&mut w.noninteractive, &mut w.inactive, &mut w.hovered, &mut w.active, &mut w.open] {
        s.corner_radius = CornerRadius::same(R);
    }
    ctx.set_visuals(v);
    ctx.global_style_mut(|s| {
        s.text_styles.insert(egui::TextStyle::Body, body(13.0));
        s.text_styles.insert(egui::TextStyle::Button, body(13.0));
        s.text_styles.insert(egui::TextStyle::Small, body(12.0));
        s.text_styles.insert(egui::TextStyle::Heading, semibold(16.0));
        s.spacing.item_spacing = vec2(8.0, GAP);
        s.spacing.button_padding = vec2(10.0, 6.0);
        s.spacing.interact_size.y = H;
        s.spacing.combo_height = 320.0;
        s.spacing.icon_width = 16.0;
        s.spacing.icon_spacing = 9.0;
    });
}

fn truncated(text: &str, font: FontId, col: Color32, width: f32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), font, col);
    job.wrap = egui::text::TextWrapping::truncate_at_width(width.max(0.0));
    job
}

/// A group heading: 13 px SemiBold, sentence case; `note` is a quiet status on the same line (so it never adds height).
pub fn heading(ui: &mut Ui, name: &str, note: &str, note_col: Color32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 15.0), Sense::hover());
    let p = ui.painter();
    let g = p.layout_no_wrap(name.into(), semibold(13.0), FG);
    let w = g.size().x;
    p.galley(rect.left_top(), g, FG);
    if !note.is_empty() {
        let g = p.layout_job(truncated(note, body(12.0), note_col, rect.width() - w - 12.0));
        p.galley(Pos2::new(rect.right() - g.size().x, rect.top() + 1.0), g, note_col);
    }
}

/// The rule between groups.
pub fn rule(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), Sense::hover());
    ui.painter().hline(r.x_range(), r.center().y, Stroke::new(1.0, LINE));
}

/// A label in the 84 px column, then `add` with the rest of the width, 30 px tall.
pub fn row<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.allocate_ui_with_layout(vec2(ui.available_width(), H), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let (r, _) = ui.allocate_exact_size(vec2(LABEL_W, H), Sense::hover());
        let col = if ui.is_enabled() { LABEL } else { LABEL.gamma_multiply(0.6) };
        let g = ui.painter().layout_no_wrap(label.into(), body(13.0), col);
        ui.painter().galley(Pos2::new(r.left(), r.center().y - g.size().y / 2.0), g, col);
        ui.spacing_mut().item_spacing.x = 8.0;
        add(ui)
    })
    .inner
}

/// A 12 px line lined up with the controls of `row`, truncated (full text on hover), always `h` tall.
pub fn note(ui: &mut Ui, text: &str, col: Color32, h: f32, wrap: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let inner = Rect::from_min_max(rect.min + vec2(LABEL_W, 0.0), rect.max);
    ui.scope_builder(egui::UiBuilder::new().max_rect(inner), |ui| {
        let l = egui::Label::new(egui::RichText::new(text).size(12.0).color(col));
        ui.add(if wrap { l.wrap() } else { l.truncate() });
    });
}

/// A wrapped note that never exceeds its reserved height `h` (two lines): longer text ends in an ellipsis, and
/// hovering shows the full text plus `tip` (the precise detail), so nothing can push the rows below it.
pub fn note_capped(ui: &mut Ui, text: &str, tip: &str, col: Color32, h: f32) {
    let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
    let width = rect.width() - LABEL_W;
    let mut job = egui::text::LayoutJob::single_section(text.to_owned(), egui::TextFormat::simple(egui::FontId::proportional(12.0), col));
    job.wrap = egui::text::TextWrapping { max_width: width, max_rows: 2, break_anywhere: false, overflow_character: Some('…') };
    let galley = ui.fonts_mut(|f| f.layout_job(job));
    ui.painter().with_clip_rect(rect).galley(rect.min + vec2(LABEL_W, 0.0), galley, col);
    if !tip.is_empty() {
        resp.on_hover_text(format!("{text}\n{tip}"));
    }
}

/// The drop-down chevron, for `ComboBox::icon`.
pub fn chevron_icon(ui: &Ui, rect: Rect, _: &egui::style::WidgetVisuals, _open: bool) {
    chevron(ui.painter(), Pos2::new(rect.right() - 5.0, rect.center().y), LABEL);
}

pub fn chevron(p: &egui::Painter, c: Pos2, col: Color32) {
    p.add(Shape::line(vec![c + vec2(-3.5, -1.6), c + vec2(0.0, 1.9), c + vec2(3.5, -1.6)], Stroke::new(1.4, col)));
}

/// One rounded track of equal pieces; the chosen one is simply lighter. True when the choice changed.
pub fn segmented<T: PartialEq + Copy>(ui: &mut Ui, value: &mut T, items: &[(T, &str)]) -> bool {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), H), Sense::hover());
    let enabled = ui.is_enabled();
    let p = ui.painter().clone();
    p.rect(rect, R, SEG_BG, Stroke::new(1.0, FIELD_LINE), egui::StrokeKind::Inside);
    let inner = rect.shrink(3.0);
    let gap = 2.0;
    // Each piece is as wide as its text plus an equal share of the room left, so a long choice is never cut short.
    let tw: Vec<f32> = items.iter().map(|(_, n)| p.layout_no_wrap(n.to_string(), body(13.0), FG).size().x).collect();
    let spare = ((inner.width() - gap * (items.len() - 1) as f32 - tw.iter().sum::<f32>()) / items.len() as f32).max(0.0);
    let mut x = inner.left();
    let mut changed = false;
    for (i, (val, name)) in items.iter().enumerate() {
        let seg = Rect::from_min_size(Pos2::new(x, inner.top()), vec2(tw[i] + spare, inner.height()));
        x += tw[i] + spare + gap;
        let r = ui.interact(seg, ui.scope_id().with(("seg", i, *name)), Sense::click());
        let sel = *value == *val;
        if sel {
            p.rect_filled(seg, 5, if enabled { SEG_ON } else { grey(0x3a) });
        } else if r.hovered() && enabled {
            p.rect_filled(seg, 5, grey(0x36));
        }
        let col = match (sel, enabled) {
            (true, true) => SEG_ON_FG,
            (false, true) => FG2,
            _ => grey(0x6a),
        };
        let g = p.layout_job(truncated(name, body(13.0), col, seg.width() - 8.0));
        p.galley(seg.center() - g.size() / 2.0, g, col);
        if r.clicked() && !sel {
            *value = *val;
            changed = true;
        }
    }
    changed
}

/// A 34 x 20 switch; on is light grey with a dark knob.
pub fn switch(ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, mut r) = ui.allocate_exact_size(vec2(34.0, 20.0), Sense::click());
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    let t = ui.ctx().animate_bool_responsive(r.id, *on);
    let (track, knob) = if *on { (ON, ON_FG) } else { (TRACK, KNOB_OFF) };
    let a = if ui.is_enabled() { 1.0 } else { 0.4 };
    let p = ui.painter();
    p.rect_filled(rect, 10, track.gamma_multiply(a));
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, t);
    p.circle_filled(Pos2::new(x, rect.center().y), 8.0, knob.gamma_multiply(a));
    r
}

/// A 16 px check box with its text.
pub fn checkbox(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let g = ui.painter().layout_no_wrap(text.into(), body(13.0), FG);
    let (rect, mut r) = ui.allocate_exact_size(vec2(16.0 + 9.0 + g.size().x, H), Sense::click());
    if r.clicked() {
        *on = !*on;
        r.mark_changed();
    }
    let a = if ui.is_enabled() { 1.0 } else { 0.4 };
    let b = Rect::from_min_size(Pos2::new(rect.left(), rect.center().y - 8.0), vec2(16.0, 16.0));
    let p = ui.painter();
    if *on {
        p.rect_filled(b, 4, ON.gamma_multiply(a));
        let m = |x: f32, y: f32| b.min + vec2(x, y);
        p.add(Shape::line(vec![m(4.2, 8.4), m(6.9, 11.0), m(11.8, 5.2)], Stroke::new(2.0, ON_FG)));
    } else {
        p.rect(b, 4, FIELD, Stroke::new(1.0, BOX_LINE.gamma_multiply(a)), egui::StrokeKind::Inside);
    }
    p.galley(Pos2::new(b.right() + 9.0, rect.center().y - g.size().y / 2.0), g, FG.gamma_multiply(a));
    r
}

/// A 4 px track with a 14 px knob over a logarithmic `range`. Changed when dragged or clicked.
pub fn slider(ui: &mut Ui, value: &mut f64, range: std::ops::RangeInclusive<f64>, width: f32) -> Response {
    let (rect, mut r) = ui.allocate_exact_size(vec2(width, H), Sense::click_and_drag());
    let (lo, hi) = (range.start().ln(), range.end().ln());
    let rail = rect.shrink2(vec2(7.0, 0.0));
    if let Some(pos) = r.interact_pointer_pos().filter(|_| r.dragged() || r.clicked()) {
        let t = ((pos.x - rail.left()) / rail.width()).clamp(0.0, 1.0) as f64;
        let nv = (lo + t * (hi - lo)).exp();
        if (nv - *value).abs() > 1e-9 {
            *value = nv;
            r.mark_changed();
        }
    }
    let t = ((value.max(*range.start()).ln() - lo) / (hi - lo)).clamp(0.0, 1.0) as f32;
    let x = rail.left() + rail.width() * t;
    let p = ui.painter();
    let cy = rect.center().y;
    p.rect_filled(Rect::from_min_max(Pos2::new(rect.left(), cy - 2.0), Pos2::new(rect.right(), cy + 2.0)), 2, TRACK);
    p.rect_filled(Rect::from_min_max(Pos2::new(rect.left(), cy - 2.0), Pos2::new(x, cy + 2.0)), 2, ON);
    p.circle_filled(Pos2::new(x, cy + 0.5), 7.5, Color32::from_black_alpha(50));
    p.circle_filled(Pos2::new(x, cy), 7.0, FG);
    r
}

pub type Icon = fn(&egui::Painter, Pos2, Color32);

/// A filled, rounded button drawn by hand: `icon` (if any) then the text, centred.
#[allow(clippy::too_many_arguments)]
pub fn button(ui: &mut Ui, size: Vec2, text: &str, font: FontId, fill: Color32, line: Option<Color32>, fg: Color32, icon: Option<Icon>) -> Response {
    let (rect, r) = ui.allocate_exact_size(size, Sense::click());
    let enabled = ui.is_enabled();
    let fill = if r.hovered() && enabled { lighten(fill) } else { fill };
    let a = if enabled { 1.0 } else { 0.45 };
    let p = ui.painter();
    p.rect(rect, 8, fill.gamma_multiply(if enabled { 1.0 } else { 0.5 }), line.map_or(Stroke::NONE, |c| Stroke::new(1.0, c)), egui::StrokeKind::Inside);
    let g = p.layout_no_wrap(text.into(), font, fg);
    let iw = if icon.is_some() { 15.0 + 7.0 } else { 0.0 };
    let x0 = rect.center().x - (g.size().x + iw) / 2.0;
    if let Some(f) = icon {
        f(p, Pos2::new(x0 + 7.5, rect.center().y), fg.gamma_multiply(a));
    }
    p.galley(Pos2::new(x0 + iw, rect.center().y - g.size().y / 2.0), g, fg.gamma_multiply(a));
    r
}

fn lighten(c: Color32) -> Color32 {
    let f = |v: u8| v.saturating_add(if v > 200 { 12 } else { 8 });
    Color32::from_rgba_unmultiplied(f(c.r()), f(c.g()), f(c.b()), c.a())
}

/// Underlined text that acts as a button.
pub fn link(ui: &mut Ui, text: &str) -> Response {
    let enabled = ui.is_enabled();
    let col = if enabled { FG } else { LABEL.gamma_multiply(0.7) };
    let g = ui.painter().layout_no_wrap(text.into(), body(13.0), col);
    let (rect, r) = ui.allocate_exact_size(vec2(g.size().x, 20.0), Sense::click());
    let y = rect.center().y - g.size().y / 2.0;
    let under = if r.hovered() && enabled { grey(0x99) } else { grey(0x55) };
    let p = ui.painter();
    p.galley(Pos2::new(rect.left(), y), g, col);
    p.hline(rect.x_range(), y + 16.5, Stroke::new(1.0, if enabled { under } else { grey(0x40) }));
    if enabled { r.on_hover_cursor(egui::CursorIcon::PointingHand) } else { r }
}

// ---------------------------------------------------------------- icons, 16 px, simple strokes

fn s(c: Color32) -> Stroke {
    Stroke::new(1.4, c)
}

fn arc(c: Pos2, r: f32, from: f32, to: f32) -> Vec<Pos2> {
    (0..=20)
        .map(|i| {
            let a = (from + (to - from) * i as f32 / 20.0).to_radians();
            c + vec2(a.cos(), a.sin()) * r
        })
        .collect()
}

pub fn folder(p: &egui::Painter, c: Pos2, col: Color32) {
    let m = |x: f32, y: f32| c + vec2(x - 8.0, y - 8.0);
    p.add(Shape::closed_line(vec![m(2.0, 3.5), m(6.2, 3.5), m(7.7, 5.1), m(14.0, 5.1), m(14.0, 13.0), m(2.0, 13.0)], s(col)));
}

/// Refresh: an open circle turning clockwise, arrowhead at the top right.
pub fn refresh(p: &egui::Painter, c: Pos2, col: Color32) {
    p.add(Shape::line(arc(c, 5.0, -48.0, 270.0), s(col)));
    let m = |x: f32, y: f32| c + vec2(x - 8.0, y - 8.0);
    p.add(Shape::line(vec![m(13.0, 2.8), m(13.0, 5.4), m(10.4, 5.4)], s(col)));
}

/// Rotate: refresh mirrored (counter-clockwise, arrowhead at the top left).
pub fn rotate(p: &egui::Painter, c: Pos2, col: Color32) {
    p.add(Shape::line(arc(c, 5.0, -90.0, 228.0), s(col)));
    let m = |x: f32, y: f32| c + vec2(x - 8.0, y - 8.0);
    p.add(Shape::line(vec![m(3.0, 2.8), m(3.0, 5.4), m(5.6, 5.4)], s(col)));
}

pub fn minus(p: &egui::Painter, c: Pos2, col: Color32) {
    p.line_segment([c + vec2(-4.0, 0.0), c + vec2(4.0, 0.0)], s(col));
}

pub fn plus(p: &egui::Painter, c: Pos2, col: Color32) {
    minus(p, c, col);
    p.line_segment([c + vec2(0.0, -4.0), c + vec2(0.0, 4.0)], s(col));
}

/// A 30 px square icon button with a 1 px outline.
pub fn icon_button(ui: &mut Ui, icon: Icon) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(H, H), Sense::click());
    ui.painter().rect(rect, R, if r.hovered() { FIELD_HOVER } else { FIELD }, Stroke::new(1.0, FIELD_LINE), egui::StrokeKind::Inside);
    icon(ui.painter(), rect.center(), FG2);
    r
}

/// −  n  + in one 36 px tall field; the number can also be dragged or typed.
pub fn stepper(ui: &mut Ui, n: &mut i32, range: std::ops::RangeInclusive<i32>) -> Response {
    let (rect, whole) = ui.allocate_exact_size(vec2(88.0, 36.0), Sense::hover());
    ui.painter().rect(rect, 8, FIELD, Stroke::new(1.0, FIELD_LINE), egui::StrokeKind::Inside);
    let side = |x: f32| Rect::from_min_size(rect.min + vec2(x, 0.0), vec2(30.0, 36.0));
    let steps: [(Rect, i64, Icon); 2] = [(side(0.0), -1, minus), (side(58.0), 1, plus)];
    for (r, d, icon) in steps {
        let resp = ui.interact(r, ui.scope_id().with(("step", d)), Sense::click());
        let next = *n as i64 + d;
        let ok = next >= *range.start() as i64 && next <= *range.end() as i64;
        if resp.hovered() && ok {
            ui.painter().rect_filled(r.shrink(4.0), 5, FIELD_HOVER);
        }
        icon(ui.painter(), r.center(), if ok { FG2 } else { grey(0x5a) });
        if resp.clicked() && ok {
            *n = next as i32;
        }
    }
    let mid = Rect::from_min_size(rect.min + vec2(30.0, 4.0), vec2(28.0, 28.0));
    // A child Ui, so the number does not move the parent's cursor.
    {
        let ui = &mut ui.new_child(egui::UiBuilder::new().max_rect(mid));
        let w = &mut ui.visuals_mut().widgets;
        for s in [&mut w.inactive, &mut w.hovered, &mut w.active] {
            s.weak_bg_fill = Color32::TRANSPARENT;
            s.bg_fill = Color32::TRANSPARENT;
            s.bg_stroke = Stroke::NONE;
        }
        ui.spacing_mut().interact_size = vec2(28.0, 28.0);
        ui.spacing_mut().button_padding = vec2(0.0, 0.0);
        ui.style_mut().override_font_id = Some(semibold(13.0));
        ui.add_sized([28.0, 28.0], egui::DragValue::new(n).range(range).speed(0.05));
    }
    whole
}

/// "2026-11-30" as "30 Nov"; anything else unchanged.
pub fn short_date(iso: &str) -> String {
    const M: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut it = iso.split('-');
    match (it.next(), it.next().and_then(|m| m.parse::<usize>().ok()), it.next().and_then(|d| d.parse::<u32>().ok())) {
        (Some(_), Some(m @ 1..=12), Some(d)) => format!("{d} {}", M[m - 1]),
        _ => iso.to_string(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn calibration_dates_read_as_day_and_month() {
        assert_eq!(super::short_date("2026-11-30"), "30 Nov");
        assert_eq!(super::short_date("2026-01-05"), "5 Jan");
        assert_eq!(super::short_date("yesterday"), "yesterday");
    }
}
