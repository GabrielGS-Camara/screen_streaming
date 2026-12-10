//! A running broadcast: one capture/encode pipeline shared by every viewer,
//! one WebRTC connection per viewer, and the feedback loop between them.
//!
//! ```text
//!  capture ─► encode ─► RTP payloads ─┬─► viewer 1 (own seq numbers, pacing)
//!  (pipeline.rs, one per broadcast)   ├─► viewer 2
//!                                     └─► ...
//!        ▲                                   │
//!        └──── keyframe requests, bitrate ◄──┘  (RTCP: PLI/FIR, RR, REMB)
//! ```
//!
//! Compared to the old design (session.rs):
//! - Every viewer is handled the same way; the old "first viewer" special
//!   case (whose failed handshake failed the whole broadcast) is gone.
//! - Capture/encode only runs while someone is watching (stops ~10 s after
//!   the last viewer leaves, restarts when someone joins).
//! - Viewers' RTCP feedback is actually used: PLI/FIR -> instant keyframe,
//!   packet loss / REMB -> lower bitrate, recovery -> back up.
//! - RTP packets are paced (big keyframes are not dumped on the network in
//!   one burst, which on Wi-Fi caused loss exactly when it hurts most).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ::rtc::peer_connection::configuration::media_engine::{MIME_TYPE_H264, MIME_TYPE_OPUS};
use ::rtc::rtcp;
use ::rtc::rtcp::compound_packet::CompoundPacket;
use ::rtc::rtcp::payload_feedbacks::full_intra_request::FullIntraRequest;
use ::rtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use ::rtc::rtcp::payload_feedbacks::receiver_estimated_maximum_bitrate::ReceiverEstimatedMaximumBitrate;
use ::rtc::rtcp::receiver_report::ReceiverReport;
use ::rtc::rtp;
use ::rtc::rtp_transceiver::rtp_sender::{RTCRtpCodingParameters, RTCRtpEncodingParameters, RtpCodecKind};
use serde::{Deserialize, Serialize};
use tokio::sync::{broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use webrtc::media_stream::track_local::static_rtp::TrackLocalStaticRTP;
use webrtc::media_stream::track_local::{TrackLocal, TrackLocalEvent};
use webrtc::media_stream::MediaStreamTrack;
use webrtc::peer_connection::{
    PeerConnection, RTCIceCandidateInit, RTCPeerConnectionState, RTCSdpType, RTCSessionDescription,
};

use crate::audio_capture::AudioTarget;
use crate::capture::{self, CaptureSource};
use crate::net;
use crate::pipeline::{
    self, AudioPacketOut, AudioPipeline, MediaClock, PipelineStats, StatsSnapshot, VideoControl, VideoFrameOut,
    VideoPipeline,
};
use crate::quality::StreamSettings;
use crate::rtc::{self as peer, PeerEvent};
use crate::relay::{self, ClientMessage, SignalingEvent};

type BoxError = Box<dyn std::error::Error + Send + Sync>;
type GuestId = u32;

/// How long capture/encode keeps running after the last viewer leaves
/// (someone reconnecting right away doesn't wait for an encoder restart).
const IDLE_STOP_AFTER: Duration = Duration::from_secs(10);
/// How often the shared window is checked for being minimized.
const PAUSE_CHECK_EVERY: Duration = Duration::from_millis(300);
/// How long a viewer has to complete the WebRTC handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(30);
/// A viewer whose connection stays "disconnected" this long is dropped.
const DISCONNECTED_GRACE: Duration = Duration::from_secs(12);
/// RTP packets sent back-to-back before yielding ~1 ms (pacing). 24
/// packets of 1200 bytes per ms is ~230 Mbit/s — never a bottleneck, but
/// enough to stop a 300 KB keyframe from hitting the network as one burst.
const PACING_BURST: usize = 24;
/// Frames buffered per viewer before it counts as lagging. At 120 fps
/// that's ~1 s; a viewer that falls further behind skips to the next
/// keyframe instead of accumulating delay (the old app's freezes came from
/// exactly that kind of unbounded backlog).
const VIDEO_CHANNEL_FRAMES: usize = 120;
const AUDIO_CHANNEL_PACKETS: usize = 100;

/// One message relayed through the pairing servers (see relay.rs): WebRTC
/// signaling, in the exact JSON shape browsers produce
/// (`{kind:"sdp", type:"answer", sdp}` /
/// `{kind:"ice_candidate", candidate, sdpMid, sdpMLineIndex, ...}`), and the
/// broadcast's small session messages (pause, viewer list, photos), which
/// src/js/player.js reads.
///
/// SDP is rebuilt with `RTCSessionDescription::offer/answer` (never
/// deserialized whole): that type's internal parsed cache is skipped by
/// serde, and `set_remote_description` with an unparsed one hangs.
#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum RelayPayload {
    Sdp {
        #[serde(rename = "type")]
        sdp_type: RTCSdpType,
        sdp: String,
    },
    IceCandidate(RTCIceCandidateInit),
    /// Broadcaster → viewer: the shared window was minimized (`paused`) or
    /// opened again. `seq` grows with every change, so a repeat that took a
    /// slower broker can't undo a newer state.
    State { paused: bool, seq: u64 },
    /// Broadcaster → viewer: who is watching ("Espectadores:"); `you` is
    /// the receiving viewer. Photos travel separately ([`Self::Photo`]), once
    /// per viewer, so this list stays tiny and can be repeated.
    Viewers { you: GuestId, viewers: Vec<ViewerEntry> },
    /// Broadcaster → viewer: one viewer's profile photo.
    Photo { id: GuestId, photo: String },
    /// Viewer → broadcaster: a photo from the list never arrived.
    NeedPhoto { id: GuestId },
}

#[derive(Clone, Serialize, Deserialize)]
struct ViewerEntry {
    id: GuestId,
    name: String,
    #[serde(rename = "hasPhoto")]
    has_photo: bool,
}

