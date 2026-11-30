//! Colors from the Omarchy theme, if present; otherwise egui's dark visuals.

use eframe::egui::{Color32, Visuals};

pub struct Theme {
    pub bg: Color32,
    pub fg: Color32,
    pub accent: Color32,
}

fn parse_hex(s: &str) -> Option<Color32> {
    let s = s.trim();
    let s = match s.strip_prefix('"') {
        Some(r) => r.split('"').next().unwrap_or(""),
        None => s.split_whitespace().next().unwrap_or(""),
    };
    let s = s.trim_start_matches('#');
    (s.len() == 6).then(|| u32::from_str_radix(s, 16).ok()).flatten().map(|v| Color32::from_rgb((v >> 16) as u8, (v >> 8) as u8, v as u8))
}

pub fn parse_colors(toml: &str) -> Option<Theme> {
    let get = |key: &str| toml.lines().find_map(|l| l.split_once('=').filter(|(k, _)| k.trim() == key).and_then(|(_, v)| parse_hex(v)));
    Some(Theme { bg: get("background")?, fg: get("foreground")?, accent: get("accent")? })
}

pub fn load() -> Option<Theme> {
    let home = std::env::var_os("HOME")?;
    let p = std::path::Path::new(&home).join(".config/omarchy/current/theme/colors.toml");
    parse_colors(&std::fs::read_to_string(p).ok()?)
}

pub fn lighten(c: Color32, t: f32) -> Color32 {
    let f = |v: u8| (v as f32 + (255.0 - v as f32) * t) as u8;
    Color32::from_rgb(f(c.r()), f(c.g()), f(c.b()))
}

pub fn apply(ctx: &eframe::egui::Context, t: &Option<Theme>) -> (Color32, Color32) {
    let mut v = Visuals::dark();
    let (bg, accent) = match t {
        Some(t) => {
            let panel = lighten(t.bg, 0.04);
            v.panel_fill = panel;
            v.window_fill = panel;
            v.extreme_bg_color = lighten(t.bg, 0.02);
            v.faint_bg_color = lighten(t.bg, 0.07);
            v.override_text_color = Some(t.fg);
            v.widgets.inactive.bg_fill = lighten(t.bg, 0.12);
            v.widgets.inactive.weak_bg_fill = lighten(t.bg, 0.12);
            v.widgets.hovered.weak_bg_fill = lighten(t.bg, 0.2);
            v.widgets.hovered.bg_fill = lighten(t.bg, 0.2);
            v.selection.bg_fill = t.accent;
            v.hyperlink_color = t.accent;
            (t.bg, t.accent)
        }
        None => (v.extreme_bg_color, Color32::from_rgb(90, 150, 230)),
    };
    ctx.set_visuals(v);
    (bg, accent)
}

#[cfg(test)]
mod tests {
    #[test]
    fn parses_omarchy_colors() {
        let t = super::parse_colors("accent = \"#8e8000\"\nbackground = \"#080801\"\nforeground = \"#d0d0c0\" # note\n").unwrap();
        assert_eq!((t.bg.r(), t.accent.r(), t.fg.g()), (8, 0x8e, 0xd0));
    }
}
