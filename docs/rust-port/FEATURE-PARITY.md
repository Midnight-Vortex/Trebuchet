# Funktions-Parität: Rust-Port gegen `master`

**Zuletzt mit `master` abgeglichen:** Commit `bf1e7d9` (Release 0.9.39); Branch `ModAPI` bis `7103750`.
Der C#-Code ist aus diesem Branch entfernt; nachsehen mit `git show master:<Pfad>` bzw. `git show ModAPI:<Pfad>`.
Neues in `master` finden: `git fetch origin master && git log --oneline bf1e7d9..origin/master`.

Diese Liste ist die Prüfliste für den Nachbau. Jede Zeile steht für einen Abschnitt der Inventur
[`FEATURE-INVENTORY.md`](FEATURE-INVENTORY.md); dort stehen die Einzelheiten (Regeln, Grenzen, Standardwerte), die
erfüllt sein müssen. Ablauf siehe [`PLAN.md`](PLAN.md#parität-prüfen-ablauf).

**Status:** ⬜ offen · 🟡 teilweise · ✅ fertig (mit Test) · ➖ bewusst entfallen (Grund in der Zeile)

| Phase | ⬜ | 🟡 | ✅ |
|-------|----|----|----|
| Stand nach Phase 0 (87 Abschnitte) | 76 | 11 | 0 |
| Stand nach dem Design-Entwurf | 70 | 17 | 0 |
| Stand nach Welle 3 (GUI mit echten Daten, Konsole, Abgleich aller Zeilen) | 2 | 25 | 76 |

---

## 1. Editionen, Kommandozeile, Einzelinstanz, Neustart

| Inventur | Status | Rust | Bemerkung |
|---|---|---|---|
| Editionen (App-IDs, Ordner, Dateinamen, Binaries, INI-Ordner, `-xls=ext`) | ✅ | `trebuchet-core::edition`, `constants` | Alles portiert; Namen der UI-Einstellungsdateien in `trebuchet-data::ui_config`, Prüfung der Client-Installation in `operations.rs` (`is_client_install_valid`) |
| Trebuchet-Kommandozeile (`--catapult`, `--experiment`, `--restart`, `--send-ctrl-c`, Mutex, Editionsauswahl, Neustart, Autostart, Fenstertitel) | ✅ | `main.rs`, `edition_picker.rs`, `trebuchet-os` | Editionsschalter, `--send-ctrl-c` als Erstes, Mutex `TotTrebuchet` mit Fokus auf das laufende Fenster, `--restart`, Editionsauswahl ohne Schalter (startet sich mit dem Schalter neu), `--experiment`, Neustart (auch als Administrator), Autostart in den Einstellungen, Fenstertitel, `--catapult` an den Launcher. Neu (0.10.17): scheitert OpenGL erst beim Fensterstart, startet Trebuchet einmal mit `--renderer software` neu (nur ohne Vorgabe); „Microsoft Basic Render Driver“ wählt den CPU-Renderer; Startgröße passt sich kleinen Arbeitsflächen an (RDP) |
| Boulder (`lamb client/server`, `kill`, `bot`, Exit-Codes, Logging, Startprüfungen) | ✅ | `crates/boulder` (`main.rs`, `lamb.rs`, `bot.rs`) | Editionsschalter inkl. Konfliktregel, `--experiment`, `lamb client` (`-m -s -b -a`) und `lamb server` (`-m -s -i`, laufende Server erkennen, Update vor dem Start), `kill server [i]`/`kill client`, `bot`, Boulder-Log mit Konsole, Strg+C-Helfer, Prüfung des Profilordners. Zusätzlich: `mods update/status`, `server install`. Exit-Code 1 bei Fehlern (C#: HResult der Ausnahme). |

## 2. Steam

| Inventur | Status | Rust | Bemerkung |
|---|---|---|---|
| Sitzung und Login (anonym, eine Operation zugleich, Abbruch, Fortschritt, Reconnect) | 🟡 | `trebuchet-steam::{session, status, steam}` | Eine gemeinsame anonyme Verbindung, eine Operation zugleich mit Abbruch, Fortschritt global und je Mod, Reconnect nach 3× Build 0; Tests mit Fakes. Steam-Widget mit echten Daten (Status, Backend, laufender Download live mit Name bzw. Anzahl der Mods, „x von y Mods“, MB/s und Knopf „Abbrechen“; jede Zeile der Mod-Listen zeigt ihren eigenen Fortschritt, auch wenn mehrere Mods gleichzeitig laden; ein Abbruch beendet auch die Teile, die steamroom schon angefangen hat, statt die ganze Datei zu Ende zu laden). Mod-Updates live getestet (steamroom); fehlt: Live-Test des Abbruchs |
| Server installieren/aktualisieren (Instanz 0, `buildid`, Kopien 1..N, Kopier-Marker, Junctions entfernen) | 🟡 | `trebuchet-steam::{steamroom_backend, app_info, instances, steam}` | Server-Download über steamroom (PICS, Windows-Depots, Delta mit gespeichertem Manifest), Fallback DepotDownloader, `buildid`, Kopien mit Marker, Links entfernen über Trait (`OsInstanceFs` im Launcher mit `trebuchet-os`). Fehlt: Live-Test |
| Workshop-Mods (Download, Status, Pfadauflösung, Details, Änderungsnotizen, Suche, Kompatibilität) | 🟡 | `trebuchet-steam::{webapi, mod_details, workshop_search, downloader}`, `trebuchet-core::workshop` | Download mit beiden Backends + Fallback, Status, Pfadauflösung, Web-API-Details mit 15-min-Cache, Tags nachladen, Änderungsnotizen, Suche mit Seiten und Editionsfilter, Kompatibilitätsprüfung, Delta beim Mod-Update über steamroom (Manifest der installierten Version im Mod-Ordner unter `.DepotDownloader/manifests`; entfernte Dateien werden gelöscht, unveränderte behalten). Fehlt: Live-Test. Schneller in Rust: die parallelen Mods teilen eine Grenze für Chunk-Anfragen (eine allein übrige große Mod nutzt alle Download-Plätze statt ihres Anteils), ein CDN-Client mit Serverliste für alle Mods eines Updates (10 min), Depot-Schlüssel je App einmal, Version und App aus der Web-API statt einer Steam-Anfrage je Mod (bei Fehler doch Steam), 180 s Zeitgrenze je Chunk |
| Update-Prüfung und Dateiprüfung (Verify files, unbenutzte Mods entfernen, Ordner-Watcher, Web-API-Client) | ✅ | `trebuchet-steam::{storage, steam, webapi}` | Web-API-Client, Update-Status inkl. „fehlt“, unbenutzte Mods entfernen (ganze Ordner), Steam-Cache leeren für „Daten prüfen“; „Mods aktualisieren“ lädt nur Mods mit Update, fehlende oder beschädigte (Datei fehlt), aktuelle werden übersprungen (alle nur mit der Einstellung „Alle prüfen“, Test); angebunden im Dashboard (Dateien prüfen) und in der Werkzeugkiste. Statt `FileSystemWatcher` sieht die Modliste alle 4 s nach den Dateien und nach jedem Download sofort |

## 3. Modlisten, Sync-Listen, Import/Export

| Inventur | Status | Rust | Bemerkung |
|---|---|---|---|
| Modlisten-Profil (`Modlists/<name>.json`, `trebuchet://mods/…`) | ✅ | `trebuchet-data` (`ModListProfile`, `files`) | Modell, Verweise, Laden/Speichern wie im Original; Tests. GUI im Panel Mods |
| Sync-Profil (Steam-Sammlung, JSON-URL, Grenzen, Löschen, Fallback-Auswahl) | ✅ | `trebuchet-data` (`sync`, `files`) | Modell, URL-Art, 10-MB- und Typ-Prüfung, Import, Fallback-Auswahl. Synchronisieren im Panel (Steam-Sammlung über die Web-API, JSON mit 10-MB-, Typ- und Zeitprüfung) |
| Import/Export (JSON, Text, Auto-Erkennung, „als Text bearbeiten“, Datei-Menü aller Profile) | ✅ | `trebuchet-data` (`import`, `ProfileStore`) | Importer, Auto-Erkennung, Export, Text-Bearbeitung, Datei-Menü-Logik (Namen, Umbenennen mit Verweisen, Löschen); Tests. Datei-Menü in der GUI (`profile_menu.rs`: Neu, Import, Export bei Listen, Duplizieren, Umbenennen mit Verweisen in den Einstellungen, Löschen mit Sperre für benutzte Profile, Ordner). Dateimenü importiert JSON wie das Original, Text über „Als Text bearbeiten“ (Schleife bis lesbar) |
| Modlisten-Editor (Zeilentypen, Aktionen, Drag & Drop, Sortierung/Suche nur Anzeige, Regex-Zeitlimit, Nur-Lesen) | ✅ | `mod_list.rs` | Zeilentypen (Workshop, nur ID, lokale Datei, nicht im Workshop), Status, Größe, Vorschaubild, Fortschritt des laufenden Downloads, Aktionen Update (nur wenn Downloads erlaubt), Entfernen, Workshop-Seite (öffnet den Browser über die Shell wie `Utils.OpenWeb`: `window.rs` nimmt jede `open_url`-Anfrage aus dem Frame, `trebuchet_os::files::open_web` öffnet nur http/https; gilt auch für Workshop-Suche und Discord-Anleitung, mit beiden Renderern); Ziehen ändert die Ladereihenfolge, `.pak` per Drag & Drop; Anzeige sortiert nach Ladereihenfolge/Aktualisiert (ohne Zeit zuletzt)/Name/Größe, auf- oder absteigend, Regex-Suche über Titel, Eintrag und Dateipfad, „x / y Mods“, Ansicht zurücksetzen, ungültiger Regex als Fehler; Sync-Listen nur lesend mit derselben Werkzeugleiste. Das Regex-Zeitlimit entfällt: die Regex-Engine läuft in linearer Zeit, zu große Muster gelten als ungültig; Tests. Optimiert (0.10.17): nur sichtbare Zeilen werden gezeichnet und laden Bilder (Ziehen bleibt), Vorschaubilder mit Speicher- und Decoder-Grenzen und Textur-Budget, Status und Größe springen beim Hover nicht mehr |
| Modliste aus Mod-Mismatch im Spiel-Log | ✅ | `trebuchet-data` (`mismatch`) | Alle Zeilenformen, neueste 10 Logs; ModMismatchLogChecks portiert. Knopf im Panel Mods (Name „Server <Adresse>“, Einträge ohne ID im Dialog) |
| `ModListUtil.TryParseModId` | ✅ | `trebuchet-data` (`modlist`) | Mit Tests |

## 4. Client-Profile, Spielstart, INI, Spieldateien

| Inventur | Status | Rust | Bemerkung |
|---|---|---|---|
| Client-Profil (Felder und Standardwerte, Panel-Bedingungen, Verbindungen) | ✅ | `trebuchet-data` (`ClientProfile`), `panels/game_saves.rs` | Alle Felder mit Standardwerten und Bedingungen (Enhanced, Experimente), Verbindungen bearbeiten (Spalten fester Breite: im Raster waren die Felder nur so breit wie ihre Überschrift; Passwort mit Auge zum Zeigen), Speichern nach jeder Änderung, Größe, Panel nur mit gültigem Spiel und Verwaltung |
| Client-Start (Sperre, `GameSaved`-Junction, INI, Auto-Connect, Modlisten-Datei in `%TEMP%`, Argumente, echten Prozess finden, Priorität/Affinität, Steam muss laufen) | 🟡 | `trebuchet-launcher` (`launcher::start`) | Ablauf wie `CatapultClientProcess` (Sperre, Junction, INI, Auto-Connect, Modlisten-Datei mit 30-Tage-Aufräumen, echten Prozess finden, Priorität/Affinität); Tests mit Fakes. Knöpfe im Dashboard (Starten, Starten & Verbinden, Schließen, Beenden). Bewusst anders: Verbinden mit `-continuesession` (ein Bindestrich, wie Slingshot) statt `--continuesession`, das Enhanced (UE5) nicht erkennt, das Spiel blieb im Hauptmenü; Adresse wird getrimmt. Fehlt: Test unter Windows |
| Client-INI-Einträge (Tabelle) und Konsolen-Hotkey in `Input.ini` (textuell, atomar, Encoding) | ✅ | `trebuchet-ini` (`client`, `console_hotkey`) | Alle Einträge und Eigenheiten portiert, Yuu.Ini-Verhalten aus dessen Quelle, 64 Tests im Crate. Aufruf beim Spielstart im Launcher (`write_client_ini`) |
| Spieldatei-Verwaltung (`Saved`-Zustände, Import, Rollback, Elevation, Junction-Reparatur) | 🟡 | `operations.rs` | Alle vier `Saved`-Zustände wie `OnBoardingApplyConanManagement`, Import über Staging-Ordner, Rücknahme über `replace_with_link`, Neustart als Administrator, Reparatur. `RepairBrokenJunctions` beim Start. Fehlt: Test unter Windows |
| Kopier-Engine (4–8 Worker, Lastregelung, 300 MB/s-Budget, Temp-Dateien, Abbruch) | 🟡 | `trebuchet-os::copy`, `metrics` | Alle Regeln und DirectoryCopyChecks portiert (Linux-Tests grün). Fehlt: Lauf auf Windows (CI), Anbindung |
| Verzeichnis für Saves und Profile verschieben (Prüfungen, Marker, Vergleich, Aufräumen, Startschutz) | ✅ | `trebuchet-migrate::profile_move`, `operations.rs`, `store.rs` (`startup`) | Alle Prüfungen (auch Netzlaufwerk und freier Platz über `trebuchet-os::drive`), Links, Marker, Kopie mit Vergleich, Saved-Links umbiegen, sofort speichern mit Rücknahme, Aufräumen und Startschutz beim nächsten Start; 7 Tests. Abweichung: nur der Schreibschutz wird übernommen (nicht „versteckt“/„System“) |
| Datenverzeichnis (`Config.DataDirectory`, Standard `%ProgramData%\totchinuko\trebuchet`) | ✅ | `trebuchet-data::files::AppPaths`, `operations.rs`, `boulder --data-dir` | Ändern mit Prüfung (`IsDirectoryValidForData`), Zurücksetzen, Neustart wie im Original |

## 5. Server-Profile, Instanzen, Automatik

| Inventur | Status | Rust | Bemerkung |
|---|---|---|---|
| Server-Profil (Felder und Standardwerte, Pflicht-Logfilter, lokalisierte Standardtexte, Beispiel-Save, Standardprofil-Regel) | 🟡 | `trebuchet-data` (`ServerProfile`, `log_filters`, `localized`, `example_profile`) | Modell, Pflichtfilter, lokalisierte Standardtexte, Beispiel-Save, GetDefault; Tests. Panel gebunden (`panels/server_saves.rs`). Speichern beim Tippen gebündelt (1 s) im Hintergrund, vor Wechsel, Menüaktionen, Panelwechsel und Beenden geschrieben |
| Server-Start (Ablauf 1–10, Prozess-Watcher, Wiederholung, Anhängen an laufende Server, erster Tick) | 🟡 | `trebuchet-launcher` (`launcher::start`, `process`) | Ablauf, Prüfungen, Wiederholung, Anhängen an laufende Server, Warten beim ersten Tick; Tests. Fehlt: Test mit echtem Server unter Windows. Neu (0.10.16): solange beim Start die Update-Frage offen ist, startet kein Server von selbst (bei „Installieren“ gar nicht); gleichzeitige Starts teilen sich eine Steam-Prüfung (60 s); Mod-Ordner werden in einem Durchlauf aufgelöst |
| Prozesszustände, Hänger-Erkennung, Stopp-Kette (Strg+C → RCon → Fenster → Kill), Statistiken | 🟡 | `trebuchet-launcher` (`process`) | Zustandsautomat, Hänger-Prüfung, Stopp-Kette Strg+C 45 s → RCon 3 min → Fenster → Kill, CPU/RAM (CPU zwischen den Ticks gemessen). Fehlt: Test unter Windows |
| Launcher-Tick (Reihenfolge, Watchdogs, Wachhalten) | ✅ | `trebuchet-launcher` (`tick_loop`, `launcher::tick`) | 2 s, Wächter 2 min, Reihenfolge des Originals, Wachhalten; GUI-Wächter als Ereignisse (`TickHung`, `TickFailed`). Optimiert (0.10.16): Steam-Prüfung und Update-Ansagen laufen im Hintergrund (höchstens eine), die Prozessüberwachung wartet nicht mehr darauf; eine Prozessliste und ein Profil-Lesevorgang je Tick; leere Mod-Update-Runden enden früh; ein Tick, der nur die Uhr weiterstellt, zeichnet das Fenster nicht neu |
| Nach dem Stopp (Skripte, Backup, Neustart, Absturz-Schutz 3 in 15 min) | ✅ | `trebuchet-launcher` (`launcher::tick`, `guards`, `scripts`, `backup`) | Skripte, Backup beim Herunterfahren, Neustart, Absturz-Schutz 3 in 15 min, Absturzschleifen-Meldung; Tests |
| Tägliche Neustarts (Bedingungen, Zeitpunkt = Server geht runter) | ✅ | `trebuchet-launcher` (`schedule`) | Startzeiten, Vorlauf, Höchstzahl pro Tag, Mindestlaufzeit; Tests |
| Neustart-Abläufe (Countdowns, Pause, Verschieben, Abbrechen, Fortsetzen, Dialog-Vorgaben) | ✅ | `trebuchet-launcher` (`launcher::stop`) | Countdowns mit Warnungen, Pause, Verschieben, Abbrechen mit 30-min-Sperre, Verlängern, Fortsetzen; Tests. Dialoge im Dashboard an den Launcher gebunden |
| Updates im laufenden Betrieb (Intervall, Update-Runden, Mods in Benutzung, Skripte vor/nach Update) | ✅ | `trebuchet-launcher` (`launcher::updates`, `guards`) | Intervall, Update-Runden mit gehaltenen Starts und 5-min-Frist, Mods in Benutzung, Skripte vor/nach Update, Warten auf Steam; Tests |
| `RequiresRestart.txt` | ✅ | `trebuchet-launcher` (`launcher::tick`) | Mit Test |
| Externe IP (Dienste, Cache, Benachrichtigung) | ✅ | `trebuchet-net::external_ip`, `trebuchet-launcher` | Dienste, 6 s, Cache 10 min; Prüfung alle 10 min während der Server läuft und Discord-Meldung bei Änderung; Tests |
| Makros (`{servername}` usw.) | ✅ | `trebuchet-data` (`macros`) | Alle Token, Groß-/Kleinschreibung egal, Unbekanntes bleibt; Tests |
| Server-INI-Einträge (Engine, Game, ServerSettings, DefaultEngine; „True“/„False“) | 🟡 | `trebuchet-ini` (`server`, `server_infos`, `editor`) | Alle Einträge, Lesen der Server-Infos laufender Instanzen, Speichern aus dem Konsolen-Editor (.bak). Aufruf beim Serverstart im Launcher. Wie im Original werden Zeilenumbrüche in Werten nicht gefiltert (prüfen) |
| Backups (Shutdown-Backup im DSL-Stil, Sequenz-Backup als Zip) | ✅ | `trebuchet-launcher` (`backup`) | DSL-Stil beim Herunterfahren, Zip für Sequenz und Client, Tagesordner-Grenze; Tests. Neu in Rust: Einstellung „Backups mit Zstandard packen“ (`BackupZstd`, aus; Stufe 3, etwa doppelt so schnell und ein Viertel kleiner; nur geschrieben, wenn an) |
| Netzwerk-Helfer (Adapter, Port-Test, Verbindungsinfo kopieren) | ✅ | `trebuchet-net::network_tools`, `trebuchet-data::macros::connection_info`, `panels/server_network.rs` | Adapter mit IP und MAC (kopieren, „Für MULTIHOME verwenden“), externe IP (aktualisieren), Port-Test mit Ergebnis je Port, Verbindungsinfo wie `BuildConnectionInfo` (mit Passwort und Version, über die Instanz des Saves oder Instanz 0); im Dashboard derselbe Text. Beispieladapter im Beispielmodus; Tests |
| Dashboard-Serverkarten und Download-Freigaben (`TaskBlocker`) | 🟡 | `panels/dashboard.rs`, `trebuchet-launcher` (Snapshot) | Karten aus dem Launcher-Zustand (Zustand, Spieler, Laufzeit, CPU/RAM-Verlauf, Countdown mit Abbrechen/Verschieben, Pause mit Fortsetzen, Sequenz, Absturz, Update), Auswahl von Save und Mod-Liste je Instanz und für das Spiel (auch Sync-Listen), Starten/Schließen/Neustart/Pause/Kill mit den Dialogen des Originals, alle starten/schließen/beenden, Dateien prüfen, „Aktualisiere alle Mods“ (alle Mod- und Sync-Listen, hervorgehoben, sobald eine Mod ein Update braucht; ein Dialog nur bei Fehlern oder Mods, die auf einen Neustart bzw. das Ende des Spiels warten) und „Aktualisiere Mods“ je Serverkarte und für die Mod-Liste des Spiels (nur deren Mods), Server aktualisieren, Verbindungsinfo kopieren; als Update zählen auch neu eingetragene, noch nicht geladene („fehlt“) und beschädigte Mods der gewählten Listen (Test), Spiel starten/verbinden/beenden; Freigaben wie `TaskBlocker` (`can_download_mods` für Dateien prüfen und Mods, `can_download_server` für Server aktualisieren und Alle starten, `can_launch`; gesperrte Knöpfe ausgegraut); vor dem Spielstart Prüfung „Steam läuft“ (`CheckForSteamClientRunning`; kann die Prozessliste nicht gelesen werden, wird nicht blockiert). Fehlt: Test unter Windows |

## 6. Sequenzen

| Inventur | Status | Rust | Bemerkung |
|---|---|---|---|
| Modell und Ablauf (`ActionType`-Diskriminator, Abbruch, eine Sequenz je Instanz) | ✅ | `trebuchet-data` (`Sequence`), `trebuchet-launcher` (`sequence`) | Modell, Editor in der GUI, Ablauf mit Abbruch, eine Sequenz je Instanz |
| Aktionstypen: MainAction, Wait, WaitOnline, WaitOffline, Broadcast, RConCommand, DiscordWebhook, ExecuteProcess, RestRequest, BackupServer | ✅ | `trebuchet-launcher` (`sequence`) | Alle 10 Aktionen und der interne Countdown hinter `SequenceHost`; `UseShellExecute` über `cmd /c start` |
| Sequenz-Editor | ✅ | `panels/sequence_editor.rs` | Alle 10 Aktionen mit ihren Feldern, Hinzufügen (sortiert nach Namen), Entfernen, Verschieben (neu), Speichern bei jeder Änderung; im Panel statt eigenem Fenster |

## 7. RCon, Source Query, Logs, Konsole, Webhooks

| Inventur | Status | Rust | Bemerkung |
|---|---|---|---|
| RCon (Timeouts, Keep-alive 300 s, Paketgrenzen, Warteschlange, Test-Button) | ✅ | `trebuchet-net::rcon` | Protokoll, Timeouts, Keep-alive, Grenzen, Warteschlange, ListPlayers; Tests mit Loopback-Server. Anbindung pro Server im Launcher, Test-Knopf im Server-Speicherstand, Senden in der Konsole. ListPlayers mit fester Frist von 5 s einschließlich Warteschlange |
| Source Query (A2S_INFO) | ✅ | `trebuchet-net::source_query` | Abfrage, Zeiten, ungültige Ports; Tests. Anbindung pro Server im Launcher (`NetQuery`) |
| Spiel-Log-Leser (Startmodi, Byte-Offsets, UTF-8, Kürzung) | ✅ | `trebuchet-net::log_reader`, `console`, `trebuchet-launcher`, `panels/console/offline.rs` | Alle Startmodi und Regeln, Zeilen-Routing der Konsolen-Tabs, Spielerliste; Tests. Angebunden im Launcher (laufende Server) und in der Konsole (Log gestoppter Server, `UpdateOfflineLog`). Logs gestoppter Server werden bei Ruhe seltener gelesen (bis 10 s), neue Zeilen holen sie auf 500 ms zurück |
| Konsolen-Panel (Server-Auswahl, Tabs, Senden, Verlauf, Pop-out, Puffergrenzen) | 🟡 | `panels/console/` | Eine Konsole je Instanz, Auswahl des ersten laufenden Servers, 7 Log-Tabs und 3 INI-Tabs (Editor mit Hervorhebung, Neu laden/Speichern, Strg+S), Routing über `route_log_line` und Spielerliste (`ListPlayers` im Takt), Trebuchet- und Steam-Log aus dem Speicher-Log, Offline-Log gestoppter Server, Senden mit Methode, Verlauf (Pfeiltasten), `> cmd`-Echo und `RCON: …` bei Fehlern, Pop-out als eigenes Fenster (Bit 31 der Filter wie im Original), Puffer 500 000 Zeichen mit Kürzung ab einem Viertel darüber; 22 Tests. Abweichungen: Filter wirken auf den ganzen Puffer, Zeilen im Spaltenformat, Kürzung zeilenweise. Fehlt: Test unter Windows (Pop-out bei minimiertem Hauptfenster) |
| Discord-Webhooks (Regex, mehrere URLs, Timeout, Ereignisse) | ✅ | `trebuchet-net::webhook` | Regex, Aufteilen, 15/30 s, 429-Wiederholung, Texte; Tests. Ausgelöst bei den Ereignissen des Launchers (`WebhookNotifier`) |

## 8. Discord-Bot

| Inventur | Status | Rust | Bemerkung |
|---|---|---|---|
| Verbindung und Dienst (nur Guilds-Intent, eine Guild, Zustände) | 🟡 | `trebuchet-discord` (`service`, `connection`, `twilight_transport`) | Zustandsautomat und Lebenszyklus mit Tests gegen Fakes; echte Anbindung über twilight 0.18 (ein Shard, nur Guilds). Brücke zum Launcher `trebuchet-launcher::bot` (`LauncherBotActions`: alle Aktionen mit 30-s-Übergabe und 2-s-Antwort, geteilte Statusabfrage, Mod-Versionen, Änderungsnotizen). Host in App (`panels/discord_bot/host.rs`) und Boulder (`boulder bot`). Fehlt: Live-Test gegen Discord |
| Slash-Befehle und Stufen | ✅ | `trebuchet-discord` (`command`, `command_registry`, `handler`) | Nur in der Guild registriert; Rückfall ohne Flags bei HTTP 400, globale Befehle werden geleert |
| Rechtemodell (10 Prüfungen, fail-closed) | ✅ | `trebuchet-discord` (`authorizer`, `policy`, `gate`) | Reihenfolge der Prüfungen, neutrale Absagen; Checks portiert |
| Ratenlimits, offene Rückfragen, Verschiebe-Budget | ✅ | `trebuchet-discord` (`questions`, `gate`) | Cooldown, Sperre, Nonces, `tb1:`-IDs, Budget |
| Ein-/Ausgaberegeln (Grund, Namen, Antworten) | ✅ | `trebuchet-discord` (`input_rules`, `render`) | Grund-Fenster als Label + TextInput (gleiche Grenzen) |
| Statusnachricht (Inhalt, Farben, Buttons, Abläufe, Custom-IDs, Aktualisierung) | ✅ | `trebuchet-discord` (`status_message`, `board`) | Mit Board-Checks |
| Audit-Log (Datei, Kanal, Webhook) | ✅ | `trebuchet-discord` (`audit`, `audit_feed`, `audit_texts`) | `logs/discord-bot-audit-<yyyyMM>.log`, Texte de/en |
| Community-Log | ✅ | `trebuchet-discord` (`community_log`) | Mit Checks |
| Mod-Update-Log | ✅ | `trebuchet-discord` (`mod_updates`) | Regeln und Speicher mit Tests. Quelle der Mod-Versionen: `LauncherBotActions` (`BotModUpdates`) |
| Bot-Identität (Name/Bild, sicherer Abruf) | ✅ | `trebuchet-discord` (`identity`) | Bild als Data-URI für twilight |
| Webhook-Regeln | ✅ | `trebuchet-discord` (`webhook`) | Nur discord.com-Webhooks, Prüfungen portiert |
| Geheimnisse (DPAPI, Umgebungsvariable ohne Windows, Mutex je Token) | ✅ | `trebuchet-discord` (`secrets`, `token`), `trebuchet-os` (DPAPI, Mutex) | Logik hinter `SecretStore`/`BotTokenLocks`, Token-Fingerabdruck und Schwärzung; `TREBUCHET_DISCORD_TOKEN`. Adapter `DpapiSecretStore` und `OsTokenLocks` auf `trebuchet-os` |
| Einstellungen (`discord-bot.<edition>.json`, strenges Laden) | ✅ | `trebuchet-discord` (`config`) | Strenges Laden, atomares Speichern, LimitsVersion-Upgrade, IDs als Zahl oder Text. Abweichung: Nicht-ASCII wird beim Schreiben nicht wie .NET maskiert (Lesen kompatibel) |
| Bot-Panel | 🟡 | `panels/discord_bot/` | Alle Abschnitte, Editor mit Prüfung, Geheimnisse nur schreibbar, Host mit Autostart (3 Versuche bei belegtem Token) und Abmelden beim Beenden, Einrichtungshilfe, Sicherheitsprüfung auch ohne laufenden Bot, Audit-Einträge live; an den Launcher angebunden; 36 Tests. Fehlt: Live-Test gegen Discord |
| `boulder bot` (headless, Backoff, Exit-Codes) | 🟡 | `trebuchet-discord` (`host`), `boulder` (`bot.rs`, mit Mod-API) | Host-Schleife mit Exit-Codes und Tests; Befehl in Boulder mit Launcher-Tick, Anhängen laufender Server, Installationssperre `TotTrebuchet`, DPAPI/Umgebungsvariable, Strg+C. Fehlt: Live-Test gegen Discord; Strg+C, Strg+Untbr, SIGINT, SIGTERM und SIGQUIT beenden sauber, ein zweites Signal sofort (`ShutdownSignals`, auch für `mods`/`server`) |

## 9. Selbst-Update, Abstürze, Logging, Sprachen, Einstellungen, Windows

| Inventur | Status | Rust | Bemerkung |
|---|---|---|---|
| Selbst-Update über GitHub-Releases | ✅ | `trebuchet-support::update` | Ablauf wie im Original (Asset-Typ, Version aus dem Namen, Notizen gesammelt, Download, Installer starten); Repository jetzt `Midnight-Vortex/Trebuchet` statt fest Upstream. Prüfung beim Start mit Dialog, Fortschritt und Installer (nur Windows, wie im Original). Neu: eigener Kanal der Rust-Version (Tags `rust-v*`, Setup als ZIP, Titel ohne Versionsnummer), damit die installierte C#-Version ihn nie als Update anbietet. Der Update-Dialog wächst bis zur Fensterhöhe, die Notizen scrollen darin, „Installieren“ bleibt immer sichtbar. Neu: auch im laufenden Betrieb stündlich geprüft und angeboten („Später“: dieselbe Version erst nach 12 h wieder); Hinweis, dass Server weiterlaufen und Trebuchet danach neu zu starten ist. Ein angebotenes Update steht im Trebuchet-Log der Konsolen und, mit Bot und Audit-Kanal, im Discord-Audit-Kanal. Neu (0.10.17): beim Start hält die Frage die Server mit automatischem Start höchstens 10 min an, dann gilt „Später“ und der Dialog schließt sich (Test) |
| Absturzbehandlung (Auto-Neustart 3 in 30 min, Bericht, Absturzfenster, unsauberes Ende erkennen) | ✅ | `trebuchet-support::{crash, session}` | Panic-Hook, Bericht, Neustart-Historie 3 in 30 min, Sitzungsmarker und unsauberes Ende; Tests; in `main` angebunden (Neustart nach Absturz laut Einstellung), Absturzfenster (`crash_window.rs`: eigener Prozess `--crash-window`, da der abgestürzte nicht mehr zeichnen kann; Nachricht, Aufrufstapel, Bericht speichern) |
| Logging (App-Log, Rotation, Debug-Modus, Speicher-Ring) | ✅ | `trebuchet-support::logging` | Serilog-Dateinamen, Rotation und Aufbewahrung, Zeilenformat, Server-Log-Zeilen ausgeschlossen, Debug-Log, Ring der letzten 100, Boulder-Log mit Konsole; Tests; in der App angebunden (Debug-Modus aus den UI-Einstellungen). Boulder schreibt sein eigenes Log (`init_boulder_logging`) |
| Sprachen (en, de, fr; Auswahl beim ersten Start) | ✅ | `trebuchet-i18n`, `i18n.rs`, `operations.rs` | Texte des Originals in en/de/fr, Auswahl beim ersten Start, Wechsel ohne Neustart; fr ist wie im Original unvollständig (Rückfall auf en) |
| Einstellungsdateien und Ordnerlayout, Upgrade von alter Installation | ✅ | `trebuchet-core::paths`, `trebuchet-support::legacy`, `trebuchet-migrate` | Ordner- und Dateinamen, Umstieg von `Live.Config.json` (Umwandlung und Plan wie im Original, alte Logs werden gelöscht), Umzug & Sicherung. Einstellungen lesen/schreiben (`store.rs`), Umstieg mit Dialog, Rechteanfrage, Fortschritt und Neustart beim Start (`operations.rs`) |
| Windows-spezifisch (Junctions, Reparse-Ketten, WMI, Strg+C-Helfer, DPAPI, Wachhalten, Autostart, Elevation, Fokus, ACL, Systemlast, Hänger-Probe, Explorer) | 🟡 | `trebuchet-os` | Alles portiert (Prozesse über Toolhelp statt WMI), Linux-Ersatz wo sinnvoll, 60 SAFETY-Kommentare. Neu: ohne brauchbares OpenGL (Windows Server, VMs, RDP: „GDI Generic“ 1.1, vorab mit einem unsichtbaren Fenster abgefragt) zeichnet die CPU das Fenster selbst (`crates/egui-software-backend`, höchstens 40 Bilder/s, auf allen Kernen), wie das alte Trebuchet mit Skia; dort ruhen Schatten, Glows und Animationen. Seit 0.10.5 wird nur ins Fenster kopiert, was sich geändert hat (Kacheln von 64 Pixeln, `present_with_damage`), und nichts, wenn das Bild gleich blieb; das ganze Fenster nur bei neuer Größe, wenn Windows einen Teil für ungültig erklärt (RDP verbindet neu, Fenster kommt von außerhalb des Bildschirms) und nach Verschieben/Verdecken/Fokus. Gemessen (1440×900, 24 Kerne): Scrollen 4 ms je Bild (0.10.4: 7,8 ms), Leerlauf etwa 1 Bild/s ohne Kopie. Zum Vergleich das Software-Direct3D von Windows (WARP): 350–520 ms je Bild. `--renderer opengl\|software`; jeder Startfehler erscheint in einem Meldungsfenster. Allocator ist mimalloc (`main.rs`): ein CPU-gezeichnetes Bild braucht damit rund ein Fünftel weniger Zeit (gemessen 1,5 statt 1,9 ms auf vier Threads); Fat-LTO brachte darüber hinaus nichts messbar. Fehlt: echter Windows-Testlauf (CI), Anbindung, Test auf Windows Server 2025 |

## 10. GUI

| Inventur | Status | Rust | Bemerkung |
|---|---|---|---|
| Hauptfenster (Menü, Steam-Widget, Verfügbarkeit der Panels) | ✅ | `trebuchet-app::app` | Dateimenü der Profile (Mods, Synchronisieren, Spiel- und Server-Speicherstände) bleibt beim Scrollen oben stehen (`panels::pinned`). Navigation mit Dashboard oben und Gruppen (bewusst anders geordnet als im Original, siehe [DESIGN.md](DESIGN.md#navigation)), einklappbar, Strg+1…9/Strg+B, Verfügbarkeit der Panels wie `CanBeOpened` (mit Tests), Steam-Widget mit Backend und Download. Echte Daten (Beispieldaten nur mit `--demo`/`--screenshot`); Steam-Widget mit „Verbinden“ (`ConnectCommand`) solange keine Verbindung besteht |
| Panel Mods | ✅ | `panels/mods.rs`, `mod_list.rs`, `workshop.rs`, `thumbs.rs` | Modlisten mit Dateimenü, Details von Steam (Titel, Größe, Status aktuell/Update/fehlt/beschädigt/nicht im Workshop), lokale Dateien, Suche (Regex), Sortierung nur Ansicht, Ziehen ändert die Ladereihenfolge, Entfernen, `.pak` per Drag & Drop, Als Text bearbeiten, Liste aus Mod-Mismatch, Mod-Infos neu laden, Mods aktualisieren mit Fortschritt und Abbruch (fehlgeschlagene Mods mit Grund im Dialog). Kopfbereich (Liste, Knöpfe, Suche, Zähler) bleibt stehen, die Zeilen scrollen darunter. Neu: Vorschaubilder aus dem Workshop, im Hintergrund geladen und auf der Platte zwischengespeichert (`thumbs.rs`). Workshop-Suche (`workshop.rs`: Fenster in der App, 20 je Seite, ausgeschlossener Tag der Edition, Vorschaubilder, Hinzufügen mit Editionsprüfung); Laden gesperrt, solange Spiel oder Server laufen |
| Panel Game Saves | ✅ | `panels/game_saves.rs`, `profile_menu.rs` | An `ClientProfiles` gebunden, Auswahl in `CurrentClientProfile` |
| Panel Synchronize | ✅ | `panels/sync.rs`, `profile_menu.rs`, `mod_list.rs` | Sync-Listen mit Dateimenü, Adresse fragen/ändern, Synchronisieren (Steam-Sammlung oder JSON-Export), Mods (nur lesen) mit Status, Mods aktualisieren, Mod-Infos neu laden, Serververbindungen der Liste |
| Panel Server Saves | ✅ | `panels/server_saves.rs`, `panels/sequence_editor.rs`, `panels/server_network.rs` | Alle Felder in Gruppen, Reihenfolge, Standardwerten und Sichtbarkeitsregeln des Originals, lokalisierte Standardtexte, Pflicht-Logfilter, Beispiel-Save einmalig, gemeinsame Benachrichtigungstexte und Update-Skripte (Einstellungen), Sequenz-Editor mit allen 10 Aktionen (hinzufügen, entfernen, verschieben), RCon-Testnachricht über den Launcher (Antwort je Instanz, 10 s Zeitlimit), Netzwerkkonfiguration (`panels/server_network.rs`) |
| Panel Server Consoles | 🟡 | `panels/console/` | Siehe „Konsolen-Panel“ (Abschnitt 6). Fehlt: Test unter Windows |
| Panel Dashboard | 🟡 | `panels/dashboard.rs` | Design: Kennzahlen, Spiel-Karte mit Auslastung (CPU, Speicher, Lastspitze, Betriebszeit, PID; Schalter `DisplayProcessPerformance`), Server-Karten mit Zuständen und Auslastung, Banner, Aktionen, Dialoge für Verzögerung und Pause; echte Werte vom Launcher (siehe „Dashboard-Serverkarten“). Fehlt: Test unter Windows |
| Panel Discord Bot | 🟡 | `panels/discord_bot/` | Siehe Abschnitt 8 (Bot-Panel). Abweichung: schwebende Speichern-Leiste bei ungespeicherten Änderungen |
| Panel Toolbox | ✅ | `panels/toolbox.rs` | Unbenutzte Mods zählen (Modlisten und Sync-Listen), bestätigen, mit Fortschritt entfernen |
| Panel Settings | ✅ | `panels/settings.rs`, `store.rs`, `operations.rs` | Alle Felder des Originals an `settings.*.json`/`settings.ui*.json` gebunden (kurz nach jeder Änderung gespeichert, Thema und Sprache für alle Editionen), Autostart, Spielordner finden/entfernen mit Verwaltung, Instanzanzahl, Daten- und Profilordner, Downloader (neu, `downloads.json`), Umzug & Sicherung. Sprache und Experimente wirken sofort (Original: Neustart). Mehr Instanzen als installiert werden sofort heruntergeladen (Fortschritt mit Abbrechen) |
| Einstellungsfelder (alle Arten, Standard + Zurücksetzen) | ✅ | `fields.rs`, `panels/server_network.rs`, `panels/sequence_editor.rs` | Alle Feldarten des Originals (Text, Passwort, Geheimnis, mehrzeilig, Ganzzahl, Schieberegler, Kommazahl, Auswahl, Dauer, Uhrzeit, Uhrzeiten-Liste, Karte, Datei, Ordner, CPU-Zuweisung, Neustart-Warnungen, Aktion, Titel, Netzwerk, Sequenz, Spiel- und Server-Installation) mit Standardwert und Zurücksetzen |
| Onboarding und Dialoge (Startablauf, Spieler/Server-Admin/Modder) | ✅ | `operations.rs` (`start_actions`), `dialogs.rs` | Startablauf in der Reihenfolge des Originals: Sprache beim ersten Start, Update, Altinstallation, Nutzungswahl Spieler/Server/Modder bei neuer Edition, Junction-Reparatur; Abbruch beendet mit Meldung. Alle Dialogarten. Server-Download nach der Wahl Server-Admin/Modder (`OnBoardingServerDownload`, Fortschritt mit Abbrechen; ein Fehler wird gemeldet, beendet aber nicht den Start) |
| Fenster (Editionsauswahl, Workshop-Suche, Sequenz-Editor, Konsolen-Pop-out, Bot-Hilfe, Absturz) | ✅ | `edition_picker.rs`, `workshop.rs`, `panels/sequence_editor.rs`, `panels/discord_bot/help.rs`, `crash_window.rs` | Editionsauswahl, Workshop-Suche (als Fenster in der App), Sequenz-Editor (im Panel), Bot-Hilfe, Absturzfenster, Konsolen-Pop-out (`panels/console/popup.rs`, eigenes Fenster ab 800×600; Titelleiste des Systems) |
| Gemeinsame Steuerelemente (Titelleiste, Dauer, Tags, Drag & Drop, Designs hell/dunkel) | ✅ | `widgets.rs`, `theme.rs`, `frame.rs` | Themes Schatten/Licht/System, eigene Titelleiste (Knöpfe, Verschieben, Maximieren, Größe ändern), Buttons, Pills, Chips, Schalter, Segmente, Fortschritt. Dauer-Feld (`fields::duration`), Drag & Drop (Modliste, `.pak`-Dateien). `Tag`/`TagSearcher` der Bibliothek werden in Trebuchet nicht benutzt |

## 11. Tests, CI, Installer

| Inventur | Status | Rust | Bemerkung |
|---|---|---|---|
| Regressionsprüfungen `ConsoleHotkeyChecks` | 🟡 | `cargo test` | Editionen und Workshop-Kompatibilität portiert; der Rest folgt mit den Funktionen |
| Regressionsprüfungen `ModListDisplayChecks` | 🟡 | `cargo test` | Als Rust-Tests an ihren Stellen: Sortierung/Suche/Regex/Zurücksetzen (`mod_list.rs`), Profilmenü, Sequenz-Editor, Konsolenpuffer, lokalisierte Standardtexte, Verzögerungsdialog, Log-Zeilen, `ListPlayers`, Beispiel-Save, Pflicht-Logfilter, Bot-Panel. Fehlt: Abgleich Prüfung für Prüfung mit dem Original |
| CI | ✅ | `.github/workflows/rust.yml` | fmt, clippy, Tests auf Windows und Linux; Release-Build von Trebuchet und Boulder, Setup mit Inno Setup, auf Wunsch Vorab-Release `rust-v<Version>` (ZIP, Titel ohne Version, damit die C#-Version es nicht als Update anbietet) |
| Installer (Inno Setup, AppId, kein Start nach Installation, Deinstallation fragt nach Daten) | 🟡 | `installer/trebuchet.iss` | Gleiche AppId wie 0.9.x (ersetzt die C#-Installation an Ort und Stelle, Daten bleiben), pro Benutzer mit Wahl, beschreibbarer Ordner und `logs`, optionales Desktop-Symbol, Lizenz, kein Start nach der Installation, Deinstallation fragt nach `%ProgramData%\totchinuko\trebuchet`; entfernt die DLLs der C#-Version; Icon `trebuchet.ico`. Fehlt: Installationstest unter Windows |

## 12. Dateiformate

| Inventur | Status | Rust | Bemerkung |
|---|---|---|---|
| JSON-Regeln (PascalCase, TimeSpan-Format, atomares Speichern mit `.bak`, Umgang mit kaputten Dateien) | ✅ | `trebuchet-data` (`json`, `dotnet`) | Schreibweise wie System.Text.Json, TimeSpan, atomar mit `.bak`, kaputt → `.corrupt-…`; JsonFileChecks portiert |
| `Config`, `UIConfig`, `ClientProfile`, `ClientConnection`, `ServerProfile`, `RestartWarning`, `Sequence`, `ModListProfile`, `SyncProfile`, `DiscordBotConfig` | 🟡 | `trebuchet-data`, `trebuchet-discord` (Bot-Config) | Alle Modelle, Feldreihenfolge geprüft, Rundlauf byte-genau mit Dateien im C#-Format. Fehlt: Test mit echten Dateien eines Nutzers |
| `depot.config` (Deflate + Protobuf, `INVALID_MANIFEST_ID`, atomar, kaputt → leer) | 🟡 | `trebuchet-steam::depot_config` | Lesen/Schreiben mit nachgebauten Bytes getestet; Test mit einer echten Datei aus 0.9.39 fehlt |
| Übrige Dateien (`start-dates.json`, `crash-restarts.json`, `running.session`, `crash-*.json`, `buildid`, `maps.json`, Geheimnisse, INI) | ✅ | `trebuchet-data` (`start_dates`, `crash_restarts`, `maps`), `trebuchet-support::{session, crash}`, `trebuchet-steam::instances`, `trebuchet-discord::secrets`, `trebuchet-ini` | Alle Dateien gelesen und geschrieben wie im Original; Tests in den Crates |

## 13. Mod-API (Branch `ModAPI`, Commit `7103750`, nicht in `master`)

Trebuchet sendet Modliste, Mod-Versionen und Serverzustand einer Instanz an eine kleine PHP-API auf dem Webserver
(`ModAPI/` im Branch `ModAPI`), wo die Launcher der Spieler (Slingshot) sie lesen. Der PHP-Teil bleibt im Branch
`ModAPI` und auf dem Webspace; hier ist nur die Trebuchet-Seite, ganz in Rust.

| Funktion | Status | Rust | Bemerkung |
|---|---|---|---|
| Regeln (Server-ID, Schlüssel 32–512 Zeichen, Host, nur https außer localhost, keine Zugangsdaten in der Adresse, Log ohne Query, Texte bereinigen, UTC-Zeiten) | ✅ | `trebuchet-modapi::rules` | Tests |
| Einstellungen `modapi.<edition>.json` (aus, Push-Adresse, Instanz, Server-ID, öffentliche Adresse, Passwort senden), unlesbar: Push aus, Standardwerte nie über die Datei | ✅ | `trebuchet-modapi::config`, `modapi.rs` | Dateiname und Format wie C# (`legacy`, `enhanced`, `enhancedptc`); Tests |
| Schlüssel geschützt in `.key` (DPAPI mit eigener Entropie, Temp-Datei und Tausch, nie angezeigt, im Log geschwärzt) | ✅ | `trebuchet-modapi::key_store` | Ohne Windows nicht speicherbar wie im Original; Tests mit Attrappe |
| Payload Version 1 (nur Workshop-IDs in Serverreihenfolge, lokale Mods gezählt, Versionen nur der Liste, Name/Adresse/Passwort-Regeln, Zustand als Text) | ✅ | `trebuchet-modapi::payload` | Feldnamen wie `push.php` sie prüft; Bildadresse je Mod (`Preview`, Regeln wie `ModApiRules.CleanPreview`) für die Statusseite; Tests |
| Publisher (Start nach 5 s, Änderungen 3 s gesammelt, Takt 60 s, Backoff 1–10 min, neue Einstellungen sofort, keine Weiterleitung, Schlüssel in `X-ModAPI-Key`, 15 s je Anfrage, Log nur bei Änderung) | ✅ | `trebuchet-modapi::publisher` | Tests mit pausierter Zeit; End-to-End-Test gegen den PHP-Code des Branches (`tests/end_to_end.rs`, `php -S`) grün |
| Quelle: Modliste und Speicherstand der Instanz wie Dashboard und Start | ✅ | `trebuchet-modapi::source` | Test |
| Einstellungsabschnitt „Mod API“ (alle Felder, Schlüssel speichern/entfernen mit Bestätigung, „Jetzt senden“ mit Antwort der API) | ✅ | `modapi.rs`, `panels/settings.rs` | Texte aus den `.resx` des Branches (en, de) |
| Start mit dem Launcher über die Bot-Brücke (läuft mit und ohne Bot), Ende beim Schließen | ✅ | `app.rs` | |
| Boulder: `boulder bot` sendet mit, `boulder modapi status/send/set-key` | ✅ | `boulder` (`modapi.rs`) | Neu gegenüber C# (dort nur im Fenster) |
| Live gegen `sul-tools.schattenundlichtrp.de` | ⬜ | | Erster echter Push vom PC des Nutzers (`boulder modapi send` oder „Jetzt senden“) |

## Bewusste Abweichungen vom Original (Fehler des Originals, im Rust-Port behoben)

Gefunden bei der Durchsicht aller Crates (fünf Prüfer, jeder Befund gegen Code und C# geprüft). Das Original hat
diese Fehler auch; der Rust-Port verhält sich hier absichtlich anders.

| Bereich | Original | Rust-Port |
|---|---|---|
| Mods aktualisieren (Dashboard) | „Alle Mods“ nur aus den Listen der Instanzen und des Spiels; übersprungene (laufender Server, Spiel hält Dateien offen) und fehlgeschlagene Mods nur im Log, ein Klick wirkte wie nichts | „Alle Mods“ aus allen Mod- und Sync-Listen (Wunsch des Nutzers); danach ein Dialog mit dem Ergebnis (fehlgeschlagen mit Grund, wartet auf Neustart oder Spielende, sonst „alle aktuell“) und die Mod-Infos werden neu gelesen; die Mod-Seite zeigt fehlgeschlagene Mods ebenso |
| Spielstart | Zweimal „Starten“ startet das Spiel zweimal | Der zweite Start tut nichts, solange der erste läuft |
| Spielende | Stürzt das Spiel ab (etwa beim Laden mit einem Mod, der nicht zur Spielversion passt), verschwindet es ohne Hinweis | Trebuchet liest beim Ende des Spiels dessen `ConanSandbox.log` (`trebuchet_launcher::game_crash`): endet es mit einem Absturz, zeigt eine Meldung den Fehler ohne Engine-Pfade, einen Rat (Mod neu bauen lassen / Spieldateien prüfen, Start ohne Mods) und den Log-Ordner; normales Ende und Beenden durch den Nutzer melden nichts |
| Spiel beenden nach Absturz | Nach einem Absturz bleibt das Absturzfenster des Spiels (`CrashReportClient.exe`) offen; „Beenden“ erfasst es nicht, der Knopf tut nichts mehr | Solange ein Absturzfenster der Client-Installation offen ist, bleibt „Beenden“ sichtbar und schließt es (`Launcher::kill_client`, `client_crash_window` im Snapshot); Absturzfenster anderer Installationen bleiben |
| Serverstart-Analyse | Wie lange ein Serverstart dauert und woran es liegt, zeigt nichts | Sobald ein Server zum ersten Mal antwortet, misst Trebuchet seine eigene Vorbereitung (Update-Prüfung, INI, Skripte) und die Zeit bis online und liest das Server-Log dieses Starts (`trebuchet_launcher::start_analysis`): Engine und Mods bis zu den Mod-Controllern, `LoadMap` der Karte, Zahl der Pak-Dateien, die fünf längsten Pausen mit der Zeile danach. Ins App-Log und als „Start …“ in der Serverkarte (Einzelheiten beim Darüberfahren) |
| Start während einer Start-Sequenz | Startet den Server neben der Sequenz, ihre Aktionen fallen weg | Tut nichts, die Sequenz startet den Server selbst |
| Stopp von Hand während eines Neustarts | Wird übergangen, der Server kommt wieder | Der Neustart entfällt, der Server bleibt aus (Kill behält den Neustart) |
| Starts „heute“ an Tagen der Zeitumstellung | Eine Stunde daneben | Ab lokaler Mitternacht |
| Prozesswächter | Zählt ab dem Finden des Prozesses | Zählt ab dem Prozessstart (frühe `RequiresRestart.txt` gilt) |
| Server-Update ohne bekannte Build-ID | Kopien 1..N bleiben alt | Werden neu gemacht, wenn sich Instanz 0 geändert hat |
| Kopieren in einen Ordner, der selbst ein Link ist | Schreibt durch den Link | Abgelehnt |
| Import aus ZIP | Einträge mit Laufwerk, `..`, `:` konnten aus dem Zielordner ausbrechen | Jeder Pfadteil geprüft, Ziel muss im Ordner bleiben |
| Profilnamen `.`, `..`, Endung Punkt/Leerzeichen, Gerätenamen (CON, NUL …) | Angenommen (`..` landete im Ordner darüber) | Beim Anlegen/Umbenennen abgelehnt; vorhandene Profile werden weiter gelesen |
| RCon-Warteschlange | Unbegrenzt, gescheiterte Befehle liefen später doch | Höchstens 256 Befehle, 60 s; `send_many` nimmt seine Befehle bei Fehlern zurück; Länge in UTF-8-Bytes |
| Selbst-Update | Startet die erste `.exe` ohne Größenprüfung | Nur `Trebuchet*Setup*.exe`, Größe muss stimmen, eigener Ordner in `%TEMP%`; keine Entwürfe und Testbuilds |
| Workshop-Änderungsnotizen im Discord | Ausgeschriebene Links blieben klickbar | Werden zur Domain |
| Avatar-Abruf des Bots | Adressen im Link (127.0.0.1, LAN) wurden abgerufen | Nur Adressen im Internet |

---

## Neu im Rust-Port (nicht im Original)

| Funktion | Status | Rust | Bemerkung |
|---|---|---|---|
| Download-Backend wählbar: steamroom (primär) oder DepotDownloader (sekundär) | ✅ | `BackendSettings`, `ContentDownloader::from_settings`, `boulder --backend`, Einstellungen (`downloads.json`) | Einstellung in der GUI gespeichert. Der Launcher nutzt denselben Steam-Dienst (`Arc<Steam>`) mit diesen Einstellungen |
| Automatischer Fallback auf das andere Backend (nie nach Abbruch) | ✅ | `ContentDownloader` | Tests mit Fake-Backends |
| DepotDownloader als externes Programm (Pfad, Suche neben Trebuchet/`PATH`, Fortschritt, Manifest aus Ausgabe) | 🟡 | `trebuchet-steam::depotdownloader` | Nicht live getestet |
| steamroom live auf Windows getestet | ⬜ | | Diese Entwicklungsumgebung erreicht Steam nicht |
| Design „Schatten & Licht“ mit Themes Schatten/Licht/System | ✅ | `trebuchet-app` | Alle Panels mit echten Daten, Beispieldaten mit `--demo`; [DESIGN.md](DESIGN.md). Optik-Durchgang 0.10.17: Kontrast nach WCAG AA (Grautexte, Hauptknopf `primary`, Statustexte über `tone_text`), Fokusrahmen, Hilfetexte mit „Mehr“, Kürzel in der Navigation ohne Überdeckung, Schatten im Licht-Theme korrigiert; ohne Grafikkarte ruhen Bewegungen, Glows und Verläufe, Karten bekommen einen stärkeren Rand |
| Umzug & Sicherung: Daten des installierten Trebuchet erkennen, Export als ZIP (Einstellungen, Bot, Saves, Modlisten, Sync; Spielstände und Geheimnisse wählbar), Import aus ZIP oder kopiertem Ordner mit Vorschau, Regel für Vorhandenes und Sicherung vorher | ✅ | `trebuchet-migrate` | Logik mit 13 Tests; Bereich in Einstellungen › Umzug & Sicherung mit Dialogen, Fortschritt, Abbruch beim Export |
| Neues App-Icon (Elixier neu gezeichnet, SVG-Quelle, ICO 16–256 px) | ✅ | `assets/icon/`, `examples/render_icon.rs` | Ersetzt `app.red.ico`; Logo in der App füllt sich beim Download |