/// What the broadcaster's screen hears about.
#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum BroadcastEvent {
    /// `photo`: their profile photo (a JPEG `data:` URL), if they set one.
    ViewerJoined { id: GuestId, name: String, photo: Option<String> },
    ViewerLeft { id: GuestId, name: String },
    InternetAccess(net::InternetAccess),
    Stats(BroadcastStats),
    /// Something the broadcaster should know but that doesn't end the
    /// broadcast (window closed, encoder trouble).
    Warning { message: String },
    /// The shared window was minimized (viewers see "Transmissão pausada")
    /// or opened again.
    SourcePaused { paused: bool },
    Ended { reason: String },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ViewerStats {
    pub id: GuestId,
    pub name: String,
    pub connected: bool,
    pub loss_percent: f32,
    pub send_kbps: u64,
    /// The bitrate this viewer's connection can take, if limited.
    pub limit_kbps: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastStats {
    /// `None` while nobody is watching (capture/encode paused).
    pub pipeline: Option<StatsSnapshot>,
    pub viewers: Vec<ViewerStats>,
}

/// Where the sound comes from, or `None` without sound: a window's own
/// sound when sharing one window (other programs stay out), else the whole
/// computer's (the chosen playback device).
fn audio_target(settings: &StreamSettings) -> Option<AudioTarget> {
    if !settings.audio {
        return None;
    }
    match &settings.source {
        CaptureSource::Window { hwnd } => capture::window_audio_process(*hwnd).map(AudioTarget::Process),
        CaptureSource::Monitor { .. } => Some(AudioTarget::Device(settings.audio_device_id.clone())),
    }
}

pub type EventSink = Arc<dyn Fn(BroadcastEvent) + Send + Sync>;

/// Shown to the broadcaster right after starting.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BroadcastInfo {
    /// The 8-character code viewers type in "Assistir" — all they need, from
    /// any network (see relay.rs).
    pub code: String,
}

enum Command {
    Apply(StreamSettings),
    Stop(oneshot::Sender<()>),
}

/// Handle to a running broadcast. Dropping it without [`Broadcast::stop`]
/// also ends it (the controller notices the closed command channel).
pub struct Broadcast {
    commands: mpsc::UnboundedSender<Command>,
    pub info: BroadcastInfo,
}

impl Broadcast {
    pub async fn start(
        settings: StreamSettings,
        name: String,
        photo: Option<String>,
        max_viewers: Option<u32>,
        events: EventSink,
    ) -> Result<Self, BoxError> {
        let (code, signaling_tx, signaling_rx) = relay::host(max_viewers, display_name(&name), photo).await?;
        let info = BroadcastInfo { code };

        let (commands, commands_rx) = mpsc::unbounded_channel();
        let controller = Controller::new(settings, signaling_tx, events.clone());
        tokio::spawn(controller.run(signaling_rx, commands_rx));
        Ok(Self { commands, info })
    }

    /// New settings ("Aplicar alterações"). Viewers stay connected; only
    /// the pipeline parts that actually changed are restarted.
    pub fn apply(&self, settings: StreamSettings) {
        let _ = self.commands.send(Command::Apply(settings));
    }

    /// True once the broadcast has ended by itself or been stopped.
    pub fn is_finished(&self) -> bool {
        self.commands.is_closed()
    }

    pub async fn stop(self) {
        let (ack, done) = oneshot::channel();
        if self.commands.send(Command::Stop(ack)).is_ok() {
            let _ = tokio::time::timeout(Duration::from_secs(10), done).await;
        }
    }
}

fn display_name(name: &str) -> String {
    let name = name.trim();
    if name.is_empty() {
        std::env::var("COMPUTERNAME").unwrap_or_else(|_| "Transmissão".into())
    } else {
        name.chars().take(40).collect()
    }
}

/// Raises the Windows timer resolution to 1 ms while broadcasting, so the
/// pacing sleeps and the capture frame pacing are accurate (the default
/// 15.6 ms tick makes a "1 ms" sleep take up to 16 ms).
struct TimerResolution;

impl TimerResolution {
    fn raise() -> Self {
        unsafe {
            windows::Win32::Media::timeBeginPeriod(1);
        }
        Self
    }
}

impl Drop for TimerResolution {
    fn drop(&mut self) {
        unsafe {
            windows::Win32::Media::timeEndPeriod(1);
        }
    }
}

/// Shared between a viewer's tasks and the controller (stats, bitrate).
#[derive(Default)]
struct ViewerShared {
    connected: AtomicBool,
    sent_bytes: AtomicU64,
    send_rate_bps: AtomicU64,
    loss_permille: AtomicU32,
    /// Bitrate this viewer's connection can take; `u64::MAX` = no limit seen.
    limit_bps: AtomicU64,
}

struct Viewer {
    name: String,
    photo: Option<String>,
    inbox: mpsc::UnboundedSender<serde_json::Value>,
    shared: Arc<ViewerShared>,
    media_slot: Option<u16>,
    task: JoinHandle<()>,
}

/// Everything viewers need from the pipelines.
#[derive(Clone)]
struct MediaHub {
    video: broadcast::Sender<Arc<VideoFrameOut>>,
    audio: broadcast::Sender<Arc<AudioPacketOut>>,
    control: Arc<VideoControl>,
}

struct Controller {
    settings: StreamSettings,
    signaling: mpsc::UnboundedSender<ClientMessage>,
    events: EventSink,
    hub: MediaHub,
    clock: MediaClock,
    stats: Arc<PipelineStats>,
    video: Option<VideoPipeline>,
    audio: Option<AudioPipeline>,
    viewers: HashMap<GuestId, Viewer>,
    ended_tx: mpsc::UnboundedSender<GuestId>,
    ended_rx: mpsc::UnboundedReceiver<GuestId>,
    idle_since: Option<Instant>,
    warned_source_closed: bool,
    warned_error: Option<String>,
    /// The shared window is minimized right now.
    paused: bool,
    /// Bumped on every pause/resume (see `RelayPayload::State`).
    state_seq: u64,
    state_changed_at: Instant,
    ticks: u64,
    /// When each (requester, photo owner) photo was last re-sent on request.
    photo_resends: HashMap<(GuestId, GuestId), Instant>,
}

