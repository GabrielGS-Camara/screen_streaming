// Pairing over the internet, viewer side — the browser twin of
// src-tauri/src/relay.rs (read that file's header for the why).
//
// Both PCs connect *out* to public MQTT brokers over secure WebSocket and
// talk through a room derived from the 8-character code. Every message is
// encrypted (AES-256-GCM, key derived from the code with PBKDF2), sent
// through every broker at once and deduplicated on arrival. Only the pairing
// and a few small session messages (pause, viewer list, profile photos) go
// through here; video and audio flow directly between the PCs.
//
// Needs WebCrypto, i.e. a secure context: the app's own window
// (tauri.localhost) and any https:// page qualify.

export const BROKERS = [
  'wss://broker.emqx.io:8084/mqtt',
  'wss://broker.hivemq.com:8884/mqtt',
  'wss://test.mosquitto.org:8081/mqtt',
];

const KDF_SALT = 'screen_streaming/relay/v1';
const KDF_ROUNDS = 60000;
const TOPIC_PREFIX = 'ssv1';
const enc = new TextEncoder();
const dec = new TextDecoder();

/** Pairing codes: 8 characters from digits and uppercase letters, minus
 *  the look-alikes 0/O and 1/I. Same list as CODE_ALPHABET in relay.rs. */
export const CODE_ALPHABET = '23456789ABCDEFGHJKLMNPQRSTUVWXYZ';
export const CODE_LENGTH = 8;

const isCode = (s) => s.length === CODE_LENGTH && [...s].every((c) => CODE_ALPHABET.includes(c));

/** "K7PM3QXD" -> "K7PM 3QXD" (easier to read and dictate). */
export function formatCode(code) {
  return code.length > 4 ? `${code.slice(0, 4)} ${code.slice(4)}` : code;
}

/** Finds the code in whatever the user typed or pasted: "k7pm3qxd",
 *  "K7PM 3QXD", "K7PM-3QXD", "Código: K7PM 3QXD, entra lá", "…#K7PM3QXD".
 *  Lowercase is accepted. Returns the code or null. */
export function findCode(text) {
  if (!text) return null;
  const t = String(text).toUpperCase();
  const hash = t.lastIndexOf('#');
  if (hash >= 0) {
    const c = t.slice(hash + 1).replace(/[\s-]/g, '');
    if (isCode(c)) return c;
  }
  const whole = t.replace(/[\s-]/g, '');
  if (isCode(whole)) return whole;
  // Inside a longer message: a standalone 8-character word, else two
  // 4-character words in a row ("K7PM 3QXD") — the last one wins, since
  // codes usually come after words like "código".
  const words = t.split(/[^A-Z0-9]+/).filter(Boolean);
  for (let i = words.length - 1; i >= 0; i--) if (isCode(words[i])) return words[i];
  for (let i = words.length - 2; i >= 0; i--) {
    if (words[i].length === 4 && isCode(words[i] + words[i + 1])) return words[i] + words[i + 1];
  }
  return null;
}

export function randomHex(bytes) {
  const b = crypto.getRandomValues(new Uint8Array(bytes));
  return Array.from(b, (x) => x.toString(16).padStart(2, '0')).join('');
}

/** Room name + AES key for a code. Same output as RoomKeys::derive. */
export async function deriveRoom(code) {
  if (!globalThis.crypto?.subtle) {
    throw new Error('Este navegador não oferece criptografia nesta página (abra-a por https).');
  }
  const material = await crypto.subtle.importKey('raw', enc.encode(code), 'PBKDF2', false, ['deriveBits']);
  const bits = new Uint8Array(await crypto.subtle.deriveBits(
    { name: 'PBKDF2', salt: enc.encode(KDF_SALT), iterations: KDF_ROUNDS, hash: 'SHA-256' },
    material,
    48 * 8,
  ));
  const room = Array.from(bits.slice(0, 16), (x) => x.toString(16).padStart(2, '0')).join('');
  const key = await crypto.subtle.importKey('raw', bits.slice(16), 'AES-GCM', false, ['encrypt', 'decrypt']);
  return { room, key };
}

