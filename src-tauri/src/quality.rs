//! What the broadcaster chose to send, and the derived numbers (output
//! size, default bitrate) the pipeline needs.

use crate::capture::CaptureSource;

/// `fps` value meaning "no ceiling": every frame Windows delivers (up to
/// the monitor's refresh rate) is encoded.
pub const UNLIMITED_FPS: u32 = 0;

/// The quality a broadcast uses unless the broadcaster picks another one in
/// "Transmissão" (360p/480p/720p/1080p, 15/30/60/120 fps): 1080p at 60 fps,
/// at least what Discord's best "60 fps" stream offers. The bitrate is
/// always automatic: derived from the choice (see [`auto_bitrate_bps`]) and
/// lowered per viewer when their network can't keep up (`RateController`
/// in broadcast.rs). Smaller sources are never upscaled.
pub const DEFAULT_HEIGHT: u32 = 1080;
pub const DEFAULT_FPS: u32 = 60;

fn default_height() -> u32 {
    DEFAULT_HEIGHT
}
fn default_fps() -> u32 {
    DEFAULT_FPS
}
fn yes() -> bool {
    true
}

/// Everything the "Transmitir" screen sends when starting or applying:
/// source, resolution, fps and sound. Missing fields keep the defaults
/// above.
#[derive(Debug, Clone, PartialEq, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamSettings {
    pub source: CaptureSource,
    /// Output height ceiling. Never upscales.
    #[serde(default = "default_height")]
    pub resolution_height: u32,
    /// Frame rate ceiling, or [`UNLIMITED_FPS`].
    #[serde(default = "default_fps")]
    pub fps: u32,
    /// Target video bitrate in kbit/s, or `None` for "automático" (derived
    /// from resolution and fps, see [`auto_bitrate_bps`]). Either way it's
    /// a *ceiling*: the sender lowers it on its own when a viewer's network
    /// can't keep up.
    #[serde(default)]
    pub bitrate_kbps: Option<u32>,
    pub audio: bool,
    #[serde(default)]
    pub audio_device_id: Option<String>,
    /// Raises the capture/encode threads' CPU priority, so a heavy game
    /// can't starve the stream. Always on.
    #[serde(default = "yes")]
    pub boost_performance: bool,
}

impl StreamSettings {
    pub fn nominal_fps(&self) -> u32 {
        nominal_fps(self.fps)
    }

    /// Bitrate ceiling for an output of `width x height`.
    pub fn bitrate_ceiling_bps(&self, width: u32, height: u32) -> u64 {
        match self.bitrate_kbps {
            Some(kbps) if kbps > 0 => kbps as u64 * 1000,
            _ => auto_bitrate_bps(width, height, self.nominal_fps()),
        }
    }
}

/// A concrete frame rate for the encoder's rate control, even when the
/// user picked "Ilimitado".
pub fn nominal_fps(fps: u32) -> u32 {
    if fps == UNLIMITED_FPS { 120 } else { fps.clamp(1, 240) }
}

/// Scales `(source_width, source_height)` down to fit `max_height`, keeping
/// the aspect ratio, never scaling up. Both sides are rounded to even
/// numbers (NV12/H.264 need even dimensions).
pub fn target_dimensions(source_width: u32, source_height: u32, max_height: u32) -> (u32, u32) {
    if source_width == 0 || source_height == 0 {
        return (2, 2);
    }
    let height = max_height.min(source_height).max(2);
    let width = ((source_width as u64 * height as u64) / source_height as u64).max(2) as u32;
    (width & !1, height & !1)
}

/// A good-looking H.264 bitrate for live game/video content. Based on
/// bits-per-pixel (what streaming services and game-streaming tools use),
/// slightly higher at lower frame rates (each frame must look good on its
/// own) and slightly lower per pixel at very high resolutions (where
/// compression is more efficient).
///
/// Examples: 720p60 ≈ 8 Mbps, 1080p30 ≈ 12 Mbps, 1080p60 ≈ 19 Mbps,
/// 1440p60 ≈ 27 Mbps, 2160p60 ≈ 51 Mbps.
///
/// (The old table went up to 24 Mbps at 1080p and 100 Mbps at 4K
/// regardless of fps — those numbers were raised repeatedly to fight a
/// pixelation that actually came from the viewer re-encoding every frame
/// to JPEG, and on Wi-Fi they caused packet loss and freezes instead.)
pub fn auto_bitrate_bps(width: u32, height: u32, fps: u32) -> u64 {
    let pixels = width as f64 * height as f64;
    let fps = fps.max(1) as f64;
    let mut bpp = if fps >= 50.0 { 0.15 } else { 0.20 };
    if pixels > 2_100_000.0 {
        bpp *= 0.8;
    }
    if pixels > 4_000_000.0 {
        bpp *= 0.85;
    }
    let bps = pixels * fps.min(144.0) * bpp;
    (bps as u64).clamp(2_000_000, 80_000_000)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscales_keeping_aspect_ratio_and_evenness() {
        assert_eq!(target_dimensions(1920, 1080, 480), (852, 480));
        assert_eq!(target_dimensions(1920, 1080, 720), (1280, 720));
    }

    #[test]
    fn never_scales_up_past_the_source() {
        assert_eq!(target_dimensions(640, 480, 1080), (640, 480));
        assert_eq!(target_dimensions(1001, 701, 1080), (1000, 700));
    }

    #[test]
    fn takes_the_quality_the_broadcaster_picked() {
        let s: StreamSettings = serde_json::from_value(serde_json::json!({
            "source": {"type": "window", "hwnd": 42},
            "resolutionHeight": 720,
            "fps": 120,
            "audio": false,
        }))
        .unwrap();
        assert_eq!((s.resolution_height, s.fps, s.nominal_fps()), (720, 120, 120));
    }

    #[test]
    fn defaults_to_1080p60_when_not_picked() {
        let s: StreamSettings = serde_json::from_value(serde_json::json!({
            "source": {"type": "monitor", "index": 0},
            "audio": true,
        }))
        .unwrap();
        assert_eq!((s.resolution_height, s.fps, s.bitrate_kbps, s.boost_performance), (1080, 60, None, true));
    }

    #[test]
    fn auto_bitrate_is_in_a_sane_range() {
        let b = auto_bitrate_bps(1920, 1080, 60);
        assert!((15_000_000..25_000_000).contains(&b), "{b}");
        let b4k = auto_bitrate_bps(3840, 2160, 60);
        assert!((40_000_000..=80_000_000).contains(&b4k), "{b4k}");
        assert!(auto_bitrate_bps(1920, 1080, 30) < b);
    }
}
