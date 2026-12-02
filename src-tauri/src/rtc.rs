//! WebRTC peer-connection setup for the broadcaster (built on the
//! `webrtc`/`rtc` 0.20 crates). Viewers use their browser engine's own
//! WebRTC (WebView2 inside the app, or any Chrome/Edge), so this side only
//! ever *sends*.
//!
//! What is negotiated, and why:
//! - **H.264 High** (`64001f`) first, Constrained Baseline (`42e01f`) as a
//!   fallback offer. The hardware encoders produce High profile: better
//!   quality per bit than Baseline (the old setup's only option).
//! - RTCP feedback on video: `nack` (retransmit a lost packet instead of
//!   showing a smeared picture), `nack pli` / `ccm fir` (viewer asks for a
//!   fresh keyframe after unrecoverable loss — the old app received these
//!   and ignored them, so a single lost packet could leave the picture
//!   corrupted until the next periodic keyframe) and `goog-remb` (viewer's
//!   bandwidth estimate, used for adaptive bitrate).
//! - Deliberately **no `transport-cc`**: when it's negotiated, Chrome stops
//!   sending REMB and expects the sender to run the congestion controller
//!   itself, which this stack doesn't.
//! - **Opus** stereo at full band with in-band FEC.

use std::sync::Arc;

use rtc::ice::mdns::MulticastDnsMode;
use rtc::interceptor::Registry;
use rtc::peer_connection::configuration::interceptor_registry::{configure_nack, configure_rtcp_reports};
use rtc::peer_connection::configuration::media_engine::{MIME_TYPE_H264, MIME_TYPE_OPUS, MediaEngine};
use rtc::rtp_transceiver::rtp_sender::{
    RTCPFeedback, TYPE_RTCP_FB_CCM, TYPE_RTCP_FB_GOOG_REMB,
};
use rtc::rtp_transceiver::rtp_sender::{RTCRtpCodec, RTCRtpCodecParameters, RtpCodecKind};
use tokio::sync::mpsc;
use webrtc::peer_connection::{
    PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCConfiguration,
    RTCConfigurationBuilder, RTCIceCandidateInit, RTCIceServer, RTCPeerConnectionIceEvent,
    RTCPeerConnectionState, SettingEngine,
};

use crate::audio_codec::OPUS_BITRATE;

type BoxError = Box<dyn std::error::Error + Send + Sync>;

pub const H264_HIGH_PT: u8 = 102;
pub const H264_BASELINE_PT: u8 = 106;
pub const OPUS_PT: u8 = 111;

fn h264_codec(profile_level_id: &str) -> RTCRtpCodec {
    RTCRtpCodec {
        mime_type: MIME_TYPE_H264.to_owned(),
        clock_rate: 90_000,
        channels: 0,
        sdp_fmtp_line: format!("level-asymmetry-allowed=1;packetization-mode=1;profile-level-id={profile_level_id}"),
        rtcp_feedback: vec![],
    }
}

pub fn h264_high_codec() -> RTCRtpCodec {
    h264_codec("64001f")
}

pub fn opus_codec() -> RTCRtpCodec {
    RTCRtpCodec {
        mime_type: MIME_TYPE_OPUS.to_owned(),
        clock_rate: 48_000,
        channels: 2,
        // `stereo=1`: without it Chrome downmixes to mono. `minptime=10` and
        // `useinbandfec=1` match what browsers offer themselves.
        sdp_fmtp_line: format!("minptime=10;useinbandfec=1;stereo=1;sprop-stereo=1;maxaveragebitrate={OPUS_BITRATE}"),
        rtcp_feedback: vec![],
    }
}

fn new_media_engine() -> Result<MediaEngine, BoxError> {
    let mut media_engine = MediaEngine::default();
    media_engine.register_codec(
        RTCRtpCodecParameters { rtp_codec: h264_high_codec(), payload_type: H264_HIGH_PT, ..Default::default() },
        RtpCodecKind::Video,
    )?;
    media_engine.register_codec(
        RTCRtpCodecParameters { rtp_codec: h264_codec("42e01f"), payload_type: H264_BASELINE_PT, ..Default::default() },
        RtpCodecKind::Video,
    )?;
    media_engine.register_codec(
        RTCRtpCodecParameters { rtp_codec: opus_codec(), payload_type: OPUS_PT, ..Default::default() },
        RtpCodecKind::Audio,
    )?;
    media_engine.register_feedback(
        RTCPFeedback { typ: TYPE_RTCP_FB_CCM.to_owned(), parameter: "fir".to_owned() },
        RtpCodecKind::Video,
    );
    media_engine.register_feedback(
        RTCPFeedback { typ: TYPE_RTCP_FB_GOOG_REMB.to_owned(), parameter: String::new() },
        RtpCodecKind::Video,
    );
    Ok(media_engine)
}

/// Several public STUN servers: if one is down or blocked, ICE still finds
/// this machine's public address through another.
pub fn ice_configuration() -> RTCConfiguration {
    RTCConfigurationBuilder::new()
        .with_ice_servers(vec![RTCIceServer {
            urls: vec![
                "stun:stun.l.google.com:19302".to_owned(),
                "stun:stun1.l.google.com:19302".to_owned(),
                "stun:stun.cloudflare.com:3478".to_owned(),
            ],
            ..Default::default()
        }])
        .build()
}

