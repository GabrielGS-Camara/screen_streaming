// Round profile pictures: the person's photo, or their initials on a
// colored circle when they haven't set one. Used in the header, the
// broadcaster's viewer list, "Assistindo a:" and "Espectadores:".

const PHOTO_PREFIX = "data:image/jpeg;base64,";
const MAX_PHOTO_LENGTH = 140_000;

/** True for a photo as the app makes and sends them (JPEG data: URL).
 *  Anything else from the network is ignored and shown as initials. */
export function isPhoto(value) {
  return typeof value === "string" && value.startsWith(PHOTO_PREFIX) && value.length <= MAX_PHOTO_LENGTH;
}

export function initials(name) {
  const words = String(name || "").trim().split(/\s+/).filter(Boolean);
  if (words.length === 0) return "?";
  const first = [...words[0]][0] ?? "";
  const last = words.length > 1 ? [...words[words.length - 1]][0] ?? "" : "";
  return (first + last).toUpperCase();
}

/** Same name, same color, on every screen. */
function hue(name) {
  let h = 0;
  for (const ch of String(name || "")) h = (h * 31 + ch.codePointAt(0)) % 360;
  return h;
}

/** Fills `el` (a .avatar) with the photo or the initials. */
export function paintAvatar(el, name, photo) {
  el.replaceChildren();
  el.classList.toggle("has-photo", isPhoto(photo));
  if (isPhoto(photo)) {
    const img = document.createElement("img");
    img.src = photo;
    img.alt = "";
    img.draggable = false;
    el.append(img);
    el.style.removeProperty("--avatar-hue");
  } else {
    el.textContent = initials(name);
    el.style.setProperty("--avatar-hue", String(hue(name)));
  }
}

/** A new round avatar, `size` CSS pixels wide. */
export function createAvatar(name, photo, size = 32) {
  const el = document.createElement("span");
  el.className = "avatar";
  el.setAttribute("aria-hidden", "true");
  el.style.setProperty("--avatar-size", `${size}px`);
  paintAvatar(el, name, photo);
  return el;
}

/** One "photo + name" row, as used in every people list. */
export function createPersonRow(name, photo, { size = 32, suffix = "", tag = "li" } = {}) {
  const row = document.createElement(tag);
  row.className = "person";
  const label = document.createElement("span");
  label.className = "person-name";
  label.textContent = name;
  if (suffix) {
    const extra = document.createElement("span");
    extra.className = "person-suffix";
    extra.textContent = ` ${suffix}`;
    label.append(extra);
  }
  row.append(createAvatar(name, photo, size), label);
  return row;
}
