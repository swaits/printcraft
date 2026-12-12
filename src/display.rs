//! Which color space the preview is rendered for. One decision, in order:
//! 1. `~/.config/printcraft/display.icc` (explicit override; broken -> sRGB, never guess past it)
//! 2. Under Hyprland (`HYPRLAND_INSTANCE_SIGNATURE` set) the compositor manages display color, so the preview is rendered in sRGB with no app conversion (converting too would double-correct). Hyprland's `hyprctl monitors -j` does not reliably report a monitor ICC profile, so the session environment — not `hyprctl` output — is the signal.
//! 3. a monitor profile found for the screen (colord, then the X11 `_ICC_PROFILE` atom)
//! 4. sRGB.
//!
//! `None` as the profile means sRGB with no conversion.

fn usable(data: &[u8]) -> bool {
    use lcms2::{Profile, ProfileClassSignature, Transform, PixelFormat, Intent};
    let Ok(p) = Profile::new_icc(data) else { return false };
    p.device_class() == ProfileClassSignature::DisplayClass
        && p.color_space() == lcms2::ColorSpaceSignature::RgbData
        && Transform::<[u8; 3], [u8; 3]>::new(&Profile::new_srgb(), PixelFormat::RGB_8, &p, PixelFormat::RGB_8, Intent::RelativeColorimetric).is_ok()
}
use std::process::Command;

pub struct Decision {
    pub icc: Option<Vec<u8>>,
    pub why: String,
}

pub type Source<'a> = (&'static str, &'a dyn Fn() -> Option<Vec<u8>>);

/// `override_icc`: the override file's bytes if it exists. `compositor`: the full user-visible why if the
/// compositor manages display color (then the preview is sRGB with no app conversion), if it does.
/// `found`: discovered monitor profiles, tried in order and only when needed.
pub fn decide(override_icc: Option<Vec<u8>>, compositor: Option<String>, found: &[Source]) -> Decision {
    let d = |icc, why: String| Decision { icc, why };
    if let Some(b) = override_icc {
        return if usable(&b) {
            d(Some(b), "display.icc override".into())
        } else {
            d(None, "display.icc override is not a valid RGB profile: using sRGB".into())
        };
    }
    if let Some(why) = compositor {
        return d(None, why);
    }
    let mut broken = vec![];
    for (name, get) in found {
        match get() {
            Some(b) if usable(&b) => return d(Some(b), format!("monitor profile from {name}")),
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

/// Under Hyprland the compositor manages display color, so the preview is rendered in sRGB.
/// The only reliable signal is the session environment: `hyprctl monitors -j` does not reliably
/// report a monitor ICC profile on current Hyprland.
pub fn hyprland_why(is_hyprland: bool) -> Option<String> {
    is_hyprland.then(|| "Display via Hyprland (sRGB)".into())
}

/// colord: `Filename:` of the default profile of the first display device (`colormgr`), when colord runs.
pub fn colord_path(devices: &str, profile: impl Fn(&str) -> Option<String>) -> Option<String> {
    let mut ids = devices.lines().filter_map(|l| l.strip_prefix("Device ID:"));
    let id = ids.next()?.trim();
    if ids.next().is_some() { return None; } // Do not guess which monitor the window is on.
    profile(id)?.lines().find_map(|l| l.strip_prefix("Filename:")).map(|p| p.trim().to_string())
}

/// `xprop -root -notype _ICC_PROFILE` prints `_ICC_PROFILE = 0, 1, 2, ...`.
pub fn parse_xprop(out: &str) -> Option<Vec<u8>> {
    let v = out.split_once('=')?.1;
    let b: Option<Vec<u8>> = v.split(',').map(|n| n.trim().parse().ok()).collect();
    b.filter(|b| !b.is_empty())
}

/// The real-machine decision. Logs one line to stderr.
pub fn resolve() -> Decision {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let override_icc = home.and_then(|h| match std::fs::read(h.join(".config/printcraft/display.icc")) {
        Ok(bytes) => Some(bytes),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(_) => Some(Vec::new()),
    });
    let compositor = hyprland_why(std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").is_some());
    let colord = || {
        let p = colord_path(&run("colormgr", &["get-devices-by-kind", "display"])?, |id| run("colormgr", &["device-get-default-profile", id]))?;
        std::fs::read(p).ok()
    };
    let x11 = || if std::env::var_os("DISPLAY").is_some() { parse_xprop(&run("xprop", &["-root", "-notype", "-len", "4000000", "_ICC_PROFILE"])?) } else { None };
    let d = decide(override_icc, compositor, &[("colord", &colord), ("X11 _ICC_PROFILE", &x11)]);
    eprintln!("printcraft: display color: {}", d.why);
    d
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
        let d = decide(None, Some("Display via Hyprland (sRGB)".into()), &[("a", &|| Some(srgb()))]);
        assert!(d.icc.is_none() && d.why == "Display via Hyprland (sRGB)");
    }
    #[test]
    fn hyprland_never_consults_colord() {
        use std::cell::Cell;
        let called = Cell::new(false);
        let d = decide(None, hyprland_why(true), &[("colord", &|| { called.set(true); Some(srgb()) })]);
        assert!(d.icc.is_none(), "decision must be sRGB (None)");
        assert!(!called.get(), "colord source must never be called under Hyprland");
        assert_eq!(d.why, "Display via Hyprland (sRGB)");
        assert_eq!(hyprland_why(false), None);
    }
    #[test]
    fn override_wins_under_hyprland() {
        use std::cell::Cell;
        let called = Cell::new(false);
        let d = decide(Some(srgb()), hyprland_why(true), &[("colord", &|| { called.set(true); Some(b"junk".to_vec()) })]);
        assert!(d.icc.is_some() && d.why.contains("override"));
        assert!(!called.get());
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
    fn printer_profile_cannot_be_a_monitor() {
        let bytes = include_bytes!("../tests/fixtures/Canon_Selphy_CP1200_srgb.icc");
        assert!(decide(Some(bytes.to_vec()), None, &[]).icc.is_none());
        assert!(colord_path("Device ID: a\nDevice ID: b", |_| panic!("ambiguous")).is_none());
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
