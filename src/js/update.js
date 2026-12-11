// "Nova versão disponível": checks GitHub Releases for a newer version
// (Rust: check_update / install_update in lib.rs) and offers a one-click
// update. The installer closes the app and opens the new version by itself.

import { invoke, listenTauriEvent, getAppVersion } from "./tauri.js";

const FIRST_CHECK_MS = 4000;
const RECHECK_MS = 6 * 60 * 60 * 1000; // the app can stay open in the tray for days

/** The small "v2.1.1" under the app's name (stays hidden outside the app). */
function showVersion() {
  getAppVersion?.()
    .then((version) => {
      const label = document.querySelector("#app-version");
      label.textContent = `v${version}`;
      label.hidden = false;
    })
    .catch(() => {});
}

export function setupUpdate() {
  showVersion();
  const bar = document.querySelector("#update-bar");
  const text = document.querySelector("#update-text");
  const now = document.querySelector("#update-now");
  const later = document.querySelector("#update-later");
  let offered = null;
  let installing = false;
  let dismissed = false;

  const setText = (title, detail) => {
    text.textContent = title;
    if (detail) {
      const small = document.createElement("small");
      small.textContent = detail;
      text.append(small);
    }
  };

  const offer = (info) => {
    offered = info.version;
    setText(
      `Nova versão disponível: ${info.version}`,
      "Clique em “Atualizar agora”. O app fecha e abre de novo sozinho em alguns segundos.",
    );
    now.hidden = false;
    later.hidden = false;
    now.disabled = false;
    bar.hidden = false;
  };

  const check = async () => {
    if (installing || dismissed || offered) return;
    try {
      const info = await invoke("check_update");
      if (info) offer(info);
    } catch {
      // Offline, GitHub unreachable, or outside the app: try again later.
    }
  };

  later.addEventListener("click", () => {
    dismissed = true;
    bar.hidden = true;
  });

  now.addEventListener("click", async () => {
    installing = true;
    now.disabled = true;
    later.hidden = true;
    setText("Baixando a atualização…", "Não feche o app.");
    const stopListening = listenTauriEvent
      ? await listenTauriEvent("update-progress", ({ payload }) => {
          if (!payload.total) return;
          const pct = Math.min(100, Math.round((payload.downloaded / payload.total) * 100));
          setText(`Baixando a atualização… ${pct}%`, "Não feche o app.");
        })
      : () => {};
    try {
      await invoke("install_update");
      setText("Instalando…", "O app vai fechar e abrir de novo sozinho.");
    } catch {
      installing = false;
      setText("Não foi possível atualizar agora.", "Confira a internet e tente de novo.");
      now.disabled = false;
      later.hidden = false;
    } finally {
      stopListening();
    }
  });

  setTimeout(check, FIRST_CHECK_MS);
  setInterval(check, RECHECK_MS);
}
