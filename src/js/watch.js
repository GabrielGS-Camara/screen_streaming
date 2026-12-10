// "Assistir": type the 8-character code, watch with the shared player. The
// broadcaster is found over the internet through the relay (relay.js),
// whatever network each one is on.
import { createPlayerView, StreamPlayer, parseCode, formatCode } from "./player.js";
import { getUserName } from "./name.js";
import { isBroadcastingAudio } from "./broadcast.js";
import { createPersonRow } from "./avatar.js";
import { getProfilePhoto } from "./profile.js";

const $ = (id) => document.getElementById(id);
const IDLE_MESSAGE = "Digite o código ao lado para começar.";
let player;

function setStatus(text, kind = "") {
  const el = $("watch-status");
  el.textContent = text;
  el.className = "status" + (kind ? ` is-${kind}` : "");
}

/** "Assistindo a:" — who is broadcasting. */
function renderHost(name, photo) {
  const box = $("watching-person");
  box.replaceChildren(createPersonRow(name || "Transmissão", photo, { size: 40, tag: "div" }));
  $("watching-card").hidden = false;
}

/** "Espectadores:" — everyone watching, this computer included. */
function renderViewers(viewers) {
  const list = $("watch-viewers");
  list.replaceChildren(
    ...viewers.map((v) => createPersonRow(v.name, v.photo, { suffix: v.you ? "(você)" : "" })),
  );
  $("viewers-card").hidden = viewers.length === 0;
}

function setWatching(watching, title = "") {
  $("watch-layout").classList.toggle("is-watching", watching);
  if (!watching) {
    $("watching-card").hidden = true;
    $("viewers-card").hidden = true;
  }
  $("watch-fullscreen").disabled = true; // until there's video
  $("watch-bar").hidden = !watching;
  $("watch-title").textContent = title;
}

/** Shows the code as "K7PM 3QXD" (uppercase, grouped) while typing.
 *  Pasted messages with other words are left alone until submitted. */
function formatCodeInput() {
  const input = $("invite-input");
  const atEnd = input.selectionStart === input.value.length;
  const upper = input.value.toUpperCase();
  const bare = upper.replace(/[\s-]/g, "");
  if (/^[A-Z0-9]{0,8}$/.test(bare)) {
    if (atEnd) input.value = formatCode(bare);
    else if (upper !== input.value) {
      const pos = input.selectionStart;
      input.value = upper;
      input.setSelectionRange(pos, pos);
    }
  }
}

function onSubmit(event) {
  event.preventDefault();
  const code = parseCode($("invite-input").value);
  if (!code) {
    setStatus("Confira o código: são 8 caracteres, letras e números (nunca 0, O, 1 ou I).", "error");
    return;
  }
  $("invite-input").value = formatCode(code);
  localStorage.setItem("ss-last-code", code);
  setStatus("");
  setWatching(true, `Código ${formatCode(code)}`);
  player.start({ code, name: getUserName(), photo: getProfilePhoto() });
  if (isBroadcastingAudio()) {
    // Same PC broadcasting its sound: playing it here would be captured
    // again and loop (echo, distortion). Starts muted; M unmutes.
    player.view.video.muted = true;
    player.view.syncMute();
    setStatus("Som do player desligado: este computador está transmitindo o próprio som (evita eco). Aperte M para ligar.");
  }
}

export function setupWatch() {
  const view = createPlayerView($("player"));
  view.message.textContent = IDLE_MESSAGE;
  player = new StreamPlayer(view, {
    onPaired: (hostName, hostPhoto) => {
      if (hostName) $("watch-title").textContent = `Assistindo ${hostName}`;
      renderHost(hostName, hostPhoto);
    },
    onViewers: renderViewers,
    onStatus: (state, text) => {
      $("watch-fullscreen").disabled = view.container.classList.contains("sp-empty");
      if (state === "playing") setStatus("");
      else if (state === "reconnecting") setStatus(text);
    },
    onEnded: (reason) => {
      setWatching(false);
      setStatus(reason, "error");
      view.message.textContent = reason;
    },
  });

  $("invite-form").addEventListener("submit", onSubmit);
  $("invite-input").addEventListener("input", formatCodeInput);
  const last = localStorage.getItem("ss-last-code");
  if (last && parseCode(last)) $("invite-input").value = formatCode(last);
  $("stop-watching").addEventListener("click", () => {
    player.stop();
    setWatching(false);
    view.message.textContent = IDLE_MESSAGE;
    view.message.hidden = false;
  });
  $("watch-fullscreen").addEventListener("click", () => view.toggleFullscreen());
}
