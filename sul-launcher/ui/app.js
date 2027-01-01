"use strict";
const { invoke } = window.__TAURI__.core;
const { listen } = window.__TAURI__.event;

const $ = (id) => document.getElementById(id);
let ov = null;            // letzte Übersicht vom Backend
let busy = false;
let firstLoad = true;
let lastResult = null;    // {ok, message}
let runWarnings = [];
let mismatchInfo = null;
let currentTask = null;     // zuletzt gestarteter Vorgang (Befehl)
let taskEpoch = 0;          // zählt Auftragsstarts; ältere Übersichtsantworten werden verworfen
let lastModsKey = "";       // zuletzt gezeichnete Modliste (die Tabelle wird nur bei Änderungen neu gebaut)
let tsSeenMissing = false;  // TeamSpeak fehlte in dieser Sitzung schon einmal
let tsAwaitInstall = false; // Installer wurde gestartet, Installation steht aus
let askOpen = false;        // Frage aus dem laufenden Vorgang ist offen

// ---------- Skalierung ----------
// Der Inhalt ist für 960 x 660 entworfen und wächst oder schrumpft mit dem Fenster (wie bei einem Spiel-Launcher).
const BASE_W = 960, BASE_H = 660;
function fitWindow() {
  const scale = Math.min(window.innerWidth / BASE_W, window.innerHeight / BASE_H);
  document.documentElement.style.zoom = Math.max(0.7, Math.min(3, scale)).toFixed(3);
}
window.addEventListener("resize", fitWindow);
fitWindow();

// ---------- Hilfen ----------
function setStatus(text, kind) {
  const el = $("status");
  el.textContent = text;
  el.className = "status" + (kind ? " " + kind : "");
}

function setBar(p) {
  const bar = document.querySelector(".bar");
  const fill = $("bar-fill");
  // Der Balken ist nur zu sehen, solange etwas läuft.
  bar.classList.toggle("show", !!p);
  // Kleiner Balken: Vorbereitung der Mods, nur solange sie läuft.
  const prepOn = !!p && p.prep_total > 0 && p.prep_done < p.prep_total;
  $("prep").classList.toggle("show", prepOn);
  if (prepOn) {
    $("prep-fill").style.width = Math.round((p.prep_done / p.prep_total) * 100) + "%";
    $("prep-text").textContent = "Vorbereitung " + p.prep_done + " / " + p.prep_total;
  }
  if (!p) { bar.classList.remove("busy"); fill.style.width = "0"; return; }
  if (p.busy || !p.bytes_total) {
    if (p.total > 0 && !p.busy) {
      bar.classList.remove("busy");
      fill.style.width = Math.round((p.current / p.total) * 100) + "%";
    } else {
      bar.classList.add("busy");
      fill.style.width = "";
    }
  } else {
    bar.classList.remove("busy");
    fill.style.width = Math.min(100, (p.bytes_done / p.bytes_total) * 100).toFixed(1) + "%";
  }
}

function fmtBytes(b) {
  if (b >= 1073741824) return (b / 1073741824).toFixed(2) + " GB";
  if (b >= 1048576) return (b / 1048576).toFixed(1) + " MB";
  return Math.round(b / 1024) + " KB";
}

function confirmBox(text, yes = "Ja", no = "Nein") {
  return new Promise((resolve) => {
    $("modal-text").textContent = text;
    $("modal-yes").textContent = yes;
    $("modal-no").textContent = no;
    const before = document.activeElement;
    $("modal").classList.remove("hidden");
    // Tastatur: Fokus auf die sichere Wahl, Escape = Nein, Tab bleibt im Dialog.
    const keys = (ev) => {
      if (ev.key === "Escape") { ev.preventDefault(); done(false); }
      else if (ev.key === "Tab") {
        ev.preventDefault();
        (document.activeElement === $("modal-no") ? $("modal-yes") : $("modal-no")).focus();
      }
    };
    const done = (v) => {
      $("modal").classList.add("hidden");
      $("modal-yes").onclick = null;
      $("modal-no").onclick = null;
      document.removeEventListener("keydown", keys, true);
      if (before && before.focus) before.focus();
      resolve(v);
    };
    $("modal-yes").onclick = () => done(true);
    $("modal-no").onclick = () => done(false);
    document.addEventListener("keydown", keys, true);
    $("modal-no").focus();
  });
}

