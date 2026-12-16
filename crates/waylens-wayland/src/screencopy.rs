use anyhow::{Context, Result, bail};
use image::RgbaImage;
use std::ffi::CString;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::xdg::xdg_output::zv1::client::{zxdg_output_manager_v1, zxdg_output_v1};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1,
};
use waylens_core::{LogicalRect, OutputGeometry};

/// A captured frame buffer in RGBA8 format paired with its output metadata.
#[derive(Debug, Clone)]
pub struct CapturedFrame {
    pub image: RgbaImage,
    pub output: OutputGeometry,
}

#[derive(Debug, Clone)]
struct OutputSlot {
    wl_output: wl_output::WlOutput,
    name: Option<String>,
    logical_x: i32,
    logical_y: i32,
    logical_width: u32,
    logical_height: u32,
    physical_width: u32,
    physical_height: u32,
    int_scale: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ShmCandidate {
    format: wl_shm::Format,
    width: u32,
    height: u32,
    stride: u32,
}

struct CachedShm {
    cand: ShmCandidate,
    memfd: OwnedFd,
    byte_len: usize,
    pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
}

impl Drop for CachedShm {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
    }
}

struct WaylandState {
    shm: Option<wl_shm::WlShm>,
    screencopy: Option<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1>,
    xdg_output_mgr: Option<zxdg_output_manager_v1::ZxdgOutputManagerV1>,
    outputs: Vec<OutputSlot>,
    candidates: Vec<ShmCandidate>,
    chosen: Option<ShmCandidate>,
    y_invert: bool,
    buffer_done: bool,
    ready: bool,
    failed: bool,
    cached_shm: Option<CachedShm>,
    qh: QueueHandle<Self>,
}

impl WaylandState {
    fn new(qh: QueueHandle<Self>) -> Self {
        Self {
            shm: None,
            screencopy: None,
            xdg_output_mgr: None,
            outputs: Vec::new(),
            candidates: Vec::new(),
            chosen: None,
            y_invert: false,
            buffer_done: false,
            ready: false,
            failed: false,
            cached_shm: None,
            qh,
        }
    }

    fn reset_frame(&mut self) {
        self.candidates.clear();
        self.chosen = None;
        self.y_invert = false;
        self.buffer_done = false;
        self.ready = false;
        self.failed = false;
    }

    fn allocate_and_copy(&mut self, frame: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1) {
        if self.chosen.is_some() {
            return;
        }
        let preferred = [
            wl_shm::Format::Argb8888,
            wl_shm::Format::Xrgb8888,
            wl_shm::Format::Abgr8888,
            wl_shm::Format::Xbgr8888,
        ];
        let cand = preferred
            .iter()
            .find_map(|fmt| self.candidates.iter().find(|c| c.format == *fmt).copied());

        let Some(cand) = cand else {
            tracing::error!("no supported wl_shm format offered by zwlr_screencopy");
            self.failed = true;
            return;
        };

        let reuse = self
            .cached_shm
            .as_ref()
            .map(|c| c.cand == cand)
            .unwrap_or(false);

        if !reuse {
            self.cached_shm = None;
            let Some(shm) = &self.shm else {
                self.failed = true;
                return;
            };
            let size = (cand.stride as usize) * (cand.height as usize);
            let fd = match create_memfd(size) {
                Ok(fd) => fd,
                Err(err) => {
                    tracing::error!(error = %err, "memfd allocation failed");
                    self.failed = true;
                    return;
                }
            };
            let pool = shm.create_pool(fd.as_fd(), size as i32, &self.qh, ());
            let buffer = pool.create_buffer(
                0,
                cand.width as i32,
                cand.height as i32,
                cand.stride as i32,
                cand.format,
                &self.qh,
                (),
            );
            self.cached_shm = Some(CachedShm {
                cand,
                memfd: fd,
                byte_len: size,
                pool,
                buffer,
            });
        }

        if let Some(cached) = &self.cached_shm {
            frame.copy(&cached.buffer);
            self.chosen = Some(cand);
        } else {
            self.failed = true;
        }
    }
}

