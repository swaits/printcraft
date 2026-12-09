//! PrintCraft: simple, color-managed photo printing over IPP.

use printcraft::{app, bench};
use std::ffi::{OsStr, OsString};
use std::path::Path;

/// The paper of a canvas queue for `--canvas [QUEUE|FILE.ppd]`: the 100 x 148 mm one (else the first). Without a value,
/// the first CUPS queue whose PPD has a canvas larger than its paper.
fn canvas_paper(arg: Option<OsString>) -> Result<printcraft::canvas::CanvasPaper, String> {
    use printcraft::canvas;
    let ppd = match arg {
        Some(a) if Path::new(&a).extension().is_some_and(|e| e == "ppd") || a.to_string_lossy().contains('/') => {
            String::from_utf8_lossy(&std::fs::read(&a).map_err(|e| format!("{}: {e}", a.to_string_lossy()))?).into_owned()
        }
        Some(q) => {
            let q = q.to_string_lossy();
            canvas::fetch_ppd(&q).ok_or_else(|| format!("no PPD for queue {q}"))?
        }
        None => printcraft::cups::list_cups_queues()?.iter().find_map(|p| canvas::fetch_ppd(&p.name).filter(|t| !canvas::canvas_papers(t).is_empty())).ok_or("no CUPS queue prints on a canvas larger than its paper")?,
    };
    let papers = canvas::canvas_papers(&ppd);
    papers.iter().find(|p| p.card_mm == (100.0, 148.0)).or(papers.first()).cloned().ok_or_else(|| "that queue's PPD has no paper with a canvas larger than the paper".into())
}

fn has_version_flag(args: &[OsString]) -> bool {
    args.iter().any(|a| a == "--version" || a == "-V")
}

fn starts_with_dashes(s: &OsStr) -> bool {
    s.as_encoded_bytes().starts_with(b"--")
}

/// `--ruler-chart OUT.png [NAME] [--canvas [QUEUE|FILE.ppd]]` and `--print-chart QUEUE|URI [--format pwg|jpeg] [--dry-run]`: command-line test charts; true when handled.
fn chart_commands(a: &[OsString]) -> bool {
    let after = |f: &str| a.iter().position(|x| x == f).and_then(|i| a.get(i + 1)).cloned();
    if let Some(out) = after("--ruler-chart") {
        let name = a.get(2).filter(|n| !starts_with_dashes(n)).map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "chart".into());
        let canvas = a.iter().position(|x| x == "--canvas").map(|i| a.get(i + 1).filter(|v| !starts_with_dashes(v)).cloned());
        let (rgb, w, h, what) = match canvas.map(canvas_paper) {
            Some(Ok(p)) => {
                let (rgb, w, h) = printcraft::chart::canvas_page(300, &name, "4 × 6 in", &p);
                (rgb, w, h, format!("canvas, card {} x {} mm centred", p.card_mm.0, p.card_mm.1))
            }
            Some(Err(e)) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
            None => {
                let (rgb, w, h) = printcraft::chart::page(300, &name);
                (rgb, w, h, "100 x 148 mm".into())
            }
        };
        match printcraft::chart::write_png(Path::new(&out), &rgb, w, h, 300) {
            Ok(()) => println!("wrote {}: {w}x{h} px, {what} at 300 dpi", out.to_string_lossy()),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return true;
    }
    if let Some(photo) = after("--dry-run-print") {
        let (Some(printer), Some(out)) = (after("--printer"), after("--out")) else {
            eprintln!("usage: printcraft --dry-run-print PHOTO --printer QUEUE --out OUT.png [--size KEY]");
            std::process::exit(2);
        };
        let size = after("--size").map(|s| s.to_string_lossy().into_owned());
        if let Err(e) = printcraft::job::dry_run_cli(&photo.to_string_lossy(), &printer.to_string_lossy(), &out.to_string_lossy(), size.as_deref()) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return true;
    }
    if let Some(uri) = after("--print-chart") {
        let fmt = after("--format").map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "pwg".into());
        if let Err(e) = printcraft::chart::print_chart(&uri.to_string_lossy(), &fmt, a.iter().any(|x| x == "--dry-run")) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return true;
    }
    false
}

fn main() -> eframe::Result {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    if has_version_flag(&args) {
        println!("printcraft {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if chart_commands(&args) {
        return Ok(());
    }
    if std::env::var_os("PRINTCRAFT_PROBE").is_some() {
        // Read-only: Get-Printer-Attributes against every loopback IPP endpoint (ipp-usb), then print what came back.
        for p in printcraft::discover::probe_loopback() {
            println!("{p:?}");
            if let Ok(r) = printcraft::cups::fetch_attributes(&p.uri) {
                for g in r.attributes().groups_of(ipp::model::DelimiterTag::PrinterAttributes) {
                    for a in g.attributes() {
                        let name = a.name();
                        if name.contains("media") || name.contains("document-format") || name.contains("margin") {
                            println!("{name} = {}", a.value());
                        }
                    }
                }
            }
        }
        return Ok(());
    }
    if let Some(d) = std::env::var_os("PRINTCRAFT_BENCH_GEN") {
        bench::generate(Path::new(&d));
        return Ok(());
    }
    if let Some(p) = std::env::var_os("PRINTCRAFT_BENCH") {
        bench::run(Path::new(&p));
        return Ok(());
    }
    let arg = args.first().map(std::path::PathBuf::from);
    if let Ok(out) = std::env::var("PRINTCRAFT_SCREENSHOT") {
        // Screenshots never open a window: the UI is rendered offscreen (see offscreen.rs).
        if let Err(e) = printcraft::offscreen::screenshot(&out, arg) {
            eprintln!("screenshot failed: {e}");
            std::process::exit(1);
        }
        return Ok(());
    }
    let (ww, wh) = std::env::var("PRINTCRAFT_WINDOW").ok().and_then(|v| v.split_once('x').and_then(|(a, b)| Some((a.parse::<f32>().ok()?, b.parse::<f32>().ok()?)))).unwrap_or((1280.0, 860.0));
    let opts = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title("PrintCraft")
            .with_app_id("printcraft")
            .with_inner_size([ww, wh])
            .with_min_inner_size([ww.min(760.0), wh.min(560.0)])
            .with_drag_and_drop(true),
        ..Default::default()
    };
    eframe::run_native("PrintCraft", opts, Box::new(move |cc| Ok(Box::new(app::App::new(cc, arg)))))
}

#[cfg(test)]
mod tests {
    use super::{chart_commands, has_version_flag};
    use std::ffi::OsString;

    #[cfg(unix)]
    #[test]
    fn cli_args_os_does_not_panic_on_non_utf8() {
        use std::os::unix::ffi::OsStringExt;
        let args = vec![OsString::from_vec(b"/tmp/photo_\xff.JPG".to_vec())];
        assert!(!has_version_flag(&args));
        assert!(!chart_commands(&args));
        assert!(has_version_flag(&[OsString::from_vec(b"/tmp/\xff".to_vec()), OsString::from("--version")]));
        assert!(has_version_flag(&[OsString::from("-V")]));
    }
}
