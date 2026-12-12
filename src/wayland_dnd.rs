//! Native Wayland `wl_data_device` drag-and-drop receiver (`text/uri-list`).
//!
//! `winit 0.30.x` has no Wayland drag-and-drop implementation, so drops never reach egui on Wayland.
//! On Linux/Wayland, this module attaches a private Wayland event queue (`wl_display_create_queue`)
//! to `eframe`'s existing `wl_display` via `Backend::from_foreign_display`, binds
//! `wl_data_device_manager` and every `wl_seat`, accepts `text/uri-list` drops (Copy action only),
//! reads the URI list from an OS pipe with a size cap and timeout, and delivers decoded paths to
//! `App` via an `mpsc` channel while waking egui with `request_repaint`.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

#[cfg(unix)]
use std::os::unix::io::BorrowedFd;
#[cfg(unix)]
use std::time::Duration;

#[derive(Debug)]
pub enum ReadError {
    Timeout,
    Interrupted,
    TooLarge,
    Io(std::io::Error),
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_file_uri(line: &[u8]) -> Option<PathBuf> {
    if line.len() < 7 || !line[..7].eq_ignore_ascii_case(b"file://") {
        return None;
    }
    let rest = &line[7..];
    let slash = rest.iter().position(|&b| b == b'/')?;
    let host = &rest[..slash];
    if !host.is_empty() && !host.eq_ignore_ascii_case(b"localhost") {
        return None;
    }
    let encoded = &rest[slash..];
    let mut decoded = Vec::with_capacity(encoded.len());
    let mut i = 0;
    while i < encoded.len() {
        match encoded[i] {
            b'%' => {
                if i + 2 >= encoded.len() {
                    return None;
                }
                let hi = hex_val(encoded[i + 1])?;
                let lo = hex_val(encoded[i + 2])?;
                let byte = (hi << 4) | lo;
                if byte == 0 {
                    return None;
                }
                decoded.push(byte);
                i += 3;
            }
            0 => return None,
            b => {
                decoded.push(b);
                i += 1;
            }
        }
    }
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        Some(PathBuf::from(OsString::from_vec(decoded)))
    }
    #[cfg(not(unix))]
    {
        String::from_utf8(decoded).ok().map(PathBuf::from)
    }
}

/// Parses an RFC 2483 `text/uri-list` payload into local filesystem paths.
///
/// Ignores blank lines, `#` comment lines, non-`file://` schemes, non-local hosts, and malformed
/// percent escapes or embedded NUL bytes. Percent-decodes directly into raw OS path bytes on Unix
/// so spaces, apostrophes, Unicode, and non-UTF-8 filenames decode without panicking.
pub fn parse_uri_list(bytes: &[u8]) -> Vec<PathBuf> {
    let mut trimmed = bytes;
    while let Some(rest) = trimmed.strip_suffix(b"\0") {
        trimmed = rest;
    }
    let mut paths = Vec::new();
    for raw_line in trimmed.split(|&b| b == b'\n') {
        let line = raw_line.strip_suffix(b"\r").unwrap_or(raw_line);
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        if let Some(path) = parse_file_uri(line) {
            paths.push(path);
        }
    }
    paths
}

/// Reads from a non-blocking pipe `read_fd` until EOF, bounded by `max_bytes` and `timeout`.
///
/// When `wake_fd` becomes readable (shutdown requested), returns `ReadError::Interrupted` at once.
#[cfg(unix)]
pub fn read_uri_list_from_fd(
    read_fd: BorrowedFd<'_>,
    wake_fd: Option<BorrowedFd<'_>>,
    max_bytes: usize,
    timeout: Duration,
) -> Result<Vec<u8>, ReadError> {
    use rustix::event::{poll, PollFd, PollFlags, Timespec};
    use rustix::io::{read, Errno};
    use std::time::Instant;

    let deadline = Instant::now() + timeout;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut fds = [
        PollFd::from_borrowed_fd(read_fd, PollFlags::IN),
        PollFd::from_borrowed_fd(wake_fd.unwrap_or(read_fd), PollFlags::IN),
    ];
    let count = if wake_fd.is_some() { 2 } else { 1 };
    loop {
        let remaining = deadline.checked_duration_since(Instant::now()).ok_or(ReadError::Timeout)?;
        let wait = Timespec::try_from(remaining).map_err(|_| ReadError::Timeout)?;
        match poll(&mut fds[..count], Some(&wait)) {
            Ok(0) => return Err(ReadError::Timeout),
            Err(Errno::INTR) => continue,
            Err(e) => return Err(ReadError::Io(e.into())),
            Ok(_) => {}
        }
        if !fds[1].revents().is_empty() {
            return Err(ReadError::Interrupted);
        }
        match read(read_fd, &mut chunk) {
            Ok(0) => return Ok(buf),
            Ok(n) if buf.len().saturating_add(n) > max_bytes => return Err(ReadError::TooLarge),
            Ok(n) => buf.extend_from_slice(&chunk[..n]),
            Err(Errno::INTR | Errno::AGAIN) => continue,
            Err(e) => return Err(ReadError::Io(e.into())),
        }
    }
}

