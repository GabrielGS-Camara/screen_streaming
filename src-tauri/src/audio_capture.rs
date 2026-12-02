//! System audio loopback capture via WASAPI (crate `wasapi`) — captures
//! whatever this machine is currently playing (the default output device's
//! own mix), the audio-side equivalent of `capture.rs`'s screen capture.
//! Used when the user enables "Transmitir áudio do sistema".
//!
//! Loopback here means the *whole* system mix (every app's output, cursor
//! sounds included). Windows also supports capturing just one process's
//! audio tree — `wasapi::AudioClient::new_application_loopback_client`,
//! already available in this same crate — which is what a future "exclude
//! just Discord" feature (asked about, confirmed viable, not implemented —
//! see CLAUDE_SESSIONS.md) would build on instead of this whole-system
//! capture.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use wasapi::{DeviceEnumerator, Direction, SampleType, StreamMode, WaveFormat};

pub const SAMPLE_RATE: u32 = 48_000;
pub const CHANNELS: usize = 2;
/// 20ms per chunk — a standard Opus frame size (Opus only accepts 2.5/5/10/
/// 20/40/60ms), and short enough not to add noticeable extra latency next
/// to the video pipeline's own low-latency tuning (see `hw_encoding.rs`).
pub const FRAME_SAMPLES_PER_CHANNEL: usize = 960;
const FRAME_SAMPLES_TOTAL: usize = FRAME_SAMPLES_PER_CHANNEL * CHANNELS;

/// One fixed-size chunk of interleaved i16 PCM — exactly one Opus frame's
/// worth (`FRAME_SAMPLES_PER_CHANNEL` samples per channel).
pub struct CapturedAudio {
    pub samples: Vec<i16>,
    /// Position of this chunk's first sample (per channel) since capture
    /// started — becomes the RTP timestamp, so a chunk dropped because the
    /// encoder was momentarily busy doesn't shift everything after it.
    pub start_sample: u64,
}

/// One playback device that can be captured from — `id` is what
/// [`capture_system_audio_until_stopped`] needs to open it again (via
/// `DeviceEnumerator::get_device`), `name` is what the UI shows in the
/// device picker.
#[derive(Debug, Clone, serde::Serialize)]
pub struct AudioDeviceInfo {
    pub id: String,
    pub name: String,
}

/// Lists every active playback device — what "Transmitir áudio do sistema"
/// captures from is always one of these (or the system default, when the
/// user hasn't picked one explicitly). Cheap enough to call fresh each time
/// the UI needs it rather than caching: this only enumerates, it doesn't
/// open/activate anything.
pub fn list_playback_devices() -> Result<Vec<AudioDeviceInfo>, Box<dyn std::error::Error + Send + Sync>> {
    wasapi::initialize_mta().ok()?;
    let enumerator = DeviceEnumerator::new()?;
    let collection = enumerator.get_device_collection(&Direction::Render)?;
    let count = collection.get_nbr_devices()?;
    let mut devices = Vec::with_capacity(count as usize);
    for i in 0..count {
        let device = collection.get_device_at_index(i)?;
        devices.push(AudioDeviceInfo { id: device.get_id()?, name: device.get_friendlyname()? });
    }
    Ok(devices)
}

