// "O que transmitir": whole monitor (with a picker when there are several)
// or one specific window. Windows are identified by their handle (HWND),
// not by title — titles change all the time (browser tabs, players showing
// the episode name, games showing FPS), which made the old title-based
// selection lose the window mid-broadcast.
import { invoke } from "./tauri.js";

let monitors = [];
let windows = [];
let selectedHwnd = null;
let onChange = () => {};

const $ = (id) => document.getElementById(id);

function sourceType() {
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
  const list = $("window-list");
  const filter = $("window-filter").value.trim().toLowerCase();
  const visible = windows.filter(
    (w) => !filter || w.title.toLowerCase().includes(filter) || w.process_name.toLowerCase().includes(filter),
  );
  list.innerHTML = "";
  if (visible.length === 0) {
    const p = document.createElement("p");
    p.className = "card-hint";
    p.textContent = windows.length ? "Nenhuma janela com esse nome." : "Nenhuma janela encontrada.";
    list.appendChild(p);
    return;
  }
  for (const w of visible) {
    const button = document.createElement("button");
    button.type = "button";
    button.className = "window-option" + (w.hwnd === selectedHwnd ? " is-selected" : "");
    button.setAttribute("role", "radio");
    button.setAttribute("aria-checked", w.hwnd === selectedHwnd ? "true" : "false");
    const title = document.createElement("span");
    title.className = "window-option-title";
    title.textContent = w.title;
    const proc = document.createElement("span");
    proc.className = "window-option-process";
    proc.textContent = `${w.process_name} · ${w.width}×${w.height}`;
    button.append(title, proc);
    button.addEventListener("click", () => {
      selectedHwnd = w.hwnd;
      renderWindows();
      onChange();
    });
    list.appendChild(button);
  }
}

export async function refreshSources() {
  try {
    const sources = await invoke("list_sources");
    monitors = sources.monitors;
    windows = sources.windows;
    if (selectedHwnd != null && !windows.some((w) => w.hwnd === selectedHwnd)) selectedHwnd = null;
  } catch (err) {
    console.error("list_sources failed:", err);
  }
  renderMonitors();
  renderWindows();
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
  $("window-filter").addEventListener("input", renderWindows);
  $("refresh-sources").addEventListener("click", refreshSources);
  refreshSources();
}