// Weggeklickte Meldungen bleiben weg, bis der Launcher neu startet oder sich ihr Text ändert.
const dismissedNotices = new Set();
function notice(text, kind, actions) {
  if (dismissedNotices.has(text)) return;
  const div = document.createElement("div");
  div.className = "notice" + (kind ? " " + kind : "");
  const span = document.createElement("span");
  span.textContent = text;
  div.appendChild(span);
  if (actions && actions.length) {
    const acts = document.createElement("div");
    acts.className = "acts";
    for (const a of actions) {
      const b = document.createElement("button");
      b.textContent = a.label;
      b.onclick = a.run;
      acts.appendChild(b);
    }
    div.appendChild(acts);
  }
  const close = document.createElement("button");
  close.className = "icon notice-close";
  close.textContent = "×";
  close.title = "Meldung ausblenden";
  close.setAttribute("aria-label", "Meldung ausblenden");
  close.onclick = () => { dismissedNotices.add(text); div.remove(); };
  div.appendChild(close);
  $("notices").appendChild(div);
}

// ---------- Hauptansicht ----------
function renderNotices() {
  $("notices").innerHTML = "";
  if (!ov) return;
  if (ov.notice) notice(ov.notice, "");
  if (ov.update_version && !busy) notice("Slingshot " + ov.update_version + " ist verfügbar (installiert: " + ov.version + ").", "", [{ label: "Aktualisieren", run: runSelfUpdate }]);
  if (ov.game_running) notice("Conan Exiles läuft. Beitreten, Starten und Aktualisieren sind gesperrt, bis das Spiel beendet ist.", "");
  else if (!ov.steam_running) notice("Steam läuft nicht. Steam muss zum Spielen laufen.", "warn", [{ label: "Steam starten", run: () => invoke("start_steam").catch(showError) }]);
  if (ov.setup_hint) notice(ov.setup_hint, "warn", [{ label: "Einstellungen", run: openSettings }]);
  if (ov.from_mismatch) notice("Die Modliste stammt aus dem letzten Mod-Mismatch des Servers.", "");
  if (mismatchInfo && mismatchInfo.pending && !busy && !ov.game_running) {
    const where = mismatchInfo.server ? "Server " + mismatchInfo.server + ", " : "";
    const skipped = mismatchInfo.without_id && mismatchInfo.without_id.length
      ? " " + mismatchInfo.without_id.length + " Einträge ohne Workshop-ID werden übersprungen (" + mismatchInfo.without_id.join(", ") + ")."
      : "";
    notice("Der Server hat eine andere Modliste gemeldet (" + where + mismatchInfo.count + " Mods, " + mismatchInfo.time + ")." + skipped + " Übernehmen und neu laden?", "warn", [
      { label: "Übernehmen", run: applyMismatch },
      { label: "Ignorieren", run: dismissMismatch },
    ]);
  }
  if (ov.server) for (const n of ov.server.notices) notice(n, "warn");
  renderBallistaNotices();
  for (const w of runWarnings) notice(w, "");
}

// ---------- Update von Slingshot ----------
let updateAsked = false;   // die Rückfrage kam in dieser Sitzung schon
async function runSelfUpdate() {
  if (!ov || !ov.update_version || busy) return;
  const version = ov.update_version;   // genau diese Fassung wird bestätigt und installiert
  const text = "Slingshot " + version + " ist verfügbar (installiert: " + ov.version + ").\n\n"
    + "Jetzt herunterladen und installieren? Slingshot wird dafür kurz beendet und startet danach neu. Einstellungen und Mods bleiben erhalten.";
  if (!(await confirmBox(text, "Aktualisieren", "Später"))) return;
  if (busy) return;
  startTask("self_update", { version }, "Update wird gesucht …");
}
async function updateCheck() {
  try { await invoke("update_check"); } catch (e) { /* nur Anzeige */ }
  await refresh();
  if (ov && ov.update_version && !updateAsked && !busy && !ov.game_running) {
    updateAsked = true;
    await runSelfUpdate();
  }
}

