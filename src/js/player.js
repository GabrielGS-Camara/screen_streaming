// Viewer: receives the broadcast with the browser engine's own WebRTC
// (WebView2 inside the app, or Chrome/Edge/Firefox with viewer.html).
// Shared by the app's "Assistir" tab and by viewer.html, so both behave
// exactly the same. Pairing (finding the broadcaster by its code and
// exchanging the connection details) goes through relay.js, as do the
// broadcaster's small session messages (pause, viewer list, photos).
//
// Why native WebRTC instead of decoding in Rust (the old design): the
// browser decodes H.264 on the GPU, has a real jitter buffer, recovers
// from packet loss (NACK, keyframe requests), keeps audio and video in
// sync and draws straight to the screen. The old path decoded on the CPU,
// re-encoded every frame to JPEG and pushed it through a local HTTP
// server into an <img> — that, plus an unbounded frame queue, was the main
// source of the freezes and growing delay.

import { ViewerRelay, randomHex, findCode, formatCode } from './relay.js';
import { invoke } from './tauri.js';
import { isPhoto } from './avatar.js';

const RECONNECT_DELAYS_MS = [1000, 2000, 3000, 5000, 5000, 8000, 10000];

/** Finds the pairing code in typed/pasted text (see relay.js). */
export const parseCode = findCode;
export { formatCode };

/** Builds the player markup inside `container` and returns its parts.
 *  Controls overlay the video and hide while the mouse is still. */