impl Controller {
    fn new(settings: StreamSettings, signaling: mpsc::UnboundedSender<ClientMessage>, events: EventSink) -> Self {
        let (ended_tx, ended_rx) = mpsc::unbounded_channel();
        let hub = MediaHub {
            video: broadcast::channel(VIDEO_CHANNEL_FRAMES).0,
            audio: broadcast::channel(AUDIO_CHANNEL_PACKETS).0,
            control: VideoControl::new(),
        };
        let mut settings = settings;
        settings.audio_device_id = settings.audio_device_id.filter(|d| !d.is_empty());
        Self {
            settings,
            signaling,
            events,
            hub,
            clock: MediaClock::new(),
            stats: Arc::default(),
            video: None,
            audio: None,
            viewers: HashMap::new(),
            ended_tx,
            ended_rx,
            idle_since: None,
            warned_source_closed: false,
            warned_error: None,
            paused: false,
            state_seq: 0,
            state_changed_at: Instant::now(),
            ticks: 0,
            photo_resends: HashMap::new(),
        }
    }

    fn emit(&self, event: BroadcastEvent) {
        (self.events)(event);
    }

    async fn run(
        mut self,
        mut signaling_rx: mpsc::UnboundedReceiver<SignalingEvent>,
        mut commands: mpsc::UnboundedReceiver<Command>,
    ) {
        let _timer = TimerResolution::raise();

        // Router port opening runs in the background (takes a few seconds
        // and may simply not be available).
        let (mappings_tx, mut mappings_rx) = oneshot::channel();
        let events = self.events.clone();
        let upnp = tokio::spawn(async move {
            let (access, mappings) = net::open_router_ports().await;
            events(BroadcastEvent::InternetAccess(access));
            let _ = mappings_tx.send(mappings);
        });

        let mut tick = tokio::time::interval(Duration::from_secs(1));
        let mut last_tick = Instant::now();
        // Minimizing the shared window should pause the viewers' picture
        // right away, not up to a second later.
        let mut pause_check = tokio::time::interval(PAUSE_CHECK_EVERY);
        pause_check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut stop_ack = None;
        let end_reason;

        loop {
            tokio::select! {
                cmd = commands.recv() => match cmd {
                    Some(Command::Apply(settings)) => self.apply(settings).await,
                    Some(Command::Stop(ack)) => {
                        stop_ack = Some(ack);
                        end_reason = "Transmissão encerrada.".to_owned();
                        break;
                    }
                    None => {
                        end_reason = "Transmissão encerrada.".to_owned();
                        break;
                    }
                },
                event = signaling_rx.recv() => match event {
                    Some(SignalingEvent::Paired { guest_id: id, name, photo }) => self.add_viewer(id, name, photo).await,
                    Some(SignalingEvent::Relay { guest_id: id, payload }) if payload["kind"] == "need_photo" => {
                        if let Ok(RelayPayload::NeedPhoto { id: owner }) = serde_json::from_value(payload) {
                            self.resend_photo(id, owner);
                        }
                    }
                    Some(SignalingEvent::Relay { guest_id: id, payload }) => {
                        if let Some(viewer) = self.viewers.get(&id) {
                            let _ = viewer.inbox.send(payload);
                        }
                    }
                    Some(SignalingEvent::PeerLeft { guest_id: id }) => self.remove_viewer(id),
                    None => {
                        end_reason = "A conexão de pareamento foi encerrada.".to_owned();
                        break;
                    }
                },
                Some(id) = self.ended_rx.recv() => self.remove_viewer(id),
                _ = tick.tick() => {
                    let elapsed = last_tick.elapsed();
                    last_tick = Instant::now();
                    self.on_tick(elapsed).await;
                }
                _ = pause_check.tick() => self.check_paused().await,
            }
        }

        let _ = self.signaling.send(ClientMessage::Leave);
        let ids: Vec<GuestId> = self.viewers.keys().copied().collect();
        for id in ids {
            self.remove_viewer(id);
        }
        self.stop_pipelines().await;
        upnp.abort();
        if let Ok(mappings) = mappings_rx.try_recv() {
            mappings.remove().await;
        }
        // Closing the command channel first marks the handle as finished
        // (see `Broadcast::is_finished`) before anyone hears about it.
        drop(commands);
        self.emit(BroadcastEvent::Ended { reason: end_reason });
        if let Some(ack) = stop_ack {
            let _ = ack.send(());
        }
    }

    fn free_media_slot(&self) -> Option<u16> {
        (0..net::MEDIA_PORT_COUNT).find(|slot| !self.viewers.values().any(|v| v.media_slot == Some(*slot)))
    }

    async fn add_viewer(&mut self, id: GuestId, name: Option<String>, photo: Option<String>) {
        let name = name.unwrap_or_else(|| format!("Espectador {}", id + 1));
        if let Err(e) = self.ensure_pipelines().await {
            self.emit(BroadcastEvent::Warning { message: format!("Não foi possível iniciar a captura: {e}") });
        }
        let (inbox, inbox_rx) = mpsc::unbounded_channel();
        let shared = Arc::new(ViewerShared { limit_bps: AtomicU64::new(u64::MAX), ..Default::default() });
        let media_slot = self.free_media_slot();
        let port = media_slot.map(|s| net::MEDIA_PORT_BASE + s).unwrap_or(0);
        let task = tokio::spawn(run_viewer(
            id,
            port,
            self.hub.clone(),
            self.signaling.clone(),
            inbox_rx,
            shared.clone(),
            self.ended_tx.clone(),
        ));
        self.viewers.insert(id, Viewer { name: name.clone(), photo: photo.clone(), inbox, shared, media_slot, task });
        if self.paused {
            // Joined while the window is minimized: show the pause at once.
            self.send_state(Some(id));
        }
        // "Espectadores:" — the newcomer gets everyone's photo, everyone
        // else gets the newcomer's, then all get the new list.
        for (other, viewer) in &self.viewers {
            if *other == id {
                continue;
            }
            if let Some(p) = &viewer.photo {
                send_relay(&self.signaling, id, &RelayPayload::Photo { id: *other, photo: p.clone() });
            }
            if let Some(p) = &photo {
                send_relay(&self.signaling, *other, &RelayPayload::Photo { id, photo: p.clone() });
            }
        }
        self.send_viewer_list();
        self.idle_since = None;
        self.emit(BroadcastEvent::ViewerJoined { id, name, photo });
    }