// ---------- Ballista (diese Fassung startet Ballista statt TeamSpeak) ----------
function renderBallistaNotices() {
  const o = ov.ballista;
  if (!o || !o.enabled || busy || o.installed) return;
  notice((o.error || "Ballista ist nicht installiert.") + " Für den Sprachchat wird es gebraucht; die Einrichtung gibt es beim Team von Schatten und Licht.", "warn", [
    { label: "Erneut prüfen", run: refresh },
  ]);
}

function renderBallistaLine() {
  const el = $("ts-line");
  const o = ov && ov.ballista;
  if (!o || !o.enabled) { el.classList.add("hidden"); return; }
  const text = !o.installed ? "Ballista: nicht installiert" : "Ballista: installiert" + (o.running ? " · läuft" : "");
  el.textContent = text;
  el.className = "tsline " + (o.installed ? "ok" : "warn");
  el.title = o.installed ? "Ballista: " + o.exe : (o.error || "");
}

function renderBallistaSettings() {
  const o = ov.ballista;
  const info = $("on-info");
  if (!o || !o.enabled) {
    info.textContent = "Ausgeschaltet: Ballista wird nicht gestartet, keine Hinweise.";
    info.className = "info";
  } else if (!o.installed) {
    info.textContent = o.error || "Ballista ist nicht installiert.";
    info.className = "info err";
  } else {
    info.textContent = "Erkannt: " + o.exe + (o.running ? " · Ballista läuft" : "");
    info.className = "info ok";
  }
}

// ---------- TeamSpeak (in dieser Fassung ohne Anzeige) ----------
function renderTsNotices() {
  const t = ov.ts;
  if (!t || !t.enabled || busy) return;
  if (!t.installed) {
    const acts = [];
    if (t.installer_available) acts.push({ label: "TeamSpeak 3 installieren", run: () => startTask("ts_installer", {}, "TeamSpeak 3 wird heruntergeladen …") });
    if (tsAwaitInstall) acts.push({ label: "Erneut prüfen", run: refresh });
    const text = ov.settings.ts_dir && t.error ? t.error : "TeamSpeak 3 ist nicht installiert. Für den Sprachchat wird es gebraucht.";
    notice(text, "warn", acts);
  } else if (t.plugin_available && !t.plugin_ok && t.plugin_foreign) {
    // Von Hand installiert: nur melden, wenn auf dem Server eine andere Fassung liegt.
    if (t.update === true) {
      notice("Für das TeamSpeak-Plugin gibt es ein Update. Es wird beim nächsten Spielstart installiert.", "", [
        { label: "Jetzt aktualisieren", run: () => startTask("ts_plugin", {}, "TeamSpeak-Plugin wird geprüft …") },
      ]);
    }
  } else if (t.plugin_available && !t.plugin_ok) {
    notice("Das TeamSpeak-Plugin für den Sprachchat ist nicht installiert.", "warn", [
      { label: "Plugin installieren", run: () => startTask("ts_plugin", {}, "TeamSpeak-Plugin wird geprüft …") },
    ]);
  } else if (t.update === true) {
    notice("Für das TeamSpeak-Plugin gibt es ein Update. Es wird beim nächsten Spielstart installiert.", "", [
      { label: "Jetzt aktualisieren", run: () => startTask("ts_plugin", {}, "TeamSpeak-Plugin wird geprüft …") },
    ]);
  }
}

