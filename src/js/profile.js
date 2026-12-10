// "Foto de perfil": the round picture next to "Seu nome". Clicking it opens
// a dialog to choose an image and frame it: the circle in the dialog is
// exactly what everyone will see (drag to move, the bar or the mouse wheel
// to zoom). The result is a 256×256 JPEG at 92 % quality — never below
// 75 % (only if the picture is very detailed, to keep the pairing messages
// small) — saved next to the app by the backend (profile.rs).
import { invoke } from "./tauri.js";
import { paintAvatar } from "./avatar.js";
import { getUserName } from "./name.js";

const STAGE = 280; // crop area, CSS px (matches .crop-stage)
const CIRCLE = 240; // the visible circle inside it
const INSET = (STAGE - CIRCLE) / 2;
const MAX_ZOOM = 4;
const OUTPUT_SIZES = [256, 224, 192];
const QUALITIES = [0.92, 0.88, 0.84, 0.8, 0.75]; // never below 75 %
const MAX_LENGTH = 90_000; // data: URL characters (~66 KB of JPEG)

const $ = (id) => document.getElementById(id);
let photo = null;
/** The image being framed: natural size, scale that covers the circle,
 *  zoom on top of that and its top-left corner inside the stage. */
let crop = null;

/** The saved photo (JPEG data: URL) or null. */
export function getProfilePhoto() {
  return photo;
}

function paintHeader() {
  paintAvatar($("profile-avatar"), getUserName(), photo);
}

// ───────────────────────────── Framing ──────────────────────────────

const scale = () => crop.base * crop.zoom;

function clamp() {
  const s = scale();
  crop.x = Math.min(INSET, Math.max(INSET + CIRCLE - crop.w * s, crop.x));
  crop.y = Math.min(INSET, Math.max(INSET + CIRCLE - crop.h * s, crop.y));
}

function render() {
  const s = scale();
  const img = $("crop-image");
  img.style.width = `${crop.w * s}px`;
  img.style.height = `${crop.h * s}px`;
  img.style.transform = `translate(${crop.x}px, ${crop.y}px)`;
  $("crop-zoom-slider").value = String(crop.zoom);
}

/** Zooms keeping the point under (cx, cy) — the circle's center by
 *  default — where it is. */
function zoomTo(zoom, cx = STAGE / 2, cy = STAGE / 2) {
  const before = scale();
  const ix = (cx - crop.x) / before;
  const iy = (cy - crop.y) / before;
  crop.zoom = Math.min(MAX_ZOOM, Math.max(1, zoom));
  const after = scale();
  crop.x = cx - ix * after;
  crop.y = cy - iy * after;
  clamp();
  render();
}

function startCrop(img) {
  if (crop) URL.revokeObjectURL(crop.img.src); // "Outra imagem"
  const w = img.naturalWidth;
  const h = img.naturalHeight;
  const base = CIRCLE / Math.min(w, h);
  crop = { img, w, h, base, zoom: 1, x: STAGE / 2 - (w * base) / 2, y: STAGE / 2 - (h * base) / 2 };
  const view = $("crop-image");
  view.src = img.src;
  setMode("crop");
  clamp();
  render();
  $("crop-stage").focus();
}

/** Draws the circle's square onto a canvas `size` px wide, halving in
 *  steps so a big photo shrinks smoothly. */
function drawCropped(size) {
  const s = scale();
  let source = crop.img;
  let sx = (INSET - crop.x) / s;
  let sy = (INSET - crop.y) / s;
  let side = CIRCLE / s;
  while (side > size * 2) {
    const half = Math.round(side / 2);
    const step = document.createElement("canvas");
    step.width = step.height = half;
    const g = step.getContext("2d");
    g.imageSmoothingQuality = "high";
    g.drawImage(source, sx, sy, side, side, 0, 0, half, half);
    source = step;
    sx = sy = 0;
    side = half;
  }
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = size;
  const g = canvas.getContext("2d");
  g.fillStyle = "#ffffff"; // transparent PNGs: white, not black
  g.fillRect(0, 0, size, size);
  g.imageSmoothingQuality = "high";
  g.drawImage(source, sx, sy, side, side, 0, 0, size, size);
  return canvas;
}

/** The framed picture as a JPEG data: URL (quality 92 % → 75 % at most). */
function exportPhoto() {
  for (const size of OUTPUT_SIZES) {
    const canvas = drawCropped(size);
    for (const quality of QUALITIES) {
      const url = canvas.toDataURL("image/jpeg", quality);
      if (url.length <= MAX_LENGTH) return url;
    }
  }
  return null;
}

// ───────────────────────────── Dialog ───────────────────────────────

function setStatus(text, kind = "") {
  const el = $("profile-status");
  el.textContent = text;
  el.className = "status" + (kind ? ` is-${kind}` : "");
}