pub struct WaylandDnd {
    rx: Option<Receiver<PathBuf>>,
    #[cfg(target_os = "linux")]
    worker: Option<linux::Worker>,
}

impl WaylandDnd {
    fn empty() -> Self {
        Self {
            rx: None,
            #[cfg(target_os = "linux")]
            worker: None,
        }
    }

    pub fn try_start(cc: &eframe::CreationContext<'_>) -> Self {
        #[cfg(target_os = "linux")]
        {
            linux::try_start(cc)
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = cc;
            Self::empty()
        }
    }

    /// Drains any pending dropped paths, returning the most recent one.
    pub fn drain_latest(&self) -> Option<PathBuf> {
        let rx = self.rx.as_ref()?;
        let mut latest = None;
        while let Ok(p) = rx.try_recv() {
            latest = Some(p);
        }
        latest
    }

    #[cfg(test)]
    pub fn try_recv(&self) -> Option<PathBuf> {
        self.rx.as_ref()?.try_recv().ok()
    }

    /// Stops the background Wayland event-queue thread and waits for it to release all proxies.
    /// Must be called before `wl_display` is torn down (called from `App::on_exit` and `Drop`).
    pub fn stop(&mut self) {
        #[cfg(target_os = "linux")]
        if let Some(worker) = self.worker.take() {
            worker.stop();
        }
        self.rx = None;
    }

    #[cfg(test)]
    pub fn from_receiver(rx: Receiver<PathBuf>) -> Self {
        Self {
            rx: Some(rx),
            #[cfg(target_os = "linux")]
            worker: None,
        }
    }

    /// Starts the native Wayland DnD thread for an explicit `(wl_display, wl_surface)` pair.
    ///
    /// # Safety
    /// `display_ptr` must be a live `*mut wl_display` that outlives this `WaylandDnd` (until
    /// `stop()` or `drop()` completes), and `surface_ptr` must be a valid `*mut wl_surface` on it.
    #[cfg(all(target_os = "linux", test))]
    pub unsafe fn start_raw(
        display_ptr: *mut std::ffi::c_void,
        surface_ptr: *mut std::ffi::c_void,
        on_drop: Box<dyn Fn() + Send + Sync>,
    ) -> Self {
        unsafe { linux::start_raw(display_ptr, surface_ptr, on_drop) }
    }
}

impl Drop for WaylandDnd {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{parse_uri_list, read_uri_list_from_fd, ReadError, WaylandDnd};
    use raw_window_handle::{HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle};
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::io;
    use std::os::unix::io::{AsFd, OwnedFd};
    use rustix::event::{poll, PollFd, PollFlags};
    use std::path::PathBuf;
    use std::sync::mpsc::{self, Sender};
    use std::time::Duration;
    use wayland_backend::client::{Backend, ObjectId, WaylandError};
    use wayland_client::protocol::wl_data_device_manager::DndAction;
    use wayland_client::protocol::{wl_data_device, wl_data_device_manager, wl_data_offer, wl_registry, wl_seat};
    use wayland_client::{event_created_child, Connection, Dispatch, Proxy, QueueHandle, WEnum};

    const MIME_URI_LIST: &str = "text/uri-list";
    const MAX_URI_LIST_BYTES: usize = 1024 * 1024;
    const DROP_READ_TIMEOUT: Duration = Duration::from_secs(2);

    pub(super) struct Worker {
        wake_tx: OwnedFd,
        join: std::thread::JoinHandle<()>,
    }

    impl Worker {
        pub(super) fn stop(self) {
            // Closing the only writer wakes both the display poll and a stalled drop.
            drop(self.wake_tx);
            let _ = self.join.join();
        }
    }

    fn make_pipe() -> io::Result<(OwnedFd, OwnedFd)> {
        use rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
        use rustix::pipe::{pipe_with, PipeFlags};
        let (r, w) = pipe_with(PipeFlags::CLOEXEC)?;
        // Only the receiver is nonblocking. The file manager gets a normal writer.
        fcntl_setfl(&r, fcntl_getfl(&r)? | OFlags::NONBLOCK)?;
        Ok((r, w))
    }

