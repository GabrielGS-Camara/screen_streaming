// "Qualidade": fixed at 1080p60 with automatic bitrate (the backend's
// defaults, see quality.rs) — the only choice left is the computer's sound.
// The choice is remembered between runs.
import { invoke } from "./tauri.js";

const STORAGE_KEY = "ss-audio";
const $ = (id) => document.getElementById(id);

export function getQualitySettings() {
  return {
    audio: $("audio-toggle").checked,
    audioDeviceId: $("audio-device-select").value || null,
  };
}

function save() {
  localStorage.setItem(STORAGE_KEY, JSON.stringify(getQualitySettings()));
}

function load() {
  try {
    const s = JSON.parse(localStorage.getItem(STORAGE_KEY) || "null");
    if (s) $("audio-toggle").checked = s.audio !== false;
    return s;
  } catch {
    return null;
  }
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
  const saved = load();
  $("audio-device-row").hidden = !$("audio-toggle").checked;
  loadAudioDevices(saved?.audioDeviceId);

  const changedAndSave = () => {
    save();
    changed();
  };
  $("audio-device-select").addEventListener("change", changedAndSave);
  $("audio-toggle").addEventListener("change", () => {
    $("audio-device-row").hidden = !$("audio-toggle").checked;
    changedAndSave();
  });
}