function renderTsLine() {
  const el = $("ts-line");
  const t = ov && ov.ts;
  if (!t || !t.enabled) { el.classList.add("hidden"); return; }
  let text, kind = "";
  if (!t.installed) { text = "TeamSpeak: nicht installiert"; kind = "warn"; }
  else if (!t.plugin_available) { text = "TeamSpeak: installiert"; }
  else if (!t.plugin_ok && t.plugin_foreign) {
    if (t.update === true) { text = "TeamSpeak: Plugin installiert, Update verfügbar"; kind = "warn"; }
    else if (t.remote_error) { text = "TeamSpeak: Plugin installiert (Abgleich mit dem Server nicht möglich)"; }
    else { text = "TeamSpeak: Plugin installiert (wird geprüft)"; }
  }
  else if (!t.plugin_ok) { text = "TeamSpeak: Plugin nicht installiert"; kind = "warn"; }
  else if (t.update === true) { text = "TeamSpeak: Plugin " + t.plugin_version + ", Update verfügbar"; kind = "warn"; }
  else if (t.remote_error) { text = "TeamSpeak: Plugin " + t.plugin_version + " (Server nicht erreichbar)"; }
  else { text = "TeamSpeak: Plugin " + t.plugin_version + (t.update === false ? " aktuell" : ""); kind = "ok"; }
  if (t.installed && t.running) text += " · läuft";
  el.textContent = text;
  el.className = "tsline" + (kind ? " " + kind : "");
  el.title = t.installed ? "TeamSpeak-Ordner: " + t.install_dir + "\nPlugin-Ordner: " + t.plugins_dir : (t.error || "");
}

function renderTsSettings() {
  const t = ov.ts;
  const info = $("ts-info");
  if (!t.enabled) {
    info.textContent = "Ausgeschaltet: kein Plugin, kein Start, keine Hinweise.";
    info.className = "info";
  } else if (!t.installed) {
    info.textContent = t.error || "TeamSpeak 3 ist nicht installiert.";
    info.className = "info err";
  } else {
    let plugin = "nicht installiert";
    if (!t.plugin_ok && t.plugin_foreign) plugin = "installiert" + (t.update === true ? " (Update verfügbar)" : "");
    if (t.plugin_ok) plugin = t.plugin_version + (t.update === true ? " (Update verfügbar)" : t.update === false ? " (aktuell)" : "");
    info.textContent = "Erkannt: " + t.install_dir + " · Plugin: " + plugin + (t.running ? " · TeamSpeak läuft" : "");
    info.title = "Plugin-Ordner: " + t.plugins_dir;
    info.className = "info ok";
  }
  $("btn-ts-install").classList.toggle("hidden", !(t.enabled && !t.installed && t.installer_available));
  $("btn-ts-plugin").classList.toggle("hidden", !(t.enabled && t.installed && t.plugin_available));
}

// Hat TeamSpeak in dieser Sitzung gefehlt und ist jetzt da, wird das Plugin gleich installiert.
function tsAutoPlugin() {
  return;   // Ballista-Fassung: kein TeamSpeak-Plugin
  const t = ov && ov.ts;
  if (!t || !t.enabled) return;
  if (!t.installed) { tsSeenMissing = true; return; }
  if (!tsSeenMissing || busy || ov.game_running) return;
  tsSeenMissing = false;
  tsAwaitInstall = false;
  if (t.plugin_available && !t.plugin_ok) startTask("ts_plugin", {}, "TeamSpeak wurde gefunden, das Plugin wird installiert …");
}

// Die Prüfungen laufen nacheinander, damit nie ein älteres Ergebnis ein neueres überschreibt.
let tsChain = Promise.resolve();
function tsCheck() {
  tsChain = tsChain.then(async () => {
    await refresh();   // Ballista-Fassung: kein Abgleich mit dem TeamSpeak-Plugin-Server
  }).catch(() => {});   // ein Fehler darf die Reihe nicht dauerhaft anhalten
  return tsChain;
}

// ---------- Serverstatus (Mod-API) ----------
let serverChecking = false;
async function serverCheck() {
  if (serverChecking) return;
  serverChecking = true;
  try { await invoke("server_check"); } catch (e) { /* nur Anzeige */ }
  serverChecking = false;
  if (!busy) await refresh();
}

