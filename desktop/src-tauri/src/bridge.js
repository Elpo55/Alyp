(() => {
  if (window !== window.top) return;
  const invoke = (cmd, args = {}) =>
    window.__TAURI_INTERNALS__.invoke("request", { cmd, args }).catch((error) => {
      throw error instanceof Error ? error : new Error(String(error));
    });
  const queued = new Set([
    "init", "theme", "saveDisplayName", "remember", "saveProfile", "rememberDevice",
    "setSidebarDancer", "loadLanguage", "setLanguage", "saveIntegrationSetting", "saveBotToken", "forgetBotToken",
    "savePushSettings", "forgetPushKey", "closeReady", "discardAndClose",
  ]);
  let saved = Promise.resolve();
  let light = false;
  let caption;
  let labels;
  let updateLabels;
  function request(cmd, args = {}) {
    if (cmd === "windowChrome") {
      light = args.light === true;
      labels = args.labels;
      updateLabels?.();
      if (caption) caption.toggleAttribute("light", light);
      return Promise.resolve(true);
    }
    if (!queued.has(cmd)) return saved.then(() => invoke(cmd, args));
    const reply = saved.then(() => invoke(cmd, args));
    saved = reply.catch(() => {});
    return reply;
  }
  function subscribe(name, callback) {
    const listener = (e) => callback(e.detail);
    window.addEventListener(name, listener);
    return () => window.removeEventListener(name, listener);
  }
  Object.defineProperty(window, "alyp", {
    value: Object.freeze({
      request,
      onClosing: (fn) => subscribe("alyp:closing", fn),
      onMinimized: (fn) => subscribe("alyp:minimized", fn),
      onWorkspaceError: (fn) => subscribe("alyp:workspace-error", fn),
    }),
  });
  if (!navigator.userAgent.includes("Windows")) return;
  const action = (name) => window.__TAURI_INTERNALS__.invoke("caption", { name });
  window.addEventListener("mousedown", (event) => {
    if (event.button !== 0 || !event.target.closest(".welcome-brand,.brandbar,main > header")) return;
    if (event.target.closest("button,a,input,[role=button]")) return;
    event.preventDefault();
    action(event.detail === 2 ? "maximize" : "drag");
  });
  document.addEventListener("DOMContentLoaded", () => {
    caption = document.createElement("div");
    caption.toggleAttribute("light", light);
    const shadow = caption.attachShadow({ mode: "closed" });
    const style = document.createElement("style");
    style.textContent =
      ":host{display:flex;position:fixed;top:0;right:0;z-index:2147483647;color:#e9edf2;user-select:none}" +
      ":host([light]){color:#4f5e74}" +
      "button{display:grid;place-items:center;appearance:none;color:inherit;background:none;border:0;width:46px;height:40px;padding:0;font:10px 'Segoe Fluent Icons','Segoe MDL2 Assets'}" +
      "button:hover{background:#ffffff18}:host([light]) button:hover{background:#00000010}" +
      "button:last-of-type:hover,:host([light]) button:last-of-type:hover{background:#c42b1c;color:white}" +
      "button:active{opacity:.82}";
    shadow.append(style);
    function button(name, glyph) {
      const item = document.createElement("button");
      item.type = "button";
      item.setAttribute("aria-label", name);
      item.textContent = glyph;
      item.addEventListener("click", () => action(name.toLowerCase()));
      shadow.append(item);
      return item;
    }
    const minimize = button("Minimize", "\ue921");
    const maximize = button("Maximize", "\ue922");
    const close = button("Close", "\ue8bb");
    let maximized = false;
    updateLabels = () => {
      if (!labels) return;
      minimize.setAttribute("aria-label", labels.minimize);
      maximize.setAttribute("aria-label", maximized ? labels.restore : labels.maximize);
      close.setAttribute("aria-label", labels.close);
    };
    updateLabels();
    document.body.append(caption);
    subscribe("alyp:maximized", (on) => {
      maximize.textContent = on ? "\ue923" : "\ue922";
      maximized = on;
      updateLabels();
    });
  }, { once: true });
})();