async function seal(key, text) {
  const nonce = crypto.getRandomValues(new Uint8Array(12));
  const ct = new Uint8Array(await crypto.subtle.encrypt({ name: 'AES-GCM', iv: nonce }, key, enc.encode(text)));
  const out = new Uint8Array(12 + ct.length);
  out.set(nonce);
  out.set(ct, 12);
  return out;
}

async function open(key, data) {
  if (data.length < 28) return null;
  try {
    const pt = await crypto.subtle.decrypt({ name: 'AES-GCM', iv: data.slice(0, 12) }, key, data.slice(12));
    return dec.decode(pt);
  } catch {
    return null; // not for us / wrong code
  }
}

// ── MQTT 3.1.1, QoS 0 only ──────────────────────────────────────────────

function concat(parts) {
  const len = parts.reduce((n, p) => n + p.length, 0);
  const out = new Uint8Array(len);
  let i = 0;
  for (const p of parts) { out.set(p, i); i += p.length; }
  return out;
}

function str(s) {
  const b = enc.encode(s);
  return concat([new Uint8Array([b.length >> 8, b.length & 0xff]), b]);
}

function packet(header, body) {
  const len = [];
  let n = body.length;
  do {
    let byte = n % 128;
    n = Math.floor(n / 128);
    if (n > 0) byte |= 0x80;
    len.push(byte);
  } while (n > 0);
  return concat([new Uint8Array([header, ...len]), body]);
}

const connectPacket = (clientId) =>
  packet(0x10, concat([str('MQTT'), new Uint8Array([4, 0x02, 0, 30]), str(clientId)]));
const subscribePacket = (topic) => packet(0x82, concat([new Uint8Array([0, 1]), str(topic), new Uint8Array([0])]));
const publishPacket = (topic, payload) => packet(0x30, concat([str(topic), payload]));
const PINGREQ = new Uint8Array([0xc0, 0]);

/** Splits a byte stream into MQTT packets. */
class PacketReader {
  constructor() { this.buf = new Uint8Array(0); }
  push(data) {
    this.buf = concat([this.buf, data]);
    const out = [];
    for (;;) {
      if (this.buf.length < 2) break;
      let len = 0; let mult = 1; let i = 1; let complete = false;
      while (i < this.buf.length && i <= 4) {
        const b = this.buf[i++];
        len += (b & 0x7f) * mult;
        mult *= 128;
        if (!(b & 0x80)) { complete = true; break; }
      }
      if (!complete) { if (i > 4) this.buf = new Uint8Array(0); break; }
      if (this.buf.length < i + len) break;
      out.push({ header: this.buf[0], body: this.buf.slice(i, i + len) });
      this.buf = this.buf.slice(i + len);
    }
    return out;
  }
}

function parsePublish(header, body) {
  const tlen = (body[0] << 8) | body[1];
  const topic = dec.decode(body.slice(2, 2 + tlen));
  let rest = 2 + tlen;
  if ((header >> 1) & 3) rest += 2;
  return { topic, payload: body.slice(rest) };
}

/** One broker connection that keeps reconnecting until closed. */
class BrokerLink {
  constructor(url, listenTopic, onPayload, onReady) {
    this.url = url;
    this.listenTopic = listenTopic;
    this.onPayload = onPayload;
    this.onReady = onReady;
    this.ready = false;
    this.closed = false;
    this.backoff = 1000;
    this.connect();
  }

