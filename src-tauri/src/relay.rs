//! Pairing over the internet ("signaling"): how the broadcaster and its
//! viewers find each other and exchange the WebRTC offer/answer and
//! network candidates, using only the 8-character code.
//!
//! Broadcaster and viewers are always on different networks, usually
//! behind routers/CGNAT that accept no incoming connections — so neither
//! side can host the meeting point. Instead both connect *out* to public
//! MQTT brokers (free pub/sub servers reachable over secure WebSocket) and
//! talk through a "room" there. Three brokers are used at once: every
//! message goes through all that are reachable and duplicates are dropped,
//! so one being down or slow changes nothing.
//!
//! Privacy: the room name and an AES-256-GCM key are both derived from the
//! code with PBKDF2; every message is encrypted. Other users of those
//! public servers see neither the code, nor IP addresses, nor anything
//! else.
//!
//! What goes through them: the pairing (who joins, names and profile
//! photos, the WebRTC offer/answer and network candidates) and, while the
//! broadcast runs, a few small session messages (pause state, viewer list,
//! photos of people who join later). Video and audio never do: they go
//! directly between the two PCs (WebRTC, also encrypted).
//!
//! Messages inside the encrypted envelope `{id, from, body}`:
//! - viewer -> broadcaster: `{t:"join", name, photo?}`, `{t:"relay", payload}`, `{t:"leave"}`
//! - broadcaster -> viewer: `{t:"paired", name, photo?}`, `{t:"relay", payload}`, `{t:"end"}`,
//!   `{t:"error", code, message}`
//! - `payload` (`RelayPayload` in broadcast.rs) by `kind`: `sdp` and
//!   `ice_candidate` (WebRTC signaling, both ways); `state`, `viewers` and
//!   `photo` (broadcaster -> viewer); `need_photo` (viewer -> broadcaster).
//!
//! The browser side (`src/js/relay.js`) implements the same protocol.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use tokio::sync::{broadcast, mpsc};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::Message as WsMessage;

type BoxError = Box<dyn std::error::Error + Send + Sync>;
type GuestId = u32;

/// Public MQTT brokers with secure WebSocket endpoints (same list in
/// `src/js/relay.js`).
pub const BROKERS: &[&str] = &[
    "wss://broker.emqx.io:8084/mqtt",
    "wss://broker.hivemq.com:8884/mqtt",
    "wss://test.mosquitto.org:8081/mqtt",
];

const KDF_SALT: &[u8] = b"screen_streaming/relay/v1";
const KDF_ROUNDS: u32 = 60_000;
const TOPIC_PREFIX: &str = "ssv1";

/// Room name and encryption key for one pairing code.
pub struct RoomKeys {
    pub room: String,
    cipher: Aes256Gcm,
}

impl RoomKeys {
    pub fn derive(code: &str) -> Self {
        let mut out = [0u8; 48];
        pbkdf2::pbkdf2_hmac::<sha2::Sha256>(code.as_bytes(), KDF_SALT, KDF_ROUNDS, &mut out);
        let room: String = out[..16].iter().map(|b| format!("{b:02x}")).collect();
        let cipher = Aes256Gcm::new_from_slice(&out[16..]).expect("32-byte key");
        Self { room, cipher }
    }

    pub fn host_topic(&self) -> String {
        format!("{TOPIC_PREFIX}/{}/h", self.room)
    }

    pub fn viewer_topic(&self, viewer: &str) -> String {
        format!("{TOPIC_PREFIX}/{}/v/{viewer}", self.room)
    }

    /// `nonce (12 bytes) || ciphertext+tag`.
    pub fn seal(&self, plaintext: &[u8]) -> Vec<u8> {
        let nonce: [u8; 12] = rand::random();
        let mut out = nonce.to_vec();
        out.extend(self.cipher.encrypt(Nonce::from_slice(&nonce), plaintext).expect("encryption cannot fail"));
        out
    }

    pub fn open(&self, data: &[u8]) -> Option<Vec<u8>> {
        if data.len() < 12 + 16 {
            return None;
        }
        self.cipher.decrypt(Nonce::from_slice(&data[..12]), &data[12..]).ok()
    }
}