    fn remove_viewer(&mut self, id: GuestId) {
        if let Some(viewer) = self.viewers.remove(&id) {
            // Dropping the inbox makes the viewer task close its connection;
            // abort is the backstop if it's stuck mid-handshake.
            drop(viewer.inbox);
            let task = viewer.task;
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(3)).await;
                task.abort();
            });
            self.emit(BroadcastEvent::ViewerLeft { id, name: viewer.name });
            self.photo_resends.retain(|(to, owner), _| *to != id && *owner != id);
            self.send_viewer_list();
            if self.viewers.is_empty() {
                self.idle_since = Some(Instant::now());
            }
        }
    }

    async fn ensure_pipelines(&mut self) -> Result<(), String> {
        // A minimized window has nothing to capture (and Windows may refuse
        // to start on it): wait until it's opened (see `check_paused`).
        if self.video.is_none() && !capture::source_is_minimized(&self.settings.source) {
            let (settings, clock, control, stats, out) = (
                self.settings.clone(),
                self.clock,
                self.hub.control.clone(),
                self.stats.clone(),
                self.hub.video.clone(),
            );
            let video = tokio::task::spawn_blocking(move || {
                pipeline::start_video(&settings, clock, control, stats, out).map_err(|e| e.to_string())
            })
            .await
            .map_err(|e| e.to_string())??;
            self.video = Some(video);
            self.warned_source_closed = false;
        }
        if let (Some(target), None) = (audio_target(&self.settings), &self.audio) {
            let (clock, out) = (self.clock, self.hub.audio.clone());
            let started = tokio::task::spawn_blocking(move || pipeline::start_audio(target, clock, out).map_err(|e| e.to_string()))
                .await
                .map_err(|e| e.to_string())
                .and_then(|r| r);
            match started {
                Ok(audio) => self.audio = Some(audio),
                Err(e) => self.emit(BroadcastEvent::Warning { message: format!("Transmitindo sem som: {e}") }),
            }
        }
        Ok(())
    }

    async fn stop_pipelines(&mut self) {
        let video = self.video.take();
        let audio = self.audio.take();
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(v) = video {
                v.stop();
            }
            if let Some(a) = audio {
                a.stop();
            }
        })
        .await;
    }

    async fn apply(&mut self, settings: StreamSettings) {
        let mut settings = settings;
        settings.audio_device_id = settings.audio_device_id.filter(|d| !d.is_empty());
        let old = std::mem::replace(&mut self.settings, settings.clone());
        let video_changed = old.source != settings.source
            || old.resolution_height != settings.resolution_height
            || old.fps != settings.fps
            || old.bitrate_kbps != settings.bitrate_kbps
            || old.boost_performance != settings.boost_performance;
        let audio_changed = audio_target(&old) != audio_target(&settings);

        if video_changed {
            if let Some(video) = self.video.take() {
                let _ = tokio::task::spawn_blocking(move || video.stop()).await;
            }
        }
        if audio_changed {
            if let Some(audio) = self.audio.take() {
                let _ = tokio::task::spawn_blocking(move || audio.stop()).await;
            }
        }
        if !self.viewers.is_empty() {
            if let Err(e) = self.ensure_pipelines().await {
                self.emit(BroadcastEvent::Warning { message: format!("Não foi possível aplicar: {e}") });
            }
        }
    }

    /// Pauses/resumes the broadcast as the shared window is minimized and
    /// opened again.
    async fn check_paused(&mut self) {
        let paused = capture::source_is_minimized(&self.settings.source);
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        self.state_seq += 1;
        self.state_changed_at = Instant::now();
        self.hub.control.source_paused.store(paused, Ordering::Relaxed);
        if !paused {
            // Fresh picture for everyone the moment it's back.
            self.hub.control.force_keyframe();
        }
        self.send_state(None);
        self.emit(BroadcastEvent::SourcePaused { paused });
        // Capture doesn't start on a minimized window (see
        // `ensure_pipelines`): start it now that there's something to show.
        if !paused && !self.viewers.is_empty() && self.video.is_none() {
            if let Err(e) = self.ensure_pipelines().await {
                self.emit(BroadcastEvent::Warning { message: format!("Não foi possível iniciar a captura: {e}") });
            }
        }
    }

    /// Sends every viewer the current "Espectadores:" list.
    fn send_viewer_list(&self) {
        let mut viewers: Vec<ViewerEntry> = self
            .viewers
            .iter()
            .map(|(id, v)| ViewerEntry { id: *id, name: v.name.clone(), has_photo: v.photo.is_some() })
            .collect();
        viewers.sort_by_key(|v| v.id);
        for id in self.viewers.keys() {
            send_relay(&self.signaling, *id, &RelayPayload::Viewers { you: *id, viewers: viewers.clone() });
        }
    }

    /// A viewer missed a photo (the pairing servers don't guarantee
    /// delivery). At most once every 5 s per photo, per viewer.
    fn resend_photo(&mut self, to: GuestId, owner: GuestId) {
        let (Some(_), Some(Some(photo))) = (self.viewers.get(&to), self.viewers.get(&owner).map(|v| &v.photo)) else {
            return;
        };
        let now = Instant::now();
        if self.photo_resends.get(&(to, owner)).is_some_and(|t| now - *t < Duration::from_secs(5)) {
            return;
        }
        self.photo_resends.insert((to, owner), now);
        send_relay(&self.signaling, to, &RelayPayload::Photo { id: owner, photo: photo.clone() });
    }

    /// Tells one viewer (or all of them) whether the picture is paused.
    fn send_state(&self, to: Option<GuestId>) {
        let payload = RelayPayload::State { paused: self.paused, seq: self.state_seq };
        for id in self.viewers.keys().filter(|id| to.is_none_or(|to| to == **id)) {
            send_relay(&self.signaling, *id, &payload);
        }
    }

    async fn on_tick(&mut self, elapsed: Duration) {
        self.ticks += 1;
        // The pairing servers don't guarantee delivery: repeat the state
        // every few seconds while paused, and for a little while after
        // resuming, so nobody stays stuck on "Transmissão pausada".
        let recent = self.state_changed_at.elapsed() < Duration::from_secs(10);
        if (self.paused || (recent && self.state_seq > 0)) && self.ticks % 3 == 0 {
            self.send_state(None);
        }
        // Same for the viewer list (small: names only).
        if self.ticks % 5 == 0 {
            self.send_viewer_list();
        }

        // Per-viewer send rates, and the bitrate every connected viewer can
        // take (the shared encoder follows the slowest one).
        let secs = elapsed.as_secs_f64().max(0.001);
        let pipeline = self.video.as_ref().map(|_| self.stats.snapshot(elapsed));
        // A viewer's limit only matters (and is only shown) when it's
        // below what the encoder would send anyway.
        let ceiling = pipeline
            .as_ref()
            .filter(|p| p.width > 0)
            .map(|p| self.settings.bitrate_ceiling_bps(p.width, p.height))
            .unwrap_or(u64::MAX);
        let mut network_limit = u64::MAX;
        let mut viewers = Vec::with_capacity(self.viewers.len());
        for (id, viewer) in &self.viewers {
            let s = &viewer.shared;
            let bytes = s.sent_bytes.swap(0, Ordering::Relaxed);
            let rate = (bytes as f64 * 8.0 / secs) as u64;
            s.send_rate_bps.store(rate, Ordering::Relaxed);
            let connected = s.connected.load(Ordering::Relaxed);
            let limit = s.limit_bps.load(Ordering::Relaxed);
            if connected {
                network_limit = network_limit.min(limit);
            }
            viewers.push(ViewerStats {
                id: *id,
                name: viewer.name.clone(),
                connected,
                loss_percent: s.loss_permille.load(Ordering::Relaxed) as f32 / 10.0,
                send_kbps: rate / 1000,
                limit_kbps: (limit < ceiling).then_some(limit / 1000),
            });
        }
        viewers.sort_by_key(|v| v.id);
        self.hub
            .control
            .network_bitrate
            .store(if network_limit == u64::MAX { 0 } else { network_limit }, Ordering::Relaxed);

        self.emit(BroadcastEvent::Stats(BroadcastStats { pipeline, viewers }));

        if self.video.is_some() && self.stats.source_closed.load(Ordering::Relaxed) && !self.warned_source_closed {
            self.warned_source_closed = true;
            self.emit(BroadcastEvent::Warning {
                message: "A janela ou tela capturada foi fechada. Escolha outra fonte e clique em Aplicar.".into(),
            });
        }
        let error = self.stats.error.lock().unwrap().clone();
        if error.is_some() && error != self.warned_error {
            self.emit(BroadcastEvent::Warning { message: error.clone().unwrap_or_default() });
        }
        self.warned_error = error;

        if self.viewers.is_empty() && (self.video.is_some() || self.audio.is_some()) {
            let since = *self.idle_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= IDLE_STOP_AFTER {
                self.stop_pipelines().await;
                self.idle_since = None;
            }
        }
    }
}

