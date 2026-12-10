// "Transmitir": start/stop, the pairing code, who is watching, live
// numbers, and the network helpers (router/UPnP status, Windows Firewall).
import { invoke, listenTauriEvent } from "./tauri.js";
import { copyToClipboard } from "./clipboard.js";
import { getSource, describeSource } from "./source-picker.js";
import { getQualitySettings } from "./quality.js";
import { getUserName } from "./name.js";
import { formatCode } from "./relay.js";
import { createAvatar } from "./avatar.js";

const VIEWER_LIMIT_KEY = "ss-viewer-limit";
const MAX_VIEWERS = 99;

const $ = (id) => document.getElementById(id);
let live = false;
let info = null;
/** The settings the running broadcast actually uses (what was last
 *  started or applied, not what the pickers show right now). */
let applied = null;
/** The shared window is minimized (the backend says so as soon as the
 *  broadcast starts — possibly before `start_broadcast` returns). */
let sourcePaused = false;
/** Viewers' photos (from "viewer_joined") and their avatar elements, kept
 *  so the list, redrawn every second, doesn't rebuild the images. */
const viewerPhotos = new Map();
const viewerAvatars = new Map();

function setStatus(text, kind = "") {
  const el = $("broadcast-status");
  el.textContent = text;
  el.className = "status" + (kind ? ` is-${kind}` : "");
}

/** "Ao vivo", or "Pausada" while the shared window is minimized. */
function showLiveStatus() {
  if (sourcePaused) setStatus("Pausada: a janela está minimizada. Quem assiste vê “Transmissão pausada”.", "warn");
  // After a page reload the pickers don't know the running source.
  else setStatus(applied ? `Ao vivo — ${describeSource()}` : "Ao vivo", "success");
}

function clampViewers(value) {
  const n = Math.round(Number(value));
  return Number.isFinite(n) ? Math.min(MAX_VIEWERS, Math.max(1, n)) : null;
}

/** The viewer cap, or null for no cap ("Limitar espectadores" unchecked). */
function maxViewers() {
  if (!$("limit-viewers").checked) return null;
  return clampViewers($("max-viewers-input").value) ?? clampViewers($("max-viewers-slider").value);
}

function collectSettings() {
  const source = getSource();
  if (!source) return null;
  return { source, ...getQualitySettings() };
}

/** True while this PC broadcasts the whole computer's sound — watching
 *  here at the same time would play the sound back into the capture (echo
 *  loop). A single window's sound doesn't include this app's player. */
export function isBroadcastingAudio() {
  const s = applied ?? collectSettings();
  return live && !!s?.audio && s.source.type === "monitor";
}

/** Called by the source/quality pickers whenever something changes. */
export function settingsChanged() {
  if (live) $("apply-broadcast-settings").disabled = false;
}

function setLive(isLive) {
  live = isLive;
  $("live-card").classList.toggle("is-live", isLive);
  $("apply-broadcast-settings").disabled = true;
  if (!isLive) {
    info = null;
    applied = null;
    viewerPhotos.clear();
    viewerAvatars.clear();
    $("firewall-card").hidden = true;
    $("viewer-list").innerHTML = "";
    $("net-status").innerHTML = "";
    for (const id of ["stat-resolution", "stat-fps", "stat-bitrate", "stat-encoder"]) $(id).textContent = "—";
  }
}

function netLine(dotClass, html) {
  const div = document.createElement("div");
  div.className = "net-line";
  div.innerHTML = `<span class="net-dot ${dotClass}"></span><span>${html}</span>`;
  return div;
}

function renderNetwork(internet) {
  const box = $("net-status");
  box.innerHTML = "";
  if (!info) return;
  if (!internet) {
    box.appendChild(netLine("", "Preparando a conexão pela internet…"));
  } else if (internet.status === "open") {
    box.appendChild(netLine("ok", "Internet pronta: portas abertas no roteador automaticamente."));
  } else if (internet.status === "cgnat") {
    box.appendChild(netLine("warn",
      "Sua operadora usa IP compartilhado (CGNAT). Normalmente conecta assim mesmo; se alguém não conseguir, " +
      "instalem nos dois computadores uma VPN gratuita (Radmin VPN, ZeroTier ou Tailscale) — o app usa ela sozinho."));
  } else {
    box.appendChild(netLine("ok", "Internet pronta."));
  }
}