  connect() {
    if (this.closed) return;
    let ws;
    try {
      ws = new WebSocket(this.url, 'mqtt');
    } catch {
      this.retry();
      return;
    }
    ws.binaryType = 'arraybuffer';
    this.ws = ws;
    const reader = new PacketReader();
    ws.onopen = () => ws.send(connectPacket('ssv' + randomHex(8)));
    ws.onmessage = (event) => {
      for (const { header, body } of reader.push(new Uint8Array(event.data))) {
        const type = header >> 4;
        if (type === 2) {
          if (body[1] !== 0) { ws.close(); return; }
          ws.send(subscribePacket(this.listenTopic));
        } else if (type === 9) {
          this.ready = true;
          this.backoff = 1000;
          this.onReady();
        } else if (type === 3) {
          const { topic, payload } = parsePublish(header, body);
          if (topic === this.listenTopic) this.onPayload(payload);
        }
      }
    };
    ws.onclose = ws.onerror = () => {
      if (this.ws !== ws) return;
      this.ws = null;
      this.ready = false;
      this.retry();
    };
    clearInterval(this.pingTimer);
    this.pingTimer = setInterval(() => {
      if (this.ready && ws.readyState === WebSocket.OPEN) ws.send(PINGREQ);
    }, 20000);
  }

  retry() {
    clearInterval(this.pingTimer);
    if (this.closed) return;
    clearTimeout(this.retryTimer);
    this.retryTimer = setTimeout(() => this.connect(), this.backoff);
    this.backoff = Math.min(this.backoff * 2, 20000);
  }

  publish(topic, payload) {
    if (this.ready && this.ws?.readyState === WebSocket.OPEN) this.ws.send(publishPacket(topic, payload));
  }

  close() {
    this.closed = true;
    clearInterval(this.pingTimer);
    clearTimeout(this.retryTimer);
    const ws = this.ws;
    this.ws = null;
    if (ws) {
      ws.onclose = ws.onerror = ws.onmessage = ws.onopen = null;
      try {
        if (ws.readyState === WebSocket.OPEN) ws.send(new Uint8Array([0xe0, 0])); // DISCONNECT
        ws.close();
      } catch { /* ignore */ }
    }
  }
}

/**
 * A viewer's encrypted line to the broadcaster with `code`.
 * `onMessage(body)` receives the broadcaster's messages
 * ({t:"paired"|"relay"|"end"|"error", ...}).
 */
export class ViewerRelay {
  constructor(code, viewerId, onMessage) {
    this.code = code;
    this.id = viewerId;
    this.onMessage = onMessage;
    this.links = [];
    this.seen = new Set();
    this.closed = false;
  }

  /** Connects; resolves once at least one broker is ready. */
  async open(timeoutMs = 12000) {
    const { room, key } = await deriveRoom(this.code);
    if (this.closed) return;
    this.key = key;
    this.hostTopic = `${TOPIC_PREFIX}/${room}/h`;
    const listen = `${TOPIC_PREFIX}/${room}/v/${this.id}`;
    await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('timeout')), timeoutMs);
      const ready = () => { clearTimeout(timer); resolve(); };
      this.links = BROKERS.map((url) => new BrokerLink(url, listen, (p) => this.receive(p), ready));
    });
  }

  async receive(payload) {
    const text = await open(this.key, payload);
    if (!text || this.closed) return;
    let env;
    try { env = JSON.parse(text); } catch { return; }
    if (!env.id || env.from !== 'h' || this.seen.has(env.id)) return;
    this.seen.add(env.id);
    if (this.seen.size > 2000) this.seen.clear();
    this.onMessage(env.body ?? {});
  }

  async send(body) {
    if (!this.key || this.closed) return;
    const sealed = await seal(this.key, JSON.stringify({ id: randomHex(8), from: this.id, body }));
    for (const link of this.links) link.publish(this.hostTopic, sealed);
  }

  close(sayGoodbye = true) {
    if (this.closed) return;
    const finish = () => {
      this.closed = true;
      for (const link of this.links) link.close();
      this.links = [];
    };
    if (sayGoodbye && this.key) {
      this.send({ t: 'leave' }).finally(() => setTimeout(finish, 300));
      // Stop delivering anything to the old session right away.
      this.onMessage = () => {};
    } else {
      finish();
    }
  }
}