fn send_relay(signaling: &mpsc::UnboundedSender<ClientMessage>, to: GuestId, payload: &RelayPayload) {
    if let Ok(value) = serde_json::to_value(payload) {
        let _ = signaling.send(ClientMessage::Relay { payload: value, to });
    }
}

fn new_track(kind: RtpCodecKind, stream_id: &str, ssrc: u32) -> Arc<TrackLocalStaticRTP> {
    let (id, codec) = match kind {
        RtpCodecKind::Audio => ("audio", peer::opus_codec()),
        _ => ("video", peer::h264_high_codec()),
    };
    Arc::new(TrackLocalStaticRTP::new(MediaStreamTrack::new(
        stream_id.to_owned(),
        format!("{stream_id}-{id}"),
        id.to_owned(),
        kind,
        vec![RTCRtpEncodingParameters {
            rtp_coding_parameters: RTCRtpCodingParameters { ssrc: Some(ssrc), ..Default::default() },
            codec,
            ..Default::default()
        }],
    )))
}

/// One viewer's whole life: handshake, sending, feedback, teardown.
async fn run_viewer(
    id: GuestId,
    media_port: u16,
    hub: MediaHub,
    signaling: mpsc::UnboundedSender<ClientMessage>,
    inbox: mpsc::UnboundedReceiver<serde_json::Value>,
    shared: Arc<ViewerShared>,
    ended: mpsc::UnboundedSender<GuestId>,
) {
    if let Err(e) = serve_viewer(id, media_port, hub, &signaling, inbox, &shared).await {
        eprintln!("[broadcast] viewer {id}: {e}");
    }
    shared.connected.store(false, Ordering::Relaxed);
    let _ = ended.send(id);
}

async fn serve_viewer(
    id: GuestId,
    media_port: u16,
    hub: MediaHub,
    signaling: &mpsc::UnboundedSender<ClientMessage>,
    mut inbox: mpsc::UnboundedReceiver<serde_json::Value>,
    shared: &Arc<ViewerShared>,
) -> Result<(), BoxError> {
    let (events_tx, mut events) = mpsc::unbounded_channel();
    let pc = peer::new_sender_connection(net::ice_udp_addrs(media_port), events_tx).await?;
    let result = drive_viewer(id, &pc, hub, signaling, &mut inbox, &mut events, shared).await;
    let _ = pc.close().await;
    result
}

