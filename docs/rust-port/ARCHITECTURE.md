# Architektur des Rust-Ports

Wie die Crates zusammenspielen. Das Verhalten im Einzelnen steht in [`FEATURE-INVENTORY.md`](FEATURE-INVENTORY.md),
der Stand in [`FEATURE-PARITY.md`](FEATURE-PARITY.md).

## Crates

```
trebuchet-app (GUI, egui)      boulder (Kommandozeile)
        │                              │
        └──────────────┬───────────────┘
                trebuchet-launcher  ──────────────►  trebuchet-discord (Bot, nur über den Trait BotActions)
                       │
   ┌──────────┬────────┼──────────┬──────────────┬───────────────┐
trebuchet-data  trebuchet-ini  trebuchet-net  trebuchet-os  trebuchet-steam  trebuchet-support
   │                                                              │
trebuchet-core (Editionen, Konstanten, Pfade)   trebuchet-i18n (Texte en/de/fr)
```

| Crate | Inhalt | Original |
|---|---|---|
| `trebuchet-core` | Editionen, App-IDs, Datei- und Ordnernamen, Workshop-Regeln, Standardpfade | `Constants.cs`, `GameEdition.cs` |
| `trebuchet-data` | Einstellungen, UI-Einstellungen, Profile, Modlisten, Sequenzen (Modell), JSON-Dateien, Verweise, Makros | `Config.cs`, `UIConfig.cs`, `*Profile.cs`, `JsonFile.cs`, `AppFiles*.cs`, `ServerMacros.cs` … |
| `trebuchet-ini` | INI-Dateien von Spiel und Server, Konsolen-Taste | `YuuIni/*`, `ConsoleHotkeySettings.cs` |
| `trebuchet-net` | RCon, Source Query, Spiel-Log-Leser, Discord-Webhooks, REST, externe IP, Port-Test | `Rcon.cs`, `SourceQueryReader.cs`, `LogReader.cs` … |
| `trebuchet-os` | Junctions, Prozesse, Strg+C-Helfer, DPAPI, Wachhalten, Autostart, Einzelinstanz, Kopier-Engine | `tot-lib/OsSpecific`, `TrebuchetLib/OsSpecific`, `DirectoryCopy.cs` … |
| `trebuchet-steam` | Downloads (steamroom/DepotDownloader), Web API, Mod-Details, Updates, Suche, Server-Instanzen | `Steam.cs`, `SteamWorksWebAPI`, DepotDownloader-Fork |
| `trebuchet-support` | Logging, Absturzberichte, Sitzungsmarker, Selbst-Update, Umstieg von alten Installationen | `App.axaml.cs`, `GithubUpdater.cs`, `SessionMarker.cs` … |
| `trebuchet-i18n` | Texte (951 en/de, 723 fr) | `Resources*.resx` (dazu die Mod-API-Texte des Branches `ModAPI`) |
| `trebuchet-launcher` | Starten, Stoppen, Neustarts, Countdowns, Pausen, Update-Runden, Sequenzen, Backups, Skripte, Benachrichtigungen, Tick | `Launcher.cs`, `Processes/*`, `Sequences/SequenceRunner.cs`, `BackupManager.cs` … |
| `trebuchet-discord` | Discord-Bot | `TrebuchetLib/DiscordBot/*` |
| `trebuchet-migrate` | Umzug & Sicherung, Verschieben des Profilordners | `Operations.cs`, Profilordner-Umzug |
| `trebuchet-modapi` | Mod-API: Modliste, Versionen und Serverzustand an die PHP-API für die Launcher der Spieler | `TrebuchetLib/ModApi/*` (Branch `ModAPI`) |
| `trebuchet-app` | Fenster, Panels, Dialoge | `Trebuchet/`, `tot-gui-lib/` |
| `boulder` | Kommandozeile (`lamb`, `kill`, `bot`, `modapi`, dazu `mods`, `server`) | `Boulder/` |

## Der Launcher-Thread

Im Original läuft der Launcher auf dem UI-Thread: alle Aufrufe und alle `await`-Fortsetzungen kommen dort an,
seine Tabellen sind nicht threadsicher, Bot-Aufrufe werden auf diesen Thread geschickt (`AvaloniaBotDispatcher`,
`SerialBotDispatcher`).

Der Rust-Port bildet das nach, ohne die GUI zu blockieren:

