//! H.264 encoding of NV12 frames: GPU hardware encoders through FFmpeg
//! (NVIDIA NVENC, AMD AMF, Intel QuickSync, Windows Media Foundation), with
//! the CPU `openh264` encoder as a last-resort fallback so the app still
//! works on machines/VMs without a usable hardware encoder.
//!
//! Tuned for **live streaming to a WebRTC viewer**, which changes a few
//! things compared with the old settings:
//!
//! - **No lookahead / no B-frames / no async queues.** The old config asked
//!   NVENC for 16 and QuickSync for 32 frames of lookahead — at 30 fps that
//!   is up to a full second of extra delay, and QuickSync's lookahead mode
//!   is expensive enough on integrated GPUs to cap the frame rate by itself.
//! - **Keyframes on demand.** WebRTC receivers ask for a fresh keyframe
//!   (RTCP PLI/FIR) when packets are lost or a viewer joins; we honor that
//!   instead of making them wait for the next periodic one (which is what
//!   left the image smeared/frozen for a second or more after any loss).
//! - **Bitrate can change on the fly** (NVENC/QuickSync natively; the
//!   others by reopening the encoder), driven by the viewers' network
//!   feedback, so a weaker Wi-Fi gets a lower bitrate instead of packet
//!   loss and freezes.

use ffmpeg_next as ffmpeg;
use ffmpeg::Rational;
use ffmpeg::codec::context::Context as CodecContext;
use ffmpeg::codec::encoder::video::Encoder as FfEncoder;
use ffmpeg::format::Pixel;
use ffmpeg::software::scaling::context::Context as ScalingContext;
use ffmpeg::software::scaling::flag::Flags as ScalingFlags;
use ffmpeg::util::frame::video::Video as VideoFrame;

use crate::gpu::Nv12Image;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// RTP video clock rate (always 90 kHz for video).
pub const VIDEO_CLOCK_RATE: i64 = 90_000;

/// Hardware encoders, in order of preference. The first one that opens on
/// this machine wins.
const HARDWARE_ENCODERS: &[&str] = &["h264_nvenc", "h264_amf", "h264_qsv", "h264_mf"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EncoderConfig {
    pub width: u32,
    pub height: u32,
    /// Nominal frame rate (for rate control and GOP length; real frames
    /// can arrive slower).
    pub fps: u32,
    pub bitrate_bps: u64,
}

/// One encoded access unit (a whole video frame), Annex-B formatted.
pub struct EncodedFrame {
    pub data: Vec<u8>,
    /// Presentation time in 90 kHz units (the value given to `encode`).
    pub pts: i64,
    pub keyframe: bool,
}

fn encoder_options(name: &str, cfg: &EncoderConfig) -> ffmpeg::Dictionary<'static> {
    let mut o = ffmpeg::Dictionary::new();
    match name {
        "h264_nvenc" => {
            o.set("preset", "p4");
            o.set("tune", "ll");
            o.set("rc", "vbr");
            o.set("profile", "high");
            o.set("zerolatency", "1");
            o.set("delay", "0");
            o.set("rc-lookahead", "0");
            o.set("forced-idr", "1");
            o.set("spatial-aq", "1");
            o.set("aq-strength", "8");
            // Two-pass at quarter resolution: noticeably better bit
            // allocation on hard frames for a tiny cost, no added latency.
            if cfg.width * cfg.height <= 2560 * 1440 {
                o.set("multipass", "qres");
            }
        }
        "h264_amf" => {
            o.set("usage", "lowlatency_high_quality");
            o.set("quality", "balanced");
            o.set("rc", "vbr_peak");
            o.set("profile", "high");
            o.set("vbaq", "1");
            o.set("preanalysis", "0");
            o.set("forced_idr", "1");
            o.set("async_depth", "1");
            o.set("header_spacing", "0");
        }
        "h264_qsv" => {
            // "faster" instead of "slow": QuickSync on integrated GPUs
            // shares power/bandwidth with whatever game is running —
            // keeping up at the target fps matters more than the last few
            // percent of compression efficiency.
            o.set("preset", if cfg.width * cfg.height * cfg.fps > 1920 * 1080 * 60 { "veryfast" } else { "faster" });
            o.set("profile", "high");
            o.set("scenario", "gamestreaming");
            o.set("async_depth", "1");
            o.set("look_ahead", "0");
            o.set("forced_idr", "1");
            o.set("low_delay_brc", "1");
        }
        "h264_mf" => {
            o.set("scenario", "display_remoting");
            o.set("rate_control", "ld_vbr");
            o.set("quality", "70");
            // Media Foundation may silently pick a *software* H.264 MFT if
            // this isn't set, defeating the point of this tier.
            o.set("hw_encoding", "1");
        }
        _ => {}
    }
    o
}