export function createPlayerView(container) {
  container.classList.add('sp-player', 'sp-empty');
  container.innerHTML = `
    <video class="sp-video" autoplay playsinline></video>
    <div class="sp-message" data-role="message"></div>
    <div class="sp-paused" data-role="paused" role="status" hidden>
      <span class="sp-paused-icon" aria-hidden="true"></span>
      <strong>Transmissão pausada</strong>
      <span>Quem está transmitindo minimizou a janela. A imagem volta sozinha quando ela for aberta de novo.</span>
    </div>
    <button type="button" class="sp-unmute" data-role="unmute" hidden>🔊 Clique para ativar o som</button>
    <pre class="sp-stats" data-role="stats" hidden></pre>
    <div class="sp-controls" data-role="controls">
      <button type="button" class="sp-btn" data-role="mute" title="Mudo (M)" aria-label="Mudo">🔊</button>
      <input type="range" class="sp-volume" data-role="volume" min="0" max="100" value="100" title="Volume (↑/↓)" aria-label="Volume" />
      <span class="sp-spacer"></span>
      <label class="sp-mode" title="Fluidez: um pouco mais de atraso, imagem sem engasgos. Baixo atraso: o mais imediato possível.">
        <select data-role="mode" aria-label="Modo de reprodução">
          <option value="smooth">Fluidez</option>
          <option value="low">Baixo atraso</option>
        </select>
      </label>
      <button type="button" class="sp-btn" data-role="stats-toggle" title="Estatísticas (S)" aria-label="Estatísticas">📊</button>
      <button type="button" class="sp-btn" data-role="fullscreen" title="Tela cheia (F)" aria-label="Tela cheia">⛶</button>
    </div>`;
  const q = (role) => container.querySelector(`[data-role="${role}"]`);
  const view = {
    container,
    video: container.querySelector('video'),
    message: q('message'),
    paused: q('paused'),
    unmute: q('unmute'),
    stats: q('stats'),
    controls: q('controls'),
    mute: q('mute'),
    volume: q('volume'),
    mode: q('mode'),
    statsToggle: q('stats-toggle'),
    fullscreen: q('fullscreen'),
  };

  const savedVolume = Number(localStorage.getItem('sp-volume') ?? 100);
  view.volume.value = String(savedVolume);
  view.video.volume = savedVolume / 100;
  view.mode.value = localStorage.getItem('sp-mode') || 'smooth';
  view.stats.hidden = localStorage.getItem('sp-stats') !== '1';

  const syncMute = () => {
    const silent = view.video.muted || view.video.volume === 0;
    view.mute.textContent = silent ? '🔇' : '🔊';
    view.mute.title = silent ? 'Ativar som (M)' : 'Mudo (M)';
    // The "click to enable sound" pill only matters while muted.
    if (!view.video.muted) view.unmute.hidden = true;
  };
  const setVolume = (percent) => {
    const v = Math.max(0, Math.min(100, Math.round(percent)));
    view.volume.value = String(v);
    view.video.volume = v / 100;
    view.video.muted = false;
    localStorage.setItem('sp-volume', String(v));
    syncMute();
  };
  view.volume.addEventListener('input', () => setVolume(Number(view.volume.value)));
  const toggleMute = () => {
    if (view.video.muted || view.video.volume === 0) {
      // Unmuting with the slider at zero would stay silent.
      if (view.video.volume === 0) setVolume(50);
      view.video.muted = false;
      view.video.play().catch(() => {});
    } else {
      view.video.muted = true;
    }
    syncMute();
  };
  view.mute.addEventListener('click', toggleMute);
  view.unmute.addEventListener('click', () => {
    view.video.muted = false;
    view.video.play().catch(() => {});
    syncMute();
  });
  view.statsToggle.addEventListener('click', () => {
    view.stats.hidden = !view.stats.hidden;
    localStorage.setItem('sp-stats', view.stats.hidden ? '0' : '1');
  });
  const toggleFullscreen = () => {
    if (document.fullscreenElement) document.exitFullscreen().catch(() => {});
    else container.requestFullscreen().catch(() => {});
  };
  view.fullscreen.addEventListener('click', toggleFullscreen);
  view.video.addEventListener('dblclick', toggleFullscreen);
  view.toggleFullscreen = toggleFullscreen;
  document.addEventListener('fullscreenchange', () => {
    const on = document.fullscreenElement === container;
    view.fullscreen.textContent = on ? '🗗' : '⛶';
    view.fullscreen.title = on ? 'Sair da tela cheia (F ou Esc)' : 'Tela cheia (F)';
    // Inside the app, HTML fullscreen only fills the window: make the
    // window itself fullscreen too (no-op in a browser).
    invoke('set_window_fullscreen', { fullscreen: !!document.fullscreenElement }).catch(() => {});
  });

  // Auto-hide controls and cursor while watching.
  let hideTimer = null;
  const showControls = () => {
    container.classList.remove('sp-idle');
    clearTimeout(hideTimer);
    hideTimer = setTimeout(() => container.classList.add('sp-idle'), 2500);
  };
  container.addEventListener('mousemove', showControls);
  container.addEventListener('pointerdown', showControls);
  container.addEventListener('focusin', showControls);
  container.addEventListener('mouseleave', () => {
    if (!container.contains(document.activeElement)) container.classList.add('sp-idle');
  });
  showControls();

  view.keyHandler = (e) => {
    if (e.ctrlKey || e.altKey || e.metaKey || e.repeat && !['ArrowUp', 'ArrowDown'].includes(e.key)) return;
    const t = e.target;
    // Typing in a text field (name, code) — not a shortcut. The player's
    // own slider/menu/buttons don't block shortcuts.
    const typing = t && (t.isContentEditable || t.tagName === 'TEXTAREA'
      || (t.tagName === 'INPUT' && !['range', 'checkbox', 'radio', 'button'].includes(t.type)));
    if (typing) return;
    const visible = document.fullscreenElement === container || (container.isConnected && container.offsetParent !== null);
    if (!visible) return;
    const key = e.key.toLowerCase();
    if (key === 'f') toggleFullscreen();
    else if (key === 'm') toggleMute();
    else if (key === 's') view.statsToggle.click();
    else if ((key === 'arrowup' || key === 'arrowdown') && t?.tagName !== 'INPUT' && t?.tagName !== 'SELECT') {
      e.preventDefault();
      setVolume(Number(view.volume.value) + (key === 'arrowup' ? 5 : -5));
    } else {
      return;
    }
    showControls();
  };
  document.addEventListener('keydown', view.keyHandler);
  view.syncMute = syncMute;
  return view;
}

/** One viewing session, with automatic reconnection. */
export class StreamPlayer {
  /**
   * @param {object} view from createPlayerView
   * @param {object} callbacks { onStatus(state, text), onEnded(reason),
   *   onPaired(hostName, hostPhoto), onViewers([{ id, name, photo, you }]) }
   */
  constructor(view, callbacks = {}) {
    this.view = view;
    this.cb = callbacks;
    this.relay = null;
    this.viewerId = randomHex(8);
    this.pc = null;
    this.pendingCandidates = [];
    this.stopped = true;
    this.attempt = 0;
    this.statsTimer = null;
    this.lastStats = null;
    this.target = null;
    this.hasPlayed = false;
    this.stateSeq = -1;
    this.viewers = [];
    this.you = null;
    this.photos = new Map(); // viewer id → photo (data: URL)
    this.photoAsked = new Map(); // viewer id → when it was last asked for
    view.mode.addEventListener('change', () => {
      localStorage.setItem('sp-mode', view.mode.value);
      this.applyLatencyMode();
    });
  }

