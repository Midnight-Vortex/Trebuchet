# Plan: Trebuchet in Rust (Branch `masterinrust`)

**Ziel:** Trebuchet komplett in Rust neu bauen. Es soll alles können, was das Original im Branch `master` kann
(C#/.NET 10/Avalonia, Stand **0.9.39**, Commit `bf1e7d9`), nur schneller, schlanker und robuster.

**Steam-Inhalte:** [steamroom](https://github.com/landaire/steamroom) (Rust, MIT/Apache-2.0) ist der **primäre**
Downloader für Mods und Serverdateien, DepotDownloader der **sekundäre**. Geht der eine nicht, wird umgeschaltet:
von Hand in den Einstellungen und auf Wunsch automatisch (Fallback).

---

## Grundregeln

1. **`master` ist die Referenz.** Der C#-Code ist in diesem Branch entfernt (alle Funktionen portiert, siehe
   Checkliste); nachgesehen wird mit `git show master:<Pfad>`. Die Mod-API steht im Branch `ModAPI`. Nach den Tests
   unter Windows und live (Steam, Discord, Mod-API) wird `masterinrust` nach `master` gebracht.
2. **Parität prüfen, regelmäßig.** Die Checkliste [`FEATURE-PARITY.md`](FEATURE-PARITY.md) listet jede Funktion des
   Originals. Nach jeder Phase und vor jedem Merge wird sie durchgegangen (Ablauf unten).
3. **Gleiche Dateien.** Einstellungen, Profile, Modlisten, Ordnerlayout, `depot.config` und INI-Einträge bleiben
   kompatibel. Die C#- und die Rust-Version können dasselbe Datenverzeichnis benutzen; der Umstieg braucht keinen
   neuen Download und keine Migration.
4. **Nichts fällt still weg.** Was bewusst anders wird, steht mit Begründung in der Checkliste (Status ➖).
5. **Jede Phase endet grün:** `cargo fmt`, `cargo clippy -D warnings`, `cargo test` (CI: `.github/workflows/rust.yml`,
   Windows und Linux).

---

## Architektur

Cargo-Workspace im Wurzelverzeichnis (`Cargo.toml`), Crates unter `crates/`:

| C# (`master`, Branch `ModAPI`)                           | Rust-Crate                                         |
|----------------------------------------------------------|----------------------------------------------------|
| `TrebuchetLib/Constants.cs`, `GameEdition.cs`            | `trebuchet-core`                                   |
| `DepotDownloader/` (Fork, SteamKit2), `Services/Steam.cs`| `trebuchet-steam` (steamroom, DepotDownloader extern) |
| `SteamWorksWebAPI/` (Workshop-Suche, Details)            | `trebuchet-steam` (Modul `webapi`)                 |
| `TrebuchetLib/` Profile, Dateien, Makros, Sequenzen      | `trebuchet-data`                                   |
| `TrebuchetLib/` Launcher, Prozesse, Zeitpläne            | `trebuchet-launcher`                               |
| RCon, Source Query, Logs, Webhooks, REST, Netzwerk       | `trebuchet-net`                                    |
| INI-Einträge (Yuu.Ini)                                   | `trebuchet-ini`                                    |
| `TrebuchetLib/DiscordBot/`                               | `trebuchet-discord`                                |
| `TrebuchetLib/ModApi/` (Branch `ModAPI`)                 | `trebuchet-modapi`                                 |
| `tot-lib/` Updater, Logging, Absturz, Umstieg            | `trebuchet-support`, `trebuchet-migrate`           |
| `tot-lib/OsSpecific`, Junctions, DPAPI, Kopien           | `trebuchet-os`                                     |
| `Boulder/`                                               | `boulder`                                          |
| `Trebuchet/` + `tot-gui-lib/` (Avalonia-GUI)             | `trebuchet-app` (egui/eframe)                      |
| `Tests/*` (Regressions-Harnesses)                        | `cargo test` in den Crates                         |
| `build_setup.iss` (Inno Setup)                           | `installer/trebuchet.iss`                          |

### Steam-Backends (`crates/trebuchet-steam`)

```
ContentDownloader ──► primäres Backend ──Fehler (nicht Abbruch) + Fallback an──► sekundäres Backend
                         │                                                          │
                 steamroom (Standard)                                  DepotDownloader (extern)
                         └────────────── gleiches Layout + depot.config ────────────┘
```

- **steamroom** (`steamroom_backend.rs`): im Prozess, anonymer Login wie im Original, `PublishedFile.GetDetails`
  → Depot-Key → CDN → `DepotJob` mit `verify`: unveränderte Dateien bleiben liegen, ein Update lädt nur Geändertes.
  Die Verbindung wird wiederverwendet und nach einem Fehler neu aufgebaut.
- **DepotDownloader** (`depotdownloader.rs`): externes Programm
  ([SteamRE/DepotDownloader](https://github.com/SteamRE/DepotDownloader), GPL-2.0 wie Trebuchet), anonym,
  `-app <App> -pubfile <ID> -dir <Mod-Ordner>` bzw. `-app <Server-App> -branch … -dir …`. Pfad aus den Einstellungen,
  sonst neben Trebuchet oder im `PATH`. Fortschritt und Manifest-ID kommen aus seiner Ausgabe.
- **Gemeinsam** (`layout.rs`, `depot_config.rs`): `<Daten>/Workshop/<App-ID>/<Mod-ID>/`, installierte Manifeste in
  `Workshop/.DepotDownloader/depot.config` (Deflate + Protobuf, wie protobuf-net es schreibt). Vor dem Download wird
  der Eintrag als unfertig markiert (`u64::MAX`), wie im Original: ein abgebrochener Download gilt als beschädigt.
- **Einstellungen** (`BackendSettings`): `primary` (steamroom | DepotDownloader), `fallback` (an/aus),
  `depot_downloader_path`, `max_downloads`. Ein Abbruch durch den Nutzer schaltet nie um.
- **Zum Ausprobieren:** `boulder mods update <IDs> [--backend depotdownloader] [--no-fallback]`,
  `boulder mods status <IDs>`, `boulder server install --dir <Ordner>`.

**Noch offen im Steam-Teil:**

- Server-Download über steamroom (PICS-App-Info → Depots des Branches → `DepotJob` je Depot, Build-ID).
  Bis dahin kommt der Server über den Fallback von DepotDownloader.
- Manifest-Cache, damit Dateien, die ein Mod-Update entfernt, auch lokal gelöscht werden (Delta).
- Steam Web API: Workshop-Suche, Mod-Details, Änderungsnotizen, Update-Prüfung (`CheckModsForUpdate`).
- Workshop-Einträge ohne Depot-Inhalt (alte `file_url`-Einträge): steamroom meldet Fehler, der Fallback übernimmt.
- Live-Test auf Windows: Diese Entwicklungsumgebung erreicht die Steam-Server nicht.

---

## Phasen

Jede Phase endet mit grüner CI und einem Durchgang durch die betroffenen Abschnitte der Checkliste.

| Phase | Inhalt | Fertig, wenn |
|-------|--------|--------------|
| **0 Vorbereitung** ✅ | Branch, Workspace, Editionen/Konstanten, Backend-Schnittstelle mit steamroom + DepotDownloader + Fallback, `depot.config`-kompatibler Speicher, `boulder mods/server`, Plan, Checkliste, CI | `cargo build/test/clippy` grün |
| **1 Steam & Daten** | Live-Test beider Backends auf Windows; Server über steamroom; Web API; Update-Prüfung; Einstellungen (`settings.*.json`) und alle Profile (Client, Server, Modliste, Sync) lesen/schreiben, Feld für Feld kompatibel | Rust liest und schreibt die Dateien von 0.9.39 ohne Verlust (Round-Trip-Tests mit echten Dateien) |
| **2 Launcher-Kern** | Client/Server starten und stoppen, Argumente, INI-Einträge, Junctions/Saved-Verwaltung, Instanzen, Zeitpläne, Warnungen, Absturz-Neustart, RCON, Source Query, Logs/Konsole, Sequenzen, Backups, Webhooks, REST | Server läuft unter Rust-Trebuchet einen Tag mit Zeitplan-Neustart und Mod-Update |
| **3 Boulder** | `lamb client/server`, `kill`, `bot`, Editionsschalter, Strg+C-Helfer | gleiche Kommandozeile wie das C#-Boulder |
| **4 Discord-Bot** | Befehle, Buttons, Rechte, Statusnachrichten, Audit-, Community- und Mod-Update-Log, Geheimnisse (DPAPI) | Test gegen einen Test-Discord-Server |
| **5 GUI** | Design „Schatten & Licht“ ✅ ([`DESIGN.md`](DESIGN.md)); alle Panels mit echten Daten, Onboarding, Dialoge, Sprachen (en, de, fr) | jede Funktion der Checkliste ist in der GUI erreichbar |
| **6 Auslieferung** | Selbst-Update, Absturzbericht, Installer, Umstieg von 0.9.x, Release | Installer ersetzt eine 0.9.x-Installation ohne Datenverlust; C#-Code wird entfernt (in `masterinrust` erledigt, die Vorlage bleibt in `master`) |

---

## Entscheidungen

- **GUI-Framework: egui/eframe** (MIT/Apache, ein Binary, schnell für viele Live-Anzeigen wie Dashboard, Konsolen,
  Countdowns). iced wäre aufwendiger, Slint passt mit seiner Lizenz nicht ohne Weiteres zu GPL-2.0.
  Das Design steht in [`DESIGN.md`](DESIGN.md).
- **Eigene Titelleiste** wie im Original (Fensterknöpfe, Verschieben, Größe ändern selbst gebaut); die Titelleiste
  des Systems bleibt als Ausweichmöglichkeit (`--native-frame`). Steam steht in der Navigation statt in der Titelleiste.
- **Neues App-Icon:** das Elixier neu gezeichnet (`crates/trebuchet-app/assets/icon/`), auch für den Installer.

## Offene Entscheidungen

1. **Auslieferung von DepotDownloader:** im Installer mitliefern (GPL-2.0, Quelle verlinken) oder nur einen Pfad
   in den Einstellungen anbieten.
2. **Lizenz der Rust-Crates:** vorerst `GPL-2.0-only` wie `LICENSE.txt`.

---

## Parität prüfen: Ablauf

- **Status je Funktion** in `FEATURE-PARITY.md`: ⬜ offen · 🟡 teilweise · ✅ fertig (mit Test) · ➖ bewusst entfallen (Grund).
- **Nach jeder Phase:** alle Punkte der Phase durchgehen, mit der C#-Datei daneben (`git show master:<Pfad>`).
- **Neues in `master` nachziehen:** Der zuletzt abgeglichene Commit steht oben in der Checkliste.
  `git fetch origin master && git log --oneline <Commit>..origin/master` zeigt, was dazukam. Neue Funktionen kommen
  in die Checkliste, danach wird der Commit oben aktualisiert.
- **Vor dem Merge nach `master`:** keine ⬜ und 🟡 mehr.
