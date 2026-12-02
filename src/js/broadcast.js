// "Transmitir": start/stop, the pairing code, who is watching, live
// numbers, and the network helpers (router/UPnP status, Windows Firewall).
import { invoke, listenTauriEvent } from "./tauri.js";
import { copyToClipboard } from "./clipboard.js";
import { getSource, describeSource } from "./source-picker.js";
import { getQualitySettings } from "./quality.js";
import { getUserName } from "./name.js";
import { formatCode } from "./relay.js";

// Slider stops for "Máximo de espectadores" (null = no cap).
const MAX_VIEWERS_STOPS = [1, 2, 5, 10, null];

const $ = (id) => document.getElementById(id);
let live = false;
let info = null;

function setStatus(text, kind = "") {
  const el = $("broadcast-status");
  el.textContent = text;
  el.className = "status" + (kind ? ` is-${kind}` : "");
}

function maxViewers() {
  return MAX_VIEWERS_STOPS[Number($("max-viewers-slider").value)];
}

function collectSettings() {
  const source = getSource();
  if (!source) return null;
  return { source, ...getQualitySettings() };
}

/** True while this PC broadcasts with sound — watching here at the same
 *  time would play the sound back into the capture (echo loop). */
export function isBroadcastingAudio() {
  return live && getQualitySettings().audio;
}

/** Called by the source/quality pickers whenever something changes. */
export function settingsChanged() {
  if (live) $("apply-broadcast-settings").disabled = false;
}

function setLive(isLive) {
  live = isLive;
  $("broadcast-idle").hidden = isLive;
  $("broadcast-live").hidden = !isLive;
  $("apply-broadcast-settings").disabled = true;
  if (!isLive) {
    info = null;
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
    li.innerHTML = `<span class="net-dot ${quality}"></span><span class="viewer-name"></span><span class="viewer-meta"></span>`;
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
  setStatus("Conectando à internet…");
  try {
    showLive(await invoke("start_broadcast", { settings, name: getUserName(), maxViewers: maxViewers() }));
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
    setStatus(`Ao vivo — ${describeSource()}`, "success");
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
  setStatus("Ao vivo", "success");
  checkFirewall();
}

export function setupBroadcast() {
  const slider = $("max-viewers-slider");
  const saved = localStorage.getItem("ss-max-viewers");
  if (saved !== null && saved >= 0 && saved < MAX_VIEWERS_STOPS.length) slider.value = saved;
  const updateSlider = () => {
    const v = maxViewers();
    $("max-viewers-value").textContent = v == null ? "Ilimitado" : String(v);
    localStorage.setItem("ss-max-viewers", slider.value);
  };
  slider.addEventListener("input", updateSlider);
  updateSlider();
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
