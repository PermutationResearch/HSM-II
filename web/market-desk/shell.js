// Windows 98 shell shared by every page: Start menu (mouse and keyboard),
// window minimize/maximize, taskbar clock. Cosmetic state only; nothing here
// reads or writes chain data. Classic script: CSP is script-src 'self'.
(() => {
  const $ = (id) => document.getElementById(id);
  const start = $("start-button"), menu = $("start-menu"), win = document.querySelector(".window");

  const storageKey = "robinhood98.preferences.v1";
  const defaults = { timeZone: "America/New_York", hourFormat: "24", showSeconds: true };
  const normalize = (value) => {
    const result = { ...defaults };
    if (!value || typeof value !== "object") return result;
    try {
      if (typeof value.timeZone === "string") {
        new Intl.DateTimeFormat("en-US", { timeZone: value.timeZone });
        result.timeZone = value.timeZone;
      }
    } catch { /* Invalid timezone uses the default. */ }
    if (["12", "24"].includes(value.hourFormat)) result.hourFormat = value.hourFormat;
    if (typeof value.showSeconds === "boolean") result.showSeconds = value.showSeconds;
    return result;
  };
  const read = () => {
    try { return normalize(JSON.parse(localStorage.getItem(storageKey))); }
    catch { return { ...defaults }; }
  };
  let preferences = read();
  const dateFormatters = new Map();
  const formatDate = (value, { timeOnly = false, zone = true, settings = preferences } = {}) => {
    const date = new Date(value);
    if (!Number.isFinite(date.getTime())) return "—";
    const options = { timeZone: settings.timeZone, hourCycle: settings.hourFormat === "12" ? "h12" : "h23", hour: "2-digit", minute: "2-digit" };
    if (settings.showSeconds) options.second = "2-digit";
    if (!timeOnly) Object.assign(options, { year: "numeric", month: "short", day: "numeric" });
    if (zone) options.timeZoneName = "short";
    const key = JSON.stringify(options);
    if (!dateFormatters.has(key)) {
      if (dateFormatters.size >= 16) dateFormatters.delete(dateFormatters.keys().next().value);
      dateFormatters.set(key, new Intl.DateTimeFormat("en-US", options));
    }
    return dateFormatters.get(key).format(date);
  };
  window.desktopPreferences = Object.freeze({ formatDate });
  const tick = () => {
    const clock = $("clock");
    if (!clock) return;
    clock.textContent = preferences.timeZone === "America/New_York"
      ? `${formatDate(Date.now(), { timeOnly: true, zone: false })} NYC`
      : formatDate(Date.now(), { timeOnly: true });
    clock.title = `Timezone: ${preferences.timeZone} · Change in Start → Settings`;
  };
  const notify = () => { tick(); window.dispatchEvent(new Event("desktop-preferences-change")); };
  window.addEventListener("storage", (event) => {
    if (event.key === storageKey || event.key === null) { preferences = read(); notify(); }
  });

  const dialog = document.createElement("dialog");
  dialog.className = "shell-settings";
  dialog.setAttribute("aria-labelledby", "settings-title");
  dialog.innerHTML = `
    <div class="title-bar"><span class="title-bar-text" id="settings-title">⚙ Settings</span><div class="title-bar-controls"><button type="button" id="settings-close" aria-label="Close settings">✕</button></div></div>
    <form id="settings-form" class="shell-settings-body">
      <h2>Date & time</h2><p>Choose how times appear across Live Tape, Stock Screener and Portfolio Lab.</p>
      <label for="settings-timezone">Timezone</label><select id="settings-timezone"></select>
      <div class="shell-settings-row"><div><label for="settings-format">Clock format</label><select id="settings-format"><option value="24">24-hour · 14:30</option><option value="12">12-hour · 2:30 PM</option></select></div><label class="shell-settings-check"><input id="settings-seconds" type="checkbox">Show seconds</label></div>
      <div class="shell-settings-preview"><span>Preview</span><output id="settings-preview"></output></div>
      <p class="shell-settings-note">Saved in this browser. Market sessions and calculation windows stay tied to the source data.</p>
      <p id="settings-error" role="alert" hidden></p>
      <div class="shell-settings-actions"><button type="button" id="settings-reset">Use defaults</button><button type="button" id="settings-cancel">Cancel</button><button type="submit">Save settings</button></div>
    </form>`;
  document.body.append(dialog);
  const zones = new Set(["UTC", "America/New_York", "America/Toronto", "America/Chicago", "America/Denver", "America/Los_Angeles", "Europe/London", "Europe/Paris", "Asia/Dubai", "Asia/Kolkata", "Asia/Singapore", "Asia/Hong_Kong", "Asia/Tokyo", "Australia/Sydney", Intl.DateTimeFormat().resolvedOptions().timeZone, ...(Intl.supportedValuesOf?.("timeZone") || [])]);
  const timezone = $("settings-timezone");
  for (const zone of [...zones].sort()) timezone.add(new Option(zone.replaceAll("_", " ").replaceAll("/", " / "), zone));
  const formValues = () => ({ timeZone: timezone.value, hourFormat: $("settings-format").value, showSeconds: $("settings-seconds").checked });
  const preview = () => { $("settings-preview").textContent = formatDate(Date.now(), { settings: formValues() }); };
  const populate = (value) => {
    if (![...timezone.options].some(option => option.value === value.timeZone)) timezone.add(new Option(value.timeZone, value.timeZone));
    timezone.value = value.timeZone;
    $("settings-format").value = value.hourFormat;
    $("settings-seconds").checked = value.showSeconds;
    $("settings-error").hidden = true;
    preview();
  };
  $("settings-form").addEventListener("input", preview);
  $("settings-reset").addEventListener("click", () => populate(defaults));
  for (const id of ["settings-close", "settings-cancel"]) $(id).addEventListener("click", () => dialog.close());
  dialog.addEventListener("close", () => start?.focus());
  // Keep page-level trading/filter shortcuts out of the settings window.
  dialog.addEventListener("keydown", event => event.stopPropagation());
  $("settings-form").addEventListener("submit", event => {
    event.preventDefault();
    const next = normalize(formValues());
    try { localStorage.setItem(storageKey, JSON.stringify(next)); }
    catch {
      $("settings-error").textContent = "Could not save settings. Browser storage may be disabled or full. Your previous settings are unchanged.";
      $("settings-error").hidden = false;
      return;
    }
    preferences = next;
    notify();
    dialog.close();
  });

  if (start && menu) {
    const items = () => [...menu.querySelectorAll("a, button")];
    const setOpen = (open) => {
      menu.hidden = !open;
      start.classList.toggle("open", open);
      start.setAttribute("aria-expanded", String(open));
      if (open) items()[0]?.focus();
    };
    const settingsItem = document.createElement("li");
    const settingsButton = document.createElement("button");
    settingsButton.type = "button";
    settingsButton.textContent = "Settings…";
    settingsButton.setAttribute("aria-label", "Settings…");
    settingsButton.className = "start-settings";
    settingsItem.append(settingsButton);
    menu.querySelector("ul").append(settingsItem);
    settingsButton.addEventListener("click", () => { setOpen(false); populate(preferences); dialog.showModal(); timezone.focus(); });
    start.addEventListener("click", (event) => { event.stopPropagation(); setOpen(menu.hidden); });
    document.addEventListener("click", (event) => { if (!menu.hidden && !menu.contains(event.target)) setOpen(false); });
    document.addEventListener("keydown", (event) => {
      if (menu.hidden) return;
      if (event.key === "Escape") { setOpen(false); start.focus(); return; }
      if (event.key === "ArrowDown" || event.key === "ArrowUp") {
        const list = items(), at = list.indexOf(document.activeElement);
        const next = event.key === "ArrowDown" ? (at + 1) % list.length : (at - 1 + list.length) % list.length;
        list[next]?.focus();
        event.preventDefault();
      }
    });
    // Tabbing out of the menu closes it, the way a real Start menu loses focus.
    menu.addEventListener("focusout", (event) => {
      const to = event.relatedTarget;
      if (!menu.hidden && to && !menu.contains(to) && to !== start) setOpen(false);
    });
  }

  if (win) {
    const status = $("win-status");
    const idle = status ? status.textContent : "";
    win.querySelectorAll("[data-win]").forEach((button) => button.addEventListener("click", () => {
      if (button.dataset.win === "min") win.classList.toggle("minimized");
      if (button.dataset.win === "max") { win.classList.toggle("maximized"); win.classList.remove("minimized"); }
      const minimized = win.classList.contains("minimized"), maximized = win.classList.contains("maximized");
      win.querySelector('[data-win="max"]')?.setAttribute("aria-pressed", String(maximized));
      if (status) status.textContent = minimized ? "minimized" : maximized ? "maximized" : idle;
    }));
    // Clicking the window's own taskbar entry restores it from minimized.
    document.querySelector(".task.active")?.addEventListener("click", (event) => {
      if (win.classList.contains("minimized")) { event.preventDefault(); win.classList.remove("minimized"); }
    });
  }

  tick();
  setInterval(tick, 1000);
})();