function renderServerLine() {
  const el = $("server-line");
  const s = ov && ov.server;
  if (!s) { el.classList.add("hidden"); return; }
  el.textContent = s.line;
  el.className = "serverline" + (s.kind ? " " + s.kind : "");
  el.title = s.detail || "";
}

function renderMain() {
  if (!ov) return;
  const blocked = busy || ov.game_running;
  $("btn-play").disabled = blocked || !!ov.game_error || (!ov.source_set && ov.mods.length === 0);
  $("btn-launch").disabled = $("btn-play").disabled;
  $("btn-update").disabled = blocked || (!ov.source_set && ov.mods.length === 0);
  $("btn-cancel").classList.toggle("hidden", !busy);
  $("btn-settings").disabled = busy;
  const cb = $("btn-char");
  cb.textContent = ov.settings.character_name ? "⚔ " + ov.settings.character_name : "⚔ Charaktername eintragen";
  cb.classList.add("hidden");   // Ballista-Fassung: Ballista nimmt den Discord-Namen
  cb.disabled = busy;

  if (!busy) {
    if (lastResult) {
      setStatus(lastResult.message, lastResult.ok ? "ok" : "err");
    } else if (ov.game_running) {
      setStatus("Conan Exiles läuft.");
    } else if (ov.mods.length === 0) {
      setStatus("Noch keine Modliste geladen.");
    } else {
      const missing = ov.mods.length - ov.mods_ready;
      setStatus(missing === 0 ? ov.mods.length + " Mods geladen" : missing + " von " + ov.mods.length + " Mods fehlen noch");
    }
  }
  const meta = [];
  if (ov.last_sync) meta.push("Liste vom " + ov.last_sync);
  meta.push("Version " + ov.version);
  $("meta").textContent = meta.join(" · ");
  $("btn-mods").textContent = "Modliste anzeigen (" + ov.mods.length + ")";

  const body = $("modrows");
  const modsKey = JSON.stringify(ov.mods);
  if (modsKey !== lastModsKey) {
  lastModsKey = modsKey;
  body.innerHTML = "";
  for (const m of ov.mods) {
    const tr = document.createElement("tr");
    const cells = [[String(m.nr), "num"], [m.title, ""], [m.date || "–", ""], [m.status, m.status !== "geladen" ? "missing" : ""]];
    for (const [text, cls] of cells) {
      const td = document.createElement("td");
      td.textContent = text;
      if (cls) td.className = cls;
      tr.appendChild(td);
    }
    tr.title = "Workshop-ID " + m.id;
    body.appendChild(tr);
  }
  }
  $("modpanel-title").textContent = "Modliste (" + ov.mods.length + ", Ladereihenfolge)";
  renderServerLine();
  renderBallistaLine();
  renderNotices();
}

async function refresh() {
  try {
    const epoch = taskEpoch;
    const fresh = await invoke("overview");
    if (epoch !== taskEpoch) return;   // inzwischen wurde ein Auftrag gestartet: diese Antwort ist veraltet
    ov = fresh;
    busy = ov.busy;
    renderMain();
    tsAutoPlugin();
    if (firstLoad) {
      firstLoad = false;
      // Erst den Namen erfragen, dann die Einstellungen öffnen, damit das Formular den Namen schon enthält.
      if (ov.setup_hint) openSettings();
    }
  } catch (e) {
    showError(e);
  }
}

function showError(e) {
  setStatus(String(e), "err");
}

async function checkMismatch() {
  try {
    mismatchInfo = await invoke("check_mismatch");
  } catch (e) {
    mismatchInfo = null;
  }
  renderNotices();
  return mismatchInfo;
}

async function startTask(cmd, args, text) {
  lastResult = null;
  runWarnings = [];
  try {
    await invoke(cmd, args);
    taskEpoch++;
    currentTask = cmd;
    busy = true;
    setStatus(text);
    setBar({ busy: true });
    renderMain();
  } catch (e) {
    showError(e);
  }
}

