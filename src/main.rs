//! PrintCraft: simple, color-managed photo printing over IPP.

use printcraft::{app, bench};

/// `--ruler-chart OUT.png [NAME]` and `--print-chart URI --format pwg|jpeg`: command-line test charts; true when handled.
fn chart_commands() -> bool {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let after = |f: &str| a.iter().position(|x| x == f).and_then(|i| a.get(i + 1)).cloned();
    if let Some(out) = after("--ruler-chart") {
        let name = a.get(2).filter(|n| !n.starts_with("--")).cloned().unwrap_or_else(|| "chart".into());
        let (rgb, w, h) = printcraft::chart::page(300, &name);
        match printcraft::chart::write_png(std::path::Path::new(&out), &rgb, w, h, 300) {
            Ok(()) => println!("wrote {out}: {w}x{h} px, 100 x 148 mm at 300 dpi"),
            Err(e) => {
                eprintln!("{e}");
                std::process::exit(1);
            }
        }
        return true;
    }
    if let Some(uri) = after("--print-chart") {
        let fmt = after("--format").unwrap_or_else(|| "pwg".into());
        if let Err(e) = printcraft::chart::print_chart(&uri, &fmt) {
            eprintln!("{e}");
            std::process::exit(1);
        }
        return true;
    }
    false
}

fn main() -> eframe::Result {
    if chart_commands() {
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
        bench::generate(std::path::Path::new(&d));
        return Ok(());
    }
    if let Some(p) = std::env::var_os("PRINTCRAFT_BENCH") {
        bench::run(std::path::Path::new(&p));
        return Ok(());
    }
    let arg = std::env::args_os().nth(1).map(std::path::PathBuf::from);
    let (ww, wh) = std::env::var("PRINTCRAFT_WINDOW").ok().and_then(|v| v.split_once('x').and_then(|(a, b)| Some((a.parse::<f32>().ok()?, b.parse::<f32>().ok()?)))).unwrap_or((1280.0, 820.0));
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
