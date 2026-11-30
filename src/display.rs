//! Which color space the preview is rendered for. One decision, in order:
//! 1. `~/.config/printcraft/display.icc` (explicit override; broken -> sRGB, never guess past it)
//! 2. the compositor already color-manages sRGB surfaces -> render sRGB, no app conversion (converting too would double-correct)
//! 3. a monitor profile found for the screen (colord, then the X11 `_ICC_PROFILE` atom)
//! 4. sRGB.
//! `None` as the profile means sRGB with no conversion.

use crate::color::is_rgb;
use std::process::Command;

pub struct Decision {
    pub icc: Option<Vec<u8>>,
    pub why: String,
}

pub type Source<'a> = (&'static str, &'a dyn Fn() -> Option<Vec<u8>>);

/// `override_icc`: the override file's bytes if it exists. `compositor`: why the compositor manages color, if it does.
/// `found`: discovered monitor profiles, tried in order and only when needed.
pub fn decide(override_icc: Option<Vec<u8>>, compositor: Option<String>, found: &[Source]) -> Decision {
    let d = |icc, why: String| Decision { icc, why };
    if let Some(b) = override_icc {
        return if is_rgb(&b) {
            d(Some(b), "display.icc override".into())
        } else {
            d(None, "display.icc override is not a valid RGB profile: using sRGB".into())
        };
    }
    if let Some(why) = compositor {
        return d(None, format!("compositor color-manages the screen ({why}): rendering sRGB, no app conversion"));
    }
    let mut broken = vec![];
    for (name, get) in found {
        match get() {
            Some(b) if is_rgb(&b) => return d(Some(b), format!("monitor profile from {name}")),
            Some(_) => broken.push(*name),
            None => {}
        }
    }
    let note = if broken.is_empty() { String::new() } else { format!(" (invalid profile from {})", broken.join(", ")) };
    d(None, format!("no monitor profile found{note}: assuming sRGB"))
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let o = Command::new(cmd).args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

fn str_field<'a>(chunk: &'a str, key: &str) -> Option<&'a str> {
    let rest = &chunk[chunk.find(&format!("\"{key}\""))? + key.len() + 2..];
    let rest = rest.trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
    Some(&rest[..rest.find('"')?])
}

/// From `hyprctl monitors -j`: does Hyprland itself convert for this monitor's ICC profile? Looks at the focused monitor
/// (else the first). Managed = a non-empty `icc*` key, or a `colorManagementPreset` of `icc`.
pub fn hyprland_managed(json: &str) -> Option<String> {
    let chunks: Vec<&str> = json.split("\"id\":").skip(1).collect();
    let c = chunks.iter().find(|c| c.contains("\"focused\": true")).or(chunks.first())?;
    if let Some(p) = str_field(c, "colorManagementPreset") {
        if p.eq_ignore_ascii_case("icc") {
            return Some("Hyprland monitor icc".into());
        }
    }
    for key in ["icc", "iccFile", "iccProfile"] {
        if let Some(v) = str_field(c, key).filter(|v| !v.is_empty() && *v != "none") {
            return Some(format!("Hyprland monitor icc {v}"));
        }
    }
    None
}

/// colord: `Filename:` of the default profile of the first display device (`colormgr`), when colord runs.
pub fn colord_path(devices: &str, profile: impl Fn(&str) -> Option<String>) -> Option<String> {
    let id = devices.lines().find_map(|l| l.strip_prefix("Device ID:"))?.trim();
    profile(id)?.lines().find_map(|l| l.strip_prefix("Filename:")).map(|p| p.trim().to_string())
}

/// `xprop -root -notype _ICC_PROFILE` prints `_ICC_PROFILE = 0, 1, 2, ...`.
pub fn parse_xprop(out: &str) -> Option<Vec<u8>> {
    let v = out.split_once('=')?.1;
    let b: Option<Vec<u8>> = v.split(',').map(|n| n.trim().parse().ok()).collect();
    b.filter(|b| !b.is_empty())
}