/// FFmpeg-backed hardware encoder.
struct HardwareEncoder {
    encoder: FfEncoder,
    name: &'static str,
    cfg: EncoderConfig,
    frame: VideoFrame,
}

// FFmpeg contexts are only touched from the encode thread.
unsafe impl Send for HardwareEncoder {}

impl HardwareEncoder {
    fn open(name: &'static str, cfg: EncoderConfig) -> Result<Self, BoxError> {
        let codec = ffmpeg::encoder::find_by_name(name).ok_or("not in this FFmpeg build")?;
        let mut video = CodecContext::new_with_codec(codec).encoder().video()?;
        video.set_width(cfg.width);
        video.set_height(cfg.height);
        video.set_format(Pixel::NV12);
        video.set_time_base(Rational(1, VIDEO_CLOCK_RATE as i32));
        video.set_frame_rate(Some(Rational(cfg.fps as i32, 1)));
        video.set_bit_rate(cfg.bitrate_bps as usize);
        video.set_max_bit_rate((cfg.bitrate_bps * 3 / 2) as usize);
        // Long-ish GOP: keyframes are requested on demand when needed, the
        // periodic ones are only a safety net (each one is a bitrate spike).
        video.set_gop(cfg.fps.max(1) * 4);
        video.set_max_b_frames(0);
        video.set_colorspace(ffmpeg::color::Space::BT709);
        video.set_color_range(ffmpeg::color::Range::MPEG);
        unsafe {
            let ctx = video.as_mut_ptr();
            // Half a second of VBV buffer: lets quality breathe on hard
            // frames without multi-second bitrate bursts on the network.
            (*ctx).rc_buffer_size = (cfg.bitrate_bps / 2) as i32;
            (*ctx).color_primaries = ffmpeg::ffi::AVColorPrimaries::AVCOL_PRI_BT709;
            (*ctx).color_trc = ffmpeg::ffi::AVColorTransferCharacteristic::AVCOL_TRC_BT709;
        }
        let encoder = video.open_as_with(codec, encoder_options(name, &cfg))?;
        Ok(Self { encoder, name, cfg, frame: VideoFrame::new(Pixel::NV12, cfg.width, cfg.height) })
    }

    fn encode(&mut self, image: &Nv12Image, pts: i64, keyframe: bool) -> Result<Vec<EncodedFrame>, BoxError> {
        let (w, h) = (self.cfg.width as usize, self.cfg.height as usize);
        {
            let stride = self.frame.stride(0);
            let dst = self.frame.data_mut(0);
            for row in 0..h {
                dst[row * stride..row * stride + w].copy_from_slice(&image.data[row * w..(row + 1) * w]);
            }
        }
        {
            let stride = self.frame.stride(1);
            let dst = self.frame.data_mut(1);
            let uv = &image.data[w * h..];
            for row in 0..h / 2 {
                dst[row * stride..row * stride + w].copy_from_slice(&uv[row * w..(row + 1) * w]);
            }
        }
        self.frame.set_pts(Some(pts));
        self.frame.set_kind(if keyframe { ffmpeg::picture::Type::I } else { ffmpeg::picture::Type::None });
        self.encoder.send_frame(&self.frame)?;

        let mut out = Vec::new();
        let mut packet = ffmpeg::Packet::empty();
        loop {
            match self.encoder.receive_packet(&mut packet) {
                Ok(()) => {
                    if let Some(data) = packet.data() {
                        out.push(EncodedFrame { data: data.to_vec(), pts: packet.pts().unwrap_or(pts), keyframe: packet.is_key() });
                    }
                }
                Err(ffmpeg::Error::Other { errno }) if errno == ffmpeg::ffi::EAGAIN => break,
                Err(ffmpeg::Error::Eof) => break,
                Err(e) => return Err(e.into()),
            }
        }
        Ok(out)
    }

    /// NVENC and QuickSync pick up a changed `bit_rate` on the next frame
    /// (FFmpeg reconfigures them in place, no keyframe).
    fn supports_live_bitrate(&self) -> bool {
        matches!(self.name, "h264_nvenc" | "h264_qsv")
    }

    fn set_bitrate(&mut self, bps: u64) {
        unsafe {
            let ctx = self.encoder.as_mut_ptr();
            (*ctx).bit_rate = bps as i64;
            (*ctx).rc_max_rate = (bps * 3 / 2) as i64;
            // QuickSync rejects a reset that changes the VBV buffer size
            // ("incompatible video parameters"), so it keeps the one it was
            // opened with; NVENC accepts it.
            if self.name == "h264_nvenc" {
                (*ctx).rc_buffer_size = (bps / 2) as i32;
            }
        }
        self.cfg.bitrate_bps = bps;
    }
}

/// I420 view of an NV12 image, for openh264.
struct I420 {
    width: usize,
    height: usize,
    y: Vec<u8>,
    u: Vec<u8>,
    v: Vec<u8>,
}