async function start(mode) {
  return startTask("start", { mode }, mode === "update" ? "Aktualisierung läuft …" : "Spielstart wird vorbereitet …");
}

async function applyMismatch() {
  try {
    await invoke("apply_mismatch");
    mismatchInfo = null;
    await refresh();
    await start("update");
  } catch (e) {
    showError(e);
  }
}

async function dismissMismatch() {
  try {
    await invoke("dismiss_mismatch");
    mismatchInfo = null;
    renderNotices();
  } catch (e) {
    showError(e);
  }
}

// ---------- Charaktername ----------
let nameOpen = null;
function askName() {
  if (nameOpen) return nameOpen;
  nameOpen = new Promise((resolve) => {
    const box = $("name-modal"), input = $("name-input"), msg = $("name-msg");
    input.value = (ov && ov.settings.character_name) || "";
    msg.textContent = "";
    box.classList.remove("hidden");
    input.focus();
    const done = (saved) => {
      box.classList.add("hidden");
      $("name-save").onclick = $("name-later").onclick = input.onkeydown = null;
      nameOpen = null;
      resolve(saved);
    };
    const save = async () => {
      try {
        await invoke("set_character_name", { name: input.value });
        ov = await invoke("overview");
        renderMain();
        done(true);
      } catch (e) {
        msg.textContent = String(e);
      }
    };
    $("name-save").onclick = save;
    $("name-later").onclick = () => done(false);
    input.onkeydown = (ev) => { if (ev.key === "Enter") save(); else if (ev.key === "Escape") done(false); };
  });
  return nameOpen;
}

// ---------- Einstellungen ----------
function openSettings() {
  if (!ov) return;
  const s = ov.settings;
  $("f-char").value = s.character_name;
  $("f-game").value = s.game_dir;
  $("f-mount").checked = s.mount_mods_in_place;
  $("f-be").checked = s.battleye;
  $("f-backend").value = s.download_backend === "steamcmd" ? "steamcmd" : "steamroom";
  $("f-sname").value = s.server.name;
  $("f-saddr").value = s.server.address;
  $("f-sport").value = s.server.port;
  $("f-spass").value = s.server.password;
  $("f-data").value = ov.data_dir;
  $("f-ts-enabled").checked = s.ts_enabled;
  $("f-ts-autostart").checked = s.ts_autostart;
  $("f-ts-autoconnect").checked = s.ts_autoconnect;
  $("f-ts-dir").value = s.ts_dir;
  renderTsSettings();
  $("f-on-enabled").checked = s.ballista_enabled;
  $("f-on-autostart").checked = s.ballista_autostart;
  $("f-on-link").value = s.ballista_link;
  renderBallistaSettings();
  const gi = $("game-info");
  if (ov.game_dir) { gi.textContent = "Erkannt: " + ov.game_dir; gi.className = "info ok"; }
  else { gi.textContent = ov.game_error || ""; gi.className = "info err"; }
  $("data-info").textContent = ov.data_fallback && !ov.data_custom
    ? "Der Programmordner ist nicht beschreibbar, darum liegen die Daten im Benutzerordner."
    : (ov.data_custom ? "Eigener Datenordner." : "Standard: Ordner data neben dem Programm.");
  const hint = $("settings-hint");
  hint.textContent = ov.setup_hint || "";
  hint.classList.toggle("hidden", !ov.setup_hint);
  $("settings-msg").textContent = "";
  $("settings-msg").className = "info";
  $("view-main").classList.add("hidden");
  $("view-settings").classList.remove("hidden");
}

function closeSettings() {
  $("view-settings").classList.add("hidden");
  $("view-main").classList.remove("hidden");
  refresh();
}

function settingsMsg(text, ok) {
  const m = $("settings-msg");
  m.textContent = text;
  m.className = "info " + (ok ? "ok" : "err");
}

