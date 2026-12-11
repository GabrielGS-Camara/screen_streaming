// Thin bridge to the Tauri backend — every other module talks to Rust only
// through these exports, never `window.__TAURI__` directly. Outside the app
// (a plain browser preview of the page) `invoke` rejects and
// `listenTauriEvent` is undefined, so callers handle both.
export const invoke =
  window.__TAURI__?.core?.invoke ?? (async () => Promise.reject(new Error("fora do app")));
export const listenTauriEvent = window.__TAURI__?.event?.listen;
/** The installed app's version (from tauri.conf.json); undefined outside the app. */
export const getAppVersion = window.__TAURI__?.app?.getVersion;