    pub(super) fn try_start(cc: &eframe::CreationContext<'_>) -> WaylandDnd {
        let Ok(dh) = cc.display_handle() else { return WaylandDnd::empty() };
        let Ok(wh) = cc.window_handle() else { return WaylandDnd::empty() };
        let (RawDisplayHandle::Wayland(wd), RawWindowHandle::Wayland(ww)) = (dh.as_raw(), wh.as_raw()) else {
            return WaylandDnd::empty();
        };
        let ctx = cc.egui_ctx.clone();
        // SAFETY: `eframe::App::on_exit` and `App::drop` both stop and join the worker thread
        // before `eframe` destroys the `winit` window and `wl_display`.
        unsafe { start_raw(wd.display.as_ptr(), ww.surface.as_ptr(), Box::new(move || ctx.request_repaint())) }
    }

    pub(super) unsafe fn start_raw(
        display_ptr: *mut c_void,
        surface_ptr: *mut c_void,
        on_drop: Box<dyn Fn() + Send + Sync>,
    ) -> WaylandDnd {
        if display_ptr.is_null() || surface_ptr.is_null() {
            return WaylandDnd::empty();
        }
        let Ok((wake_rx, wake_tx)) = make_pipe() else {
            return WaylandDnd::empty();
        };
        let (drop_tx, drop_rx) = mpsc::channel();
        // SAFETY: the caller keeps the display alive through stop(). This backend
        // owns a private event queue and never disconnects the borrowed display.
        let backend = unsafe { Backend::from_foreign_display(display_ptr.cast()) };
        let surface_addr = surface_ptr as usize;
        let Ok(join) = std::thread::Builder::new().name("wayland-dnd".into()).spawn(move || {
            run_dnd_thread(backend, surface_addr, wake_rx, drop_tx, on_drop);
        }) else {
            return WaylandDnd::empty();
        };
        WaylandDnd { rx: Some(drop_rx), worker: Some(Worker { wake_tx, join }) }
    }

    struct OfferState {
        proxy: wl_data_offer::WlDataOffer,
        has_uri_list: bool,
        selected_action: DndAction,
    }

    impl OfferState {
        fn new(proxy: wl_data_offer::WlDataOffer) -> Self {
            Self { proxy, has_uri_list: false, selected_action: DndAction::empty() }
        }
    }

    struct ActiveDnd {
        offer: OfferState,
        serial: u32,
        on_target: bool,
        accepted: bool,
    }

    struct SeatDevice {
        proxy: wl_data_device::WlDataDevice,
        active_dnd: Option<ActiveDnd>,
    }

    struct DndState {
        target_surface: usize,
        manager: Option<(u32, wl_data_device_manager::WlDataDeviceManager)>,
        seats: HashMap<u32, wl_seat::WlSeat>,
        devices: HashMap<u32, SeatDevice>,
        pending_offers: HashMap<ObjectId, OfferState>,
        wake_rx: OwnedFd,
        drop_tx: Sender<PathBuf>,
        on_drop: Box<dyn Fn() + Send + Sync>,
        shutdown: bool,
    }

    impl DndState {
        fn ensure_data_device(&mut self, seat_name: u32, qh: &QueueHandle<Self>) {
            if self.devices.contains_key(&seat_name) {
                return;
            }
            let (Some((_, mgr)), Some(seat)) = (&self.manager, self.seats.get(&seat_name)) else {
                return;
            };
            let dev = mgr.get_data_device(seat, qh, seat_name);
            self.devices.insert(seat_name, SeatDevice { proxy: dev, active_dnd: None });
        }

        fn offer_mut(&mut self, id: &ObjectId) -> Option<&mut OfferState> {
            if let Some(o) = self.pending_offers.get_mut(id) {
                return Some(o);
            }
            self.devices.values_mut().find_map(|d| {
                d.active_dnd.as_mut().filter(|a| a.offer.proxy.id() == *id).map(|a| &mut a.offer)
            })
        }

        fn cleanup(&mut self) {
            for (_, o) in self.pending_offers.drain() {
                o.proxy.destroy();
            }
            for (_, mut dev) in self.devices.drain() {
                if let Some(a) = dev.active_dnd.take() {
                    a.offer.proxy.destroy();
                }
                if dev.proxy.version() >= 2 {
                    dev.proxy.release();
                }
            }
            for (_, seat) in self.seats.drain() {
                if seat.version() >= 5 {
                    seat.release();
                }
            }
            self.manager = None;
        }
    }