  status(state, text) {
    this.view.message.textContent = state === 'playing' ? '' : text;
    this.view.message.hidden = state === 'playing';
    this.cb.onStatus?.(state, text);
  }

  /** target: { code, name, photo } */
  start(target) {
    this.stop(true);
    this.target = target;
    this.stopped = false;
    this.attempt = 0;
    this.connect();
  }

  async connect() {
    if (this.stopped) return;
    const { code, name, photo } = this.target;
    this.status('connecting', this.attempt ? 'Reconectando…' : 'Procurando a transmissão…');
    this.closeRelay();
    const relay = new ViewerRelay(code, this.viewerId, (body) => this.onSignal(relay, body));
    this.relay = relay;
    this.paired = false;
    // A new connection starts from scratch: the broadcaster sends the
    // pause state and the viewer list again.
    this.stateSeq = -1;
    this.showPaused(false);
    this.viewers = [];
    this.you = null;
    this.photos.clear();
    this.photoAsked.clear();
    this.cb.onViewers?.([]);
    try {
      await relay.open();
    } catch (e) {
      if (this.relay !== relay) return;
      const why = String(e?.message || e);
      this.fail(why === 'timeout'
        ? 'Sem conexão com os servidores de pareamento. Confira a internet deste computador.'
        : why, true);
      return;
    }
    if (this.relay !== relay || this.stopped) return;
    // "join" is repeated until the broadcaster answers: the public servers
    // don't keep messages, and one may be lost while a link reconnects.
    for (let i = 0; i < 6 && this.relay === relay && !this.paired; i++) {
      relay.send({ t: 'join', name: name || undefined, photo: isPhoto(photo) ? photo : undefined });
      await new Promise((r) => setTimeout(r, 2000));
    }
    if (this.relay === relay && !this.paired && !this.stopped) {
      this.fail('Transmissão não encontrada. Confira o código e se a transmissão ainda está ao vivo.', true);
    }
  }

  async onSignal(relay, msg) {
    if (this.relay !== relay || this.stopped) return;
    if (msg.t === 'paired') {
      if (this.paired) return;
      this.paired = true;
      const who = msg.name ? ` de ${msg.name}` : '';
      this.cb.onPaired?.(msg.name || null, isPhoto(msg.photo) ? msg.photo : null);
      this.status('connecting', `Transmissão${who} encontrada, preparando o vídeo…`);
      this.createPeer();
    } else if (msg.t === 'relay' && msg.payload?.kind === 'state') {
      this.setPaused(msg.payload);
    } else if (msg.t === 'relay' && msg.payload?.kind === 'viewers') {
      this.setViewers(msg.payload);
    } else if (msg.t === 'relay' && msg.payload?.kind === 'photo') {
      const { id, photo } = msg.payload;
      if (Number.isInteger(id) && isPhoto(photo)) {
        this.photos.set(id, photo);
        this.emitViewers();
      }
    } else if (msg.t === 'relay') {
      if (!this.paired) {
        // The offer overtook "paired" through a faster server.
        this.paired = true;
        this.createPeer();
      }
      await this.onRelay(msg.payload);
    } else if (msg.t === 'end') {
      this.fail('A transmissão foi encerrada por quem estava transmitindo.', false);
    } else if (msg.t === 'error') {
      this.fail(msg.message || 'Erro ao conectar.', false);
    }
  }

  /** "Transmissão pausada" while the broadcaster's shared window is
   *  minimized. The broadcaster repeats the state every few seconds; `seq`
   *  keeps an older repeat (through a slower server) from undoing a newer
   *  change. */
  setPaused({ paused, seq }) {
    if (typeof seq !== 'number' || seq < this.stateSeq) return;
    this.stateSeq = seq;
    this.showPaused(!!paused);
  }

  /** "Espectadores:" — names come in a small list (repeated every few
   *  seconds); photos arrive once each, and a missing one is asked for. */
  setViewers({ you, viewers }) {
    if (!Array.isArray(viewers)) return;
    this.you = Number.isInteger(you) ? you : null;
    this.viewers = viewers
      .filter((v) => Number.isInteger(v?.id) && typeof v.name === 'string')
      .map((v) => ({ id: v.id, name: v.name.slice(0, 40), hasPhoto: !!v.hasPhoto }));
    const now = performance.now();
    for (const v of this.viewers) {
      if (!v.hasPhoto || v.id === this.you || this.photos.has(v.id)) continue;
      // Photos are sent right when someone joins: give one a moment to
      // arrive before asking for it again.
      if (!this.photoAsked.has(v.id)) {
        this.photoAsked.set(v.id, now);
        continue;
      }
      if (now - this.photoAsked.get(v.id) < 4000) continue;
      this.photoAsked.set(v.id, now);
      this.sendRelay({ kind: 'need_photo', id: v.id });
    }
    this.emitViewers();
  }

