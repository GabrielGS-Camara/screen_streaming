//! Screen/window capture via the Windows Graphics Capture API (crate
//! `windows-capture`), with GPU-side NV12 conversion (see `gpu.rs`).
//!
//! Frames flow into a [`FrameSlot`]: a one-frame "mailbox" where a new
//! frame always *replaces* the one waiting (instead of being dropped when
//! the encoder is busy, which is what a bounded channel does — that kept
//! the *oldest* frame and threw away the freshest one). The encoder always
//! gets the most recent picture, so latency can't build up.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use windows_capture::capture::{CaptureControl, Context, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::monitor::Monitor;
use windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings, MinimumUpdateIntervalSettings,
    SecondaryWindowSettings, Settings,
};
use windows_capture::window::Window;

use crate::gpu::{self, CpuReadback, FrameData, GpuNv12Converter, Nv12Image};
use crate::quality;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// What to capture.
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum CaptureSource {
    /// A whole monitor. `index` is 1-based, in `Monitor::enumerate()` order
    /// (the same order [`list_monitors`] returns); `0` means "the primary
    /// monitor".
    Monitor { index: usize },
    /// One specific window, identified by its handle (HWND) — not by a
    /// title substring like before, which broke whenever the title changed
    /// (a browser switching tabs, a game showing its FPS in the title...)
    /// or matched the wrong window.
    Window { hwnd: isize },
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct MonitorInfo {
    pub index: usize,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub refresh_rate: u32,
    pub primary: bool,
}

/// Every connected monitor, for the "Tela inteira" picker.
pub fn list_monitors() -> Result<Vec<MonitorInfo>, BoxError> {
    let primary = Monitor::primary().ok().map(|m| m.as_raw_hmonitor() as usize);
    let monitors = Monitor::enumerate()?;
    Ok(monitors
        .iter()
        .enumerate()
        .map(|(i, m)| {
            let name = m
                .name()
                .ok()
                .filter(|n| !n.trim().is_empty())
                .or_else(|| m.device_string().ok())
                .unwrap_or_else(|| format!("Monitor {}", i + 1));
            MonitorInfo {
                index: i + 1,
                name,
                width: m.width().unwrap_or(0),
                height: m.height().unwrap_or(0),
                refresh_rate: m.refresh_rate().unwrap_or(0),
                primary: primary == Some(m.as_raw_hmonitor() as usize),
            }
        })
        .collect())
}

#[derive(Debug, serde::Serialize)]
pub struct CapturableWindow {
    pub hwnd: isize,
    pub title: String,
    pub process_name: String,
    pub width: u32,
    pub height: u32,
    /// Minimized to the taskbar: it can be picked; while it stays minimized
    /// the broadcast is paused (Windows doesn't draw minimized windows).
    pub minimized: bool,
}

/// Lists the windows that have a button on the taskbar — what people think
/// of as "the open windows" — for the "Uma janela" picker. Leaves out this
/// app's own window, invisible/background windows (hidden Store-app frames,
/// the touch keyboard host, tray helpers), tool palettes and dialogs owned
/// by another window.
pub fn list_capturable_windows() -> Result<Vec<CapturableWindow>, BoxError> {
    let own_pid = std::process::id();
    let mut result = Vec::new();
    for window in Window::enumerate()? {
        let hwnd = window.as_raw_hwnd();
        if !taskbar::shows_on_taskbar(hwnd) || window.process_id().ok() == Some(own_pid) {
            continue;
        }
        let title = window.title().unwrap_or_default();
        if title.trim().is_empty() {
            continue;
        }
        let minimized = taskbar::is_minimized(hwnd);
        let (width, height) = if minimized {
            (0, 0)
        } else {
            (window.width().unwrap_or(0).max(0) as u32, window.height().unwrap_or(0).max(0) as u32)
        };
        if !minimized && (width < 120 || height < 80) {
            continue;
        }
        // Store apps (Configurações, Fotos…) are drawn inside a frame owned
        // by ApplicationFrameHost.exe; name the app itself instead.
        let process_name = taskbar::store_app_content(hwnd)
            .map(|content| Window::from_raw_hwnd(content).process_name().unwrap_or_default())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| window.process_name().unwrap_or_default());
        result.push(CapturableWindow { hwnd: hwnd as isize, title, process_name, width, height, minimized });
    }
    Ok(result)
}