impl openh264::formats::YUVSource for I420 {
    fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }
    fn strides(&self) -> (usize, usize, usize) {
        (self.width, self.width / 2, self.width / 2)
    }
    fn y(&self) -> &[u8] {
        &self.y
    }
    fn u(&self) -> &[u8] {
        &self.u
    }
    fn v(&self) -> &[u8] {
        &self.v
    }
}

/// CPU fallback (Cisco OpenH264, compiled into the executable). Slower and
/// lower quality than any GPU encoder, but means "no compatible GPU" is a
/// degraded stream instead of no stream at all.
struct SoftwareEncoder {
    encoder: openh264::encoder::Encoder,
    cfg: EncoderConfig,
    i420: I420,
}

impl SoftwareEncoder {
    fn open(cfg: EncoderConfig) -> Result<Self, BoxError> {
        use openh264::encoder::{BitRate, EncoderConfig as OhConfig, FrameRate, RateControlMode, UsageType};
        let config = OhConfig::new()
            .usage_type(UsageType::ScreenContentRealTime)
            .rate_control_mode(RateControlMode::Bitrate)
            .bitrate(BitRate::from_bps(cfg.bitrate_bps.min(u32::MAX as u64) as u32))
            .max_frame_rate(FrameRate::from_hz(cfg.fps as f32))
            .skip_frames(true)
            .num_threads(4);
        let encoder = openh264::encoder::Encoder::with_api_config(openh264::OpenH264API::from_source(), config)?;
        let (w, h) = (cfg.width as usize, cfg.height as usize);
        Ok(Self {
            encoder,
            cfg,
            i420: I420 { width: w, height: h, y: vec![0; w * h], u: vec![0; w * h / 4], v: vec![0; w * h / 4] },
        })
    }

    fn encode(&mut self, image: &Nv12Image, pts: i64, keyframe: bool) -> Result<Vec<EncodedFrame>, BoxError> {
        let (w, h) = (self.cfg.width as usize, self.cfg.height as usize);
        self.i420.y.copy_from_slice(&image.data[..w * h]);
        for (i, pair) in image.data[w * h..].chunks_exact(2).enumerate() {
            self.i420.u[i] = pair[0];
            self.i420.v[i] = pair[1];
        }
        if keyframe {
            self.encoder.force_intra_frame();
        }
        let bitstream = self.encoder.encode(&self.i420)?;
        let data = bitstream.to_vec();
        if data.is_empty() {
            return Ok(vec![]);
        }
        let is_key = crate::h264::contains_idr(&data);
        Ok(vec![EncodedFrame { data, pts, keyframe: is_key }])
    }
}

enum Backend {
    Hardware(HardwareEncoder),
    Software(SoftwareEncoder),
}

pub struct VideoEncoder {
    backend: Backend,
    cfg: EncoderConfig,
}

impl VideoEncoder {
    /// Opens the best available encoder for `cfg`. `skip_hardware` forces
    /// the software encoder (used after a hardware encoder fails mid-stream).
    pub fn open(cfg: EncoderConfig, skip_hardware: bool) -> Result<Self, BoxError> {
        ffmpeg::init()?;
        let mut attempts = Vec::new();
        if !skip_hardware {
            for &name in HARDWARE_ENCODERS {
                match HardwareEncoder::open(name, cfg) {
                    Ok(e) => return Ok(Self { backend: Backend::Hardware(e), cfg }),
                    Err(e) => attempts.push(format!("{name}: {e}")),
                }
            }
            eprintln!("[encoder] no hardware encoder opened, falling back to software:\n{}", attempts.join("\n"));
        }
        let software = SoftwareEncoder::open(cfg)?;
        Ok(Self { backend: Backend::Software(software), cfg })
    }

    pub fn name(&self) -> &'static str {
        match &self.backend {
            Backend::Hardware(e) => e.name,
            Backend::Software(_) => "openh264 (software)",
        }
    }

    pub fn is_hardware(&self) -> bool {
        matches!(self.backend, Backend::Hardware(_))
    }

    pub fn config(&self) -> EncoderConfig {
        self.cfg
    }

    pub fn encode(&mut self, image: &Nv12Image, pts: i64, keyframe: bool) -> Result<Vec<EncodedFrame>, BoxError> {
        match &mut self.backend {
            Backend::Hardware(e) => e.encode(image, pts, keyframe),
            Backend::Software(e) => e.encode(image, pts, keyframe),
        }
    }

    /// Whether [`set_bitrate`](Self::set_bitrate) takes effect without
    /// reopening the encoder.
    pub fn supports_live_bitrate(&self) -> bool {
        match &self.backend {
            Backend::Hardware(e) => e.supports_live_bitrate(),
            Backend::Software(_) => false,
        }
    }

    pub fn set_bitrate(&mut self, bps: u64) {
        if let Backend::Hardware(e) = &mut self.backend {
            e.set_bitrate(bps);
        }
        self.cfg.bitrate_bps = bps;
    }
}