- **Ein eigener Thread** mit einer Tokio-Laufzeit `current_thread` und einem `LocalSet`. Der Zustand des Launchers
  gehört diesem Thread (`Rc<RefCell<…>>`, nie über ein `await` hinweg geliehen); lange Abläufe (Countdowns,
  Sequenzen, Update-Runden) sind `spawn_local`-Aufgaben auf diesem Thread. Das entspricht den `async`-Methoden des
  Originals auf dem UI-Thread.
- **`LauncherHandle`** (`Clone + Send + Sync`): der einzige Weg hinein. Jede Aktion ist eine Nachricht an den
  Launcher-Thread mit einer Antwort (`oneshot`), z. B. `catapult_server(instance)`, `restart_server_in(instance,
  delay, reason)`, `pause_automatic_restarts`, `postpone_restart`, `cancel_countdown`, `kill_server`,
  `update_mods(ids)`, `verify_files`, `check_for_updates_now`, `broadcast`, `rcon(instance, command)`.
  Die Grenzen für Aufrufe aus dem Bot (Zeitlimit für die Übergabe 30 s, für die Aktion 15 s) gelten im Bot-Adapter.
- **`LauncherSnapshot`** über einen `tokio::sync::watch`-Kanal: ein unveränderlicher Stand (Server: Zustand,
  Spieler, Laufzeit, Countdown, Pause, Sequenz-Fortschritt, Update nötig, Prozess-Werte; Client; Steam-Status und
  Fortschritt). Die GUI liest ihn in jedem Frame (`borrow()`), der Bot holt ihn für Statusnachrichten. Er wird nach
  jeder Änderung und nach jedem Tick neu veröffentlicht.
- **Ereignisse** über einen `broadcast`-Kanal: `StateChanged`, `ServerStatusChanged`, `ModVersionsChecked`,
  `SequenceProgress`, Log-Zeilen der Server (für Konsole und Discord).
- **Tick** alle 2 s auf dem Launcher-Thread, mit den Wächtern des Originals (ein Tick, der nach 2 min nicht fertig
  ist, wird übersprungen; nie zwei Ticks gleichzeitig). Die GUI-spezifischen Wächter (Neustart nach 10 min Hänger,
  Absturzfenster nach 30 Fehl-Ticks) meldet der Launcher als Ereignis; die GUI entscheidet.

## Einstellungen und Profile

- `Config` (settings.<edition>.json) liegt in einem gemeinsamen `SettingsStore` (`Arc<RwLock<Config>>` plus
  Speichern über `trebuchet-data::json`). GUI und Launcher halten das Schloss nur kurz, nie über ein `await`.
  Änderungen meldet der Store über `watch`, damit der Launcher z. B. die Instanzanzahl neu liest.
- Profile (Client, Server, Modlisten, Sync) bleiben Dateien: die GUI bearbeitet sie über `trebuchet-data`, der
  Launcher liest sie beim Start einer Instanz frisch von der Platte (wie das Original).
- `UIConfig` gehört der GUI.

## GUI

- `eframe` mit einer Tokio-Laufzeit (`multi_thread`) für Aufrufe über den `LauncherHandle`; Ergebnisse kommen über
  Kanäle zurück und lösen ein `request_repaint` aus.
- Panels lesen den `LauncherSnapshot`, schreiben Profile über `trebuchet-data` und rufen Aktionen über den Handle.
- Dialoge (Bestätigung, Verzögerung, Namenswahl, Fortschritt …) sind ein Stapel modaler Dialoge im App-Zustand,
  wie `DialogueBox` im Original.
- Aussehen nur aus `widgets.rs` und den Tokens in `theme.rs` ([`DESIGN.md`](DESIGN.md)), Texte aus `trebuchet-i18n`.

## Discord-Bot

- `trebuchet-discord` kennt den Launcher nicht. Er definiert den Trait `BotActions` (Port von `IBotActions`) und
  `BotModUpdates`; `trebuchet-launcher` stellt den Adapter (`LauncherBotActions`), der die Aufrufe über den
  `LauncherHandle` schickt.
- Die Discord-Anbindung (Gateway, Slash-Befehle, Buttons, Modals, Webhooks) sitzt hinter Traits wie im Original
  (`IBotResponder`, `IBotChannelClient`, `IBotWebhookClient`), damit die Regeln (Rechte, Limits, Texte) ohne Discord
  getestet werden.
- GUI und `boulder bot` starten denselben Bot-Host.
