//! The broadcaster's media pipelines: capture -> encode -> RTP payloads,
//! shared by every viewer (one encode pass no matter how many people
//! watch). Each viewer only adds its own RTP headers and sends.
//!
//! Timing: every frame/audio chunk is stamped with **when it was
//! captured**, on one clock shared by video and audio ([`MediaClock`]).
//! The old pipeline instead derived RTP timestamps from the time between
//! *encoder outputs*, which jittered with encode time and kept running
//! while nothing was captured — the viewer then played frames unevenly
//! ("travadinhas") and audio/video slowly drifted apart.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use bytes::Bytes;
use rtc::rtp::codec::h264::H264Payloader;
use rtc::rtp::packetizer::Payloader;
use tokio::sync::broadcast;

use crate::audio_capture;
use crate::audio_codec;
use crate::capture::{self, CaptureHandle, CaptureParams, FrameSlot, SlotResult};
use crate::gpu::{FrameData, Nv12Image};
use crate::h264::ParameterSets;
use crate::quality::{self, StreamSettings};
use crate::video_encoder::{CpuConverter, EncoderConfig, VideoEncoder, VIDEO_CLOCK_RATE};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Largest RTP payload. 1200 bytes keeps packets (with IP/UDP/SRTP
/// overhead) under the MTU of practically every link, VPNs included.
pub const RTP_MTU: usize = 1200;

/// One clock for the whole broadcast, so video and audio timestamps stay
/// consistent even when pipelines are restarted ("Aplicar alterações").
#[derive(Clone, Copy)]
pub struct MediaClock {
    origin: Instant,
    video_base: u32,
    audio_base: u32,
}

impl MediaClock {
    pub fn new() -> Self {
        Self { origin: Instant::now(), video_base: rand::random(), audio_base: rand::random() }
    }

    /// 90 kHz ticks since the broadcast started.
    pub fn video_pts(&self, at: Instant) -> i64 {
        (at.saturating_duration_since(self.origin).as_micros() as i64 * VIDEO_CLOCK_RATE) / 1_000_000
    }

    pub fn video_rtp_timestamp(&self, pts: i64) -> u32 {
        self.video_base.wrapping_add(pts as u32)
    }

    /// 48 kHz ticks since the broadcast started.
    pub fn audio_ticks(&self, at: Instant) -> u64 {
        (at.saturating_duration_since(self.origin).as_micros() as u64 * audio_capture::SAMPLE_RATE as u64) / 1_000_000
    }

    pub fn audio_rtp_timestamp(&self, ticks: u64) -> u32 {
        self.audio_base.wrapping_add(ticks as u32)
    }
}

/// One encoded video frame, already split into RTP payloads.
pub struct VideoFrameOut {
    pub payloads: Vec<Bytes>,
    pub rtp_timestamp: u32,
    pub keyframe: bool,
    pub bytes: usize,
}

/// One encoded Opus packet.
pub struct AudioPacketOut {
    pub payload: Bytes,
    pub rtp_timestamp: u32,
}

/// Feedback from viewers to the video encoder.
pub struct VideoControl {
    keyframe_requested: AtomicBool,
    last_keyframe_request: Mutex<Option<Instant>>,
    /// Bitrate the network can currently take (minimum over viewers), in
    /// bit/s; 0 = no estimate yet.
    pub network_bitrate: AtomicU64,
    /// The shared window is minimized ("Transmissão pausada"): keep
    /// repeating the last picture and ignore whatever Windows delivers
    /// while it animates to/from the taskbar.
    pub source_paused: AtomicBool,
}

impl VideoControl {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            keyframe_requested: AtomicBool::new(false),
            last_keyframe_request: Mutex::new(None),
            network_bitrate: AtomicU64::new(0),
            source_paused: AtomicBool::new(false),
        })
    }

    /// Asks for an IDR frame. Rate-limited: several viewers (or a burst of
    /// PLIs from one) within 250 ms share one keyframe — each one is a big
    /// bitrate spike.
    pub fn request_keyframe(&self) {
        let mut last = self.last_keyframe_request.lock().unwrap();
        if last.is_some_and(|t| t.elapsed() < Duration::from_millis(250)) {
            return;
        }
        *last = Some(Instant::now());
        self.keyframe_requested.store(true, Ordering::Relaxed);
    }

    /// Unconditional variant (new encoder, a new viewer that has nothing
    /// to decode from).
    pub fn force_keyframe(&self) {
        self.keyframe_requested.store(true, Ordering::Relaxed);
    }

    fn take_keyframe_request(&self) -> bool {
        self.keyframe_requested.swap(false, Ordering::Relaxed)
    }
}