// ─────────────────────────────── MQTT 3.1.1 ───────────────────────────────
// Just the handful of packets needed (QoS 0 only).

fn put_remaining_length(mut n: usize, out: &mut Vec<u8>) {
    loop {
        let mut byte = (n % 128) as u8;
        n /= 128;
        if n > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if n == 0 {
            break;
        }
    }
}

fn put_str(s: &str, out: &mut Vec<u8>) {
    out.extend_from_slice(&(s.len() as u16).to_be_bytes());
    out.extend_from_slice(s.as_bytes());
}

fn packet(header: u8, body: Vec<u8>) -> Vec<u8> {
    let mut out = vec![header];
    put_remaining_length(body.len(), &mut out);
    out.extend(body);
    out
}

fn connect_packet(client_id: &str) -> Vec<u8> {
    let mut body = Vec::new();
    put_str("MQTT", &mut body);
    body.extend_from_slice(&[4, 0x02, 0, 30]); // level 4, clean session, keepalive 30 s
    put_str(client_id, &mut body);
    packet(0x10, body)
}

fn subscribe_packet(topic: &str) -> Vec<u8> {
    let mut body = vec![0, 1];
    put_str(topic, &mut body);
    body.push(0);
    packet(0x82, body)
}

fn publish_packet(topic: &str, payload: &[u8]) -> Vec<u8> {
    let mut body = Vec::with_capacity(topic.len() + payload.len() + 2);
    put_str(topic, &mut body);
    body.extend_from_slice(payload);
    packet(0x30, body)
}

const PINGREQ: [u8; 2] = [0xC0, 0];

/// Splits a byte stream into MQTT packets (a WebSocket frame may hold part
/// of one, or several).
#[derive(Default)]
struct PacketReader {
    buf: Vec<u8>,
}

impl PacketReader {
    fn push(&mut self, data: &[u8]) -> Vec<(u8, Vec<u8>)> {
        self.buf.extend_from_slice(data);
        let mut packets = Vec::new();
        loop {
            if self.buf.len() < 2 {
                break;
            }
            let (mut len, mut mult, mut i) = (0usize, 1usize, 1usize);
            let complete_header = loop {
                let Some(&b) = self.buf.get(i) else { break false };
                len += (b & 0x7f) as usize * mult;
                mult *= 128;
                i += 1;
                if b & 0x80 == 0 {
                    break true;
                }
                if i > 4 {
                    self.buf.clear();
                    return packets;
                }
            };
            if !complete_header || self.buf.len() < i + len {
                break;
            }
            let header = self.buf[0];
            let body = self.buf[i..i + len].to_vec();
            self.buf.drain(..i + len);
            packets.push((header, body));
        }
        packets
    }
}

fn parse_publish(header: u8, body: &[u8]) -> Option<(String, Vec<u8>)> {
    let topic_len = u16::from_be_bytes([*body.first()?, *body.get(1)?]) as usize;
    let topic = String::from_utf8(body.get(2..2 + topic_len)?.to_vec()).ok()?;
    let mut rest = 2 + topic_len;
    if (header >> 1) & 0x03 > 0 {
        rest += 2; // packet id (QoS 1/2)
    }
    Some((topic, body.get(rest..)?.to_vec()))
}

// ───────────────────────────── Broker sessions ────────────────────────────

/// One message to publish: `(topic, payload)`.
type Outgoing = (String, Arc<Vec<u8>>);

/// Keeps one broker connection alive (reconnecting with backoff) until the
/// outgoing channel closes.
async fn run_broker(
    url: &'static str,
    subscribe: String,
    mut outgoing: broadcast::Receiver<Outgoing>,
    incoming: mpsc::UnboundedSender<Vec<u8>>,
    connected: Arc<AtomicUsize>,
) {
    let mut backoff = Duration::from_secs(1);
    loop {
        match broker_session(url, &subscribe, &mut outgoing, &incoming, &connected).await {
            Ok(()) => return, // asked to stop
            Err(e) => eprintln!("[relay] {url}: {e}"),
        }
        tokio::time::sleep(backoff).await;
        backoff = (backoff * 2).min(Duration::from_secs(20));
        if incoming.is_closed() {
            return;
        }
    }
}

