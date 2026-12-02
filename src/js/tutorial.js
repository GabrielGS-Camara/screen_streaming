// Mini tutorial ("Como usar") for people who don't know much about tech.
// Opens by itself the first time the app runs after being installed, and
// any time from the "Ajuda" button in the header. The text lives in
// index.html (#tutorial); this file only pages through the steps.

const SEEN_KEY = "ss-tutorial-seen";

export function setupTutorial() {
  const dialog = document.querySelector("#tutorial");
  const steps = [...dialog.querySelectorAll(".tutorial-step")];
  const dots = dialog.querySelector("#tutorial-dots");
  const prev = dialog.querySelector("#tutorial-prev");
  const next = dialog.querySelector("#tutorial-next");
  const counter = dialog.querySelector("#tutorial-counter");
  let current = 0;

  dots.innerHTML = steps
    .map((_, i) => `<button type="button" class="tutorial-dot" data-step="${i}" aria-label="Dica ${i + 1}"></button>`)
    .join("");

  const show = (i) => {
    current = Math.max(0, Math.min(steps.length - 1, i));
    steps.forEach((s, n) => (s.hidden = n !== current));
    dots.querySelectorAll(".tutorial-dot").forEach((d, n) => {
      d.classList.toggle("is-active", n === current);
      d.setAttribute("aria-current", n === current ? "step" : "false");
    });
    const last = current === steps.length - 1;
    prev.disabled = current === 0;
    next.textContent = last ? "Entendi, vamos lá" : "Próximo";
    counter.textContent = `${current + 1} de ${steps.length}`;
  };

  const open = () => {
    show(0);
    if (!dialog.open) dialog.showModal();
    next.focus();
  };

  const close = () => {
    if (dialog.open) dialog.close();
  };

  dialog.addEventListener("close", () => {
    try { localStorage.setItem(SEEN_KEY, "1"); } catch { /* ignore */ }
  });
  prev.addEventListener("click", () => show(current - 1));
  next.addEventListener("click", () => (current === steps.length - 1 ? close() : show(current + 1)));
  dots.addEventListener("click", (e) => {
    const dot = e.target.closest(".tutorial-dot");
    if (dot) show(Number(dot.dataset.step));
  });
  dialog.querySelector("#tutorial-close").addEventListener("click", close);
  // Click on the dark area around the box closes it.
  dialog.addEventListener("click", (e) => { if (e.target === dialog) close(); });
  dialog.addEventListener("keydown", (e) => {
    if (e.key === "ArrowRight") { e.preventDefault(); show(current + 1); }
    if (e.key === "ArrowLeft") { e.preventDefault(); show(current - 1); }
  });
  // Keep the player's keyboard shortcuts (F, M, S, arrows) from firing
  // behind the open tutorial.
  dialog.addEventListener("keydown", (e) => e.stopPropagation());

  document.querySelector("#open-help").addEventListener("click", open);

  let seen = false;
  try { seen = localStorage.getItem(SEEN_KEY) === "1"; } catch { /* ignore */ }
  if (!seen) open();
}
