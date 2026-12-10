// Entry point: wires up each part of the page once the DOM is ready. The
// feature logic lives in src/js/.
import { setupTabs } from "./js/tabs.js";
import { setupName } from "./js/name.js";
import { setupProfile } from "./js/profile.js";
import { setupSourcePicker } from "./js/source-picker.js";
import { setupQuality } from "./js/quality.js";
import { setupBroadcast, settingsChanged } from "./js/broadcast.js";
import { setupWatch } from "./js/watch.js";
import { setupTutorial } from "./js/tutorial.js";
import { setupUpdate } from "./js/update.js";

window.addEventListener("DOMContentLoaded", () => {
  setupTabs();
  setupName();
  setupProfile();
  setupSourcePicker(settingsChanged);
  setupQuality(settingsChanged);
  setupBroadcast();
  setupWatch();
  setupTutorial();
  setupUpdate();
});