function readForm() {
  const port = parseInt($("f-sport").value, 10);
  return {
    character_name: $("f-char").value.trim(),
    game_dir: $("f-game").value.trim(),
    server: {
      name: $("f-sname").value.trim(),
      address: $("f-saddr").value.trim(),
      port: Number.isFinite(port) && port > 0 && port < 65536 ? port : 0,
      password: $("f-spass").value,
    },
    mount_mods_in_place: $("f-mount").checked,
    battleye: $("f-be").checked,
    download_backend: $("f-backend").value,
    ts_enabled: $("f-ts-enabled").checked,
    ts_autostart: $("f-ts-autostart").checked,
    ts_autoconnect: $("f-ts-autoconnect").checked,
    ts_dir: $("f-ts-dir").value.trim(),
    ballista_enabled: $("f-on-enabled").checked,
    ballista_autostart: $("f-on-autostart").checked,
    ballista_link: $("f-on-link").value.trim(),
  };
}

async function saveSettings() {
  const s = readForm();
  if (s.server.address && !s.server.port) { settingsMsg("Bitte einen gültigen Port (1–65535) eintragen.", false); return false; }
  if (!s.server.port) s.server.port = 7777;
  try {
    await invoke("save_settings", { settings: s });
    settingsMsg("Gespeichert.", true);
    tsCheck();   // ein anderer TeamSpeak-Ordner braucht einen neuen Abgleich
    ov = await invoke("overview");
    return true;
  } catch (e) {
    settingsMsg(String(e), false);
    return false;
  }
}

// ---------- Ereignisse ----------
listen("progress", (ev) => {
  const p = ev.payload;
  busy = true;
  setStatus(p.text);
  setBar(p);
  $("substatus").textContent = p.bytes_total ? fmtBytes(p.bytes_done) + " von " + fmtBytes(p.bytes_total) : (p.total ? p.current + " von " + p.total + " fertig" : " ");
});

listen("ask", async (ev) => {
  askOpen = true;
  const yes = await confirmBox(String(ev.payload), "Ja", "Nein");
  if (!askOpen) return;
  askOpen = false;
  invoke("answer", { yes }).catch(showError);
});

listen("ask-closed", () => {
  if (askOpen) { askOpen = false; $("modal").classList.add("hidden"); }
});

listen("finished", async (ev) => {
  const f = ev.payload;
  busy = false;
  if (askOpen) { askOpen = false; $("modal").classList.add("hidden"); }
  if (currentTask === "ts_installer" && f.ok) tsAwaitInstall = true;
  // Update nicht gelaufen (andere Fassung, Download-Fehler, inzwischen zurückgezogen): neu suchen, damit der
  // Hinweis mit Knopf zum Stand auf dem Server passt.
  const retryUpdate = currentTask === "self_update";
  currentTask = null;
  lastResult = { ok: f.ok, message: f.message };
  runWarnings = f.warnings || [];
  setBar(null);
  $("substatus").textContent = " ";
  await refresh();
  if (!f.launched) await checkMismatch();
  tsCheck();
  if (retryUpdate) { try { await invoke("update_check"); } catch (e) { /* nur Anzeige */ } await refresh(); }
});

listen("game-exited", async () => {
  lastResult = null;
  setBar(null);
  await refresh();
  await checkMismatch();
});

$("btn-play").onclick = () => start("join");
$("btn-launch").onclick = () => start("launch");
$("btn-update").onclick = () => start("update");
$("btn-cancel").onclick = () => invoke("cancel");
$("btn-settings").onclick = openSettings;
$("btn-char").onclick = () => askName();
$("btn-back").onclick = closeSettings;
$("btn-mods").onclick = () => $("modpanel").classList.remove("hidden");
$("btn-mods-close").onclick = () => $("modpanel").classList.add("hidden");
$("btn-save").onclick = async () => { if (await saveSettings()) closeSettings(); };
$("form").onsubmit = (e) => e.preventDefault();

$("btn-detect").onclick = async () => {
  const gi = $("game-info");
  gi.textContent = "Suche …";
  gi.className = "info";
  try {
    const dir = await invoke("detect_game");
    $("f-game").value = "";
    gi.textContent = "Erkannt: " + dir + " (wird automatisch benutzt)";
    gi.className = "info ok";
  } catch (e) {
    gi.textContent = String(e);
    gi.className = "info err";
  }
};

