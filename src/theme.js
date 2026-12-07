// Appearance: system, light or dark.
//
// A classic script loaded from <head>, not a module, so the stored choice is
// applied before the first paint. A module would run after it, and a dark
// theme user would see a light frame on every launch.
//
// The choice is a per-machine display preference, so it lives in localStorage
// rather than config.json, which the headless exporter shares.

(function () {
  const KEY = "invar.theme";
  const CHOICES = ["system", "light", "dark"];
  const prefersDark = window.matchMedia("(prefers-color-scheme: dark)");

  function stored() {
    try {
      const value = localStorage.getItem(KEY);
      return CHOICES.includes(value) ? value : "system";
    } catch {
      return "system";
    }
  }

  let current = stored();

  /**
   * Clarity's dark tokens hang off an attribute, not a media query, so
   * "system" has to be resolved here and followed when the OS changes.
   */
  function paint() {
    const dark = current === "dark" || (current === "system" && prefersDark.matches);
    document.documentElement.setAttribute("cds-theme", dark ? "dark" : "light");
  }

  function apply() {
    paint();
    // Match the native title bar. Best effort: the webview is already right,
    // and a missing permission must not break the page.
    const win = window.__TAURI__?.window?.getCurrentWindow?.();
    win?.setTheme(current === "system" ? null : current).catch(() => {});
  }

  apply();
  prefersDark.addEventListener("change", paint);

  document.addEventListener("DOMContentLoaded", () => {
    const buttons = document.querySelectorAll("#theme-switch button");
    const mark = () =>
      buttons.forEach((b) => b.setAttribute("aria-pressed", String(b.value === current)));
    mark();
    buttons.forEach((button) =>
      button.addEventListener("click", () => {
        current = button.value;
        try {
          localStorage.setItem(KEY, current);
        } catch {
          // Unavailable storage only costs persistence; still switch now.
        }
        apply();
        mark();
      }),
    );
  });
})();