/// CPU color conversion/scaling for the capture fallback path (BGRA frames,
/// when the GPU has no usable video processor).
pub struct CpuConverter {
    scaler: ScalingContext,
    key: (u32, u32, u32, u32),
    input: VideoFrame,
    output: VideoFrame,
}

unsafe impl Send for CpuConverter {}

impl CpuConverter {
    pub fn new(in_w: u32, in_h: u32, out_w: u32, out_h: u32) -> Result<Self, BoxError> {
        ffmpeg::init()?;
        let scaler = ScalingContext::get(Pixel::BGRA, in_w, in_h, Pixel::NV12, out_w, out_h, ScalingFlags::BILINEAR)?;
        Ok(Self {
            scaler,
            key: (in_w, in_h, out_w, out_h),
            input: VideoFrame::new(Pixel::BGRA, in_w, in_h),
            output: VideoFrame::new(Pixel::NV12, out_w, out_h),
        })
    }

    pub fn matches(&self, in_w: u32, in_h: u32, out_w: u32, out_h: u32) -> bool {
        self.key == (in_w, in_h, out_w, out_h)
    }

    pub fn convert(&mut self, bgra: &[u8], out: &mut Vec<u8>) -> Result<(u32, u32), BoxError> {
        let (in_w, in_h, out_w, out_h) = self.key;
        let row = in_w as usize * 4;
        let stride = self.input.stride(0);
        let dst = self.input.data_mut(0);
        for y in 0..in_h as usize {
            dst[y * stride..y * stride + row].copy_from_slice(&bgra[y * row..(y + 1) * row]);
        }
        self.scaler.run(&self.input, &mut self.output)?;
        let (w, h) = (out_w as usize, out_h as usize);
        out.resize(w * h * 3 / 2, 0);
        let (ys, uvs) = (self.output.stride(0), self.output.stride(1));
        for y in 0..h {
            out[y * w..(y + 1) * w].copy_from_slice(&self.output.data(0)[y * ys..y * ys + w]);
        }
        for y in 0..h / 2 {
            out[w * h + y * w..w * h + (y + 1) * w].copy_from_slice(&self.output.data(1)[y * uvs..y * uvs + w]);
        }
        Ok((out_w, out_h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_image(w: u32, h: u32, phase: u8) -> Nv12Image {
        let mut data = vec![128u8; (w * h * 3 / 2) as usize];
        for (i, px) in data[..(w * h) as usize].iter_mut().enumerate() {
            *px = ((i as u32 % w) as u8).wrapping_add(phase);
        }
        Nv12Image { width: w, height: h, data }
    }

    /// Software path: always available, runs in a normal `cargo test`.
    #[test]
    fn software_encoder_produces_a_keyframe_on_request() {
        let cfg = EncoderConfig { width: 320, height: 240, fps: 30, bitrate_bps: 1_000_000 };
        let mut enc = VideoEncoder::open(cfg, true).expect("openh264 should always open");
        let first = enc.encode(&test_image(320, 240, 0), 0, true).unwrap();
        assert!(first.iter().any(|f| f.keyframe), "first frame should be a keyframe");
        let mut saw_forced_key = false;
        for i in 1..10 {
            let frames = enc.encode(&test_image(320, 240, i as u8), i * 3000, i == 5).unwrap();
            if i == 5 {
                saw_forced_key = frames.iter().any(|f| f.keyframe);
            }
        }
        assert!(saw_forced_key, "forced keyframe should come out as IDR");
    }

    /// Needs a GPU with a hardware H.264 encoder.
    #[test]
    #[ignore]
    fn hardware_encoder_opens_and_honors_keyframe_requests() {
        let cfg = EncoderConfig { width: 1280, height: 720, fps: 60, bitrate_bps: 8_000_000 };
        let mut enc = VideoEncoder::open(cfg, false).unwrap();
        println!("encoder: {}", enc.name());
        assert!(enc.is_hardware());
        let mut keys = Vec::new();
        for i in 0..30 {
            for f in enc.encode(&test_image(1280, 720, i as u8), i * 1500, i == 0 || i == 20).unwrap() {
                keys.push((f.pts, f.keyframe, f.data.len()));
            }
        }
        println!("{keys:?}");
        assert!(keys.iter().any(|(pts, key, _)| *key && *pts == 20 * 1500), "frame 20 should be a forced IDR");
        // Live bitrate change must not break the stream.
        enc.set_bitrate(4_000_000);
        enc.encode(&test_image(1280, 720, 99), 31 * 1500, false).unwrap();
    }
}