    impl Dispatch<wl_registry::WlRegistry, ()> for DndState {
        fn event(
            state: &mut Self,
            registry: &wl_registry::WlRegistry,
            event: wl_registry::Event,
            _: &(),
            _: &Connection,
            qh: &QueueHandle<Self>,
        ) {
            match event {
                wl_registry::Event::Global { name, interface, version } => match interface.as_str() {
                    "wl_data_device_manager" if state.manager.is_none() => {
                        let mgr = registry.bind::<wl_data_device_manager::WlDataDeviceManager, _, _>(
                            name,
                            version.min(3),
                            qh,
                            (),
                        );
                        state.manager = Some((name, mgr));
                        let seat_names: Vec<u32> = state.seats.keys().copied().collect();
                        for sn in seat_names {
                            state.ensure_data_device(sn, qh);
                        }
                    }
                    "wl_seat" => {
                        let seat = registry.bind::<wl_seat::WlSeat, _, _>(name, version.min(5), qh, ());
                        state.seats.insert(name, seat);
                        state.ensure_data_device(name, qh);
                    }
                    _ => {}
                },
                wl_registry::Event::GlobalRemove { name } => {
                    if let Some(mut dev) = state.devices.remove(&name) {
                        if let Some(a) = dev.active_dnd.take() {
                            a.offer.proxy.destroy();
                        }
                        if dev.proxy.version() >= 2 {
                            dev.proxy.release();
                        }
                    }
                    if let Some(seat) = state.seats.remove(&name)
                        && seat.version() >= 5
                    {
                        seat.release();
                    }
                    if state.manager.as_ref().is_some_and(|(n, _)| *n == name) {
                        state.manager = None;
                    }
                }
                _ => {}
            }
        }
    }

    wayland_client::delegate_noop!(DndState: ignore wl_data_device_manager::WlDataDeviceManager);
    wayland_client::delegate_noop!(DndState: ignore wl_seat::WlSeat);

    impl Dispatch<wl_data_offer::WlDataOffer, ()> for DndState {
        fn event(
            state: &mut Self,
            offer: &wl_data_offer::WlDataOffer,
            event: wl_data_offer::Event,
            _: &(),
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
            let Some(entry) = state.offer_mut(&offer.id()) else { return };
            match event {
                wl_data_offer::Event::Offer { mime_type } => {
                    if mime_type == MIME_URI_LIST {
                        entry.has_uri_list = true;
                    }
                }
                wl_data_offer::Event::Action { dnd_action: WEnum::Value(action) } => {
                    entry.selected_action = action;
                }
                _ => {}
            }
        }
    }

