(() => {
  const root = document.documentElement;
  // Some browsers keep nothing for pages that are files; then the choice holds for the page.
  const saved = () => { try { return localStorage.getItem("theme"); } catch { return null; } };
  const show = (theme) => {
    if (theme === "day" || theme === "night") root.dataset.theme = theme; else delete root.dataset.theme;
    for (const b of document.querySelectorAll(".theme button")) b.setAttribute("aria-pressed", b.value === (root.dataset.theme || "auto"));
  };
  // At once, so that the page does not flash in the other theme.
  show(saved());
  document.addEventListener("DOMContentLoaded", () => {
    document.querySelector(".theme").hidden = false;
    show(root.dataset.theme);
  });
  document.addEventListener("click", (e) => {
    const b = e.target instanceof Element ? e.target.closest(".theme button") : null;
    if (!b) return;
    show(b.value);
    try { localStorage.setItem("theme", b.value); } catch {}
  });
  // Other tabs, and pages that the back button brings back.
  addEventListener("storage", () => show(saved()));
  addEventListener("pageshow", (e) => { if (e.persisted) show(saved()); });
})();
