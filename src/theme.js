// Appearance: system, light or dark, and which look (skin) wears it.
//
// A classic script loaded from <head>, not a module, so the stored choice is
// applied before the first paint. A module would run after it, and a light
// theme user would see a dark frame on every launch.
//
// Both choices are per-machine display preferences, so they live in
// localStorage rather than config.json, which the headless exporter shares.

(function () {
  const root = document.documentElement;
  const prefersDark = window.matchMedia("(prefers-color-scheme: dark)");

  /** A stored choice out of a fixed list; the first entry is the default. */
  function setting(key, choices) {
    return {
      get() {
        try {
          const value = localStorage.getItem(key);
          return choices.includes(value) ? value : choices[0];
        } catch {
          return choices[0];
        }
      },
      set(value) {
        try {
          localStorage.setItem(key, value);
        } catch {
          // Unavailable storage only costs persistence; still switch now.
        }
      },
    };
  }

  const theme = setting("invar.theme", ["system", "light", "dark"]);
  const skin = setting("invar.skin", ["invar", "clarity"]);

  /**
   * Clarity's dark tokens hang off an attribute, not a media query, so
   * "system" has to be resolved here and followed when the OS changes.
   */
  function applyClarityMode(choice) {
    const dark = choice === "dark" || (choice === "system" && prefersDark.matches);
    root.setAttribute("cds-theme", dark ? "dark" : "light");
  }

  function applyTheme(choice) {
    // "system" removes the attribute and leaves prefers-color-scheme in charge.
    if (choice === "system") root.removeAttribute("data-theme");
    else root.setAttribute("data-theme", choice);
    applyClarityMode(choice);

    // Match the native title bar. Best effort: the webview is already right,
    // and a missing permission must not break the page.
    const win = window.__TAURI__?.window?.getCurrentWindow?.();
    win?.setTheme(choice === "system" ? null : choice).catch(() => {});
  }

  function applySkin(choice) {
    if (choice === "invar") root.removeAttribute("data-skin");
    else root.setAttribute("data-skin", choice);
  }

  let current = theme.get();
  applyTheme(current);
  applySkin(skin.get());
  prefersDark.addEventListener("change", () => applyClarityMode(current));

  function wire(selector, initial, choose) {
    const buttons = document.querySelectorAll(`${selector} button`);
    const mark = (choice) =>
      buttons.forEach((b) => b.setAttribute("aria-pressed", String(b.value === choice)));
    mark(initial);
    buttons.forEach((button) =>
      button.addEventListener("click", () => {
        choose(button.value);
        mark(button.value);
      }),
    );
  }

  document.addEventListener("DOMContentLoaded", () => {
    wire("#theme-switch", current, (choice) => {
      current = choice;
      theme.set(choice);
      applyTheme(choice);
    });
    wire("#skin-switch", skin.get(), (choice) => {
      skin.set(choice);
      applySkin(choice);
    });
  });
})();
