let switchTo = () => {};

/** Switches to the "broadcast" or "watch" tab. */
export function showTab(name) {
  switchTo(name);
}

export function setupTabs() {
  const tabs = document.querySelectorAll(".tab");
  const panels = {
    broadcast: document.querySelector("#panel-broadcast"),
    watch: document.querySelector("#panel-watch"),
  };

  switchTo = (name) => {
    tabs.forEach((t) => {
      const isTarget = t.dataset.tab === name;
      t.classList.toggle("is-active", isTarget);
      t.setAttribute("aria-selected", isTarget ? "true" : "false");
    });
    Object.entries(panels).forEach(([panelName, panel]) => {
      panel.classList.toggle("is-active", panelName === name);
    });
    localStorage.setItem("ss-tab", name);
  };

  tabs.forEach((tab) => tab.addEventListener("click", () => switchTo(tab.dataset.tab)));
  document.querySelectorAll("[data-switch-tab]").forEach((el) => {
    el.addEventListener("click", () => switchTo(el.dataset.switchTab));
  });
  const saved = localStorage.getItem("ss-tab");
  if (saved && panels[saved]) switchTo(saved);
}
