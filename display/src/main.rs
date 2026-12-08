//! undertow-display - lightweight Wayland wlr-layer-shell display companion for Undertow.
//!
//! Runs natively on the host Wayland session (zero Qt/Chromium dependencies), holds a
//! `zwlr_layer_shell_v1` background surface per monitor, receives shared-memory frames
//! from sandboxed Undertow over `$XDG_RUNTIME_DIR/undertow/display.sock`, and forwards
//! pointer input back for interactive wallpapers.

use std::env;
use std::io::Write;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use wayland_client::protocol::{
    wl_buffer, wl_compositor, wl_output, wl_pointer, wl_registry, wl_seat, wl_shm, wl_shm_pool,
    wl_surface,
};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols_wlr::layer_shell::v1::client::{zwlr_layer_shell_v1, zwlr_layer_surface_v1};

const CLIENT_CONFIG: u32 = 1;
const CLIENT_POINTER: u32 = 2;

const SERVER_BUFFER: u32 = 1;
const SERVER_FRAME: u32 = 2;

struct OutputWall {
    _output: wl_output::WlOutput,
    surface: wl_surface::WlSurface,
    _layer: zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
    width: u32,
    height: u32,
    configured: bool,
    closed: bool,
}

struct ShmBuffer {
    pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
    width: u32,
    height: u32,
}

impl Drop for ShmBuffer {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

struct State {
    compositor: Option<wl_compositor::WlCompositor>,
    shm: Option<wl_shm::WlShm>,
    layer_shell: Option<zwlr_layer_shell_v1::ZwlrLayerShellV1>,
    seat: Option<wl_seat::WlSeat>,
    pointer: Option<wl_pointer::WlPointer>,
    pending_outputs: Vec<wl_output::WlOutput>,
    walls: Vec<OutputWall>,
    buffers: [Option<ShmBuffer>; 2],
    last_slot: Option<usize>,
    target_w: u32,
    target_h: u32,
    config_dirty: bool,
    pointer_events: Vec<[u32; 4]>,
    last_pointer_x: u32,
    last_pointer_y: u32,
}

impl State {
    fn new() -> Self {
        Self {
            compositor: None,
            shm: None,
            layer_shell: None,
            seat: None,
            pointer: None,
            pending_outputs: Vec::new(),
            walls: Vec::new(),
            buffers: [None, None],
            last_slot: None,
            target_w: 0,
            target_h: 0,
            config_dirty: false,
            pointer_events: Vec::new(),
            last_pointer_x: 0,
            last_pointer_y: 0,
        }
    }

    fn create_pending_walls(&mut self, qh: &QueueHandle<Self>) {
        let (Some(comp), Some(shell)) = (&self.compositor, &self.layer_shell) else {
            return;
        };
        let outputs = std::mem::take(&mut self.pending_outputs);
        for output in outputs {
            let surface = comp.create_surface(qh, ());
            let layer = shell.get_layer_surface(
                &surface,
                Some(&output),
                zwlr_layer_shell_v1::Layer::Background,
                "undertow".into(),
                qh,
                self.walls.len(),
            );
            layer.set_anchor(
                zwlr_layer_surface_v1::Anchor::Top
                    | zwlr_layer_surface_v1::Anchor::Bottom
                    | zwlr_layer_surface_v1::Anchor::Left
                    | zwlr_layer_surface_v1::Anchor::Right,
            );
            layer.set_exclusive_zone(-1);
            layer.set_keyboard_interactivity(zwlr_layer_surface_v1::KeyboardInteractivity::None);
            surface.commit();

            self.walls.push(OutputWall {
                _output: output,
                surface,
                _layer: layer,
                width: 0,
                height: 0,
                configured: false,
                closed: false,
            });
        }
    }

    fn update_target_size(&mut self) {
        let mut best_w = 0u32;
        let mut best_h = 0u32;
        for w in &self.walls {
            if w.configured && !w.closed && w.width > 0 && w.height > 0 {
                if u64::from(w.width) * u64::from(w.height) >= u64::from(best_w) * u64::from(best_h)
                {
                    best_w = w.width;
                    best_h = w.height;
                }
            }
        }
        if best_w > 0 && best_h > 0 && (best_w != self.target_w || best_h != self.target_h) {
            self.target_w = best_w;
            self.target_h = best_h;
            self.config_dirty = true;
        }
    }