/// Events a peer connection reports back to whoever drives it.
#[derive(Debug)]
pub enum PeerEvent {
    LocalCandidate(RTCIceCandidateInit),
    State(RTCPeerConnectionState),
}

struct Handler {
    events: mpsc::UnboundedSender<PeerEvent>,
}

#[async_trait::async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_ice_candidate(&self, event: RTCPeerConnectionIceEvent) {
        if let Ok(init) = event.candidate.to_json() {
            let _ = self.events.send(PeerEvent::LocalCandidate(init));
        }
    }

    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        let _ = self.events.send(PeerEvent::State(state));
    }
}

async fn build(
    udp_addrs: Vec<String>,
    mdns: MulticastDnsMode,
    events: mpsc::UnboundedSender<PeerEvent>,
) -> Result<Arc<dyn PeerConnection>, BoxError> {
    let mut media_engine = new_media_engine()?;
    let registry = configure_nack(Registry::new(), &mut media_engine);
    let registry = configure_rtcp_reports(registry);

    let mut setting_engine = SettingEngine::default();
    // Browsers hide their LAN address behind a random `xxxx.local` name in
    // ICE candidates; resolving those over mDNS lets two PCs on the same
    // network connect directly without going out through the router.
    setting_engine.set_multicast_dns_mode(mdns);

    let pc = PeerConnectionBuilder::new()
        .with_configuration(ice_configuration())
        .with_media_engine(media_engine)
        .with_setting_engine(setting_engine)
        .with_interceptor_registry(registry)
        .with_handler(Arc::new(Handler { events }))
        .with_udp_addrs(udp_addrs)
        .build()
        .await?;
    Ok(Arc::new(pc))
}

/// Builds a sending peer connection gathering candidates on `udp_addrs`
/// (one `"ip:port"` per usable interface — see
/// [`crate::net::usable_local_ips`] for why not `0.0.0.0`).
///
/// Falls back to no mDNS if the mDNS socket can't be opened (UDP 5353 is
/// sometimes held exclusively by other software) and to random ports if
/// the requested ones are taken: a connection that works slightly less
/// well beats no connection.
pub async fn new_sender_connection(
    udp_addrs: Vec<String>,
    events: mpsc::UnboundedSender<PeerEvent>,
) -> Result<Arc<dyn PeerConnection>, BoxError> {
    if let Ok(pc) = build(udp_addrs.clone(), MulticastDnsMode::QueryOnly, events.clone()).await {
        return Ok(pc);
    }
    if let Ok(pc) = build(udp_addrs.clone(), MulticastDnsMode::Disabled, events.clone()).await {
        return Ok(pc);
    }
    let random_ports: Vec<String> = udp_addrs
        .iter()
        .filter_map(|a| a.rsplit_once(':').map(|(ip, _)| format!("{ip}:0")))
        .collect();
    build(random_ports, MulticastDnsMode::Disabled, events).await
}

/// After negotiation, the payload type to stamp on outgoing packets:
/// High profile if the viewer accepted it, otherwise the first codec of the
/// right kind it did accept.
pub fn pick_payload_type(codecs: &[RTCRtpCodecParameters], mime: &str) -> Option<u8> {
    let matching = || codecs.iter().filter(|c| c.rtp_codec.mime_type.eq_ignore_ascii_case(mime));
    matching()
        .find(|c| c.rtp_codec.sdp_fmtp_line.contains("profile-level-id=64"))
        .or_else(|| matching().next())
        .map(|c| c.payload_type)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prefers_high_profile_when_accepted() {
        let codecs = vec![
            RTCRtpCodecParameters { rtp_codec: h264_codec("42e01f"), payload_type: 106, ..Default::default() },
            RTCRtpCodecParameters { rtp_codec: h264_high_codec(), payload_type: 102, ..Default::default() },
        ];
        assert_eq!(pick_payload_type(&codecs, MIME_TYPE_H264), Some(102));
        assert_eq!(pick_payload_type(&codecs[..1], MIME_TYPE_H264), Some(106));
        assert_eq!(pick_payload_type(&codecs, MIME_TYPE_OPUS), None);
    }

    #[tokio::test]
    async fn builds_a_connection_and_creates_an_offer_with_our_codecs() {
        let (tx, _rx) = mpsc::unbounded_channel();
        let pc = new_sender_connection(vec!["127.0.0.1:0".to_owned()], tx).await.expect("build");
        let _ = pc.add_transceiver_from_kind(RtpCodecKind::Video, None).await.expect("video");
        let offer = pc.create_offer(None).await.expect("offer");
        assert!(offer.sdp.contains("profile-level-id=64001f"), "{}", offer.sdp);
        assert!(offer.sdp.contains("goog-remb"));
        assert!(offer.sdp.contains("nack pli"));
        assert!(!offer.sdp.contains("transport-cc"));
        pc.close().await.unwrap();
    }
}
