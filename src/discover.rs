//! Printer discovery without admin setup: mDNS/DNS-SD plus a USB (IPP-over-USB) sysfs probe.

use crate::cups::Printer;
use mdns_sd::{ServiceDaemon, ServiceEvent};
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub fn norm_uuid(s: &str) -> String {
    s.trim().trim_start_matches("urn:uuid:").to_lowercase()
}

/// Browse `_ipp._tcp` for `wait`. (`_ipps._tcp` printers also advertise `_ipp`; TLS is not built in.)
pub fn browse_mdns(wait: Duration) -> Vec<Printer> {
    let Ok(daemon) = ServiceDaemon::new() else { return vec![] };
    let _ = daemon.enable_interface(mdns_sd::IfKind::LoopbackV4); // ipp-usb is announced on `lo` only
    let Ok(rx) = daemon.browse("_ipp._tcp.local.") else { return vec![] };
    let end = Instant::now() + wait;
    let mut found: Vec<Printer> = Vec::new();
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        let Ok(ServiceEvent::ServiceResolved(info)) = rx.recv_timeout(left) else { continue };
        let rp = info.get_property_val_str("rp").unwrap_or("ipp/print").trim_start_matches('/').to_string();
        let uuid = info.get_property_val_str("UUID").map(norm_uuid);
        let mut addrs: Vec<IpAddr> = info.get_addresses().iter().copied().filter(IpAddr::is_ipv4).collect();
        addrs.sort_by_key(|a| !a.is_loopback());
        let Some(addr) = addrs.first() else { continue };
        let name = info.get_fullname().split("._ipp").next().unwrap_or("Printer").to_string();
        let p = Printer {
            name,
            uri: format!("http://{}:{}/{}", addr, info.get_port(), rp),
            make_model: info.get_property_val_str("ty").unwrap_or_default().to_string(),
            info: String::new(),
            uuid,
            cups_queue: false,
        };
        if !found.iter().any(|f| (f.uuid.is_some() && f.uuid == p.uuid) || f.uri == p.uri) {
            found.push(p);
        }
    }
    let _ = daemon.shutdown();
    found
}

/// Connect timeout and whole-request timeout for the loopback probe.
pub const PROBE_CONNECT: Duration = Duration::from_millis(300);
pub const PROBE_TOTAL: Duration = Duration::from_secs(4);

/// Ask one loopback port; gives up after `total` however the server behaves (a hard wall-clock limit, not only the client's).
pub fn probe_port(port: u16, connect: Duration, total: Duration) -> Option<Printer> {
    if crate::quiet::port_is_quiet(port) {
        return None; // the printer is printing: nothing, not even a connection, is sent to it
    }
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    std::net::TcpStream::connect_timeout(&addr, connect).ok()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(crate::cups::probe_with(&format!("http://127.0.0.1:{port}/ipp/print"), total));
    });
    rx.recv_timeout(total).ok().flatten()
}

/// ipp-usb always serves IPP on 127.0.0.1:60000 and up, whether or not avahi announces it: ask each port directly (short timeouts).
pub fn probe_loopback() -> Vec<Printer> {
    let handles: Vec<_> = (60000u16..60010).map(|port| std::thread::spawn(move || probe_port(port, PROBE_CONNECT, PROBE_TOTAL))).collect();
    handles.into_iter().filter_map(|h| h.join().ok().flatten()).collect()
}

/// CUPS queues first; discovered printers only when no queue has the same printer-uuid.
pub fn merge(queues: Vec<Printer>, found: Vec<Printer>) -> Vec<Printer> {
    let mut all = queues;
    for f in found {
        let dup = all.iter().any(|q| match (&q.uuid, &f.uuid) {
            (Some(a), Some(b)) => norm_uuid(a) == norm_uuid(b),
            _ => false,
        });
        if !dup {
            all.push(f);
        }
    }
    all
}

#[derive(Clone, Debug, PartialEq)]
pub struct UsbIpp {
    pub product: String,
}

fn read(p: &Path) -> Option<String> {
    std::fs::read_to_string(p).ok().map(|s| s.trim().to_string())
}

/// USB devices exposing an IPP-over-USB interface (class 7, subclass 1, protocol 4).
pub fn usb_ipp_devices(sysfs: &Path) -> Vec<UsbIpp> {
    let Ok(rd) = std::fs::read_dir(sysfs) else { return vec![] };
    let mut out = Vec::new();
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        let Some((dev, _)) = name.split_once(':') else { continue };
        let p = e.path();
        if read(&p.join("bInterfaceClass")).as_deref() == Some("07")
            && read(&p.join("bInterfaceSubClass")).as_deref() == Some("01")
            && read(&p.join("bInterfaceProtocol")).as_deref() == Some("04")
        {
            let d = sysfs.join(dev);
            let product = read(&d.join("product")).or_else(|| read(&d.join("manufacturer"))).unwrap_or_else(|| "A USB printer".into());
            out.push(UsbIpp { product });
        }
    }
    out.sort_by(|a, b| a.product.cmp(&b.product));
    out.dedup_by(|a, b| a.product == b.product);
    out
}