    fn present_slot(&mut self, slot: usize) {
        let Some(buf) = self.buffers.get(slot).and_then(|b| b.as_ref()) else {
            return;
        };
        self.last_slot = Some(slot);
        for w in &self.walls {
            if w.configured && !w.closed {
                w.surface.attach(Some(&buf.buffer), 0, 0);
                w.surface.damage_buffer(0, 0, buf.width as i32, buf.height as i32);
                w.surface.commit();
            }
        }
    }

    fn install_buffer(&mut self, qh: &QueueHandle<Self>, slot: usize, w: u32, h: u32, fd: OwnedFd) {
        if slot >= 2 || w == 0 || h == 0 {
            return;
        }
        let Some(shm) = &self.shm else {
            return;
        };
        let stride = (w * 4) as i32;
        let size = stride.saturating_mul(h as i32);
        if size <= 0 {
            return;
        }
        self.buffers[slot] = None;
        let pool = shm.create_pool(fd.as_fd(), size, qh, ());
        let buffer = pool.create_buffer(
            0,
            w as i32,
            h as i32,
            stride,
            wl_shm::Format::Xrgb8888,
            qh,
            (),
        );
        self.buffers[slot] = Some(ShmBuffer {
            pool,
            buffer,
            width: w,
            height: h,
        });
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_compositor" => {
                    state.compositor = Some(registry.bind(name, version.min(5), qh, ()));
                    state.create_pending_walls(qh);
                }
                "wl_shm" => {
                    state.shm = Some(registry.bind(name, version.min(1), qh, ()));
                }
                "zwlr_layer_shell_v1" => {
                    state.layer_shell = Some(registry.bind(name, version.min(4), qh, ()));
                    state.create_pending_walls(qh);
                }
                "wl_output" => {
                    let output = registry.bind(name, version.min(3), qh, ());
                    state.pending_outputs.push(output);
                    state.create_pending_walls(qh);
                }
                "wl_seat" if state.seat.is_none() => {
                    state.seat = Some(registry.bind(name, version.min(5), qh, ()));
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_compositor::WlCompositor, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_compositor::WlCompositor,
        _: wl_compositor::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_surface::WlSurface, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_surface::WlSurface,
        _: wl_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_output::WlOutput,
        _: wl_output::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm::WlShm, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_layer_shell_v1::ZwlrLayerShellV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &zwlr_layer_shell_v1::ZwlrLayerShellV1,
        _: zwlr_layer_shell_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_layer_surface_v1::ZwlrLayerSurfaceV1, usize> for State {
    fn event(
        state: &mut Self,
        layer: &zwlr_layer_surface_v1::ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                if let Some(wall) = state.walls.get_mut(*idx) {
                    if width > 0 {
                        wall.width = width;
                    }
                    if height > 0 {
                        wall.height = height;
                    }
                    wall.configured = true;
                }
                state.update_target_size();
                if let Some(slot) = state.last_slot {
                    state.present_slot(slot);
                }
            }
            zwlr_layer_surface_v1::Event::Closed => {
                if let Some(wall) = state.walls.get_mut(*idx) {
                    wall.closed = true;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        state: &mut Self,
        seat: &wl_seat::WlSeat,
        event: wl_seat::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                state.pointer = Some(seat.get_pointer(qh, ()));
            }
        }
    }
}

impl Dispatch<wl_pointer::WlPointer, ()> for State {
    fn event(
        state: &mut Self,
        _: &wl_pointer::WlPointer,
        event: wl_pointer::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            wl_pointer::Event::Motion {
                surface_x,
                surface_y,
                ..
            } => {
                let x = surface_x.max(0.0) as u32;
                let y = surface_y.max(0.0) as u32;
                state.last_pointer_x = x;
                state.last_pointer_y = y;
                // Coalesce consecutive motion events.
                if let Some(last) = state.pointer_events.last_mut() {
                    if last[0] == CLIENT_POINTER && last[3] == 0 {
                        last[1] = x;
                        last[2] = y;
                        return;
                    }
                }
                state.pointer_events.push([CLIENT_POINTER, x, y, 0]);
            }
            wl_pointer::Event::Button {
                button,
                state: WEnum::Value(btn_state),
                ..
            } if button == 0x110 /* BTN_LEFT */ => {
                let kind = match btn_state {
                    wl_pointer::ButtonState::Pressed => 1,
                    wl_pointer::ButtonState::Released => 2,
                    _ => return,
                };
                state
                    .pointer_events
                    .push([CLIENT_POINTER, state.last_pointer_x, state.last_pointer_y, kind]);
            }
            _ => {}
        }
    }
}

fn socket_path() -> PathBuf {
    let base = env::var_os("XDG_RUNTIME_DIR")
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir);
    base.join("undertow/display.sock")
}