async fn drive_viewer(
    id: GuestId,
    pc: &Arc<dyn PeerConnection>,
    hub: MediaHub,
    signaling: &mpsc::UnboundedSender<ClientMessage>,
    inbox: &mut mpsc::UnboundedReceiver<serde_json::Value>,
    events: &mut mpsc::UnboundedReceiver<PeerEvent>,
    shared: &Arc<ViewerShared>,
) -> Result<(), BoxError> {
    let stream_id = format!("screen-{:08x}", rand::random::<u32>());
    let (video_ssrc, audio_ssrc) = (rand::random::<u32>(), rand::random::<u32>());
    let video_track = new_track(RtpCodecKind::Video, &stream_id, video_ssrc);
    let audio_track = new_track(RtpCodecKind::Audio, &stream_id, audio_ssrc);
    let video_sender = pc.add_track(video_track.clone() as Arc<dyn TrackLocal>).await?;
    // Always added, even with audio off: turning audio on later with
    // "Aplicar" then just starts filling it, no renegotiation needed.
    let audio_sender = pc.add_track(audio_track.clone() as Arc<dyn TrackLocal>).await?;

    let offer = pc.create_offer(None).await?;
    pc.set_local_description(offer.clone()).await?;
    send_relay(signaling, id, &RelayPayload::Sdp { sdp_type: offer.sdp_type, sdp: offer.sdp });

    // Handshake: wait for the answer and ICE to connect.
    let deadline = tokio::time::Instant::now() + HANDSHAKE_TIMEOUT;
    let mut early_candidates = Vec::new();
    let mut have_answer = false;
    loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(PeerEvent::LocalCandidate(c)) => send_relay(signaling, id, &RelayPayload::IceCandidate(c)),
                Some(PeerEvent::State(RTCPeerConnectionState::Connected)) => break,
                Some(PeerEvent::State(RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed)) | None => {
                    return Err("a conexão falhou durante o handshake".into());
                }
                Some(PeerEvent::State(_)) => {}
            },
            message = inbox.recv() => {
                let Some(message) = message else { return Ok(()) };
                match serde_json::from_value::<RelayPayload>(message) {
                    Ok(RelayPayload::Sdp { sdp_type: RTCSdpType::Answer, sdp }) if !have_answer => {
                        pc.set_remote_description(RTCSessionDescription::answer(sdp)?).await?;
                        have_answer = true;
                        for c in early_candidates.drain(..) {
                            let _ = pc.add_ice_candidate(c).await;
                        }
                    }
                    Ok(RelayPayload::IceCandidate(c)) if !c.candidate.is_empty() => {
                        if have_answer {
                            let _ = pc.add_ice_candidate(c).await;
                        } else {
                            early_candidates.push(c);
                        }
                    }
                    _ => {}
                }
            }
            _ = tokio::time::sleep_until(deadline) => return Err("tempo esgotado no handshake".into()),
        }
    }

    let video_pt = peer::pick_payload_type(&video_sender.get_parameters().await?.rtp_parameters.codecs, MIME_TYPE_H264)
        .unwrap_or(peer::H264_HIGH_PT);
    let audio_pt = peer::pick_payload_type(&audio_sender.get_parameters().await?.rtp_parameters.codecs, MIME_TYPE_OPUS)
        .unwrap_or(peer::OPUS_PT);
    eprintln!("[broadcast] viewer {id} connected (video pt {video_pt}, audio pt {audio_pt})");
    shared.connected.store(true, Ordering::Relaxed);

    let feedback = Arc::new(Mutex::new(RateController::default()));
    let tasks = [
        tokio::spawn(forward_video(video_track.clone(), hub.video.subscribe(), video_ssrc, video_pt, hub.control.clone(), shared.clone())),
        tokio::spawn(forward_audio(audio_track.clone(), hub.audio.subscribe(), audio_ssrc, audio_pt)),
        tokio::spawn(read_feedback(video_track, video_ssrc, hub.control.clone(), shared.clone(), feedback.clone())),
        tokio::spawn(read_feedback(audio_track, video_ssrc, hub.control.clone(), shared.clone(), feedback)),
    ];
    hub.control.force_keyframe();

    let mut disconnected_since: Option<Instant> = None;
    let mut check = tokio::time::interval(Duration::from_secs(1));
    let outcome = loop {
        tokio::select! {
            event = events.recv() => match event {
                Some(PeerEvent::LocalCandidate(c)) => send_relay(signaling, id, &RelayPayload::IceCandidate(c)),
                Some(PeerEvent::State(RTCPeerConnectionState::Connected)) => disconnected_since = None,
                Some(PeerEvent::State(RTCPeerConnectionState::Disconnected)) => {
                    disconnected_since.get_or_insert_with(Instant::now);
                }
                Some(PeerEvent::State(RTCPeerConnectionState::Failed | RTCPeerConnectionState::Closed)) | None => {
                    break Err("conexão perdida".into());
                }
                Some(PeerEvent::State(_)) => {}
            },
            message = inbox.recv() => match message {
                None => break Ok(()),
                Some(message) => {
                    if let Ok(RelayPayload::IceCandidate(c)) = serde_json::from_value::<RelayPayload>(message) {
                        if !c.candidate.is_empty() {
                            let _ = pc.add_ice_candidate(c).await;
                        }
                    }
                }
            },
            _ = check.tick() => {
                if disconnected_since.is_some_and(|t| t.elapsed() > DISCONNECTED_GRACE) {
                    break Err("sem resposta do espectador".into());
                }
                if tasks[0].is_finished() {
                    break Err("envio de vídeo encerrado".into());
                }
            }
        }
    };
    for task in &tasks {
        task.abort();
    }
    outcome
}