pub fn default_sysfs() -> PathBuf {
    PathBuf::from("/sys/bus/usb/devices")
}

/// Banner text for USB IPP devices that have no loopback IPP endpoint (ipp-usb serves 127.0.0.1:60000+).
pub fn usb_hint(usb: &[UsbIpp], printers: &[Printer]) -> Option<String> {
    let loopback = printers.iter().filter(|p| p.uri.contains("://127.0.0.1:") || p.uri.contains("://localhost:") && !p.cups_queue).count();
    if usb.len() <= loopback {
        return None;
    }
    let names = usb.iter().map(|u| u.product.as_str()).collect::<Vec<_>>().join(", ");
    Some(format!(
        "{names} is plugged in by USB. To print over USB this computer needs ipp-usb: Arch `sudo pacman -S ipp-usb` \u{b7} Debian/Ubuntu `sudo apt install ipp-usb` \u{b7} Fedora `sudo dnf install ipp-usb`. Then unplug and replug the printer."
    ))
}

/// True when the `ipp-usb` program is installed: an executable on PATH or its systemd unit.
pub fn ipp_usb_installed() -> bool {
    let on_path = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("ipp-usb").is_file()));
    on_path || ["/usr/lib/systemd/system/ipp-usb.service", "/lib/systemd/system/ipp-usb.service"].iter().any(|u| Path::new(u).exists())
}

/// The install banner is about a missing program: only when a USB IPP printer is attached and ipp-usb is not installed.
pub fn install_banner(usb: &[UsbIpp], printers: &[Printer], installed: bool) -> Option<String> {
    if installed || usb.is_empty() { None } else { usb_hint(usb, printers) }
}

/// A Canon SELPHY (it prints through Gutenprint, not driverless IPP).
pub fn is_selphy(u: &UsbIpp) -> bool {
    u.product.to_lowercase().contains("selphy")
}

/// True when a Gutenprint CUPS filter is installed.
pub fn gutenprint_installed() -> bool {
    ["/usr/lib/cups/filter", "/usr/libexec/cups/filter", "/usr/lib64/cups/filter"].iter().any(|d| {
        std::fs::read_dir(d).is_ok_and(|r| r.flatten().any(|e| e.file_name().to_string_lossy().starts_with("rastertogutenprint")))
    })
}

/// A CUPS queue made with Gutenprint.
fn is_gutenprint_queue(p: &Printer) -> bool {
    p.cups_queue && p.make_model.to_lowercase().contains("gutenprint")
}

/// Banner for a USB Canon SELPHY that has no Gutenprint queue while Gutenprint is not installed.
pub fn gutenprint_banner(usb: &[UsbIpp], printers: &[Printer], installed: bool) -> Option<String> {
    let names = usb.iter().filter(|u| is_selphy(u)).map(|u| u.product.as_str()).collect::<Vec<_>>();
    if names.is_empty() || installed || printers.iter().any(is_gutenprint_queue) {
        return None;
    }
    Some(format!(
        "{} is plugged in by USB. Canon SELPHY printers need Gutenprint to print correctly. Install it: Arch `sudo pacman -S gutenprint` \u{b7} Debian/Ubuntu `sudo apt install printer-driver-gutenprint` \u{b7} Fedora `sudo dnf install gutenprint-cups`. Then add the printer in CUPS (localhost:631).",
        names.join(", ")
    ))
}