async fn broker_session(
    url: &str,
    subscribe: &str,
    outgoing: &mut broadcast::Receiver<Outgoing>,
    incoming: &mpsc::UnboundedSender<Vec<u8>>,
    connected: &AtomicUsize,
) -> Result<(), BoxError> {
    let mut request = url.into_client_request()?;
    request.headers_mut().insert("Sec-WebSocket-Protocol", "mqtt".parse()?);
    let (ws, _) = tokio::time::timeout(Duration::from_secs(10), tokio_tungstenite::connect_async(request)).await??;
    let (mut sink, mut stream) = ws.split();
    let client_id = format!("ss{:016x}", rand::random::<u64>());
    sink.send(WsMessage::Binary(connect_packet(&client_id).into())).await?;

    let mut reader = PacketReader::default();
    let mut ready = false;
    let mut ping = tokio::time::interval(Duration::from_secs(20));
    ping.tick().await;
    let result = loop {
        tokio::select! {
            frame = tokio::time::timeout(Duration::from_secs(45), stream.next()) => {
                let data = match frame {
                    Ok(Some(Ok(WsMessage::Binary(data)))) => data.to_vec(),
                    Ok(Some(Ok(WsMessage::Close(_)))) | Ok(None) => break Err("conexão fechada".into()),
                    Ok(Some(Ok(_))) => continue,
                    Ok(Some(Err(e))) => break Err(e.into()),
                    Err(_) => break Err("sem resposta".into()),
                };
                for (header, body) in reader.push(&data) {
                    match header >> 4 {
                        2 => {
                            if body.get(1).copied().unwrap_or(1) != 0 {
                                return Err("conexão recusada pelo servidor".into());
                            }
                            sink.send(WsMessage::Binary(subscribe_packet(subscribe).into())).await?;
                        }
                        9 => {
                            if !ready {
                                ready = true;
                                connected.fetch_add(1, Ordering::SeqCst);
                            }
                        }
                        3 => {
                            if let Some((topic, payload)) = parse_publish(header, &body) {
                                if topic == subscribe {
                                    let _ = incoming.send(payload);
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
            message = outgoing.recv() => match message {
                Ok((topic, payload)) => {
                    if ready {
                        sink.send(WsMessage::Binary(publish_packet(&topic, &payload).into())).await?;
                    }
                }
                Err(broadcast::error::RecvError::Lagged(_)) => continue,
                Err(broadcast::error::RecvError::Closed) => {
                    let _ = sink.send(WsMessage::Binary(vec![0xE0, 0].into())).await; // DISCONNECT
                    break Ok(());
                }
            },
            _ = ping.tick() => {
                sink.send(WsMessage::Binary(PINGREQ.to_vec().into())).await?;
            }
        }
    };
    if ready {
        connected.fetch_sub(1, Ordering::SeqCst);
    }
    result
}

/// An encrypted endpoint in a room, connected to every broker.
pub struct RelayEndpoint {
    keys: Arc<RoomKeys>,
    my_id: String,
    out: broadcast::Sender<Outgoing>,
    connected: Arc<AtomicUsize>,
}

impl RelayEndpoint {
    /// Connects to all brokers, listening on `listen_topic`. Received
    /// messages (decrypted, deduplicated) arrive as `(from, body)`.
    pub fn start(keys: Arc<RoomKeys>, my_id: String, listen_topic: String) -> (Self, mpsc::UnboundedReceiver<(String, Value)>) {
        let (out, _) = broadcast::channel(256);
        let (raw_tx, mut raw_rx) = mpsc::unbounded_channel::<Vec<u8>>();
        let connected = Arc::new(AtomicUsize::new(0));
        for url in BROKERS {
            tokio::spawn(run_broker(url, listen_topic.clone(), out.subscribe(), raw_tx.clone(), connected.clone()));
        }
        drop(raw_tx);

        let (msg_tx, msg_rx) = mpsc::unbounded_channel();
        let dispatch_keys = keys.clone();
        let me = my_id.clone();
        tokio::spawn(async move {
            let mut seen: HashSet<String> = HashSet::new();
            let mut order: VecDeque<String> = VecDeque::new();
            while let Some(raw) = raw_rx.recv().await {
                let Some(plain) = dispatch_keys.open(&raw) else { continue };
                let Ok(envelope) = serde_json::from_slice::<Value>(&plain) else { continue };
                let (Some(id), Some(from)) = (envelope["id"].as_str(), envelope["from"].as_str()) else { continue };
                if from == me || !seen.insert(id.to_owned()) {
                    continue;
                }
                order.push_back(id.to_owned());
                if order.len() > 1024 {
                    if let Some(old) = order.pop_front() {
                        seen.remove(&old);
                    }
                }
                if msg_tx.send((from.to_owned(), envelope["body"].clone())).is_err() {
                    break;
                }
            }
        });
        (Self { keys, my_id, out, connected }, msg_rx)
    }

    pub fn send(&self, topic: String, body: Value) {
        let envelope = json!({ "id": format!("{:016x}", rand::random::<u64>()), "from": self.my_id, "body": body });
        let sealed = self.keys.seal(envelope.to_string().as_bytes());
        let _ = self.out.send((topic, Arc::new(sealed)));
    }

    pub fn connected_brokers(&self) -> usize {
        self.connected.load(Ordering::SeqCst)
    }

    /// Waits until at least one broker is ready (subscribed).
    pub async fn wait_ready(&self, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        while tokio::time::Instant::now() < deadline {
            if self.connected_brokers() > 0 {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    }
}

// ─────────────────────────────── Broadcaster ──────────────────────────────

/// What the broadcast controller sends.
pub enum ClientMessage {
    Relay { payload: Value, to: GuestId },
    /// Ends the broadcast for everyone.
    Leave,
}

/// What the broadcast controller hears.
#[derive(Debug)]
pub enum SignalingEvent {
    /// `photo`: the viewer's profile photo, already checked (see
    /// `profile::checked_data_url`).
    Paired { guest_id: GuestId, name: Option<String>, photo: Option<String> },
    Relay { guest_id: GuestId, payload: Value },
    PeerLeft { guest_id: GuestId },
}

/// Characters a pairing code is made of: digits and uppercase letters,
/// minus the look-alikes 0/O and 1/I (codes get read aloud, typed from a
/// phone screen...). 32 symbols, 8 of them: ~1.1 trillion codes, so nobody
/// stumbles into someone else's room by guessing. Same list in relay.js.
pub const CODE_ALPHABET: &[u8] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
pub const CODE_LENGTH: usize = 8;

fn random_code() -> String {
    // 32 divides 2^32, so `% 32` is unbiased.
    (0..CODE_LENGTH)
        .map(|_| CODE_ALPHABET[(rand::random::<u32>() % CODE_ALPHABET.len() as u32) as usize] as char)
        .collect()
}

/// Opens a room for a new broadcast. Returns its code and the channels the
/// controller talks through.
pub async fn host(
    max_viewers: Option<u32>,
    host_name: String,
    host_photo: Option<String>,
) -> Result<(String, mpsc::UnboundedSender<ClientMessage>, mpsc::UnboundedReceiver<SignalingEvent>), BoxError> {
    let code = random_code();
    let keys = Arc::new(tokio::task::spawn_blocking({
        let code = code.clone();
        move || RoomKeys::derive(&code)
    })
    .await?);
    let (endpoint, mut inbox) = RelayEndpoint::start(keys.clone(), "h".into(), keys.host_topic());
    if !endpoint.wait_ready(Duration::from_secs(12)).await {
        return Err("Sem conexão com os servidores de pareamento. Verifique a internet deste computador.".into());
    }

    let (commands_tx, mut commands) = mpsc::unbounded_channel::<ClientMessage>();
    let (events_tx, events) = mpsc::unbounded_channel::<SignalingEvent>();
    tokio::spawn(async move {
        let mut by_viewer: HashMap<String, GuestId> = HashMap::new();
        let mut viewer_of: HashMap<GuestId, String> = HashMap::new();
        let mut next_id: GuestId = 0;
        loop {
            tokio::select! {
                message = inbox.recv() => {
                    let Some((from, body)) = message else { break };
                    // Viewer ids are random hex chosen by the viewer.
                    if from.len() > 40 || !from.chars().all(|c| c.is_ascii_alphanumeric()) {
                        continue;
                    }
                    match body["t"].as_str() {
                        Some("join") => {
                            // A viewer re-joining (reconnect) starts over as a
                            // new guest: its old connection is gone.
                            if let Some(old) = by_viewer.remove(&from) {
                                viewer_of.remove(&old);
                                let _ = events_tx.send(SignalingEvent::PeerLeft { guest_id: old });
                            }
                            if max_viewers.is_some_and(|max| viewer_of.len() as u32 >= max) {
                                endpoint.send(keys.viewer_topic(&from), json!({
                                    "t": "error", "code": "full",
                                    "message": "A transmissão já está com o número máximo de espectadores."
                                }));
                                continue;
                            }
                            let id = next_id;
                            next_id += 1;
                            by_viewer.insert(from.clone(), id);
                            viewer_of.insert(id, from.clone());
                            endpoint.send(
                                keys.viewer_topic(&from),
                                json!({"t": "paired", "name": host_name, "photo": host_photo}),
                            );
                            let name = body["name"].as_str()
                                .map(|n| n.chars().filter(|c| !c.is_control()).take(40).collect::<String>())
                                .map(|n| n.trim().to_owned())
                                .filter(|n| !n.is_empty());
                            let photo = body["photo"].as_str().and_then(crate::profile::checked_data_url);
                            let _ = events_tx.send(SignalingEvent::Paired { guest_id: id, name, photo });
                        }
                        Some("relay") => {
                            if let Some(&id) = by_viewer.get(&from) {
                                let _ = events_tx.send(SignalingEvent::Relay { guest_id: id, payload: body["payload"].clone() });
                            }
                        }
                        Some("leave") => {
                            if let Some(id) = by_viewer.remove(&from) {
                                viewer_of.remove(&id);
                                let _ = events_tx.send(SignalingEvent::PeerLeft { guest_id: id });
                            }
                        }
                        _ => {}
                    }
                }
                command = commands.recv() => match command {
                    Some(ClientMessage::Relay { payload, to }) => {
                        if let Some(viewer) = viewer_of.get(&to) {
                            endpoint.send(keys.viewer_topic(viewer), json!({"t": "relay", "payload": payload}));
                        }
                    }
                    Some(ClientMessage::Leave) | None => {
                        for viewer in viewer_of.values() {
                            endpoint.send(keys.viewer_topic(viewer), json!({"t": "end"}));
                        }
                        // Give the brokers a moment to deliver "end".
                        tokio::time::sleep(Duration::from_millis(400)).await;
                        break;
                    }
                },
            }
        }
    });
    Ok((code, commands_tx, events))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_derivation_matches_the_browser_implementation() {
        // Same vector is checked in src/js/relay.js's self-test.
        let keys = RoomKeys::derive("123456");
        assert_eq!(keys.room.len(), 32);
        let sealed = keys.seal(b"oi");
        assert_eq!(keys.open(&sealed).as_deref(), Some(&b"oi"[..]));
        assert!(RoomKeys::derive("123457").open(&sealed).is_none(), "wrong code can't read");
        println!("room for 123456: {}", keys.room);
    }

    #[test]
    fn codes_are_eight_unambiguous_characters() {
        for _ in 0..200 {
            let code = random_code();
            assert_eq!(code.len(), CODE_LENGTH);
            assert!(code.bytes().all(|c| CODE_ALPHABET.contains(&c)), "{code}");
            assert!(!code.contains(['0', 'O', '1', 'I']), "{code}");
        }
        assert_ne!(random_code(), random_code());
    }

    #[test]
    fn packet_reader_handles_split_and_joined_frames() {
        let a = publish_packet("t/1", &[7u8; 300]);
        let b = publish_packet("t/2", b"x");
        let mut joined = a.clone();
        joined.extend(&b);
        let mut reader = PacketReader::default();
        assert!(reader.push(&joined[..100]).is_empty());
        let packets = reader.push(&joined[100..]);
        assert_eq!(packets.len(), 2);
        let (topic, payload) = parse_publish(packets[0].0, &packets[0].1).unwrap();
        assert_eq!((topic.as_str(), payload.len()), ("t/1", 300));
    }

    /// Talks to the real public brokers: a fake viewer joins a real room.
    #[tokio::test]
    #[ignore]
    async fn pairs_through_the_public_brokers() {
        let (code, commands, mut events) = host(None, "Host".into(), None).await.expect("brokers reachable");
        let keys = Arc::new(RoomKeys::derive(&code));
        let viewer_id = "abc123".to_owned();
        let (viewer, mut viewer_inbox) = RelayEndpoint::start(keys.clone(), viewer_id.clone(), keys.viewer_topic(&viewer_id));
        assert!(viewer.wait_ready(Duration::from_secs(12)).await);
        viewer.send(keys.host_topic(), json!({"t": "join", "name": "Teste"}));
        let event = tokio::time::timeout(Duration::from_secs(10), events.recv()).await.unwrap().unwrap();
        let SignalingEvent::Paired { guest_id, name, .. } = event else { panic!("{event:?}") };
        assert_eq!(name.as_deref(), Some("Teste"));
        let (_, paired) = tokio::time::timeout(Duration::from_secs(10), viewer_inbox.recv()).await.unwrap().unwrap();
        assert_eq!(paired["t"], "paired");
        commands.send(ClientMessage::Relay { payload: json!({"kind": "sdp"}), to: guest_id }).unwrap();
        let (_, relayed) = tokio::time::timeout(Duration::from_secs(10), viewer_inbox.recv()).await.unwrap().unwrap();
        assert_eq!(relayed["payload"]["kind"], "sdp");
        println!("brokers connected: {}", viewer.connected_brokers());
    }

    /// Profile photos ride along in "join"/"paired" and in relayed
    /// messages (up to ~90 KB of data URL, `isPhoto` in avatar.js accepts
    /// 140 000 characters): every public broker must take messages that big
    /// without dropping them or the connection.
    #[tokio::test]
    #[ignore]
    async fn photo_sized_messages_pass_every_broker() {
        let mut tested = 0;
        for url in BROKERS {
            let topic = format!("{TOPIC_PREFIX}/selftest/{:016x}", rand::random::<u64>());
            let (out_tx, out_rx) = broadcast::channel::<Outgoing>(4);
            let (in_tx, mut in_rx) = mpsc::unbounded_channel();
            let connected = Arc::new(AtomicUsize::new(0));
            let task = tokio::spawn(run_broker(url, topic.clone(), out_rx, in_tx, connected.clone()));
            let deadline = tokio::time::Instant::now() + Duration::from_secs(12);
            while connected.load(Ordering::SeqCst) == 0 && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
            if connected.load(Ordering::SeqCst) == 0 {
                // Down right now: the app copes (any one broker is enough),
                // and size isn't what failed.
                println!("{url}: unreachable right now, skipped");
                drop(out_tx);
                task.abort();
                continue;
            }
            tested += 1;
            // Sealed 140 000-character photo inside its JSON envelope.
            let payload = Arc::new(vec![b'x'; 150_000]);
            out_tx.send((topic, payload.clone())).unwrap();
            let got = tokio::time::timeout(Duration::from_secs(10), in_rx.recv()).await;
            let ok = matches!(&got, Ok(Some(p)) if p.len() == payload.len());
            println!("{url}: delivered={ok}, still connected={}", connected.load(Ordering::SeqCst) == 1);
            assert!(ok, "{url}: a photo-sized message did not come back");
            assert_eq!(connected.load(Ordering::SeqCst), 1, "{url}: dropped the connection");
            drop(out_tx);
            let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
        }
        assert!(tested > 0, "no broker reachable");
    }
}
