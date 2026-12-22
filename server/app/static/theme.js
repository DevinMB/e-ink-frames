/* FrameHub theme: runs in <head> before the page draws, so there's no white flash.
   The choice is "auto" (follow the device), "light" or "dark", kept in localStorage. */
(function () {
  var KEY = "framehub_theme";
  var COLORS = { light: "#111827", dark: "#0f1114" };
  var media = window.matchMedia ? window.matchMedia("(prefers-color-scheme: dark)") : null;

  function choice() {
    try {
      var v = localStorage.getItem(KEY);
      return v === "light" || v === "dark" ? v : "auto";
    } catch (e) {
      return "auto";
    }
  }

  function resolved(c) {
    if (c === "light" || c === "dark") return c;
    return media && media.matches ? "dark" : "light";
  }

  function apply() {
    var mode = resolved(choice());
    document.documentElement.dataset.theme = mode;
    var meta = document.querySelector('meta[name="theme-color"]');
    if (meta) meta.setAttribute("content", COLORS[mode]);
    try {
      document.dispatchEvent(new CustomEvent("framehub:theme", { detail: { mode: mode, choice: choice() } }));
    } catch (e) {}
  }

  function set(c) {
    try {
      if (c === "light" || c === "dark") localStorage.setItem(KEY, c);
      else localStorage.removeItem(KEY);
    } catch (e) {}
    apply();
  }

  if (media) {
    var onChange = function () {
      if (choice() === "auto") apply();
    };
    if (media.addEventListener) media.addEventListener("change", onChange);
    else if (media.addListener) media.addListener(onChange);
  }
  window.addEventListener("storage", function (e) {
    if (e.key === KEY) apply();
  });
  document.addEventListener("DOMContentLoaded", apply);

  window.FrameHubTheme = { choice: choice, mode: function () { return resolved(choice()); }, set: set };
  apply();
})();