fn create_memfd(size: usize) -> Result<OwnedFd> {
    let cname = CString::new("waylens-screencopy")?;
    let raw_fd = unsafe { libc::memfd_create(cname.as_ptr(), libc::MFD_CLOEXEC) };
    if raw_fd < 0 {
        return Err(std::io::Error::last_os_error()).context("memfd_create failed");
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    let res = unsafe { libc::ftruncate(raw_fd, size as libc::off_t) };
    if res != 0 {
        return Err(std::io::Error::last_os_error()).context("ftruncate on memfd failed");
    }
    Ok(fd)
}

impl Dispatch<wl_registry::WlRegistry, ()> for WaylandState {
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
                "wl_shm" => {
                    state.shm =
                        Some(registry.bind::<wl_shm::WlShm, _, _>(name, version.min(1), qh, ()));
                }
                "zwlr_screencopy_manager_v1" => {
                    state.screencopy = Some(
                        registry.bind::<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, _, _>(
                            name,
                            version.min(3),
                            qh,
                            (),
                        ),
                    );
                }
                "zxdg_output_manager_v1" => {
                    state.xdg_output_mgr = Some(
                        registry.bind::<zxdg_output_manager_v1::ZxdgOutputManagerV1, _, _>(
                            name,
                            version.min(3),
                            qh,
                            (),
                        ),
                    );
                }
                "wl_output" => {
                    let idx = state.outputs.len();
                    let output = registry.bind::<wl_output::WlOutput, _, _>(
                        name,
                        version.min(4),
                        qh,
                        idx,
                    );
                    state.outputs.push(OutputSlot {
                        wl_output: output,
                        name: None,
                        logical_x: 0,
                        logical_y: 0,
                        logical_width: 0,
                        logical_height: 0,
                        physical_width: 0,
                        physical_height: 0,
                        int_scale: 1,
                    });
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_output::WlOutput, usize> for WaylandState {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(slot) = state.outputs.get_mut(*idx) else {
            return;
        };
        match event {
            wl_output::Event::Mode {
                flags: WEnum::Value(f),
                width,
                height,
                ..
            } if f.contains(wl_output::Mode::Current) => {
                slot.physical_width = width as u32;
                slot.physical_height = height as u32;
            }
            wl_output::Event::Scale { factor } => {
                slot.int_scale = factor.max(1);
            }
            wl_output::Event::Name { name } if slot.name.is_none() => {
                slot.name = Some(name);
            }
            _ => {}
        }
    }
}

impl Dispatch<zxdg_output_v1::ZxdgOutputV1, usize> for WaylandState {
    fn event(
        state: &mut Self,
        _: &zxdg_output_v1::ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(slot) = state.outputs.get_mut(*idx) else {
            return;
        };
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                slot.logical_x = x;
                slot.logical_y = y;
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                slot.logical_width = width.max(0) as u32;
                slot.logical_height = height.max(0) as u32;
            }
            zxdg_output_v1::Event::Name { name } => {
                slot.name = Some(name);
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, ()> for WaylandState {
    fn event(
        state: &mut Self,
        frame: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                if let WEnum::Value(fmt) = format {
                    state.candidates.push(ShmCandidate {
                        format: fmt,
                        width,
                        height,
                        stride,
                    });
                }
                if frame.version() < 3 {
                    state.allocate_and_copy(frame);
                }
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                state.buffer_done = true;
                state.allocate_and_copy(frame);
            }
            zwlr_screencopy_frame_v1::Event::Flags {
                flags: WEnum::Value(f),
            } => {
                state.y_invert = f.contains(zwlr_screencopy_frame_v1::Flags::YInvert);
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                state.ready = true;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                state.failed = true;
            }
            _ => {}
        }
    }
}

delegate_noop!(WaylandState: ignore wl_shm::WlShm);
delegate_noop!(WaylandState: ignore wl_shm_pool::WlShmPool);
delegate_noop!(WaylandState: ignore wl_buffer::WlBuffer);
delegate_noop!(WaylandState: ignore zxdg_output_manager_v1::ZxdgOutputManagerV1);
delegate_noop!(WaylandState: ignore zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1);

/// Reusable Wayland screencopy session holding one connection and a pooled `wl_shm` buffer.
pub struct WaylandCapturer {
    _conn: Connection,
    eq: EventQueue<WaylandState>,
    state: WaylandState,
}

impl WaylandCapturer {
    pub fn connect() -> Result<Self> {
        let conn = Connection::connect_to_env().context("failed to connect to Wayland display")?;
        let mut eq = conn.new_event_queue();
        let qh = eq.handle();
        let display = conn.display();
        let mut state = WaylandState::new(qh.clone());
        let _registry = display.get_registry(&qh, ());
        eq.roundtrip(&mut state)?;

        if let Some(mgr) = state.xdg_output_mgr.clone() {
            for (idx, slot) in state.outputs.iter().enumerate() {
                let _ = mgr.get_xdg_output(&slot.wl_output, &qh, idx);
            }
            eq.roundtrip(&mut state)?;
        }

        if state.screencopy.is_none() {
            bail!("compositor does not advertise zwlr_screencopy_manager_v1");
        }

        Ok(Self {
            _conn: conn,
            eq,
            state,
        })
    }

    pub fn capture_output(&mut self, output: &OutputGeometry) -> Result<RgbaImage> {
        self.capture_inner(output, None)
    }

    pub fn capture_region(
        &mut self,
        output: &OutputGeometry,
        region: LogicalRect,
    ) -> Result<RgbaImage> {
        self.capture_inner(output, Some(region))
    }

    fn capture_inner(
        &mut self,
        output: &OutputGeometry,
        region: Option<LogicalRect>,
    ) -> Result<RgbaImage> {
        self.state.reset_frame();

        let mgr = self
            .state
            .screencopy
            .as_ref()
            .context("missing zwlr_screencopy_manager_v1")?
            .clone();

        let wl_out = self
            .state
            .outputs
            .iter()
            .find(|s| s.name.as_deref() == Some(output.name.as_str()))
            .or_else(|| self.state.outputs.first())
            .context("no wl_output bound")?
            .wl_output
            .clone();

        let qh = self.eq.handle();
        let frame = match region {
            Some(r) => mgr.capture_output_region(
                0,
                &wl_out,
                r.x.round() as i32,
                r.y.round() as i32,
                r.width.round().max(1.0) as i32,
                r.height.round().max(1.0) as i32,
                &qh,
                (),
            ),
            None => mgr.capture_output(0, &wl_out, &qh, ()),
        };

        while !self.state.ready && !self.state.failed {
            self.eq.blocking_dispatch(&mut self.state)?;
        }

        if self.state.failed {
            frame.destroy();
            bail!("zwlr_screencopy frame capture failed");
        }

        let cached = self
            .state
            .cached_shm
            .as_ref()
            .context("no buffer allocated for screencopy")?;
        let image = read_memfd_to_rgba(
            &cached.memfd,
            cached.cand,
            cached.byte_len,
            self.state.y_invert,
        )?;
        frame.destroy();
        Ok(image)
    }
}

/// Fallback output discovery directly from Wayland `wl_output` + `xdg_output`.
pub(crate) fn query_wayland_outputs() -> Result<Vec<OutputGeometry>> {
    let capturer = WaylandCapturer::connect()?;
    let mut out = Vec::new();
    for (idx, slot) in capturer.state.outputs.iter().enumerate() {
        let lw = if slot.logical_width > 0 {
            slot.logical_width
        } else {
            slot.physical_width / slot.int_scale.max(1) as u32
        };
        let lh = if slot.logical_height > 0 {
            slot.logical_height
        } else {
            slot.physical_height / slot.int_scale.max(1) as u32
        };
        let scale = if lw > 0 && slot.physical_width > 0 {
            slot.physical_width as f64 / lw as f64
        } else {
            slot.int_scale.max(1) as f64
        };
        out.push(OutputGeometry {
            name: slot
                .name
                .clone()
                .unwrap_or_else(|| format!("output-{idx}")),
            logical_x: slot.logical_x,
            logical_y: slot.logical_y,
            logical_width: lw,
            logical_height: lh,
            physical_width: slot.physical_width,
            physical_height: slot.physical_height,
            scale,
            focused: idx == 0,
        });
    }
    Ok(out)
}

/// Capture an entire Wayland output into an RGBA8 image.
pub fn capture_output(output_name: Option<&str>) -> Result<CapturedFrame> {
    let target_geom = resolve_target_output(output_name)?;
    let mut cap = WaylandCapturer::connect()?;
    let image = cap.capture_output(&target_geom)?;
    Ok(CapturedFrame {
        image,
        output: target_geom,
    })
}

/// Capture a logical region of a Wayland output using `capture_output_region`.
pub fn capture_output_region(output_name: Option<&str>, rect: LogicalRect) -> Result<CapturedFrame> {
    let target_geom = resolve_target_output(output_name)?;
    let mut cap = WaylandCapturer::connect()?;
    let image = cap.capture_region(&target_geom, rect)?;
    Ok(CapturedFrame {
        image,
        output: target_geom,
    })
}

fn resolve_target_output(output_name: Option<&str>) -> Result<OutputGeometry> {
    match output_name {
        Some(name) => crate::outputs::list_outputs()?
            .into_iter()
            .find(|o| o.name == name)
            .with_context(|| format!("Wayland output '{name}' not found")),
        None => crate::outputs::focused_output(),
    }
}

fn read_memfd_to_rgba(
    fd: &OwnedFd,
    cand: ShmCandidate,
    byte_len: usize,
    y_invert: bool,
) -> Result<RgbaImage> {
    let ptr = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            byte_len,
            libc::PROT_READ,
            libc::MAP_SHARED,
            fd.as_raw_fd(),
            0,
        )
    };
    if ptr == libc::MAP_FAILED {
        return Err(std::io::Error::last_os_error()).context("mmap on memfd failed");
    }

    let raw = unsafe { std::slice::from_raw_parts(ptr as *const u8, byte_len) };
    let w = cand.width as usize;
    let h = cand.height as usize;
    let stride = cand.stride as usize;
    let mut rgba = vec![0u8; w * h * 4];

    for row in 0..h {
        let src_row = if y_invert { h - 1 - row } else { row };
        let src_line = &raw[src_row * stride..src_row * stride + w * 4];
        let dst_line = &mut rgba[row * w * 4..(row + 1) * w * 4];

        match cand.format {
            wl_shm::Format::Argb8888 => {
                for (s, d) in src_line
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst_line.as_chunks_mut::<4>().0.iter_mut())
                {
                    *d = [s[2], s[1], s[0], s[3]];
                }
            }
            wl_shm::Format::Xrgb8888 => {
                for (s, d) in src_line
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst_line.as_chunks_mut::<4>().0.iter_mut())
                {
                    *d = [s[2], s[1], s[0], 255];
                }
            }
            wl_shm::Format::Abgr8888 => {
                dst_line.copy_from_slice(src_line);
            }
            wl_shm::Format::Xbgr8888 => {
                for (s, d) in src_line
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .zip(dst_line.as_chunks_mut::<4>().0.iter_mut())
                {
                    *d = [s[0], s[1], s[2], 255];
                }
            }
            other => {
                unsafe { libc::munmap(ptr, byte_len) };
                bail!("unsupported wl_shm format: {other:?}");
            }
        }
    }

    unsafe { libc::munmap(ptr, byte_len) };
    RgbaImage::from_raw(cand.width, cand.height, rgba)
        .context("failed to construct RgbaImage from captured bytes")
}