function renderStats(stats) {
  const p = stats.pipeline;
  if (p && p.encoder) {
    $("stat-resolution").textContent = `${p.width}×${p.height}`;
    $("stat-fps").textContent = Math.round(p.fps);
    $("stat-bitrate").textContent = `${(p.bitrateKbps / 1000).toFixed(1)} Mb/s`;
    $("stat-bitrate").title = `Alvo: ${(p.targetBitrateKbps / 1000).toFixed(1)} Mbit/s`;
    $("stat-encoder").textContent = encoderLabel(p.encoder);
    $("stat-encoder").title = p.encoder;
  } else {
    $("stat-resolution").textContent = "—";
    $("stat-fps").textContent = "—";
    $("stat-bitrate").textContent = "—";
    $("stat-encoder").textContent = stats.viewers.length ? "iniciando…" : "em espera";
  }

  const list = $("viewer-list");
  list.innerHTML = "";
  for (const v of stats.viewers) {
    const li = document.createElement("li");
    const quality = !v.connected ? "bad" : v.lossPercent > 5 || v.limitKbps ? "warn" : "ok";
    const meta = !v.connected
      ? "conectando…"
      : [
          `${(v.sendKbps / 1000).toFixed(1)} Mb/s`,
          v.lossPercent > 0.5 ? `perda ${v.lossPercent.toFixed(1)}%` : null,
          v.limitKbps ? `rede limita a ${(v.limitKbps / 1000).toFixed(1)} Mb/s` : null,
        ].filter(Boolean).join(" · ");
    li.innerHTML = `<span class="viewer-name"></span><span class="viewer-meta"></span><span class="net-dot ${quality}"></span>`;
    if (!viewerAvatars.has(v.id)) viewerAvatars.set(v.id, createAvatar(v.name, viewerPhotos.get(v.id), 30));
    li.prepend(viewerAvatars.get(v.id));
    li.querySelector(".viewer-name").textContent = v.name;
    li.querySelector(".viewer-meta").textContent = meta;
    list.appendChild(li);
  }
  const n = stats.viewers.length;
  $("viewers-title").textContent = n === 0 ? "Ninguém assistindo ainda" : n === 1 ? "1 pessoa assistindo" : `${n} pessoas assistindo`;
}

function encoderLabel(name) {
  if (name.includes("nvenc")) return "NVIDIA (GPU)";
  if (name.includes("amf")) return "AMD (GPU)";
  if (name.includes("qsv")) return "Intel (GPU)";
  if (name.includes("mf")) return "Windows (GPU)";
  return "Processador";
}

async function start() {
  const settings = collectSettings();
  if (!settings) {
    setStatus("Escolha uma janela na lista antes de iniciar.", "error");
    return;
  }
  const button = $("start-broadcast");
  button.disabled = true;
  sourcePaused = false;
  setStatus("Conectando à internet…");
  try {
    const started = await invoke("start_broadcast", { settings, name: getUserName(), maxViewers: maxViewers() });
    applied = settings;
    showLive(started);
  } catch (err) {
    setStatus(String(err), "error");
  } finally {
    button.disabled = false;
  }
}

async function stop() {
  $("stop-broadcast").disabled = true;
  try {
    await invoke("stop_broadcast");
  } finally {
    $("stop-broadcast").disabled = false;
    setLive(false);
    setStatus("");
  }
}

async function apply() {
  const settings = collectSettings();
  if (!settings) {
    setStatus("Escolha uma janela na lista.", "error");
    return;
  }
  $("apply-broadcast-settings").disabled = true;
  try {
    await invoke("apply_broadcast_settings", { settings });
    applied = settings;
    showLiveStatus();
  } catch (err) {
    setStatus(String(err), "error");
  }
}