function setMode(mode) {
  const cropping = mode === "crop";
  $("crop-image").hidden = !cropping;
  $("crop-current").hidden = cropping;
  $("crop-zoom").hidden = !cropping;
  $("crop-stage").classList.toggle("is-cropping", cropping);
  $("profile-view-actions").hidden = cropping;
  $("profile-crop-actions").hidden = !cropping;
  $("profile-remove").hidden = !photo;
  $("profile-hint").textContent = cropping
    ? "Arraste a imagem para posicionar. Use a barra ou a rodinha do mouse para aproximar. O que está dentro do círculo é o que vai aparecer."
    : "Aparece ao lado do seu nome para quem você assiste e para quem assiste você.";
  if (!cropping) {
    if (crop) URL.revokeObjectURL(crop.img.src);
    crop = null;
    paintAvatar($("crop-current"), getUserName(), photo);
  }
}

function open() {
  setStatus("");
  setMode("view");
  $("profile-dialog").showModal();
}

function chooseFile() {
  const input = $("profile-file");
  input.value = "";
  input.click();
}

function loadFile(file) {
  if (!file) return;
  setStatus("");
  const url = URL.createObjectURL(file);
  const img = new Image();
  img.onload = () => {
    if (!img.naturalWidth || !img.naturalHeight) {
      setStatus("Não foi possível abrir essa imagem.", "error");
      return;
    }
    startCrop(img);
  };
  img.onerror = () => {
    URL.revokeObjectURL(url);
    setStatus("Não foi possível abrir essa imagem. Tente uma foto em JPG ou PNG.", "error");
  };
  img.src = url;
}

async function save() {
  const url = exportPhoto();
  if (!url) {
    setStatus("Essa imagem ficou grande demais. Tente outra.", "error");
    return;
  }
  $("profile-save").disabled = true;
  try {
    await invoke("save_profile_photo", { photo: url });
    photo = url;
    paintHeader();
    setMode("view");
    $("profile-dialog").close();
  } catch (err) {
    setStatus(String(err), "error");
  } finally {
    $("profile-save").disabled = false;
  }
}

async function remove() {
  try {
    await invoke("remove_profile_photo");
    photo = null;
    paintHeader();
    setMode("view");
  } catch (err) {
    setStatus(String(err), "error");
  }
}

function setupDragging() {
  const stage = $("crop-stage");
  let drag = null;
  stage.addEventListener("pointerdown", (e) => {
    if (!crop) return;
    stage.setPointerCapture(e.pointerId);
    drag = { id: e.pointerId, x: e.clientX, y: e.clientY };
    stage.classList.add("is-dragging");
  });
  stage.addEventListener("pointermove", (e) => {
    if (!crop || !drag || e.pointerId !== drag.id) return;
    crop.x += e.clientX - drag.x;
    crop.y += e.clientY - drag.y;
    drag.x = e.clientX;
    drag.y = e.clientY;
    clamp();
    render();
  });
  const end = () => {
    drag = null;
    stage.classList.remove("is-dragging");
  };
  stage.addEventListener("pointerup", end);
  stage.addEventListener("pointercancel", end);
  stage.addEventListener(
    "wheel",
    (e) => {
      if (!crop) return;
      e.preventDefault();
      const box = stage.getBoundingClientRect();
      zoomTo(crop.zoom * (e.deltaY < 0 ? 1.1 : 1 / 1.1), e.clientX - box.left, e.clientY - box.top);
    },
    { passive: false },
  );
  stage.addEventListener("keydown", (e) => {
    if (!crop) return;
    const step = e.shiftKey ? 20 : 5;
    const moves = { ArrowLeft: [step, 0], ArrowRight: [-step, 0], ArrowUp: [0, step], ArrowDown: [0, -step] };
    if (moves[e.key]) {
      crop.x += moves[e.key][0];
      crop.y += moves[e.key][1];
      clamp();
      render();
    } else if (e.key === "+" || e.key === "=") zoomTo(crop.zoom * 1.1);
    else if (e.key === "-") zoomTo(crop.zoom / 1.1);
    else return;
    e.preventDefault();
  });
  $("crop-zoom-slider").addEventListener("input", (e) => crop && zoomTo(Number(e.target.value)));
}

export async function setupProfile() {
  // Initials follow the name (also when it's filled in at startup).
  $("user-name").addEventListener("input", paintHeader);
  document.addEventListener("name-changed", paintHeader);
  paintHeader();

  $("profile-button").addEventListener("click", open);
  $("profile-close").addEventListener("click", () => $("profile-dialog").close());
  $("profile-choose").addEventListener("click", chooseFile);
  $("profile-other").addEventListener("click", chooseFile);
  $("profile-file").addEventListener("change", (e) => loadFile(e.target.files?.[0]));
  $("profile-cancel").addEventListener("click", () => setMode("view"));
  $("profile-save").addEventListener("click", save);
  $("profile-remove").addEventListener("click", remove);
  $("profile-dialog").addEventListener("close", () => setMode("view"));
  setupDragging();

  try {
    photo = (await invoke("load_profile_photo")) || null;
  } catch {
    photo = null; // outside the app (browser preview)
  }
  paintHeader();
}
