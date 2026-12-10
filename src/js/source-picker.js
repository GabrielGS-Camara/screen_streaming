// "O que transmitir": whole monitor (with a picker when there are several)
// or one specific window. Windows are identified by their handle (HWND),
// not by title — titles change all the time (browser tabs, players showing
// the episode name, games showing FPS), which made the old title-based
// selection lose the window mid-broadcast.
//
// The window list shows what has a button on the taskbar (the backend
// filters it) and follows it live: while "Uma janela" is chosen it is
// re-read every couple of seconds, so a window opened or closed shows up
// without any "refresh" button.
import { invoke } from "./tauri.js";

const LIVE_REFRESH_MS = 2000;

let monitors = [];
let windows = [];
let selectedHwnd = null;
let renderedKey = "";
let onChange = () => {};

const $ = (id) => document.getElementById(id);

export function sourceType() {
  return document.querySelector('input[name="source-type"]:checked')?.value ?? "monitor";
}

/** The source as the backend expects it, or null if a window is required
 *  but none is selected. */
export function getSource() {
  if (sourceType() === "window") {
    return selectedHwnd == null ? null : { type: "window", hwnd: selectedHwnd };
  }
  return { type: "monitor", index: Number($("monitor-select").value || 0) };
}

export function describeSource() {
  if (sourceType() === "window") {
    const w = windows.find((w) => w.hwnd === selectedHwnd);
    return w ? w.title : "janela";
  }
  return "tela inteira";
}

/** Refresh rate (Hz) of the screen being shared — for "Tela inteira" the
 *  chosen monitor, for a window the fastest monitor it could be on. 0 when
 *  unknown. */
export function sourceRefreshRate() {
  if (monitors.length === 0) return 0;
  if (sourceType() === "window") return Math.max(...monitors.map((m) => m.refresh_rate || 0));
  const value = Number($("monitor-select").value || 0);
  const monitor = monitors.find((m) => (value === 0 ? m.primary : m.index === value)) ?? monitors[0];
  return monitor.refresh_rate || 0;
}

function renderMonitors() {
  const select = $("monitor-select");
  const previous = select.value;
  select.innerHTML = "";
  for (const m of monitors) {
    const option = document.createElement("option");
    // index 0 means "primary" to the backend; real indices are 1-based.
    option.value = String(m.primary ? 0 : m.index);
    option.textContent = `${m.primary ? "Principal — " : ""}${m.name || "Monitor " + m.index} (${m.width}×${m.height}, ${m.refresh_rate} Hz)`;
    select.appendChild(option);
  }
  if ([...select.options].some((o) => o.value === previous)) select.value = previous;
  $("monitor-picker").hidden = sourceType() !== "monitor" || monitors.length < 2;
}

function renderWindows() {
  // Re-read every 2 s: only touch the DOM when something really changed,
  // so the list doesn't flicker or jump while the user scrolls it.
  const key = JSON.stringify([selectedHwnd, windows.map((w) => [w.hwnd, w.title])]);
  if (key === renderedKey) return;
  renderedKey = key;

  const list = $("window-list");
  const scrollTop = list.scrollTop;
  list.innerHTML = "";
  if (windows.length === 0) {
    const p = document.createElement("p");
    p.className = "card-hint";
    p.textContent = "Nenhuma janela aberta. Abra o jogo ou o programa que quer mostrar.";
    list.appendChild(p);
    return;
  }
  for (const w of windows) {
    const selected = w.hwnd === selectedHwnd;
    const button = document.createElement("button");
    button.type = "button";
    button.className = "window-option" + (selected ? " is-selected" : "");
    button.setAttribute("role", "radio");
    button.setAttribute("aria-checked", selected ? "true" : "false");
    button.title = w.title;
    const title = document.createElement("span");
    title.className = "window-option-title";
    title.textContent = w.title;
    button.append(title);
    button.addEventListener("click", () => {
      selectedHwnd = w.hwnd;
      renderWindows();
      onChange();
    });
    list.appendChild(button);
  }
  list.scrollTop = scrollTop;
}

export async function refreshSources() {
  try {
    const sources = await invoke("list_sources");
    monitors = sources.monitors;
    windows = sources.windows;
    if (selectedHwnd != null && !windows.some((w) => w.hwnd === selectedHwnd)) {
      // The chosen window was closed.
      selectedHwnd = null;
      onChange();
    }
  } catch (err) {
    console.error("list_sources failed:", err);
  }
  renderMonitors();
  renderWindows();
  document.dispatchEvent(new Event("sources-updated"));
}

/** Keeps the window list current while it is on screen. */
function startLiveRefresh() {
  setInterval(() => {
    const onScreen =
      sourceType() === "window" && !document.hidden && $("panel-broadcast").classList.contains("is-active");
    if (onScreen) refreshSources();
  }, LIVE_REFRESH_MS);
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden && sourceType() === "window") refreshSources();
  });
}

export function setupSourcePicker(changed) {
  onChange = changed;
  document.querySelectorAll('input[name="source-type"]').forEach((radio) =>
    radio.addEventListener("change", () => {
      const isWindow = sourceType() === "window";
      $("window-picker").hidden = !isWindow;
      renderMonitors();
      if (isWindow) refreshSources();
      onChange();
    }),
  );
  $("monitor-select").addEventListener("change", () => onChange());
  refreshSources();
  startLiveRefresh();
}