/// Captures system audio indefinitely, sending fixed-size PCM chunks
/// through `tx` until `stop` is set or the receiving end goes away. Runs
/// synchronously (blocks the calling thread) — call from a dedicated
/// thread, same convention as `capture::capture_frames_until_stopped`.
///
/// `device_id` selects a specific playback device (an id from
/// [`list_playback_devices`]) to capture from instead of the system's
/// current default — `None` keeps the old "whatever the default output is"
/// behavior.
///
/// `tx` is bounded for the same reason the screen-capture channel is (see
/// `capture.rs`'s `FrameStream`): a consumer (the Opus encoder) that falls
/// behind should skip old audio instead of building a growing backlog —
/// a dropped chunk is a brief click, a backlog is audio that keeps sliding
/// further out of sync and never recovers.
pub fn capture_system_audio_until_stopped(
    device_id: Option<&str>,
    stop: Arc<AtomicBool>,
    tx: std::sync::mpsc::SyncSender<CapturedAudio>,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    wasapi::initialize_mta().ok()?;

    let enumerator = DeviceEnumerator::new()?;
    // The *device* is a playback endpoint (`Direction::Render` — what's
    // actually playing, not a microphone). Loopback mode itself is
    // triggered by the *direction argument passed to `initialize_client`*
    // below being `Direction::Capture` while the device's own direction is
    // `Render` — confirmed by reading the crate's own `initialize_client`
    // source (`api.rs`): it only sets `AUDCLNT_STREAMFLAGS_LOOPBACK` on
    // exactly that (device_direction, requested_direction) combination.
    // Passing `Direction::Render` for both (what a literal reading of the
    // `record.rs` example's comment suggests) compiles fine but throws
    // `AUDCLNT_E_WRONG_ENDPOINT_TYPE` at `Initialize()` — caught by a real
    // capture test on this machine, not just reasoned about.
    let device = match device_id {
        Some(id) => enumerator.get_device(id)?,
        None => enumerator.get_default_device(&Direction::Render)?,
    };
    let mut audio_client = device.get_iaudioclient()?;

    let desired_format =
        WaveFormat::new(16, 16, &SampleType::Int, SAMPLE_RATE as usize, CHANNELS, None);
    let blockalign = desired_format.get_blockalign() as usize;
    let chunk_bytes = FRAME_SAMPLES_PER_CHANNEL * blockalign;

    let (_default_period, min_period) = audio_client.get_device_period()?;
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns: min_period };
    audio_client.initialize_client(&desired_format, &Direction::Capture, &mode)?;

    let h_event = audio_client.set_get_eventhandle()?;
    let capture_client = audio_client.get_audiocaptureclient()?;
    let mut byte_queue: VecDeque<u8> = VecDeque::new();

    audio_client.start_stream()?;

    // WASAPI loopback delivers *nothing* while the system is silent. Left
    // alone, that makes the audio timeline stop and restart, so the viewer
    // drifts out of sync with the video after every pause. Fill those gaps
    // with silence so the stream always advances at exactly real time.
    let started = std::time::Instant::now();
    let mut emitted_samples: u64 = 0;
    let send = |samples: Vec<i16>, emitted: &mut u64| -> bool {
        let start_sample = *emitted;
        *emitted += FRAME_SAMPLES_PER_CHANNEL as u64;
        !matches!(
            tx.try_send(CapturedAudio { samples, start_sample }),
            Err(std::sync::mpsc::TrySendError::Disconnected(_))
        )
    };

    while !stop.load(Ordering::Relaxed) {
        capture_client.read_from_device_to_deque(&mut byte_queue)?;

        while byte_queue.len() >= chunk_bytes {
            let samples: Vec<i16> = byte_queue
                .drain(..chunk_bytes)
                .collect::<Vec<u8>>()
                .chunks_exact(2)
                .map(|b| i16::from_le_bytes([b[0], b[1]]))
                .collect();
            debug_assert_eq!(samples.len(), FRAME_SAMPLES_TOTAL);
            if !send(samples, &mut emitted_samples) {
                let _ = audio_client.stop_stream();
                return Ok(());
            }
        }

        let expected = (started.elapsed().as_secs_f64() * SAMPLE_RATE as f64) as u64;
        // More than three frames behind real time: the device is idle.
        while expected > emitted_samples + 3 * FRAME_SAMPLES_PER_CHANNEL as u64 {
            if !send(vec![0; FRAME_SAMPLES_TOTAL], &mut emitted_samples) {
                let _ = audio_client.stop_stream();
                return Ok(());
            }
        }

        // Short timeout so silence gaps are filled promptly; a real device
        // period is 3-10 ms, so this only matters while nothing plays.
        let _ = h_event.wait_for_event(20);
    }

    let _ = audio_client.stop_stream();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Not run in CI (no real audio device) — run manually with
    /// `cargo test -- --ignored --nocapture` on a real machine, **with
    /// something actually playing audio at the time** (a video, music,
    /// even a beep). Found the hard way, not assumed: unlike screen
    /// capture (which still ticks over on a static desktop), WASAPI
    /// loopback only delivers packets while the audio engine has an
    /// active render stream — on a genuinely idle/silent system this test
    /// captures zero chunks and fails, which isn't a bug in the capture
    /// code, just WASAPI's own idle behavior.
    #[test]
    #[ignore]
    fn captures_real_system_audio_chunks() {
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let stop_for_thread = stop.clone();
        let capture_thread =
            std::thread::spawn(move || capture_system_audio_until_stopped(None, stop_for_thread, tx));

        let mut chunks = 0;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while std::time::Instant::now() < deadline {
            if let Ok(chunk) = rx.recv_timeout(std::time::Duration::from_millis(200)) {
                assert_eq!(chunk.samples.len(), FRAME_SAMPLES_TOTAL);
                chunks += 1;
            }
        }

        stop.store(true, Ordering::Relaxed);
        drop(rx);
        capture_thread
            .join()
            .expect("capture thread panicked")
            .expect("capture failed");

        println!("captured {chunks} chunk(s) of {FRAME_SAMPLES_PER_CHANNEL} samples/channel in ~2s");
        assert!(chunks > 0, "expected at least one real audio chunk from WASAPI loopback");
    }
}