/// Live numbers for the broadcaster's screen.
#[derive(Default)]
pub struct PipelineStats {
    pub encoder: Mutex<String>,
    pub width: AtomicU32,
    pub height: AtomicU32,
    frames: AtomicU64,
    bytes: AtomicU64,
    pub target_bitrate: AtomicU64,
    pub source_closed: AtomicBool,
    pub error: Mutex<Option<String>>,
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StatsSnapshot {
    pub encoder: String,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub bitrate_kbps: u64,
    pub target_bitrate_kbps: u64,
}

impl PipelineStats {
    /// Frames/bytes since the previous call, turned into rates.
    pub fn snapshot(&self, elapsed: Duration) -> StatsSnapshot {
        let secs = elapsed.as_secs_f64().max(0.001);
        let frames = self.frames.swap(0, Ordering::Relaxed);
        let bytes = self.bytes.swap(0, Ordering::Relaxed);
        StatsSnapshot {
            encoder: self.encoder.lock().unwrap().clone(),
            width: self.width.load(Ordering::Relaxed),
            height: self.height.load(Ordering::Relaxed),
            fps: frames as f64 / secs,
            bitrate_kbps: (bytes as f64 * 8.0 / secs / 1000.0) as u64,
            target_bitrate_kbps: self.target_bitrate.load(Ordering::Relaxed) / 1000,
        }
    }
}

fn boost_current_thread_priority() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
}