async function changeDataDir(path) {
  // Eingaben im Formular würden sonst durch die gespeicherten Werte ersetzt; Moddateien bleiben im alten Ordner.
  const text = "Datenordner wechseln?\n\nDeine Eingaben in den Einstellungen werden vorher gespeichert und mitgenommen, "
    + "wenn der neue Ordner noch keine Einstellungen hat. Bereits geladene Mods werden nicht mitkopiert.";
  if (!(await confirmBox(text, "Speichern und wechseln", "Abbrechen"))) return;
  if (!(await saveSettings())) return;
  try {
    const dir = await invoke("set_data_dir", { path });
    ov = await invoke("overview");
    openSettings();
    settingsMsg("Datenordner: " + dir, true);
  } catch (e) {
    settingsMsg(String(e), false);
  }
}
$("btn-data").onclick = () => changeDataDir($("f-data").value.trim());
$("btn-data-reset").onclick = () => changeDataDir(null);
$("btn-discord").onclick = () => invoke("open_link", { which: "discord" }).catch(showError);
$("btn-web").onclick = () => invoke("open_link", { which: "website" }).catch(showError);
$("btn-logs").onclick = () => invoke("open_logs").catch((e) => settingsMsg(String(e), false));

$("btn-mismatch").onclick = async () => {
  settingsMsg("Spiel-Logs werden gelesen …", true);
  const info = await checkMismatch();
  if (!info) { settingsMsg("Kein Mod-Mismatch in den Spiel-Logs gefunden.", false); return; }
  if (!info.differs) { settingsMsg("Die Liste des letzten Mismatch (" + info.time + ") stimmt mit der aktuellen überein.", true); return; }
  let text = "Letzter Mod-Mismatch: " + info.time + (info.server ? ", Server " + info.server : "") + ".\n" +
    "Der Server meldete " + info.count + " Mods. Diese Liste übernehmen und die Mods neu laden?";
  if (info.without_id.length) text += "\n\nOhne Workshop-ID (werden übersprungen): " + info.without_id.join(", ");
  if (!(await confirmBox(text, "Übernehmen", "Abbrechen"))) { settingsMsg("", true); return; }
  closeSettings();
  await applyMismatch();
};

// Laufende Programme regelmäßig prüfen (Steam, Spiel), solange nichts läuft.
setInterval(() => { if (!busy && !$("view-main").classList.contains("hidden")) refresh(); }, 6000);
// Serverstatus (Spieler, geplanter Neustart) jede Minute neu holen; Trebuchet meldet ihn ebenfalls minütlich.
setInterval(() => { if (!busy && !$("view-main").classList.contains("hidden")) serverCheck(); }, 60000);

// TeamSpeak im Formular abgewählt: Installieren-Knöpfe sofort ausblenden.
$("f-ts-enabled").addEventListener("change", () => {
  if (!$("f-ts-enabled").checked) { $("btn-ts-install").classList.add("hidden"); $("btn-ts-plugin").classList.add("hidden"); }
  else if (ov && ov.ts) renderTsSettings();
});
$("btn-ts-plugin").onclick = async () => {
  if (!$("f-ts-enabled").checked) return;   // Anbindung im Formular gerade abgewählt
  if (!(await saveSettings())) return;
  closeSettings();
  startTask("ts_plugin", {}, "TeamSpeak-Plugin wird geprüft …");
};
$("btn-ts-install").onclick = async () => {
  if (!$("f-ts-enabled").checked) return;
  if (!(await saveSettings())) return;
  closeSettings();
  startTask("ts_installer", {}, "TeamSpeak 3 wird heruntergeladen …");
};

refresh().then(() => { serverCheck(); return checkMismatch(); }).then(tsCheck).catch(() => {});
updateCheck();   // unabhängig von den anderen Prüfungen
