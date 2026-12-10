// What the broadcast sends besides the picture source:
// - the sound ("O que transmitir"): the whole computer's sound for "Tela
//   inteira" (with a choice of output device), only the chosen window's
//   own sound for "Uma janela" (the backend captures just that program);
// - the quality ("Transmissão"): resolution 360p–1080p and 15–120 fps,
//   1080p60 by default. The bitrate is always automatic (see quality.rs).
// Choices are remembered between runs.
import { invoke } from "./tauri.js";
import { sourceType, sourceRefreshRate } from "./source-picker.js";

const AUDIO_KEY = "ss-audio";
const QUALITY_KEY = "ss-stream-quality";
const RESOLUTIONS = [360, 480, 720, 1080];
const FRAME_RATES = [15, 30, 60, 120];

const $ = (id) => document.getElementById(id);
const checkedValue = (name) => Number(document.querySelector(`input[name="${name}"]:checked`)?.value);

export function getQualitySettings() {
  return {
    resolutionHeight: checkedValue("resolution") || 1080,
    fps: checkedValue("fps") || 60,
    audio: $("audio-toggle").checked,
    audioDeviceId: $("audio-device-select").value || null,
  };
}

function save() {
  const s = getQualitySettings();
  localStorage.setItem(AUDIO_KEY, JSON.stringify({ audio: s.audio, audioDeviceId: s.audioDeviceId }));
  localStorage.setItem(QUALITY_KEY, JSON.stringify({ resolutionHeight: s.resolutionHeight, fps: s.fps }));
}

function readJson(key) {
  try {
    return JSON.parse(localStorage.getItem(key) || "null");
  } catch {
    return null;
  }
}

function check(name, value) {
  const input = document.querySelector(`input[name="${name}"][value="${value}"]`);
  if (input) input.checked = true;
}

/** Mirrors `auto_bitrate_bps` in quality.rs, for a 16:9 picture. */
function estimateMbps(height, fps) {
  const pixels = Math.round((height * 16) / 9) * height;
  let bpp = fps >= 50 ? 0.15 : 0.2;
  if (pixels > 2_100_000) bpp *= 0.8;
  const bps = Math.min(Math.max(pixels * Math.min(fps, 144) * bpp, 2e6), 80e6);
  return bps / 1e6;
}

function updateQualityNote() {
  const { resolutionHeight, fps } = getQualitySettings();
  const mbps = estimateMbps(resolutionHeight, fps);
  const rate = mbps >= 10 ? Math.round(mbps) : mbps.toFixed(1).replace(".", ",");
  let note = `Até ~${rate} Mbit/s por pessoa; diminui sozinha se a internet de quem assiste não aguentar.`;
  const hz = sourceRefreshRate();
  if (hz && fps > hz + 1) note += ` Seu monitor vai até ${hz} Hz, então na prática ficam ${hz} fps.`;
  $("quality-note").textContent = note;
}

function updateAudioRow() {
  const isWindow = sourceType() === "window";
  $("audio-hint").textContent = isWindow
    ? "Só o som da janela escolhida. Outros programas (Discord, música, avisos) ficam de fora."
    : "Tudo que toca nos alto-falantes (jogo, filme, música).";
  // The output device only matters when capturing the whole computer.
  $("audio-device-row").hidden = !$("audio-toggle").checked || isWindow;
}

async function loadAudioDevices(selectedId) {
  const select = $("audio-device-select");
  try {
    const devices = await invoke("list_audio_devices");
    for (const d of devices) {
      const option = document.createElement("option");
      option.value = d.id;
      option.textContent = d.name;
      select.appendChild(option);
    }
    if (selectedId && devices.some((d) => d.id === selectedId)) select.value = selectedId;
  } catch (err) {
    console.error("list_audio_devices failed:", err);
  }
}

export function setupQuality(changed) {
  localStorage.removeItem("ss-quality"); // old presets, no longer used
  const audio = readJson(AUDIO_KEY);
  if (audio) $("audio-toggle").checked = audio.audio !== false;
  const quality = readJson(QUALITY_KEY);
  if (RESOLUTIONS.includes(quality?.resolutionHeight)) check("resolution", quality.resolutionHeight);
  if (FRAME_RATES.includes(quality?.fps)) check("fps", quality.fps);
  loadAudioDevices(audio?.audioDeviceId);
  updateAudioRow();
  updateQualityNote();

  const changedAndSave = () => {
    save();
    updateAudioRow();
    updateQualityNote();
    changed();
  };
  $("audio-device-select").addEventListener("change", changedAndSave);
  $("audio-toggle").addEventListener("change", changedAndSave);
  document
    .querySelectorAll('input[name="resolution"], input[name="fps"]')
    .forEach((input) => input.addEventListener("change", changedAndSave));
  // The sound hint and the "your monitor only does N Hz" note follow the
  // source.
  document.querySelectorAll('input[name="source-type"]').forEach((input) =>
    input.addEventListener("change", () => {
      updateAudioRow();
      updateQualityNote();
    }),
  );
  $("monitor-select").addEventListener("change", updateQualityNote);
  document.addEventListener("sources-updated", updateQualityNote);
}