/// The real-machine decision. Logs one line to stderr.
pub fn resolve() -> Option<Vec<u8>> {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let override_icc = home.and_then(|h| std::fs::read(h.join(".config/printcraft/display.icc")).ok());
    let compositor = if std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some() { run("hyprctl", &["monitors", "-j"]).and_then(|j| hyprland_managed(&j)) } else { None };
    let colord = || {
        let p = colord_path(&run("colormgr", &["get-devices-by-kind", "display"])?, |id| run("colormgr", &["device-get-default-profile", id]))?;
        std::fs::read(p).ok()
    };
    let x11 = || if std::env::var_os("DISPLAY").is_some() { parse_xprop(&run("xprop", &["-root", "-notype", "-len", "4000000", "_ICC_PROFILE"])?) } else { None };
    let d = decide(override_icc, compositor, &[("colord", &colord), ("X11 _ICC_PROFILE", &x11)]);
    eprintln!("printcraft: display color: {}", d.why);
    d.icc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn srgb() -> Vec<u8> {
        lcms2::Profile::new_srgb().icc().unwrap()
    }
    fn gray() -> Vec<u8> {
        lcms2::Profile::new_gray(&lcms2::CIExyY { x: 0.3127, y: 0.329, Y: 1.0 }, &lcms2::ToneCurve::new(2.2)).unwrap().icc().unwrap()
    }
    const MON: &str = r#"[{ "id": 0, "name": "eDP-1", "focused": true, "colorManagementPreset": "srgb", "sdrBrightness": 1 }]"#;

    #[test]
    fn override_wins_over_everything() {
        let d = decide(Some(srgb()), Some("x".into()), &[("a", &|| Some(srgb()))]);
        assert!(d.icc.is_some() && d.why.contains("override"));
    }
    #[test]
    fn broken_override_is_srgb_not_a_guess() {
        let d = decide(Some(b"junk".to_vec()), None, &[("a", &|| Some(srgb()))]);
        assert!(d.icc.is_none() && d.why.contains("not a valid"));
        let d = decide(Some(gray()), None, &[("a", &|| Some(srgb()))]);
        assert!(d.icc.is_none());
    }
    #[test]
    fn compositor_managed_means_no_app_conversion() {
        let d = decide(None, Some("hypr".into()), &[("a", &|| Some(srgb()))]);
        assert!(d.icc.is_none() && d.why.contains("no app conversion"));
    }
    #[test]
    fn discovered_profile_is_used_in_order_and_lazily() {
        let d = decide(None, None, &[("colord", &|| None), ("x11", &|| Some(srgb()))]);
        assert!(d.icc.is_some() && d.why.contains("x11"));
        let d = decide(None, None, &[("colord", &|| Some(srgb())), ("x11", &|| panic!("not needed"))]);
        assert!(d.why.contains("colord"));
    }
    #[test]
    fn broken_discovered_falls_through_then_srgb() {
        let d = decide(None, None, &[("colord", &|| Some(b"junk".to_vec())), ("x11", &|| Some(srgb()))]);
        assert!(d.why.contains("x11"));
        let d = decide(None, None, &[("colord", &|| Some(b"junk".to_vec()))]);
        assert!(d.icc.is_none() && d.why.contains("invalid profile from colord"));
        assert!(decide(None, None, &[]).icc.is_none());
    }
    #[test]
    fn hyprland_detection() {
        assert_eq!(hyprland_managed(MON), None, "preset srgb with no icc is not managed");
        assert!(hyprland_managed(&MON.replace("\"srgb\"", "\"icc\"")).is_some());
        assert!(hyprland_managed(&MON.replace("\"sdrBrightness\": 1", "\"icc\": \"/p/a.icc\"")).is_some());
        assert_eq!(hyprland_managed(&MON.replace("\"sdrBrightness\": 1", "\"icc\": \"\"")), None);
        assert_eq!(hyprland_managed("garbage"), None);
    }
    #[test]
    fn parsers() {
        assert_eq!(parse_xprop("_ICC_PROFILE = 1, 2, 255\n"), Some(vec![1, 2, 255]));
        assert_eq!(parse_xprop("_ICC_PROFILE:  not found.\n"), None);
        assert_eq!(parse_xprop("_ICC_PROFILE = 1, x"), None);
        let p = colord_path("Object Path: /a\nDevice ID: xrandr-eDP-1\n", |id| (id == "xrandr-eDP-1").then(|| "Filename: /x/m.icc\n".into()));
        assert_eq!(p.as_deref(), Some("/x/m.icc"));
    }
}