/// The one banner for the sidebar: SELPHY printers are about Gutenprint, every other USB IPP printer about ipp-usb.
pub fn banner(usb: &[UsbIpp], printers: &[Printer], ipp_usb_installed: bool, gutenprint_installed: bool) -> Option<String> {
    let others: Vec<UsbIpp> = usb.iter().filter(|u| !is_selphy(u)).cloned().collect();
    [gutenprint_banner(usb, printers, gutenprint_installed), install_banner(&others, printers, ipp_usb_installed)].into_iter().flatten().reduce(|a, b| format!("{a}\n{b}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w(p: &Path, s: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    #[test]
    fn finds_ipp_over_usb_interface_in_sysfs_fixture() {
        let uniq = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let root = std::env::temp_dir().join(format!("pc-sysfs-{}-{uniq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        w(&root.join("1-2/product"), "SELPHY CP1500\n");
        for (i, (c, s, p)) in [("07", "01", "04"), ("07", "01", "02")].iter().enumerate() {
            let d = root.join(format!("1-2:1.{i}"));
            w(&d.join("bInterfaceClass"), &format!("{c}\n"));
            w(&d.join("bInterfaceSubClass"), &format!("{s}\n"));
            w(&d.join("bInterfaceProtocol"), &format!("{p}\n"));
        }
        // a keyboard
        w(&root.join("1-3/product"), "Keyboard");
        w(&root.join("1-3:1.0/bInterfaceClass"), "03\n");
        w(&root.join("1-3:1.0/bInterfaceSubClass"), "01\n");
        w(&root.join("1-3:1.0/bInterfaceProtocol"), "01\n");
        let found = usb_ipp_devices(&root);
        assert_eq!(found, vec![UsbIpp { product: "SELPHY CP1500".into() }]);
        let hint = usb_hint(&found, &[]).unwrap();
        assert!(hint.starts_with("SELPHY CP1500 is plugged in by USB."));
        assert!(hint.contains("sudo pacman -S ipp-usb"));
        let lo = Printer { uri: "http://127.0.0.1:60000/ipp/print".into(), ..Default::default() };
        assert!(usb_hint(&found, &[lo]).is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn banner_only_when_attached_and_ipp_usb_missing() {
        let usb = vec![UsbIpp { product: "SELPHY CP1500".into() }];
        assert!(install_banner(&usb, &[], false).is_some(), "attached + missing");
        assert!(install_banner(&usb, &[], true).is_none(), "attached + installed");
        assert!(install_banner(&[], &[], false).is_none(), "none attached");
    }

    #[test]
    fn selphy_needs_gutenprint_only_when_attached_and_nothing_serves_it() {
        let selphy = vec![UsbIpp { product: "SELPHY CP1500".into() }];
        let gp_queue = Printer { name: "Canon_SELPHY_CP1500".into(), make_model: "Canon SELPHY CP1500 - CUPS+Gutenprint v5.3.5".into(), cups_queue: true, ..Default::default() };
        let other_queue = Printer { name: "Brother".into(), make_model: "Brother HL-L2350DW".into(), cups_queue: true, ..Default::default() };
        let b = gutenprint_banner(&selphy, std::slice::from_ref(&other_queue), false).unwrap();
        assert!(b.contains("sudo pacman -S gutenprint") && b.contains("sudo apt install printer-driver-gutenprint") && b.contains("sudo dnf install gutenprint-cups"), "{b}");
        assert!(gutenprint_banner(&selphy, &[], true).is_none(), "Gutenprint installed");
        assert!(gutenprint_banner(&selphy, &[gp_queue], false).is_none(), "a Gutenprint queue exists");
        assert!(gutenprint_banner(&[], &[], false).is_none(), "none attached");
        assert!(gutenprint_banner(&[UsbIpp { product: "Some Brother".into() }], &[], false).is_none(), "not a SELPHY");
        // a SELPHY never gets the ipp-usb advice; another USB printer still does
        let both = vec![selphy[0].clone(), UsbIpp { product: "Brother HL".into() }];
        let all = banner(&both, &[], false, false).unwrap();
        assert!(all.contains("gutenprint") && all.contains("sudo pacman -S ipp-usb") && !all.contains("SELPHY CP1500 is plugged in by USB. To print over USB"), "{all}");
        assert!(banner(&selphy, &[], false, true).is_none(), "SELPHY with Gutenprint installed: no ipp-usb advice either");
    }

    #[test]
    fn silent_server_is_given_up_on_within_the_timeout() {
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let _conn = l.accept(); // accept, never answer
            std::thread::sleep(Duration::from_secs(30));
        });
        let t = Instant::now();
        let r = probe_port(port, Duration::from_millis(300), Duration::from_millis(1000));
        let took = t.elapsed();
        assert!(r.is_none());
        assert!(took < Duration::from_millis(2500), "took {took:?}");
    }

    #[test]
    fn dedup_by_uuid() {
        let q = Printer { name: "q".into(), uuid: Some("urn:uuid:ABC".into()), cups_queue: true, ..Default::default() };
        let m = Printer { name: "m".into(), uuid: Some("abc".into()), ..Default::default() };
        let n = Printer { name: "n".into(), uuid: Some("zzz".into()), ..Default::default() };
        let r = merge(vec![q], vec![m, n]);
        assert_eq!(r.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["q", "n"]);
    }
}