fn send_msg(stream: &mut UnixStream, msg: [u32; 4]) -> bool {
    let mut raw = [0u8; 16];
    for (i, w) in msg.iter().enumerate() {
        raw[i * 4..(i + 1) * 4].copy_from_slice(&w.to_ne_bytes());
    }
    stream.write_all(&raw).is_ok()
}

/// Receives one 16-byte server packet plus an optional SCM_RIGHTS file descriptor.
/// Returns `Ok(None)` on EAGAIN/EWOULDBLOCK, `Err(())` on EOF or error.
fn recv_msg(fd: RawFd) -> Result<Option<([u32; 4], Option<OwnedFd>)>, ()> {
    let mut raw = [0u8; 16];
    let mut iov = libc::iovec {
        iov_base: raw.as_mut_ptr().cast(),
        iov_len: raw.len(),
    };
    let mut cmsg_buf = [0u8; 64];
    let mut hdr: libc::msghdr = unsafe { std::mem::zeroed() };
    hdr.msg_iov = &mut iov;
    hdr.msg_iovlen = 1;
    hdr.msg_control = cmsg_buf.as_mut_ptr().cast();
    hdr.msg_controllen = cmsg_buf.len();

    let n = unsafe { libc::recvmsg(fd, &mut hdr, libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC) };
    if n == 0 {
        return Err(());
    }
    if n < 0 {
        let err = std::io::Error::last_os_error().raw_os_error().unwrap_or(0);
        if err == libc::EAGAIN || err == libc::EWOULDBLOCK || err == libc::EINTR {
            return Ok(None);
        }
        return Err(());
    }
    if (n as usize) < raw.len() {
        return Err(());
    }

    let mut received_fd: Option<OwnedFd> = None;
    unsafe {
        let mut cmsg = libc::CMSG_FIRSTHDR(&hdr);
        while !cmsg.is_null() {
            if (*cmsg).cmsg_level == libc::SOL_SOCKET && (*cmsg).cmsg_type == libc::SCM_RIGHTS {
                let mut raw_fd: RawFd = -1;
                std::ptr::copy_nonoverlapping(
                    libc::CMSG_DATA(cmsg),
                    (&mut raw_fd as *mut RawFd).cast(),
                    std::mem::size_of::<RawFd>(),
                );
                if raw_fd >= 0 {
                    received_fd = Some(OwnedFd::from_raw_fd(raw_fd));
                    break;
                }
            }
            cmsg = libc::CMSG_NXTHDR(&hdr, cmsg);
        }
    }

    let msg = [
        u32::from_ne_bytes(raw[0..4].try_into().unwrap()),
        u32::from_ne_bytes(raw[4..8].try_into().unwrap()),
        u32::from_ne_bytes(raw[8..12].try_into().unwrap()),
        u32::from_ne_bytes(raw[12..16].try_into().unwrap()),
    ];
    Ok(Some((msg, received_fd)))
}

fn parse_fps() -> u32 {
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--fps" {
            if let Some(v) = args.next().and_then(|s| s.parse::<u32>().ok()) {
                return v.clamp(1, 60);
            }
        } else if let Some(v) = arg.strip_prefix("--fps=").and_then(|s| s.parse::<u32>().ok()) {
            return v.clamp(1, 60);
        } else if arg == "-h" || arg == "--help" {
            println!("undertow-display - Wayland wlr-layer-shell display client for Undertow");
            println!("  --fps <1..60>   idle frame rate (default: 30, boosts to 60 on pointer activity)");
            std::process::exit(0);
        }
    }
    30
}

