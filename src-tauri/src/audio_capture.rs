//! Sound capture via WASAPI (crate `wasapi`), the audio-side equivalent of
//! `capture.rs`'s screen capture. Two modes ([`AudioTarget`]):
//!
//! - **Whole computer** ("Tela inteira"): loopback of a playback device's
//!   mix — everything that plays, from every program.
//! - **One program** ("Uma janela"): Windows' per-process loopback, which
//!   captures only what the chosen window's process (and its child
//!   processes, e.g. a browser's audio process) plays. Discord, music in
//!   another app, notification sounds… stay out. Needs Windows 10 version
//!   2004 or newer; on older systems the broadcast goes on without sound
//!   rather than leaking the whole computer's audio.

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
/// [`AudioTarget::Device`] needs to open it again (via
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

/// Where the sound comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AudioTarget {
    /// Everything a playback device plays; `None` = the Windows default.
    Device(Option<String>),
    /// Only what this process (and its child processes) plays.
    Process(u32),
}

/// Captures sound indefinitely, sending fixed-size PCM chunks through `tx`
/// until `stop` is set or the receiving end goes away. Runs synchronously
/// (blocks the calling thread) — call from a dedicated thread.
///
/// `ready` is called once, as soon as the capture is open (or failed to
/// open), so the caller can report "no sound" right away instead of only
/// in a log.
///
/// `tx` is bounded: a consumer (the Opus encoder) that falls behind should
/// skip old audio instead of building a growing backlog — a dropped chunk
/// is a brief click, a backlog is audio that keeps sliding out of sync.
pub fn capture_audio_until_stopped(
    target: &AudioTarget,
    stop: Arc<AtomicBool>,
    tx: std::sync::mpsc::SyncSender<CapturedAudio>,
    ready: impl FnOnce(Result<(), String>),
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let opened = open(target);
    let (audio_client, capture_client, h_event, chunk_bytes) = match opened {
        Ok(parts) => {
            ready(Ok(()));
            parts
        }
        Err(e) => {
            let message = match target {
                AudioTarget::Process(_) => format!(
                    "o Windows não deixou capturar o som só desta janela (precisa do Windows 10 versão 2004 ou mais novo): {e}"
                ),
                AudioTarget::Device(_) => e.to_string(),
            };
            ready(Err(message.clone()));
            return Err(message.into());
        }
    };
    let mut byte_queue: VecDeque<u8> = VecDeque::new();

    audio_client.start_stream()?;

    // WASAPI loopback delivers *nothing* while nothing plays. Left alone,
    // that makes the audio timeline stop and restart, so the viewer drifts
    // out of sync with the video after every pause. Fill those gaps with
    // silence so the stream always advances at exactly real time.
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
        // More than three frames behind real time: nothing is playing.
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

type Opened = (wasapi::AudioClient, wasapi::AudioCaptureClient, wasapi::Handle, usize);

/// Opens the loopback stream for `target`, in 48 kHz stereo 16-bit (Windows
/// converts from whatever the source plays).
fn open(target: &AudioTarget) -> Result<Opened, Box<dyn std::error::Error + Send + Sync>> {
    wasapi::initialize_mta().ok()?;

    let desired_format =
        WaveFormat::new(16, 16, &SampleType::Int, SAMPLE_RATE as usize, CHANNELS, None);
    let blockalign = desired_format.get_blockalign() as usize;
    let chunk_bytes = FRAME_SAMPLES_PER_CHANNEL * blockalign;

    let mut audio_client = match target {
        AudioTarget::Device(device_id) => {
            // The *device* is a playback endpoint (`Direction::Render`).
            // Loopback is triggered by passing `Direction::Capture` to
            // `initialize_client` below while the device itself is
            // `Render` — the crate only sets AUDCLNT_STREAMFLAGS_LOOPBACK on
            // exactly that combination (render+render fails with
            // AUDCLNT_E_WRONG_ENDPOINT_TYPE; caught by a real test).
            let enumerator = DeviceEnumerator::new()?;
            let device = match device_id {
                Some(id) => enumerator.get_device(id)?,
                None => enumerator.get_default_device(&Direction::Render)?,
            };
            device.get_iaudioclient()?
        }
        // `true`: include child processes — browsers and many games play
        // their sound from a helper process.
        AudioTarget::Process(pid) => wasapi::AudioClient::new_application_loopback_client(*pid, true)?,
    };

    // A process-loopback client has no device period to ask for; 0 lets
    // Windows pick its default buffer.
    let buffer_duration_hns = match target {
        AudioTarget::Device(_) => audio_client.get_device_period()?.1,
        AudioTarget::Process(_) => 0,
    };
    let mode = StreamMode::EventsShared { autoconvert: true, buffer_duration_hns };
    audio_client.initialize_client(&desired_format, &Direction::Capture, &mode)?;

    let h_event = audio_client.set_get_eventhandle()?;
    let capture_client = audio_client.get_audiocaptureclient()?;
    Ok((audio_client, capture_client, h_event, chunk_bytes))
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
            std::thread::spawn(move || capture_audio_until_stopped(&AudioTarget::Device(None), stop_for_thread, tx, |_| {}));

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

    /// Opens the per-window sound capture for the first open window (reads
    /// only, plays nothing — safe on one PC) and checks the stream runs:
    /// `cargo test -- --ignored --nocapture opens_one_windows_sound`.
    #[test]
    #[ignore]
    fn opens_one_windows_sound() {
        let window = crate::capture::list_capturable_windows().unwrap().into_iter().next().expect("an open window");
        let pid = crate::capture::window_audio_process(window.hwnd).expect("window process");
        let stop = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::sync_channel(64);
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let stop_for_thread = stop.clone();
        let thread = std::thread::spawn(move || {
            capture_audio_until_stopped(&AudioTarget::Process(pid), stop_for_thread, tx, move |r| {
                let _ = ready_tx.send(r);
            })
        });
        let ready = ready_rx.recv_timeout(std::time::Duration::from_secs(5)).expect("ready reported");
        println!("{} ({}, pid {pid}): {ready:?}", window.title, window.process_name);
        assert!(ready.is_ok());
        let mut chunks = 0;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while std::time::Instant::now() < deadline {
            if rx.recv_timeout(std::time::Duration::from_millis(100)).is_ok() {
                chunks += 1;
            }
        }
        stop.store(true, Ordering::Relaxed);
        drop(rx);
        thread.join().unwrap().unwrap();
        println!("{chunks} chunk(s) in ~1s");
        assert!(chunks >= 40, "the stream should advance in real time (silence included)");
    }
}