/// A running video pipeline (capture thread owned by `windows-capture` +
/// our encode thread).
pub struct VideoPipeline {
    capture: Option<CaptureHandle>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl VideoPipeline {
    /// Stops capture and encoding and waits for both to finish (so the
    /// hardware encoder is really closed before a new one opens). Blocking.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(capture) = self.capture.take() {
            capture.stop();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Starts capture + encode for `settings`, publishing to `out`.
pub fn start_video(
    settings: &StreamSettings,
    clock: MediaClock,
    control: Arc<VideoControl>,
    stats: Arc<PipelineStats>,
    out: broadcast::Sender<Arc<VideoFrameOut>>,
) -> Result<VideoPipeline, BoxError> {
    let slot = FrameSlot::new();
    let params = CaptureParams { max_height: settings.resolution_height, fps: settings.fps };
    let capture = capture::start_capture(&settings.source, params, slot.clone())?;
    stats.source_closed.store(false, Ordering::Relaxed);
    *stats.error.lock().unwrap() = None;

    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let settings = settings.clone();
    let thread = std::thread::Builder::new()
        .name("video-encode".into())
        .spawn(move || {
            if settings.boost_performance {
                boost_current_thread_priority();
            }
            run_video_encoder(settings, slot, clock, control, stats, out, thread_stop);
        })?;

    Ok(VideoPipeline { capture: Some(capture), stop, thread: Some(thread) })
}

fn run_video_encoder(
    settings: StreamSettings,
    slot: Arc<FrameSlot>,
    clock: MediaClock,
    control: Arc<VideoControl>,
    stats: Arc<PipelineStats>,
    out: broadcast::Sender<Arc<VideoFrameOut>>,
    stop: Arc<AtomicBool>,
) {
    let fps = settings.nominal_fps();
    let mut encoder: Option<VideoEncoder> = None;
    let mut force_software = false;
    let mut consecutive_errors = 0;
    let mut cpu_converter: Option<CpuConverter> = None;
    let mut last_image: Option<Nv12Image> = None;
    let mut last_sent = Instant::now();
    let mut last_bitrate_change = Instant::now();
    let mut parameter_sets = ParameterSets::default();
    let mut payloader = H264Payloader::default();

    while !stop.load(Ordering::Relaxed) {
        let taken = match slot.take(Duration::from_millis(100)) {
            SlotResult::Frame(frame) if control.source_paused.load(Ordering::Relaxed) => {
                slot.recycle(match frame.data {
                    FrameData::Nv12(img) => img.data,
                    FrameData::Bgra { data, .. } => data,
                });
                SlotResult::Timeout
            }
            other => other,
        };
        let (image, captured_at) = match taken {
            SlotResult::Frame(frame) => {
                let image = match frame.data {
                    FrameData::Nv12(img) => img,
                    FrameData::Bgra { width, height, data } => {
                        let (ow, oh) = quality::target_dimensions(width, height, settings.resolution_height);
                        if !cpu_converter.as_ref().is_some_and(|c| c.matches(width, height, ow, oh)) {
                            match CpuConverter::new(width, height, ow, oh) {
                                Ok(c) => cpu_converter = Some(c),
                                Err(e) => {
                                    eprintln!("[pipeline] CPU converter failed: {e}");
                                    slot.recycle(data);
                                    continue;
                                }
                            }
                        }
                        let mut nv12 = Vec::new();
                        let converted = cpu_converter.as_mut().expect("just set").convert(&data, &mut nv12);
                        slot.recycle(data);
                        match converted {
                            Ok((w, h)) => Nv12Image { width: w, height: h, data: nv12 },
                            Err(e) => {
                                eprintln!("[pipeline] CPU conversion failed: {e}");
                                continue;
                            }
                        }
                    }
                };
                if let Some(old) = last_image.take() {
                    slot.recycle(old.data);
                }
                (image, frame.captured_at)
            }
            SlotResult::Timeout => {
                // Static screen: Windows sends nothing. Re-encode the last
                // picture when a viewer needs a keyframe, and a couple of
                // times per second anyway so a stalled-looking stream is
                // never mistaken for a dead one.
                let Some(previous) = last_image.take() else { continue };
                let wants_key = control.keyframe_requested.load(Ordering::Relaxed);
                if !wants_key && last_sent.elapsed() < Duration::from_millis(500) {
                    last_image = Some(previous);
                    continue;
                }
                (previous, Instant::now())
            }
            SlotResult::Closed => {
                stats.source_closed.store(true, Ordering::Relaxed);
                break;
            }
        };

        let (w, h) = (image.width, image.height);
        let ceiling = settings.bitrate_ceiling_bps(w, h);
        let network = control.network_bitrate.load(Ordering::Relaxed);
        let target = if network > 0 { network.min(ceiling) } else { ceiling }.max(500_000);
        stats.target_bitrate.store(target, Ordering::Relaxed);

        let needs_new_encoder = match &encoder {
            None => true,
            Some(e) => {
                let cfg = e.config();
                cfg.width != w || cfg.height != h
            }
        };
        if needs_new_encoder {
            // Close the old encoder first: hardware encoders have a
            // limited number of sessions.
            drop(encoder.take());
            let cfg = EncoderConfig { width: w, height: h, fps, bitrate_bps: target };
            match VideoEncoder::open(cfg, force_software) {
                Ok(e) => {
                    eprintln!("[pipeline] encoder {} at {w}x{h}, {fps} fps, {} kbit/s", e.name(), target / 1000);
                    *stats.encoder.lock().unwrap() = e.name().to_owned();
                    stats.width.store(w, Ordering::Relaxed);
                    stats.height.store(h, Ordering::Relaxed);
                    encoder = Some(e);
                    control.force_keyframe();
                    last_bitrate_change = Instant::now();
                }
                Err(e) => {
                    eprintln!("[pipeline] no encoder available: {e}");
                    *stats.error.lock().unwrap() = Some(format!("Nenhum codificador de vídeo disponível: {e}"));
                    break;
                }
            }
        }
        let enc = encoder.as_mut().expect("opened above");

        // Follow the network estimate. Small changes are ignored (they're
        // noise); encoders that can't change bitrate live get reopened, but
        // only for big changes and rarely (each reopen costs a keyframe).
        let current = enc.config().bitrate_bps;
        let change = (target as f64 - current as f64).abs() / current.max(1) as f64;
        if enc.supports_live_bitrate() {
            if change > 0.08 && last_bitrate_change.elapsed() > Duration::from_millis(700) {
                enc.set_bitrate(target);
                last_bitrate_change = Instant::now();
            }
        } else if change > 0.3 && last_bitrate_change.elapsed() > Duration::from_secs(5) {
            let cfg = EncoderConfig { bitrate_bps: target, ..enc.config() };
            if let Ok(e) = VideoEncoder::open(cfg, force_software) {
                *enc = e;
                control.force_keyframe();
            }
            last_bitrate_change = Instant::now();
        }

        let keyframe = control.take_keyframe_request();
        let pts = clock.video_pts(captured_at);
        match enc.encode(&image, pts, keyframe) {
            Ok(frames) => {
                consecutive_errors = 0;
                for frame in frames {
                    let data = parameter_sets.process(frame.data);
                    let bytes = data.len();
                    let payloads = match payloader.payload(RTP_MTU, &Bytes::from(data)) {
                        Ok(p) if !p.is_empty() => p,
                        _ => continue,
                    };
                    stats.frames.fetch_add(1, Ordering::Relaxed);
                    stats.bytes.fetch_add(bytes as u64, Ordering::Relaxed);
                    let _ = out.send(Arc::new(VideoFrameOut {
                        payloads,
                        rtp_timestamp: clock.video_rtp_timestamp(frame.pts),
                        keyframe: frame.keyframe,
                        bytes,
                    }));
                }
                last_sent = Instant::now();
            }
            Err(e) => {
                consecutive_errors += 1;
                eprintln!("[pipeline] encode error ({consecutive_errors}): {e}");
                if consecutive_errors >= 5 {
                    // A hardware encoder that keeps failing (driver reset,
                    // GPU taken by something else): switch to software
                    // instead of silently streaming nothing.
                    if enc.is_hardware() {
                        force_software = true;
                    }
                    encoder = None;
                    consecutive_errors = 0;
                }
            }
        }
        last_image = Some(image);
    }
}

/// A running audio pipeline (WASAPI loopback capture + Opus encode).
pub struct AudioPipeline {
    stop: Arc<AtomicBool>,
    threads: Vec<JoinHandle<()>>,
}

impl AudioPipeline {
    pub fn stop(self) {
        self.stop.store(true, Ordering::Relaxed);
        for t in self.threads {
            let _ = t.join();
        }
    }
}

/// Starts capturing and encoding sound from `target`. Returns an error
/// (instead of a silent pipeline) when the capture can't be opened, e.g. a
/// Windows too old for per-window sound.
pub fn start_audio(
    target: audio_capture::AudioTarget,
    clock: MediaClock,
    out: broadcast::Sender<Arc<AudioPacketOut>>,
) -> Result<AudioPipeline, BoxError> {
    let stop = Arc::new(AtomicBool::new(false));
    let (raw_tx, raw_rx) = std::sync::mpsc::sync_channel::<audio_capture::CapturedAudio>(8);
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), String>>();

    let capture_stop = stop.clone();
    // Where sample 0 of this capture sits on the broadcast clock.
    let start_ticks = clock.audio_ticks(Instant::now());
    let capture = std::thread::Builder::new().name("audio-capture".into()).spawn(move || {
        let ready = move |r| {
            let _ = ready_tx.send(r);
        };
        if let Err(e) = audio_capture::capture_audio_until_stopped(&target, capture_stop, raw_tx, ready) {
            eprintln!("[pipeline] audio capture error: {e}");
        }
    })?;
    match ready_rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(())) => {}
        Ok(Err(message)) => {
            let _ = capture.join();
            return Err(message.into());
        }
        Err(_) => {
            stop.store(true, Ordering::Relaxed);
            return Err("o som não respondeu".into());
        }
    }

    let encode_stop = stop.clone();
    let encode = std::thread::Builder::new().name("audio-encode".into()).spawn(move || {
        let encoder = match audio_codec::AudioEncoder::new() {
            Ok(e) => e,
            Err(e) => {
                eprintln!("[pipeline] Opus encoder failed: {e}");
                return;
            }
        };
        while !encode_stop.load(Ordering::Relaxed) {
            let chunk = match raw_rx.recv_timeout(Duration::from_millis(200)) {
                Ok(c) => c,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            };
            match encoder.encode(&chunk.samples) {
                Ok(bytes) => {
                    let _ = out.send(Arc::new(AudioPacketOut {
                        payload: bytes.into(),
                        rtp_timestamp: clock.audio_rtp_timestamp(start_ticks + chunk.start_sample),
                    }));
                }
                Err(e) => eprintln!("[pipeline] Opus encode error: {e}"),
            }
        }
    })?;

    Ok(AudioPipeline { stop, threads: vec![capture, encode] })
}