/// True when the shared source is a window that is minimized right now:
/// Windows doesn't draw it, so there's nothing to capture and viewers are
/// shown "Transmissão pausada" until it's opened again.
pub fn source_is_minimized(source: &CaptureSource) -> bool {
    match source {
        CaptureSource::Window { hwnd } => taskbar::is_minimized(*hwnd as *mut std::ffi::c_void),
        CaptureSource::Monitor { .. } => false,
    }
}

/// The process whose sound belongs to the window `hwnd` (for "só o som
/// desta janela"). For a Store app that's the app inside the
/// ApplicationFrameHost frame, not the frame's host process.
pub fn window_audio_process(hwnd: isize) -> Option<u32> {
    let hwnd = hwnd as *mut std::ffi::c_void;
    let target = taskbar::store_app_content(hwnd).unwrap_or(hwnd);
    Window::from_raw_hwnd(target).process_id().ok()
}

/// The same rules the Windows taskbar uses to decide which windows get a
/// button.
mod taskbar {
    use std::ffi::c_void;

    use windows::core::w;
    use windows::Win32::Foundation::HWND;
    use windows::Win32::Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_CLOAKED};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowExW, GetWindow, GetWindowLongPtrW, IsIconic, IsWindowVisible, GWL_EXSTYLE, GW_OWNER, WS_EX_APPWINDOW,
        WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    /// Visible, not "cloaked" (Windows keeps suspended Store apps and other
    /// virtual-desktop windows around invisibly), and either marked as an
    /// app window or an ordinary unowned window that isn't a tool palette.
    pub fn shows_on_taskbar(hwnd: *mut c_void) -> bool {
        let hwnd = HWND(hwnd);
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() || is_cloaked(hwnd) {
                return false;
            }
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
            if ex_style & WS_EX_APPWINDOW.0 != 0 {
                return true;
            }
            if ex_style & (WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0) != 0 {
                return false;
            }
            GetWindow(hwnd, GW_OWNER).map_or(true, |owner| owner.is_invalid())
        }
    }

    pub fn is_minimized(hwnd: *mut c_void) -> bool {
        unsafe { IsIconic(HWND(hwnd)).as_bool() }
    }



    fn is_cloaked(hwnd: HWND) -> bool {
        let mut cloaked: u32 = 0;
        let ok = unsafe {
            DwmGetWindowAttribute(
                hwnd,
                DWMWA_CLOAKED,
                (&mut cloaked as *mut u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        ok.is_ok() && cloaked != 0
    }

    /// For a Store app's frame window, the app's own window inside it.
    pub fn store_app_content(hwnd: *mut c_void) -> Option<*mut c_void> {
        unsafe { FindWindowExW(Some(HWND(hwnd)), None, w!("Windows.UI.Core.CoreWindow"), None) }
            .ok()
            .filter(|child| !child.is_invalid())
            .map(|child| child.0)
    }
}

/// One captured frame plus the moment it was captured (used for RTP
/// timestamps, so the viewer plays frames back with their real spacing).
pub struct CapturedFrame {
    pub data: FrameData,
    pub captured_at: Instant,
}

pub enum SlotResult {
    Frame(CapturedFrame),
    Timeout,
    Closed,
}

#[derive(Default)]
struct SlotInner {
    frame: Option<CapturedFrame>,
    closed: bool,
    /// Buffers handed back by the consumer, reused by the producer so a
    /// steady stream doesn't allocate (and zero) megabytes per frame.
    spare: Vec<Vec<u8>>,
}

/// Single-frame mailbox between the capture callback and the encoder.
#[derive(Default)]
pub struct FrameSlot {
    inner: Mutex<SlotInner>,
    ready: Condvar,
}

impl FrameSlot {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn put(&self, frame: CapturedFrame) {
        let mut inner = self.inner.lock().unwrap();
        if let Some(old) = inner.frame.replace(frame) {
            // The encoder never got to the older one — recycle its buffer.
            let buf = match old.data {
                FrameData::Nv12(img) => img.data,
                FrameData::Bgra { data, .. } => data,
            };
            if inner.spare.len() < 4 {
                inner.spare.push(buf);
            }
        }
        drop(inner);
        self.ready.notify_one();
    }

    fn spare_buffer(&self) -> Vec<u8> {
        self.inner.lock().unwrap().spare.pop().unwrap_or_default()
    }

    /// Hands a no-longer-needed frame buffer back for reuse.
    pub fn recycle(&self, buffer: Vec<u8>) {
        let mut inner = self.inner.lock().unwrap();
        if inner.spare.len() < 4 {
            inner.spare.push(buffer);
        }
    }

    /// Waits up to `timeout` for a new frame.
    pub fn take(&self, timeout: Duration) -> SlotResult {
        let guard = self.inner.lock().unwrap();
        let (mut guard, _) = self
            .ready
            .wait_timeout_while(guard, timeout, |inner| inner.frame.is_none() && !inner.closed)
            .unwrap();
        if let Some(frame) = guard.frame.take() {
            return SlotResult::Frame(frame);
        }
        if guard.closed { SlotResult::Closed } else { SlotResult::Timeout }
    }

    pub fn close(&self) {
        self.inner.lock().unwrap().closed = true;
        self.ready.notify_all();
    }
}

/// Capture parameters that matter on the capture side (the rest of the
/// quality settings only matter to the encoder).
#[derive(Debug, Clone, Copy)]
pub struct CaptureParams {
    /// Output height ceiling (the GPU scales down to it, never up).
    pub max_height: u32,
    /// Frame rate ceiling; [`quality::UNLIMITED_FPS`] for none.
    pub fps: u32,
}

struct Handler {
    slot: Arc<FrameSlot>,
    params: CaptureParams,
    device: windows::Win32::Graphics::Direct3D11::ID3D11Device,
    context: windows::Win32::Graphics::Direct3D11::ID3D11DeviceContext,
    converter: Option<GpuNv12Converter>,
    readback: Option<CpuReadback>,
    gpu_unavailable: bool,
    next_due: Option<Instant>,
    stop: Arc<AtomicBool>,
}

impl GraphicsCaptureApiHandler for Handler {
    type Flags = (Arc<FrameSlot>, CaptureParams, Arc<AtomicBool>);
    type Error = BoxError;

    fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
        let (slot, params, stop) = ctx.flags;
        gpu::raise_gpu_priority(&ctx.device);
        Ok(Self {
            slot,
            params,
            device: ctx.device,
            context: ctx.device_context,
            converter: None,
            readback: None,
            gpu_unavailable: false,
            next_due: None,
            stop,
        })
    }

    fn on_frame_arrived(&mut self, frame: &mut Frame, control: InternalCaptureControl) -> Result<(), Self::Error> {
        if self.stop.load(Ordering::Relaxed) {
            control.stop();
            return Ok(());
        }

        // Frame pacing: Windows delivers a frame whenever the screen
        // changes (up to the monitor's refresh rate). Keep only as many as
        // the chosen fps, evenly spaced — and skip the GPU work entirely
        // for the ones we drop.
        let now = Instant::now();
        if self.params.fps != quality::UNLIMITED_FPS {
            let interval = Duration::from_secs_f64(1.0 / self.params.fps as f64);
            match self.next_due {
                Some(due) if now + Duration::from_micros(1500) < due => return Ok(()),
                Some(due) => {
                    let next = due + interval;
                    self.next_due = Some(if next < now { now + interval } else { next });
                }
                None => self.next_due = Some(now + interval),
            }
        }

        let (in_w, in_h) = (frame.width(), frame.height());
        if in_w < 2 || in_h < 2 {
            return Ok(());
        }
        let format = frame.desc().Format;
        let texture = frame.as_raw_texture().clone();

        if !self.gpu_unavailable {
            let (out_w, out_h) = quality::target_dimensions(in_w, in_h, self.params.max_height);
            if !self.converter.as_ref().is_some_and(|c| c.matches(in_w, in_h, out_w, out_h)) {
                self.converter = None;
                match GpuNv12Converter::new(&self.device, &self.context, format, in_w, in_h, out_w, out_h) {
                    Ok(c) => self.converter = Some(c),
                    Err(e) => {
                        eprintln!("[capture] GPU conversion unavailable, using CPU fallback: {e}");
                        self.gpu_unavailable = true;
                    }
                }
            }
            if let Some(converter) = self.converter.as_mut() {
                let mut buffer = self.slot.spare_buffer();
                match converter.convert(&texture, &mut buffer) {
                    Ok(()) => {
                        self.slot.put(CapturedFrame {
                            data: FrameData::Nv12(Nv12Image { width: out_w, height: out_h, data: buffer }),
                            captured_at: now,
                        });
                        return Ok(());
                    }
                    Err(e) => {
                        eprintln!("[capture] GPU conversion failed, using CPU fallback: {e}");
                        self.converter = None;
                        self.gpu_unavailable = true;
                    }
                }
            }
        }

        if !self.readback.as_ref().is_some_and(|r| r.matches(in_w, in_h)) {
            self.readback = Some(CpuReadback::new(&self.device, &self.context, format, in_w, in_h)?);
        }
        let mut buffer = self.slot.spare_buffer();
        self.readback.as_mut().expect("just set").read(&texture, &mut buffer)?;
        self.slot.put(CapturedFrame {
            data: FrameData::Bgra { width: in_w, height: in_h, data: buffer },
            captured_at: now,
        });
        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Self::Error> {
        // The captured window was closed (or the monitor went away).
        self.slot.close();
        Ok(())
    }
}

/// A running capture. Stopping (or dropping) it ends the capture thread
/// right away — even if the screen is completely static and no frame ever
/// arrives again (the old design only checked its stop flag *inside* the
/// frame callback, so stopping a capture of a static window could hang
/// forever, freezing "Parar"/"Aplicar").
pub struct CaptureHandle {
    control: Option<CaptureControl<Handler, BoxError>>,
    stop: Arc<AtomicBool>,
    slot: Arc<FrameSlot>,
}

impl CaptureHandle {
    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(control) = self.control.take() {
            let _ = control.stop();
        }
        self.slot.close();
    }
}

impl Drop for CaptureHandle {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

/// Starts capturing `source` on a background thread, delivering frames to
/// `slot` until the returned handle is stopped/dropped.
pub fn start_capture(source: &CaptureSource, params: CaptureParams, slot: Arc<FrameSlot>) -> Result<CaptureHandle, BoxError> {
    let stop = Arc::new(AtomicBool::new(false));
    let flags = (slot.clone(), params, stop.clone());
    // 1 ms: don't let Windows throttle delivery below the monitor's real
    // refresh rate (high-refresh monitors, "Ilimitado") — our own pacing
    // above decides which frames to keep.
    let interval = MinimumUpdateIntervalSettings::Custom(Duration::from_millis(1));

    let control = match source {
        CaptureSource::Monitor { index } => {
            let monitor = if *index == 0 { Monitor::primary()? } else { Monitor::from_index(*index)? };
            Handler::start_free_threaded(Settings::new(
                monitor,
                CursorCaptureSettings::WithCursor,
                DrawBorderSettings::WithoutBorder,
                SecondaryWindowSettings::Default,
                interval,
                DirtyRegionSettings::Default,
                ColorFormat::Bgra8,
                flags,
            ))
            .map_err(|e| format!("não foi possível capturar a tela: {e}"))?
        }
        CaptureSource::Window { hwnd } => {
            let window = Window::from_raw_hwnd(*hwnd as *mut std::ffi::c_void);
            if !window.is_valid() {
                return Err("a janela escolhida foi fechada — escolha outra".into());
            }
            Handler::start_free_threaded(Settings::new(
                window,
                CursorCaptureSettings::WithCursor,
                DrawBorderSettings::WithoutBorder,
                SecondaryWindowSettings::Include,
                interval,
                DirtyRegionSettings::Default,
                ColorFormat::Bgra8,
                flags,
            ))
            .map_err(|e| format!("não foi possível capturar a janela: {e}"))?
        }
    };

    Ok(CaptureHandle { control: Some(control), stop, slot })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore]
    fn lists_monitors_and_windows() {
        println!("{:#?}", list_monitors().unwrap());
        for w in list_capturable_windows().unwrap() {
            println!("{:>10} {:>5}x{:<5} {:<5} {:<24} {}", w.hwnd, w.width, w.height, w.minimized, w.process_name, w.title);
        }
    }

    /// Needs a real display/GPU: `cargo test -- --ignored --nocapture`.
    /// Measures how many frames/s the GPU NV12 path really delivers.
    #[test]
    #[ignore]
    fn captures_primary_monitor_as_nv12() {
        let slot = FrameSlot::new();
        let handle = start_capture(
            &CaptureSource::Monitor { index: 0 },
            CaptureParams { max_height: 1080, fps: quality::UNLIMITED_FPS },
            slot.clone(),
        )
        .expect("capture failed to start");

        let start = Instant::now();
        let mut frames = 0;
        let mut kind = "";
        while start.elapsed() < Duration::from_secs(3) {
            if let SlotResult::Frame(f) = slot.take(Duration::from_millis(500)) {
                frames += 1;
                kind = match &f.data {
                    FrameData::Nv12(img) => {
                        assert_eq!(img.data.len() as u32, img.width * img.height * 3 / 2);
                        "nv12 (GPU)"
                    }
                    FrameData::Bgra { .. } => "bgra (CPU fallback)",
                };
            }
        }
        handle.stop();
        println!("{frames} frames in 3s ({kind})");
        assert!(frames > 0);
    }
}