    impl Dispatch<wl_data_device::WlDataDevice, u32> for DndState {
        fn event(
            state: &mut Self,
            _: &wl_data_device::WlDataDevice,
            event: wl_data_device::Event,
            &seat_name: &u32,
            conn: &Connection,
            _: &QueueHandle<Self>,
        ) {
            match event {
                wl_data_device::Event::DataOffer { id } => {
                    state.pending_offers.insert(id.id(), OfferState::new(id));
                }
                wl_data_device::Event::Selection { id: Some(offer) } => {
                    // PrintCraft delegates clipboard handling elsewhere; destroy selection offers immediately.
                    state.pending_offers.remove(&offer.id());
                    offer.destroy();
                }
                wl_data_device::Event::Enter { serial, surface, id, .. } => {
                    let on_target = surface.id().as_ptr() as usize == state.target_surface;
                    let offer_state = id.map(|offer| {
                        state.pending_offers.remove(&offer.id()).unwrap_or_else(|| OfferState::new(offer))
                    });
                    if let Some(dev) = state.devices.get_mut(&seat_name) {
                        if let Some(prev) = dev.active_dnd.take() {
                            prev.offer.proxy.destroy();
                        }
                        if let Some(offer) = offer_state {
                            let accepted = on_target && offer.has_uri_list;
                            if accepted {
                                offer.proxy.accept(serial, Some(MIME_URI_LIST.to_owned()));
                                if offer.proxy.version() >= 3 {
                                    // Copy only: never accept Move (which could cause a file manager to delete the photo).
                                    offer.proxy.set_actions(DndAction::Copy, DndAction::Copy);
                                }
                            } else {
                                offer.proxy.accept(serial, None);
                                if offer.proxy.version() >= 3 {
                                    offer.proxy.set_actions(DndAction::empty(), DndAction::empty());
                                }
                            }
                            dev.active_dnd = Some(ActiveDnd { offer, serial, on_target, accepted });
                        }
                    } else if let Some(offer) = offer_state {
                        offer.proxy.destroy();
                    }
                }
                wl_data_device::Event::Motion { .. } => {
                    if let Some(active) = state.devices.get_mut(&seat_name).and_then(|d| d.active_dnd.as_mut())
                        && !active.accepted && active.on_target
                        && active.offer.has_uri_list
                    {
                        active.offer.proxy.accept(active.serial, Some(MIME_URI_LIST.to_owned()));
                        if active.offer.proxy.version() >= 3 {
                            active.offer.proxy.set_actions(DndAction::Copy, DndAction::Copy);
                        }
                        active.accepted = true;
                    }
                }
                wl_data_device::Event::Leave => {
                    if let Some(active) = state.devices.get_mut(&seat_name).and_then(|d| d.active_dnd.take()) {
                        active.offer.proxy.destroy();
                    }
                }
                wl_data_device::Event::Drop => {
                    let Some(active) = state.devices.get_mut(&seat_name).and_then(|d| d.active_dnd.take()) else {
                        return;
                    };
                    if active.on_target && active.accepted && active.offer.has_uri_list {
                        let data = match make_pipe() {
                            Ok((read_fd, write_fd)) => {
                                active.offer.proxy.receive(MIME_URI_LIST.to_owned(), write_fd.as_fd());
                                let _ = conn.flush();
                                // Drop our copy of the write end immediately so EOF is observed once the source closes it.
                                drop(write_fd);
                                let res = read_uri_list_from_fd(
                                    read_fd.as_fd(),
                                    Some(state.wake_rx.as_fd()),
                                    MAX_URI_LIST_BYTES,
                                    DROP_READ_TIMEOUT,
                                );
                                drop(read_fd);
                                if matches!(res, Err(ReadError::Interrupted)) {
                                    state.shutdown = true;
                                }
                                res.ok()
                            }
                            Err(_) => None,
                        };
                        // A failed read or an unusable URI is not a successful transfer.
                        if let Some(path) = data.and_then(|bytes| parse_uri_list(&bytes).into_iter().next()) {
                            if state.drop_tx.send(path).is_err() {
                                state.shutdown = true;
                            } else {
                                if active.offer.proxy.version() >= 3 && active.offer.selected_action == DndAction::Copy {
                                    active.offer.proxy.finish();
                                }
                                (state.on_drop)();
                            }
                        }
                        active.offer.proxy.destroy();
                    } else {
                        active.offer.proxy.destroy();
                        let _ = conn.flush();
                    }
                }
                _ => {}
            }
        }

        event_created_child!(DndState, wl_data_device::WlDataDevice, [
            wl_data_device::EVT_DATA_OFFER_OPCODE => (wl_data_offer::WlDataOffer, ()),
        ]);
    }

    fn flush_nonblocking(conn: &Connection) -> bool {
        match conn.flush() {
            Ok(()) => true,
            Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => true,
            Err(_) => false,
        }
    }

    fn run_dnd_thread(
        backend: Backend,
        surface_addr: usize,
        wake_rx: OwnedFd,
        drop_tx: Sender<PathBuf>,
        on_drop: Box<dyn Fn() + Send + Sync>,
    ) {
        let conn = Connection::from_backend(backend);
        let mut eq = conn.new_event_queue::<DndState>();
        let qh = eq.handle();
        let registry = conn.display().get_registry(&qh, ());

        let mut state = DndState {
            target_surface: surface_addr,
            manager: None,
            seats: HashMap::new(),
            devices: HashMap::new(),
            pending_offers: HashMap::new(),
            wake_rx,
            drop_tx,
            on_drop,
            shutdown: false,
        };

        loop {
            if state.shutdown || !flush_nonblocking(&conn) {
                break;
            }
            if eq.dispatch_pending(&mut state).is_err() || state.shutdown || !flush_nonblocking(&conn) {
                break;
            }
            // Official multi-threaded Wayland read protocol (`wl_display_prepare_read_queue`):
            // returns `None` if another thread (e.g. winit) already queued events onto our private evq.
            let Some(guard) = eq.prepare_read() else {
                continue;
            };
            let mut fds = [
                PollFd::from_borrowed_fd(guard.connection_fd(), PollFlags::IN),
                PollFd::new(&state.wake_rx, PollFlags::IN),
            ];
            match poll(&mut fds, None) {
                Err(rustix::io::Errno::INTR) => continue,
                Err(_) => break,
                Ok(_) => {}
            }
            if !fds[1].revents().is_empty() || !fds[0].revents().contains(PollFlags::IN) {
                break;
            }
            match guard.read() {
                Ok(_) => {}
                Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(_) => break,
            }
        }

        state.cleanup();
        drop(registry);
        let _ = conn.flush();
        drop(eq);
        drop(state);
        drop(conn);
    }
}