  emitViewers() {
    const own = isPhoto(this.target?.photo) ? this.target.photo : null;
    this.cb.onViewers?.(this.viewers.map((v) => ({
      id: v.id,
      name: v.name,
      you: v.id === this.you,
      photo: v.id === this.you ? own : this.photos.get(v.id) ?? null,
    })));
  }

  showPaused(paused) {
    this.view.paused.hidden = !paused;
    this.view.container.classList.toggle('sp-is-paused', paused);
  }

  sendRelay(payload) {
    this.relay?.send({ t: 'relay', payload });
  }

  createPeer() {
    this.closePeer();
    const pc = new RTCPeerConnection({
      iceServers: [{ urls: ['stun:stun.l.google.com:19302', 'stun:stun.cloudflare.com:3478'] }],
      bundlePolicy: 'max-bundle',
    });
    this.pc = pc;
    this.pendingCandidates = [];
    const stream = new MediaStream();
    pc.ontrack = (event) => {
      stream.addTrack(event.track);
      this.applyLatencyMode();
      const video = this.view.video;
      if (video.srcObject !== stream) video.srcObject = stream;
      this.view.container.classList.remove('sp-empty');
      this.play();
    };
    pc.onicecandidate = (event) => {
      if (event.candidate) this.sendRelay({ kind: 'ice_candidate', ...event.candidate.toJSON() });
    };
    pc.onconnectionstatechange = () => {
      if (this.pc !== pc) return;
      if (pc.connectionState === 'connected') {
        this.attempt = 0;
        this.startStats();
      } else if (pc.connectionState === 'failed') {
        this.scheduleReconnect();
      }
    };
    this.view.video.onplaying = () => this.status('playing', '');
    this.view.video.onwaiting = () => this.status('buffering', 'Carregando…');
  }

  async onRelay(payload) {
    const pc = this.pc;
    if (!pc || !payload) return;
    try {
      if (payload.kind === 'sdp' && payload.type === 'offer') {
        if (pc.remoteDescription) return; // duplicate offer
        await pc.setRemoteDescription({ type: 'offer', sdp: payload.sdp });
        const answer = await pc.createAnswer();
        await pc.setLocalDescription(answer);
        this.sendRelay({ kind: 'sdp', type: 'answer', sdp: answer.sdp });
        // Candidates that arrived before the offer (messages can overtake
        // each other through different servers).
        const pending = this.pendingCandidates;
        this.pendingCandidates = [];
        for (const c of pending) await pc.addIceCandidate(c).catch(() => {});
      } else if (payload.kind === 'ice_candidate' && payload.candidate) {
        const candidate = {
          candidate: payload.candidate,
          sdpMid: payload.sdpMid ?? null,
          sdpMLineIndex: payload.sdpMLineIndex ?? null,
          usernameFragment: payload.usernameFragment ?? null,
        };
        if (!pc.remoteDescription) this.pendingCandidates.push(candidate);
        else await pc.addIceCandidate(candidate);
      }
    } catch (e) {
      console.warn('signaling error', e);
    }
  }

  play() {
    const video = this.view.video;
    video.play().catch(() => {
      // Autoplay with sound blocked (browser policy): play muted and
      // offer a button to turn the sound on.
      video.muted = true;
      this.view.syncMute();
      this.view.unmute.hidden = false;
      video.play().catch(() => {});
    });
  }

  /** "Fluidez" keeps ~150 ms of buffer to absorb network hiccups (no
   *  stutter); "Baixo atraso" asks for the minimum. */
  applyLatencyMode() {
    if (!this.pc) return;
    const low = this.view.mode.value === 'low';
    for (const receiver of this.pc.getReceivers()) {
      try {
        if ('jitterBufferTarget' in receiver) receiver.jitterBufferTarget = low ? 0 : 150;
        if ('playoutDelayHint' in receiver) receiver.playoutDelayHint = low ? 0 : 0.15;
      } catch { /* not supported */ }
    }
  }

  scheduleReconnect() {
    if (this.stopped) return;
    this.closePeer();
    this.closeRelay();
    const delay = RECONNECT_DELAYS_MS[Math.min(this.attempt, RECONNECT_DELAYS_MS.length - 1)];
    this.attempt += 1;
    if (this.attempt > 20) {
      this.fail('A conexão caiu e não voltou.', false);
      return;
    }
    this.status('reconnecting', `Conexão perdida — reconectando (tentativa ${this.attempt})…`);
    clearTimeout(this.reconnectTimer);
    this.reconnectTimer = setTimeout(() => this.connect(), delay);
  }

