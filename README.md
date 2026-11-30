# Trebuchet (Rust)

Launcher für Conan Exiles: Spiel und Dedicated Server starten, Mods und Server aus dem Steam Workshop laden und
aktuell halten, Neustarts mit Warnungen planen, RCon, Konsolen, Discord-Bot und die Mod-API für die Launcher der
Spieler. Dieser Branch (`masterinrust`) ist Trebuchet komplett in Rust; die C#-Version (bis 0.9.39) steht in `master`
und ist die Vorlage für Verhalten, Standardwerte und Dateiformate.

- Plan und Phasen: [docs/rust-port/PLAN.md](docs/rust-port/PLAN.md)
- Prüfliste gegen das Original: [docs/rust-port/FEATURE-PARITY.md](docs/rust-port/FEATURE-PARITY.md), Einzelheiten in
  [docs/rust-port/FEATURE-INVENTORY.md](docs/rust-port/FEATURE-INVENTORY.md)
- Aufbau der Crates: [docs/rust-port/ARCHITECTURE.md](docs/rust-port/ARCHITECTURE.md), Design „Schatten & Licht“:
  [docs/rust-port/DESIGN.md](docs/rust-port/DESIGN.md)
- Discord-Bot einrichten: [docs/INSTALLME.md](docs/INSTALLME.md)

## Installieren

Das Setup (`Trebuchet-Rust-Setup.exe`, im Vorab-Release `rust-v<Version>` als ZIP) hat dieselbe AppId wie 0.9.x und
ersetzt eine installierte C#-Version an Ort und Stelle. Einstellungen, Speicherstände, Modlisten und heruntergeladene
Daten bleiben, die Rust-Version liest dieselben Dateien.

Nach der Installation Trebuchet über das Startmenü oder die Desktop-Verknüpfung starten. Das Setup startet es absichtlich
nicht: Auf manchen Windows-Versionen erbt ein vom Setup gestartetes Programm RedirectionGuard und kann dann den
`Saved`-Verknüpfungen von Trebuchet nicht folgen (Conan meldet, es könne `Saved/ExtractedMods` nicht anlegen).

Die Rust-Version bietet die C#-Version nie als Update an und umgekehrt: Ihre Releases haben eigene Tags (`rust-v*`).

## Bauen

```
cargo build --release -p trebuchet-app -p boulder
```

Vor jedem Commit: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`,
`cargo test --workspace`. Die CI (`.github/workflows/rust.yml`) prüft Windows und Linux und baut auf Wunsch das Setup
(`installer/trebuchet.iss` mit `.tools/InnoSetup6`).

Kommandozeile des Fensters: `--live`, `--enhanced`, `--ptc` (Edition; ohne Angabe fragt Trebuchet), `--catapult`
(alle Server beim Start starten), `--experiment`, `--demo` (Beispieldaten, nichts wird geschrieben).

## Boulder

`boulder` ist die Kommandozeile ohne Fenster (Edition mit `--live`, `--enhanced` oder `--ptc`):

| Befehl | Was es tut |
|---|---|
| `boulder lamb client --modlist <Liste> --save <Save> [--battle-eye] [--auto-connect <Verbindung>]` | Startet das Spiel wie Trebuchet und endet |
| `boulder lamb server --modlist <Liste> --save <Save> --instance <n>` | Startet eine Serverinstanz und endet |
| `boulder kill server <n>`, `boulder kill client` | Beendet Server oder Spiel |
| `boulder bot` | Launcher und Discord-Bot ohne Fenster, mit Mod-API; Strg+C, SIGTERM oder Strg+Untbr beendet sauber, ein zweites Signal sofort |
| `boulder modapi status` | Zeigt die Einstellungen der Mod-API (den Schlüssel nur als gesetzt oder nicht) |
| `boulder modapi send` | Sendet einmal mit den gespeicherten Einstellungen, auch wenn automatisches Senden aus ist |
| `boulder modapi set-key` | Speichert den Schlüssel, gelesen als eine Zeile von der Standardeingabe |
| `boulder mods update <IDs>`, `boulder mods status` | Workshop-Mods laden bzw. anzeigen |
| `boulder server install --dir <Ordner>` | Dedicated Server installieren oder aktualisieren |

## Mod-API

Trebuchet sendet die Modliste eines Servers (in Serverreihenfolge), die Mod-Versionen und den Serverzustand an eine
kleine PHP-API auf deinem Webserver, wo die Launcher der Spieler (z. B. Slingshot) sie vor jedem Start lesen. Die API
liegt im Branch `ModAPI` (Ordner `ModAPI/`), die Trebuchet-Seite in `crates/trebuchet-modapi`.

1. Auf dem Webserver mit `php tools/genkey.php <server-id>` einen Schlüssel erzeugen; nur die ausgegebene Hash-Zeile
   kommt in `config.php` unter `keys`.
2. In Trebuchet unter Einstellungen › Mod-API: Push-Adresse (`https://<host>/modapi/push.php`), Server-ID und den
   Schlüssel eintragen, „An die Mod-API senden“ einschalten und „Jetzt senden“ zum Prüfen. Ohne Fenster:
   `boulder modapi set-key` und `boulder modapi send`.
3. Die Launcher lesen `https://<host>/modapi/?server=<server-id>` (JSON im Format einer Sync-Liste; im Browser eine
   Statusseite).

Der Schlüssel wird nur geschützt für deinen Windows-Benutzer gespeichert, nie angezeigt und nie ins Log geschrieben.
Gesendet wird nur über https (http nur an localhost zum Ausprobieren), Weiterleitungen werden nicht befolgt.

## Lizenz

GPL-2.0, siehe [LICENSE.txt](LICENSE.txt).