async fn forward_video(
    track: Arc<TrackLocalStaticRTP>,
    mut frames: broadcast::Receiver<Arc<VideoFrameOut>>,
    ssrc: u32,
    payload_type: u8,
    control: Arc<VideoControl>,
    shared: Arc<ViewerShared>,
) {
    let mut sequence: u16 = rand::random();
    // Nothing can be decoded before a keyframe: skip until one arrives
    // (at start, and after this viewer lagged and frames were dropped).
    let mut waiting_for_keyframe = true;
    let mut last_request = Instant::now();
    loop {
        let frame = match frames.recv().await {
            Ok(frame) => frame,
            Err(broadcast::error::RecvError::Lagged(skipped)) => {
                eprintln!("[broadcast] viewer lagged, skipped {skipped} frames");
                waiting_for_keyframe = true;
                control.request_keyframe();
                last_request = Instant::now();
                continue;
            }
            Err(broadcast::error::RecvError::Closed) => return,
        };
        if waiting_for_keyframe {
            if !frame.keyframe {
                if last_request.elapsed() > Duration::from_secs(1) {
                    control.force_keyframe();
                    last_request = Instant::now();
                }
                continue;
            }
            waiting_for_keyframe = false;
        }
        let count = frame.payloads.len();
        for (i, payload) in frame.payloads.iter().enumerate() {
            let packet = rtp::packet::Packet {
                header: rtp::header::Header {
                    version: 2,
                    marker: i + 1 == count,
                    payload_type,
                    sequence_number: sequence,
                    timestamp: frame.rtp_timestamp,
                    ssrc,
                    ..Default::default()
                },
                payload: payload.clone(),
            };
            sequence = sequence.wrapping_add(1);
            if let Err(e) = track.write_rtp(packet).await {
                eprintln!("[broadcast] video write failed: {e}");
                return;
            }
            if (i + 1) % PACING_BURST == 0 && i + 1 < count {
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
        }
        shared.sent_bytes.fetch_add(frame.bytes as u64, Ordering::Relaxed);
    }
}

async fn forward_audio(
    track: Arc<TrackLocalStaticRTP>,
    mut packets: broadcast::Receiver<Arc<AudioPacketOut>>,
    ssrc: u32,
    payload_type: u8,
) {
    let mut sequence: u16 = rand::random();
    loop {
        let packet = match packets.recv().await {
            Ok(p) => p,
            Err(broadcast::error::RecvError::Lagged(_)) => continue,
            Err(broadcast::error::RecvError::Closed) => return,
        };
        let packet = rtp::packet::Packet {
            header: rtp::header::Header {
                version: 2,
                payload_type,
                sequence_number: sequence,
                timestamp: packet.rtp_timestamp,
                ssrc,
                ..Default::default()
            },
            payload: packet.payload.clone(),
        };
        sequence = sequence.wrapping_add(1);
        if track.write_rtp(packet).await.is_err() {
            return;
        }
    }
}

/// Loss-based bitrate control for one viewer (AIMD, like the loss half of
/// WebRTC's own controller):
/// - starts at [`RateController::START`] (safe for almost any home
///   internet upload) and climbs from there — over the internet, opening at
///   the full 1080p60 rate on a slower link would start the stream with a
///   burst of loss and a frozen first second;
/// - more than 10% of packets lost -> cut proportionally to the loss;
/// - 2-10% -> hold;
/// - under 2% -> grow 8% per report (~1 s), but only while the stream is
///   actually using at least half of the limit: a still screen sends
///   little, and growing then would "approve" a rate the network never
///   carried — the next fast scene would hit the full rate untested.
///   Past [`RateController::UNLIMITED_ABOVE`] the limit is dropped.
///
/// REMB (the browser's delay-based estimate) is only trusted when it says
/// less than what is actually being sent — i.e. the network queue is
/// building up. On a still screen the browser's estimate sinks with the
/// low traffic, and obeying it blindly would make the next fast scene
/// start blurry.
struct RateController {
    limit: Option<f64>,
}

impl Default for RateController {
    fn default() -> Self {
        Self { limit: Some(Self::START) }
    }
}

impl RateController {
    /// ~1080p60 at Discord-like quality; reaches the full automatic rate
    /// (~19 Mbit/s) in about 8 s when the network keeps up.
    const START: f64 = 10_000_000.0;
    const MIN: f64 = 500_000.0;
    /// Above any automatic 1080p60 rate (~19 Mbit/s).
    const UNLIMITED_ABOVE: f64 = 30_000_000.0;

    fn on_loss(&mut self, fraction_lost: f64, send_rate: f64) {
        if fraction_lost > 0.10 {
            let base = self.limit.unwrap_or(f64::MAX).min(send_rate.max(Self::MIN));
            self.limit = Some((base * (1.0 - 0.5 * fraction_lost)).max(Self::MIN));
        } else if fraction_lost < 0.02 {
            if let Some(limit) = self.limit.filter(|limit| send_rate >= limit * 0.5) {
                let grown = limit * 1.08;
                self.limit = (grown < Self::UNLIMITED_ABOVE).then_some(grown);
            }
        }
    }

    fn on_remb(&mut self, remb: f64, send_rate: f64) {
        if remb > 0.0 && send_rate > Self::MIN && remb < send_rate * 0.85 {
            let current = self.limit.unwrap_or(f64::MAX);
            self.limit = Some(current.min(remb).max(Self::MIN));
        }
    }

    fn limit_bps(&self) -> u64 {
        self.limit.map(|l| l as u64).unwrap_or(u64::MAX)
    }
}

fn flatten_rtcp(packets: Vec<Box<dyn rtcp::Packet>>, out: &mut Vec<Box<dyn rtcp::Packet>>) {
    for packet in packets {
        if let Some(compound) = packet.as_any().downcast_ref::<CompoundPacket>() {
            let inner: Vec<Box<dyn rtcp::Packet>> = compound.0.iter().map(|p| p.cloned()).collect();
            flatten_rtcp(inner, out);
        } else {
            out.push(packet);
        }
    }
}

async fn read_feedback(
    track: Arc<TrackLocalStaticRTP>,
    video_ssrc: u32,
    control: Arc<VideoControl>,
    shared: Arc<ViewerShared>,
    rate: Arc<Mutex<RateController>>,
) {
    while let Some(TrackLocalEvent::OnRtcpPacket(packets)) = track.poll().await {
        let mut flat = Vec::new();
        flatten_rtcp(packets, &mut flat);
        for packet in flat {
            let any = packet.as_any();
            if any.is::<PictureLossIndication>() || any.is::<FullIntraRequest>() {
                control.request_keyframe();
            } else if let Some(remb) = any.downcast_ref::<ReceiverEstimatedMaximumBitrate>() {
                let send_rate = shared.send_rate_bps.load(Ordering::Relaxed) as f64;
                let mut rate = rate.lock().unwrap();
                rate.on_remb(remb.bitrate as f64, send_rate);
                shared.limit_bps.store(rate.limit_bps(), Ordering::Relaxed);
            } else if let Some(rr) = any.downcast_ref::<ReceiverReport>() {
                for report in rr.reports.iter().filter(|r| r.ssrc == video_ssrc) {
                    let fraction = report.fraction_lost as f64 / 256.0;
                    shared.loss_permille.store((fraction * 1000.0) as u32, Ordering::Relaxed);
                    let send_rate = shared.send_rate_bps.load(Ordering::Relaxed) as f64;
                    let mut rate = rate.lock().unwrap();
                    rate.on_loss(fraction, send_rate);
                    shared.limit_bps.store(rate.limit_bps(), Ordering::Relaxed);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_controller_cuts_on_loss_and_recovers() {
        let mut rc = RateController::default();
        assert_eq!(rc.limit_bps(), 10_000_000, "starts safe");
        rc.on_loss(0.0, 10_000_000.0);
        assert_eq!(rc.limit_bps(), 10_800_000, "climbs while there's no loss");
        rc.on_loss(0.0, 1_000_000.0);
        assert_eq!(rc.limit_bps(), 10_800_000, "a still screen doesn't prove anything");
        rc.on_loss(0.2, 10_000_000.0);
        assert_eq!(rc.limit_bps(), 9_000_000);
        rc.on_loss(0.05, 9_000_000.0);
        assert_eq!(rc.limit_bps(), 9_000_000, "moderate loss holds");
        for _ in 0..200 {
            let limit = rc.limit_bps().min(40_000_000) as f64;
            rc.on_loss(0.0, limit * 0.9);
        }
        assert_eq!(rc.limit_bps(), u64::MAX, "recovers fully");
    }

    #[test]
    fn remb_only_limits_when_below_actual_sending() {
        let mut rc = RateController { limit: None };
        rc.on_remb(1_000_000.0, 600_000.0);
        assert_eq!(rc.limit_bps(), u64::MAX, "still screen: low REMB ignored");
        rc.on_remb(5_000_000.0, 12_000_000.0);
        assert_eq!(rc.limit_bps(), 5_000_000);
    }

    #[test]
    fn relay_payload_matches_browser_json() {
        let answer: RelayPayload = serde_json::from_value(serde_json::json!({
            "kind": "sdp", "type": "answer", "sdp": "v=0"
        }))
        .unwrap();
        assert!(matches!(answer, RelayPayload::Sdp { sdp_type: RTCSdpType::Answer, .. }));
        let candidate: RelayPayload = serde_json::from_value(serde_json::json!({
            "kind": "ice_candidate",
            "candidate": "candidate:1 1 udp 2122260223 192.168.0.5 50000 typ host",
            "sdpMid": "0", "sdpMLineIndex": 0, "usernameFragment": "abcd"
        }))
        .unwrap();
        assert!(matches!(candidate, RelayPayload::IceCandidate(c) if c.sdp_mid.as_deref() == Some("0")));
    }

    /// player.js reads exactly this shape for "Transmissão pausada".
    #[test]
    fn pause_state_reaches_the_player_in_its_shape() {
        let state = serde_json::to_value(RelayPayload::State { paused: true, seq: 3 }).unwrap();
        assert_eq!(state, serde_json::json!({"kind": "state", "paused": true, "seq": 3}));
        let event = serde_json::to_value(BroadcastEvent::SourcePaused { paused: false }).unwrap();
        assert_eq!(event, serde_json::json!({"type": "source_paused", "paused": false}));
    }

    /// player.js reads these shapes for "Espectadores:" and sends
    /// "need_photo" back.
    #[test]
    fn viewer_list_and_photos_match_the_player() {
        let list = RelayPayload::Viewers {
            you: 2,
            viewers: vec![ViewerEntry { id: 2, name: "Ana".into(), has_photo: true }],
        };
        assert_eq!(
            serde_json::to_value(list).unwrap(),
            serde_json::json!({"kind": "viewers", "you": 2, "viewers": [{"id": 2, "name": "Ana", "hasPhoto": true}]})
        );
        let photo = RelayPayload::Photo { id: 2, photo: "data:image/jpeg;base64,AA==".into() };
        assert_eq!(
            serde_json::to_value(photo).unwrap(),
            serde_json::json!({"kind": "photo", "id": 2, "photo": "data:image/jpeg;base64,AA=="})
        );
        let need: RelayPayload = serde_json::from_value(serde_json::json!({"kind": "need_photo", "id": 5})).unwrap();
        assert!(matches!(need, RelayPayload::NeedPhoto { id: 5 }));
    }

    #[test]
    fn events_serialize_in_the_shape_the_ui_reads() {
        let internet = serde_json::to_value(BroadcastEvent::InternetAccess(net::InternetAccess::Open {
            external_ip: "177.1.2.3".into(),
        }))
        .unwrap();
        assert_eq!(internet, serde_json::json!({"type": "internet_access", "status": "open", "externalIp": "177.1.2.3"}));

        let stats = serde_json::to_value(BroadcastEvent::Stats(BroadcastStats {
            pipeline: None,
            viewers: vec![ViewerStats {
                id: 3,
                name: "Ana".into(),
                connected: true,
                loss_percent: 1.5,
                send_kbps: 9000,
                limit_kbps: Some(8000),
            }],
        }))
        .unwrap();
        assert_eq!(stats["type"], "stats");
        assert_eq!(stats["viewers"][0]["lossPercent"], 1.5);
        assert_eq!(stats["viewers"][0]["limitKbps"], 8000);
    }

    /// Manual end-to-end run: broadcasts the primary monitor so a real
    /// browser can watch with the printed code. `SS_E2E_SECS` sets how
    /// long. Sound is off unless `SS_E2E_AUDIO=1`: watching on the same PC
    /// plays the captured sound back into the capture (a feedback loop).
    #[tokio::test(flavor = "multi_thread")]
    #[ignore]
    async fn manual_end_to_end_broadcast() {
        let settings: StreamSettings = serde_json::from_value(serde_json::json!({
            "source": {"type": "monitor", "index": 0},
            "resolutionHeight": 1080,
            "fps": 60,
            "audio": std::env::var("SS_E2E_AUDIO").is_ok_and(|v| v == "1"),
        }))
        .unwrap();
        let events: EventSink = Arc::new(|event| match event {
            BroadcastEvent::Stats(s) => println!("STATS {}", serde_json::to_string(&s).unwrap()),
            other => println!("EVENT {other:?}"),
        });
        let broadcast = Broadcast::start(settings, "Teste".into(), None, None, events).await.unwrap();
        println!("CODE {}", broadcast.info.code);
        println!("INFO {:?}", broadcast.info);
        let secs = std::env::var("SS_E2E_SECS").ok().and_then(|s| s.parse().ok()).unwrap_or(120);
        tokio::time::sleep(Duration::from_secs(secs)).await;
        broadcast.stop().await;
    }
}