fn main() -> ExitCode {
    let fps = parse_fps();
    let conn = match Connection::connect_to_env() {
        Ok(c) => c,
        Err(e) => {
            eprintln!("undertow-display: could not connect to Wayland: {e}");
            return ExitCode::FAILURE;
        }
    };

    let mut event_queue = conn.new_event_queue();
    let qh = event_queue.handle();
    let mut state = State::new();

    conn.display().get_registry(&qh, ());
    if let Err(e) = event_queue.roundtrip(&mut state) {
        eprintln!("undertow-display: Wayland roundtrip failed: {e}");
        return ExitCode::FAILURE;
    }

    if state.layer_shell.is_none() {
        eprintln!("undertow-display: compositor does not expose zwlr_layer_shell_v1");
        return ExitCode::FAILURE;
    }

    let _ = event_queue.roundtrip(&mut state);

    let sock_path = socket_path();
    let mut stream: Option<UnixStream> = None;
    let mut last_connect_attempt = Instant::now() - Duration::from_secs(10);

    loop {
        if let Err(e) = event_queue.dispatch_pending(&mut state) {
            eprintln!("undertow-display: Wayland dispatch error: {e}");
            return ExitCode::FAILURE;
        }
        let _ = conn.flush();

        // Connect or reconnect to Undertow's display bridge socket.
        if stream.is_none()
            && state.target_w > 0
            && state.target_h > 0
            && last_connect_attempt.elapsed() >= Duration::from_secs(1)
        {
            last_connect_attempt = Instant::now();
            if let Ok(mut s) = UnixStream::connect(&sock_path) {
                let _ = s.set_nonblocking(true);
                if send_msg(&mut s, [CLIENT_CONFIG, state.target_w, state.target_h, fps]) {
                    state.config_dirty = false;
                    stream = Some(s);
                }
            }
        }

        // Push resolution changes and pointer events to Undertow.
        if let Some(ref mut s) = stream {
            let mut ok = true;
            if state.config_dirty && state.target_w > 0 && state.target_h > 0 {
                ok = send_msg(s, [CLIENT_CONFIG, state.target_w, state.target_h, fps]);
                state.config_dirty = false;
            }
            if ok && !state.pointer_events.is_empty() {
                for ev in state.pointer_events.drain(..) {
                    if !send_msg(s, ev) {
                        ok = false;
                        break;
                    }
                }
            }
            if !ok {
                stream = None;
                state.buffers = [None, None];
                state.last_slot = None;
            }
        } else {
            state.pointer_events.clear();
        }

        // Poll Wayland + bridge socket together.
        let read_guard = event_queue.prepare_read();
        let wl_fd = read_guard
            .as_ref()
            .map(|g| g.connection_fd().as_raw_fd())
            .unwrap_or(-1);

        let mut fds = [
            libc::pollfd {
                fd: wl_fd,
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: stream.as_ref().map(|s| s.as_raw_fd()).unwrap_or(-1),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let nfds: libc::nfds_t = if fds[1].fd >= 0 { 2 } else { 1 };
        let timeout_ms = if stream.is_none() { 500 } else { 100 };

        let ret = unsafe { libc::poll(fds.as_mut_ptr(), nfds, timeout_ms) };

        if ret > 0 && (fds[0].revents & libc::POLLIN) != 0 {
            if let Some(guard) = read_guard {
                let _ = guard.read();
            }
        } else {
            drop(read_guard);
        }

        if ret > 0 && nfds == 2 && (fds[1].revents & (libc::POLLIN | libc::POLLHUP | libc::POLLERR)) != 0 {
            let mut disconnect = false;
            if let Some(ref s) = stream {
                let sfd = s.as_raw_fd();
                loop {
                    match recv_msg(sfd) {
                        Ok(Some((msg, maybe_fd))) => match msg[0] {
                            SERVER_BUFFER => {
                                if let Some(fd) = maybe_fd {
                                    state.install_buffer(&qh, msg[1] as usize, msg[2], msg[3], fd);
                                }
                            }
                            SERVER_FRAME => {
                                state.present_slot(msg[1] as usize);
                            }
                            _ => {}
                        },
                        Ok(None) => break,
                        Err(()) => {
                            disconnect = true;
                            break;
                        }
                    }
                }
            }
            if disconnect {
                stream = None;
                state.buffers = [None, None];
                state.last_slot = None;
            }
        }
    }
}