  fail(text, retryable) {
    if (retryable && this.attempt > 0) {
      this.scheduleReconnect();
      return;
    }
    this.stop(true);
    this.status('ended', text);
    this.cb.onEnded?.(text);
  }

  startStats() {
    clearInterval(this.statsTimer);
    this.lastStats = null;
    this.statsTimer = setInterval(() => this.updateStats(), 1000);
  }

  async updateStats() {
    const pc = this.pc;
    if (!pc) return;
    let report;
    try { report = await pc.getStats(); } catch { return; }
    let video = null; let pair = null; let audio = null;
    const byId = new Map();
    report.forEach((s) => {
      byId.set(s.id, s);
      if (s.type === 'inbound-rtp' && s.kind === 'video') video = s;
      if (s.type === 'inbound-rtp' && s.kind === 'audio') audio = s;
      if (s.type === 'candidate-pair' && (s.nominated || s.selected) && s.state === 'succeeded') pair = s;
    });
    if (!video) return;
    const prev = this.lastStats;
    this.lastStats = { video, at: performance.now() };
    if (!prev) return;
    const secs = (performance.now() - prev.at) / 1000;
    const kbps = Math.round(((video.bytesReceived - prev.video.bytesReceived) * 8) / secs / 1000);
    const lost = (video.packetsLost ?? 0) - (prev.video.packetsLost ?? 0);
    const received = (video.packetsReceived ?? 0) - (prev.video.packetsReceived ?? 0);
    const lossPct = received + lost > 0 ? (100 * lost) / (received + lost) : 0;
    const emitted = (video.jitterBufferEmittedCount ?? 0) - (prev.video.jitterBufferEmittedCount ?? 0);
    const bufferMs = emitted > 0
      ? Math.round((1000 * ((video.jitterBufferDelay ?? 0) - (prev.video.jitterBufferDelay ?? 0))) / emitted)
      : null;
    let route = '';
    if (pair) {
      const local = byId.get(pair.localCandidateId);
      const remote = byId.get(pair.remoteCandidateId);
      const types = [local?.candidateType, remote?.candidateType];
      const v6 = String(remote?.address ?? remote?.ip ?? '').includes(':');
      route = types.includes('relay') ? 'retransmitida (TURN)'
        : `direta pela internet${v6 ? ' (IPv6)' : ''}`;
    }
    const lines = [
      `${video.frameWidth ?? '?'}×${video.frameHeight ?? '?'} @ ${Math.round(video.framesPerSecond ?? 0)} fps`,
      `Taxa: ${(kbps / 1000).toFixed(1)} Mbit/s`,
      `Perda: ${lossPct.toFixed(1)}%`,
      bufferMs !== null ? `Buffer: ${bufferMs} ms` : null,
      pair?.currentRoundTripTime != null ? `Latência de rede: ${Math.round(pair.currentRoundTripTime * 1000)} ms` : null,
      `Quadros perdidos: ${video.framesDropped ?? 0} · Congelamentos: ${video.freezeCount ?? 0}`,
      video.decoderImplementation ? `Decodificador: ${video.decoderImplementation}${video.powerEfficientDecoder ? ' (GPU)' : ''}` : null,
      route ? `Conexão: ${route}` : null,
      audio ? `Áudio: ${audio.packetsReceived ? 'recebendo' : 'sem áudio'}` : null,
    ].filter(Boolean);
    this.view.stats.textContent = lines.join('\n');
  }

  closePeer() {
    clearInterval(this.statsTimer);
    if (this.pc) {
      this.pc.ontrack = this.pc.onicecandidate = this.pc.onconnectionstatechange = null;
      try { this.pc.close(); } catch { /* already closed */ }
      this.pc = null;
    }
  }

  closeRelay() {
    if (this.relay) {
      this.relay.close();
      this.relay = null;
    }
  }

  stop(silent = false) {
    this.stopped = true;
    clearTimeout(this.reconnectTimer);
    this.closePeer();
    this.closeRelay();
    const video = this.view.video;
    video.onplaying = video.onwaiting = null;
    video.srcObject = null;
    this.view.container.classList.add('sp-empty');
    // Ended/left while in fullscreen: back to the app, where the message
    // and the code box are.
    if (document.fullscreenElement === this.view.container) document.exitFullscreen().catch(() => {});
    this.view.unmute.hidden = true;
    this.showPaused(false);
    this.view.stats.textContent = '';
    if (!silent) this.status('idle', '');
  }
}