async function checkFirewall() {
  try {
    $("firewall-card").hidden = await invoke("firewall_status");
  } catch {
    $("firewall-card").hidden = true;
  }
}

async function fixFirewall() {
  const status = $("firewall-status");
  status.textContent = "Aguardando a permissão do Windows…";
  status.className = "status";
  try {
    const ok = await invoke("fix_firewall");
    status.textContent = ok ? "Liberado!" : "Não confirmado — tente de novo.";
    status.className = "status " + (ok ? "is-success" : "is-error");
    if (ok) setTimeout(() => ($("firewall-card").hidden = true), 2500);
  } catch (err) {
    status.textContent = String(err);
    status.className = "status is-error";
  }
}

function onEvent(event) {
  switch (event.type) {
    case "stats":
      if (live) renderStats(event);
      break;
    case "internet_access":
      if (live) renderNetwork(event);
      break;
    case "warning":
      setStatus(event.message, "error");
      break;
    case "viewer_joined":
      if (event.photo) viewerPhotos.set(event.id, event.photo);
      viewerAvatars.delete(event.id);
      break;
    case "viewer_left":
      viewerPhotos.delete(event.id);
      viewerAvatars.delete(event.id);
      break;
    case "source_paused":
      sourcePaused = event.paused;
      if (live) showLiveStatus();
      break;
    case "ended":
      if (live) {
        setLive(false);
        setStatus(event.reason);
      }
      break;
    default:
      break;
  }
}

/** Shows a broadcast as live (after starting it, or after the page
 *  reloaded while it kept running in the backend). */
function showLive(broadcastInfo) {
  info = broadcastInfo;
  $("share-code").textContent = formatCode(info.code);
  setLive(true);
  renderNetwork(null);
  showLiveStatus();
  checkFirewall();
}

function setupViewerLimit() {
  const checkbox = $("limit-viewers");
  const slider = $("max-viewers-slider");
  const input = $("max-viewers-input");
  localStorage.removeItem("ss-max-viewers"); // old 1/2/5/10/∞ slider
  try {
    const saved = JSON.parse(localStorage.getItem(VIEWER_LIMIT_KEY) || "null");
    if (saved) {
      checkbox.checked = !!saved.on;
      const n = clampViewers(saved.max);
      if (n) slider.value = input.value = String(n);
    }
  } catch {
    /* ignore a corrupt value */
  }
  const save = () =>
    localStorage.setItem(VIEWER_LIMIT_KEY, JSON.stringify({ on: checkbox.checked, max: clampViewers(slider.value) }));
  const showRow = () => ($("viewer-limit-row").hidden = !checkbox.checked);

  checkbox.addEventListener("change", () => {
    showRow();
    save();
  });
  slider.addEventListener("input", () => {
    input.value = slider.value;
    save();
  });
  // Typing: follow along while the number is valid, tidy up when leaving.
  input.addEventListener("input", () => {
    const n = Number(input.value);
    if (Number.isInteger(n) && n >= 1 && n <= MAX_VIEWERS) {
      slider.value = String(n);
      save();
    }
  });
  input.addEventListener("change", () => {
    const n = clampViewers(input.value) ?? Number(slider.value);
    input.value = slider.value = String(n);
    save();
  });
  showRow();
}

export function setupBroadcast() {
  setupViewerLimit();
  invoke("current_broadcast")
    .then((running) => {
      if (!running || live) return;
      showLive(running);
      if (running.internet) renderNetwork(running.internet);
    })
    .catch(() => {});

  $("start-broadcast").addEventListener("click", start);
  $("stop-broadcast").addEventListener("click", stop);
  $("apply-broadcast-settings").addEventListener("click", apply);
  $("copy-share-code").addEventListener("click", (e) => info && copyToClipboard(info.code, e.currentTarget));
  $("fix-firewall").addEventListener("click", fixFirewall);
  listenTauriEvent?.("broadcast-event", (e) => onEvent(e.payload));
}
