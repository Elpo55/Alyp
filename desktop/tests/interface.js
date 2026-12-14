async (session) => {
  const request = (cmd, args = {}) => window.__TAURI_INTERNALS__.invoke("request", { cmd, args });
  const errors = [];
  const pages = [];
  const themes = [];
  const find = (selector) => document.querySelector(selector);
  const byName = (selector, label) => [...document.querySelectorAll(selector)].find((item) => item.textContent.trim() === label);
  const check = (value, message) => {
    if (!value) throw new Error(message);
  };
  const delay = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
  const until = async (condition, label, timeout = 7000) => {
    const end = performance.now() + timeout;
    while (!condition()) {
      if (performance.now() > end) {
        const warning = document.querySelector('[role="alert"]');
        throw new Error(label + (warning ? " " + warning.textContent : ""));
      }
      await delay(50);
    }
  };
  const fill = (input, value) => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value").set.call(input, value);
    input.dispatchEvent(new InputEvent("input", {
      bubbles: true, inputType: value ? "insertText" : "deleteContentBackward", data: value || null,
    }));
  };
  const choose = async (selector, label) => {
    find(selector).click();
    await until(() => byName('[role="option"]', label), "Missing option " + label);
    byName('[role="option"]', label).click();
    await until(() => find(selector).textContent.trim() === label, "Option not selected " + label);
  };
  const checkQueue = async () => {
    const tile = (index) => find('[data-queue-index="' + index + '"]');
    const name = (index) => tile(index)?.querySelector("strong")?.textContent;
    await until(() => tile(0)?.draggable && tile(1)?.draggable, "Queue cannot be reordered");
    check(name(0) === "Bull" && name(1) === "Jessie", "Saved order was lost");
    const dataTransfer = new DataTransfer();
    const drag = (index, type) => {
      const target = tile(index);
      const { x, y, width, height } = target.getBoundingClientRect();
      target.dispatchEvent(new DragEvent(type, {
        bubbles: true, cancelable: true, dataTransfer, clientX: x + width / 2, clientY: y + height / 2,
      }));
    };
    drag(0, "dragstart");
    drag(1, "dragover");
    drag(1, "drop");
    drag(0, "dragend");
    await until(() => name(0) === "Jessie" && name(1) === "Bull", "Reordering by drag failed");
    find("#queue-entry-1").dispatchEvent(new KeyboardEvent("keydown", {
      key: "ArrowLeft", altKey: true, bubbles: true, cancelable: true,
    }));
    await until(() => name(0) === "Bull" && name(1) === "Jessie", "Keyboard reordering failed");
    check(document.activeElement.id === "queue-entry-0", "Keyboard focus did not follow the moved entry");
  };
  const pick = async (name) => {
    const row = () => byName(".file-row", name);
    await until(row, "No file " + name);
    row().click();
    const open = () => byName(".file-actions button", "Open");
    await until(() => open() && !open().disabled, "File selection not accepted");
    open().click();
    await until(() => !find(".file-footer"), "Picker did not close");
  };
  const checkCalibration = async (navigate, api, size) => {
    await navigate("Settings");
    byName(".settings-tabs button", "Device & performance").click();
    await until(() => byName("button", "Calibrate touch controls"), "Missing calibration command");
    const advanced = byName("button", "Advanced performance");
    advanced.click();
    const game = '[aria-label="Game app"]';
    await until(() => find(game), "Game app setting is missing");
    check(find(game).textContent.trim() === "Brawl Stars", "Unexpected default package");
    await choose(game, "Brawl Stars (BSD)");
    await choose(game, "Brawl Stars");
    advanced.click();
    byName("button", "Calibrate touch controls").click();
    await until(() => byName("button", "Open screenshot"), "No screenshot command");
    byName("button", "Open screenshot").click();
    await pick("Écran.png");
    await until(() => find(".cal-image img")?.naturalWidth === 640, "Calibration image missing");
    const steps = [[5, 10], [95, 90], [23, 72], [85, 67], [80, 75], [88, 85], [77, 82]];
    for (const [i, [x, y]] of steps.entries()) {
      const field = (axis) => find('[aria-label="Next point ' + axis + ' (%)"]');
      fill(field("X"), String(x));
      fill(field("Y"), String(y));
      await until(() => !field("Y").disabled && field("Y").value === String(y), "Point not set");
      field("Y").form.requestSubmit();
      await until(() => document.querySelectorAll(".cal-image span").length === i + 1, "Point " + i);
    }
    byName("button", "Save").click();
    const exportButton = () => byName("button", "Export profile…");
    await until(() => exportButton() && !exportButton().disabled, "Calibration did not save");
    check((await api("init")).profile?.includes("viewport"), "Stored profile has no viewport");
    exportButton().click();
    const field = () => find('.file-footer input[aria-label="File name"]');
    await until(() => field() && !field().disabled, "No profile file name");
    fill(field(), size);
    await until(() => field().value === size, "File name was not accepted");
    field().form.requestSubmit();
    await until(() => !find(".file-footer"), "Profile export failed");
  };
  const checkLanguages = async (api, firstRun) => {
    const trigger = () => find(".language-setting button");
    const search = () => find(".language-search input");
    const open = async () => {
      trigger().click();
      await until(() => search() && document.activeElement === search(), "Language search did not get focus");
      check(search().value === "", "Previous language search still present");
      const box = find(".language-popup").getBoundingClientRect();
      check(box.top >= -1 && box.bottom <= innerHeight + 1, "Language picker outside window");
      const flags = [...document.querySelectorAll(".language-item .language-flag")];
      check(flags.length === document.querySelectorAll(".language-item").length && flags.length > 1, "Missing language flags");
      await Promise.all(flags.map(flag => flag.decode()));
    };
    const change = async (query, label, code) => {
      await open();
      fill(search(), query);
      const choice = () => find(".language-item > span");
      await until(() => choice()?.textContent === label, "Missing language " + label);
      if (code === "fr") {
        await until(() => choice()?.parentElement.hasAttribute("data-highlighted"), "First language not highlighted");
        search().dispatchEvent(new KeyboardEvent("keydown", { key: "Enter", bubbles: true, cancelable: true }));
      } else {
        choice().click();
      }
      await until(() => !search() && !trigger().disabled, "Language menu still open");
      if (code) await until(() => document.documentElement.lang === code, "Language not applied: " + code);
      check(find(".language-setting .language-flag").src.endsWith("/" + document.documentElement.lang + ".svg"), "Wrong flag");
      check((await api("init")).language === code, "Language was not saved: " + code);
    };
    const initial = document.documentElement.lang;
    if (firstRun) await change("english", "English", "en");
    const name = find("#display-name");
    fill(name, "Unsaved");
    await open();
    fill(search(), "zzzzzz");
    await until(() => find(".language-empty")?.textContent === "No languages found.", "Missing empty result");
    search().dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", bubbles: true }));
    await until(() => !search(), "Cannot dismiss language picker");
    await change("francais", "Français", "fr");
    check(find("#language-label").textContent === "Langue", "Settings stayed in English");
    check(find("#display-name").value === "Unsaved", "Language change discarded a draft");
    await change("auto", "Langue du système", "");
    if (firstRun) check(document.documentElement.lang === initial, "System language not restored");
    await change("english", "English", "en");
    fill(name, "Alex");
  };
  const checkSession = async (navigate, api) => {
    await navigate("Debug");
    const benchmark = () => byName(".debug-page button", "Run benchmark");
    await until(benchmark, "Device benchmark is unavailable");
    benchmark().click();
    await until(() => find(".device-benchmark [role=status]"), "Benchmark did not start");
    byName(".device-benchmark button", "Cancel").click();
    await until(() => !find(".device-benchmark"), "Could not cancel the benchmark");
    benchmark().click();
    await until(() => find(".benchmark-result") || find(".device-benchmark [role=alert]"), "Device benchmark timed out", 35000);
    check(find(".benchmark-result")?.textContent.includes("CPU"), find(".device-benchmark")?.textContent);
    const times = Array.from(find(".benchmark-result").querySelectorAll("dt"));
    const metric = name => times.find(el => el.textContent === name)?.nextElementSibling?.textContent;
    check(/^\d+(\.\d+)? ms$/.test(metric("ADB round trip")), "Missing ADB timing");
    check(metric("Game window") === "In focus", "Missing game visibility");
    find('.device-benchmark [aria-label="Close dialog"]').click();
    await until(() => !find(".device-benchmark"), "Benchmark did not close");
    await navigate("Dashboard");
    const action = (name) => byName('.bot-actions button:not(:disabled)', name);
    await until(() => action("Start"), "Start is disabled");
    action("Start").click();
    await until(() => action("Pause"), "Session did not start", 15000);
    const running = await api("state");
    check(running.active && running.queue?.length === 2, "Unexpected running queue");
    check(!find(".queue-tile").draggable, "The active queue is editable");
    check(running.queue[0].brawler === "Bull" && running.queue[0].trophies === 1000, "Incorrect target");
    await navigate("Debug");
    const image = () => find(".debug-stage img");
    await until(() => image()?.naturalWidth && find(".debug-rates"), "Missing live preview", 25000);
    check(!benchmark(), "Benchmark can interfere with a session");
    check(image().naturalWidth === 576 && image().naturalHeight === 288,
      "Unexpected calibrated preview " + image().naturalWidth + "x" + image().naturalHeight);
    byName(".debug-page button", "Freeze preview").click();
    await until(() => image()?.alt === "Frozen frame", "Preview did not freeze");
    byName(".debug-page button", "Frame details").click();
    await until(() => find("#debug-timings")?.textContent.includes("CPU"), "Missing inference timings");
    byName(".debug-page button", "Resume preview").click();
    await until(() => image()?.alt === "Latest game frame", "Preview did not resume");
    await navigate("Dashboard");
    action("Pause").click();
    await until(() => action("Resume"), "Pause did not take effect");
    check((await api("state")).paused, "Engine not paused");
    action("Resume").click();
    await until(() => action("Pause"), "Resume did not take effect");
    action("Stop").click();
    await until(() => action("Start"), "Session did not stop", 15000);
    const ended = await api("state");
    check(ended.failed === false && !ended.active, "Session ended in an error");
    await navigate("Debug");
    await until(() => image()?.alt === "Last captured frame", "Session preview was lost");
  };
  const checkHistory = async (navigate) => {
    await navigate("History");
    const count = (n) => find(".history-count")?.textContent === n + " matches";
    await until(() => count(156), "Match count not restored");
    find('.history-pagination [aria-label="Next"]').click();
    await until(() => find(".history-pagination span")?.textContent.includes("Page 2"), "History paging");
    const field = find(".history-search input");
    fill(field, "Jessie");
    await until(() => count(30) && !find(".history-pagination"), "History filter");
    check([...document.querySelectorAll(".match-brawler")].every((row) => row.textContent.includes("Jessie")), "Wrong brawler");
    fill(field, "");
    await until(() => count(156), "History filter not cleared");
    byName(".history-heading button", "Trophy history").click();
    await until(() => find(".chart-series")?.getAttribute("d"), "Trophy chart missing");
    const chart = find(".trophy-chart");
    const inspect = (key) => chart.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
    inspect("Home");
    await until(() => find(".chart-tooltip"), "No match details on chart");
    const first = find(".chart-tooltip").textContent;
    inspect("End");
    await until(() => find(".chart-tooltip")?.textContent !== first, "Chart keyboard navigation");
    const readings = () => document.querySelectorAll(".trophy-readings tbody tr");
    check(readings().length === 120, "Missing recent matches");
    const newest = readings()[0].textContent;
    byName(".trophy-matches-heading button", "Older matches").click();
    await until(() => readings().length === 6 && readings()[0].textContent !== newest, "Older trophy page");
    byName(".trophy-matches-heading button", "Newer matches").click();
    await until(() => readings().length === 120 && readings()[0].textContent === newest, "Newer trophy page");
    find('.trophy-dialog [aria-label="Close dialog"]').click();
    await until(() => !find(".trophy-dialog"), "Trophy dialog stuck");
    await navigate("Logs");
    const lines = () => [...document.querySelectorAll(".console-message")];
    await until(() => lines().length === 200, "Recent log page");
    check(lines().at(-1).textContent === "Event 206", "Latest event missing");
    byName(".console-bar button", "Older").click();
    await until(() => lines().length === 6 && lines()[0].textContent === "Event 1", "Older log page");
    byName(".console-bar button", "Newer").click();
    await until(() => lines().length === 200 && lines()[0].textContent === "Event 7", "Log page boundary");
  };
  window.addEventListener("unhandledrejection", (e) => errors.push(String(e.reason)));
  window.addEventListener("error", (e) => errors.push(e.message));
  try {
    check(Object.isFrozen(window.alyp), "Missing desktop bridge");
    check(document.styleSheets.length > 0, "Stylesheet missing");
    const api = window.alyp.request;
    const init = await api("init");
    check(Array.isArray(init.systemLanguages), "Missing system languages");
    check(init.language === (init.displayName ? "en" : ""), "Language preference not restored");
    if (!init.displayName) {
      await until(() => document.querySelector(".welcome input"), "Welcome screen did not load");
      const input = document.getElementById("display-name");
      fill(input, "Alex");
      await until(() => !document.querySelector(".display-name-form button").disabled, "Name was not accepted");
      input.form.requestSubmit();
    }
    await until(() => document.querySelector(".dashboard-banner h1"), "Dashboard did not load");
    check(document.querySelector(".dashboard-banner h1").textContent.includes("Alex"), "Name not restored");
    const navigation = "#app-sidebar [data-slot=sidebar-menu-button]";
    const labels = Array.from(document.querySelectorAll(navigation));
    check(labels.length === 8, "Unexpected navigation");
    if (!init.displayName) {
      labels.at(-1).click();
      await until(() => find(".settings-tabs button"), "Settings not accessible on first launch");
      find(".settings-tabs button").click();
      await until(() => find(".language-setting button"), "Missing language setting");
      await checkLanguages(api, true);
    }
    await Promise.all([...document.images].filter((img) => img.loading !== "lazy").map((img) => img.decode()));
    const navigate = async (label) => {
      const button = byName(navigation, label);
      check(button, "Missing " + label);
      button.click();
      await until(() => button.getAttribute("aria-current") === "page", "Navigation failed");
      await delay(80);
      const page = document.querySelector("main.workspace");
      const alert = document.querySelector(".workspace-error");
      check(!alert, alert?.textContent);
      check(page.offsetWidth && page.offsetHeight && page.childElementCount > 1, "Page is empty");
      check(page.scrollWidth <= page.clientWidth + 1, "Overflow on " + page.dataset.page);
      return page.dataset.page;
    };
    for (const button of labels.slice(1).concat(labels[0])) {
      pages.push(await navigate(button.textContent.trim()));
    }
    if (init.displayName) {
      check(!init.sidebarDancer && !find(".sidebar-art img"), "Sidebar preference not restored");
      check(init.theme === "ocean" && document.documentElement.dataset.palette === "ocean", "Theme not restored");
      check(init.profile?.includes("support"), "Playstyle not restored");
      await checkHistory(navigate);
    }
    await navigate("Brawlers");
    for (const name of ["Rey", "Ruby", "Thunder Frogs"]) {
      const selector = '.brawler-catalog button[aria-label="Select ' + name + '"]';
      await until(() => find(selector), "Missing brawler " + name);
      const item = find(selector);
      item.scrollIntoView({ block: "nearest" });
      const portrait = item.querySelector("img");
      await until(() => portrait?.naturalWidth > 0, "Missing portrait for " + name);
      check(Math.max(portrait.naturalWidth, portrait.naturalHeight) <= 256, "Oversized portrait for " + name);
      item.click();
      await until(() => item.getAttribute("aria-pressed") === "true", "Cannot select " + name);
    }
    await navigate("Playstyles");
    if (!init.displayName) {
      byName("button", "Import .pyla").click();
      await pick("Sample.pyla");
    }
    await until(() => byName(".style-row h2", "Sample"), "Imported playstyle missing");
    const bull = '[aria-label="Playstyle for Bull"]';
    await until(() => find(bull), "Saved roster missing");
    find('[aria-label="Next brawlers"]').click();
    await until(() => find('[aria-label="Next brawlers"]').disabled, "Roster paging");
    const search = find(".style-assignments input");
    fill(search, "rt");
    await until(() => find('[aria-label="Playstyle for R-T"]') && !find(bull), "Roster filter");
    fill(search, "");
    await until(() => find(bull), "Roster filter not cleared");
    if (!init.displayName) await choose(bull, "Survival");
    const support = byName(".style-row h2", "Support").closest("article");
    const apply = support.querySelector("button");
    if (!init.displayName) apply.click();
    await until(() => apply.disabled && apply.classList.contains("style-applied"), "Default playstyle not applied");
    check(find(bull).textContent.trim() === "Survival", "Brawler override was lost");
    check(find('[aria-label="Playstyle for Jessie"]').textContent.trim() === "Default (Support)", "Default did not propagate");
    await navigate("Push all to");
    await until(() => find(".push-roster"), "Cached roster missing");
    const order = Array.from(document.querySelectorAll(".push-brawler"), (row) => row.textContent);
    check(order.join(",") === "Bull,Jessie", "Wrong trophy filter or order");
    if (!init.displayName) byName(".push-preview button", "Replace current queue").click();
    await until(() => find(".push-status"), "Queue not restored");
    await navigate("Brawlers");
    const save = byName("button", "Save");
    check(save, "Missing save button");
    save.click();
    await until(() => byName('[role="status"]', "Saved"), "Profile not saved");
    const saved = await api("init");
    check(saved.profile?.includes("support"), "Saved profile is stale");
    check(saved.profile?.includes("survive"), "Saved override missing");
    const appearance = async () => {
      await navigate("Settings");
      byName(".settings-tabs button", "Appearance").click();
      await until(() => find(".theme-choice"), "No themes");
    };
    await checkCalibration(navigate, api, session ? "wide" : init.displayName ? "compact" : "normal");
    await appearance();
    if (init.displayName) await checkLanguages(api, false);
    const dancer = find(".personalization-card [role=checkbox]");
    check(dancer, "Dancer option missing");
    if (init.sidebarDancer) dancer.click();
    await until(() => dancer.getAttribute("aria-checked") === "false" && !find(".sidebar-art img"), "Dancer not disabled");
    const options = [...document.querySelectorAll(".theme-choice")].map((item) => item.dataset.theme);
    check(options.length === 9, "Unexpected theme count");
    for (const theme of options.filter((item) => item !== "ocean").concat("ocean")) {
      const input = find('.theme-choice[data-theme="' + theme + '"] input');
      input.click();
      const palette = theme === "system" ? (matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light") : theme;
      await until(() => input.checked && document.documentElement.dataset.palette === palette, "Palette not applied " + theme);
      await navigate("Dashboard");
      const img = find(".dashboard-banner picture img");
      await img.decode();
      check(img.naturalWidth && img.currentSrc.endsWith("/" + palette + ".webp"), "Wallpaper mismatch " + theme);
      themes.push(theme);
      await appearance();
    }
    for (const tab of ["Device & performance", "Integrations", "Data"]) {
      const button = byName(".settings-tabs button", tab);
      button.click();
      await until(() => button.getAttribute("aria-current") === "page", "Settings tab " + tab);
      const view = find(".settings-content");
      check(view.scrollWidth <= view.clientWidth + 1, "Settings overflow " + tab);
    }
    await navigate("Dashboard");
    const settings = await api("integrationSettings");
    check(!settings.discord.hasToken && !settings.telegram.hasToken, "Unexpected saved bot");
    check((await api("state", { serial: "emulator-5554" })).state === "Ready", "Session status missing");
    check((await api("historyPage", { page: 0 })).total === (init.displayName ? 156 : 0), "Unexpected match history");
    check((await api("init")).displayName === "Alex", "Name was not saved");
    await checkQueue();
    if (session) await checkSession(navigate, api);
    check(!errors.length, errors.join(" "));
    await request("interfaceResult", { ok: true, pages, themes, width: innerWidth, height: innerHeight, session, restored: !!init.displayName });
  } catch (error) {
    await request("interfaceResult", { ok: false, pages, themes, message: String(error), stack: error.stack, errors });
  }
}
