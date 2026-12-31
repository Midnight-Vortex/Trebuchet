# Design: Schatten & Licht

Das neue Aussehen von Trebuchet (Crate `crates/trebuchet-app`, egui/eframe). Es lehnt sich an das Original an:
dieselben Panels in einer Navigation links (jetzt mit dem Dashboard ganz oben, siehe unten), Steam-Status dabei, gleiche
Bedeutung der Farben, das rote Elixier als Marke. Neu sind zwei ausgearbeitete Themes, ruhigere Flächen und
Karten statt Listenblöcken.

| Schatten | Licht |
|---|---|
| ![Dashboard Schatten](design/dashboard-schatten.png) | ![Dashboard Licht](design/dashboard-licht.png) |
| ![Mods Schatten](design/mods-schatten.png) | ![Mods Licht](design/mods-licht.png) |
| ![Konsole Schatten](design/consoles-schatten.png) | ![Einstellungen Licht](design/settings-licht.png) |

![App-Icon](design/icon.png)

## Idee

- **Marke:** Das Icon des Originals ist ein roter Elixier-Kolben (`app.red.ico`). Er ist jetzt als Vektor gezeichnet
  (`src/logo.rs`), scharf in jeder Größe, und **füllt sich, während Steam lädt**, mit aufsteigenden Bläschen.
  Eingeklappt läuft der Fortschritt als Ring um das Steam-Symbol.
- **Schatten** (dunkel): warmes Graphit statt neutralem Grau, oben ein schwaches Glutlicht in Elixier-Rot.
- **Licht** (hell): Pergament und Sandstein (das Wüstenland von Conan), oben warmes Morgenlicht.
- **System** folgt dem Windows-Theme. Gespeichert wird die Wahl wie im Original als `UIConfig.PlateformTheme`
  (0 System, 1 Schatten, 2 Licht).

## App-Icon

Das Elixier des Originals, neu gezeichnet: ein runder Kolben mit Korken, rotes Elixier mit Bläschen und Lichtreflex,
ein goldener Funke daneben, auf einer dunklen, abgerundeten Kachel mit Glutschein. Die Kachel trägt das Icon auf
hellen und dunklen Taskleisten gleich gut.

- Quellen: `crates/trebuchet-app/assets/icon/trebuchet.svg` und `trebuchet-small.svg` (für 16 bis 32 px: weniger
  Details, kräftigere Linien).
- `cargo run -p trebuchet-app --example render_icon` erzeugt daraus `trebuchet.ico` (16, 24, 32, 48, 64, 128, 256 px,
  für Fenster, Taskleiste und Installer), `trebuchet-256.png` (Fenstericon) und `docs/rust-port/design/icon.png`.
- Das Logo in der Navigation ist dieselbe Zeichnung, aber lebendig (`src/logo.rs`): Das Elixier steigt mit dem
  Download, die Bläschen steigen, der Funke funkelt, solange Steam lädt.

## Navigation

Reihenfolge nach Bedeutung, nicht mehr nach „oben Inhalte, unten Betrieb“ wie im Original:

| Gruppe | Panels | Tastenkürzel |
|---|---|---|
| (Übersicht, oben) | Dashboard | Strg+1 |
| Spiel & Mods | Mods, Synchronisieren, Spiel-Speicherstände | Strg+2 … Strg+4 |
| Server | Server-Speicherstände, Serverkonsole, Discord-Bot | Strg+5 … Strg+7 |
| (unten) | Werkzeugkiste, Einstellungen, darunter Steam | Strg+8, Strg+9 |

- Über dem Seitentitel steht die Gruppe (z. B. „SERVER“), damit klar ist, wo man ist.
- Abzeichen: Mods zählt Updates und Probleme (gelb), das Dashboard zeigt abgestürzte Server (rot).
- Beim Zeigen erscheint rechts das Tastenkürzel. Strg+B klappt das Menü ein; der Knopf dafür sitzt neben dem Logo.
- Panels, die noch nicht gehen, sind blass und sagen beim Zeigen, was fehlt (wie `CanBeOpened` im Original):
  Spiel-Speicherstände brauchen den Spielordner, Server-Panels mindestens eine Instanz. Ist das offene Panel nicht mehr
  verfügbar, öffnet sich das erste verfügbare.
- Ist das Fenster niedrig, rücken die Einträge zusammen und Steam zeigt nur Status und Fortschritt; reicht es nicht,
  scrollen die Gruppen, Werkzeugkiste, Einstellungen und Steam bleiben unten.
- Eingeklappt bleiben die Icons; feine Linien trennen die Gruppen.

## Titelleiste

Wie das Original zeichnet Trebuchet seine Titelleiste selbst (`src/frame.rs`): Minimieren, Maximieren/Wiederherstellen
und Schließen sitzen bündig in der rechten oberen Ecke (Schließen wird beim Zeigen rot). Der Kopf jedes Panels und der
Logo-Bereich verschieben das Fenster, ein Doppelklick maximiert, die Ränder und Ecken ändern die Größe, ein feiner Rand
umgibt das Fenster. `--native-frame` schaltet auf die Titelleiste des Systems zurück (später auch als Einstellung).

## Farben (Tokens in `src/theme.rs`)

Widgets benutzen nur diese Tokens, nie feste Farben.

| Token | Schatten | Licht | Verwendung |
|---|---|---|---|
| `bg` | `#161413` | `#F6F2EB` | Inhaltsfläche |
| `sidebar` | `#0F0E0D` | `#ECE5D8` | Navigation, eine Stufe tiefer |
| `surface` | `#1E1C1A` | `#FFFDF9` | Karten |
| `well` | `#131211` | `#F0EADF` | Eingaben, Schienen, versenkte Flächen |
| `raised` | `#292623` | `#FFFFFF` | Hover, Popups, gewähltes Segment |
| `border` / `border_strong` | `#2E2A27` / `#413C37` | `#E3DACB` / `#CFC3AF` | Linien |
| `text` / `text_muted` / `text_faint` | `#EFE9E1` / `#A89F95` / `#6F6861` | `#24201B` / `#6A6157` / `#9C9286` | Text in drei Stufen; `text_faint` nur für Deko, nie für lesbare Angaben (Kontrast unter 4,5:1) |
| `accent` | `#E24B3B` | `#BB3120` | Elixier-Rot (Original `TRedBase #c42b1c`), Hauptaktionen, Auswahl |
| `primary` / `primary_hover` | `#C8392A` / `#B03224` | `#BB3120` / `#A3291A` | Fläche der Hauptaktion: Schrift `on_accent` erreicht 4,5:1 (WCAG AA) |
| `success` | `#45C484` | `#1E8A54` | Online, aktuell |
| `warning` | `#EAAA3D` | `#A96B00` | Startet, Countdown, Update verfügbar |
| `info` | `#5CA4F2` | `#2563B8` | Spieler, Hinweise, verschoben |
| `danger` | `#F2554A` | `#C42B1C` | Abgestürzt, fehlt, Beenden |
| `purple` | `#A97CE8` | `#7B40BF` | Beschädigt (wie `TPurple` im Original) |

Text in Statusfarbe (Plaketten, Chips, Gefahr-Knopf) wird über `widgets::tone_text` zur Textfarbe hin gemischt, damit er auf der getönten Fläche lesbar bleibt. Ohne Grafikkarte (`low_effects`) entfallen Schatten, Glows und Verläufe, Karten bekommen `border_strong` als Rand, Bewegungen ruhen.

Die Status-Farben sind dieselben wie in den Discord-Statusnachrichten des Originals (grün online, gelb startet/stoppt,
blau verschoben, rot gestoppt/abgestürzt).

## Schrift und Icons

- **Inter** (wie das Original über Avalonia.Fonts.Inter) in Regular, SemiBold und Bold; **Hack** für Konsolen und Pfade.
- **Phosphor Icons** statt Material Design Icons: feiner, einheitliche Strichstärke; das aktive Panel zeigt sein Icon gefüllt.
- Größen: Seitentitel 27 Bold, Kartentitel 18–19 Bold, Abschnitt 16 SemiBold, Text 13.5–14, Beschriftungen 10.5 in
  Großbuchstaben mit Sperrung.
- Herkunft und Lizenzen: `crates/trebuchet-app/assets/fonts/README.md`.

## Bausteine (`src/widgets.rs`)

| Baustein | Beschreibung |
|---|---|
| `card`, `status_card` | Fläche mit Rand, Radius 14, weichem Schatten; `status_card` mit farbiger Kante links (wie der Statusbalken der Mod-Zeilen im Original) |
| `button` (`Primary`, `Secondary`, `Ghost`, `Danger`), `icon_button` | Hauptaktion in Elixier-Rot mit leichtem Schein; Icon-Buttons mit Tooltip |
| `pill`, `chip` | Status mit Punkt (pulsiert, solange etwas läuft); kleine Marken für Tags und Zahlen |
| `segmented` | Auswahl aus wenigen Optionen mit gleitender Markierung (Theme, Downloader, Sortierung) |
| `toggle` | Schalter mit Animation (Zeilen mit Erklärung: `fields::toggle`) |
| `progress`, `sparkline`, `stat_tile`, `icon_tile` | Fortschritt mit Verlauf, CPU-Verlauf, Kennzahl-Kacheln |
| `search_field`, `field`, `caps`, `section_header` | Suche, beschriftete Felder, Abschnittsköpfe |
| `fields::Sections` | Zweite Leiste einer Konfigurationsseite: jeder `fields::section` ein Eintrag, rechts nur der gewählte Bereich; unter 840 px Seitenbreite nur Icons mit Tooltip |
| `mod_thumb` | Platzhalterbild aus der Workshop-ID (gleiche ID, gleiche Farbe), bis die Vorschaubilder geladen werden |
| `empty_state` | Leere Panels mit Icon, Text und was dort hinkommt |

## Panels im Entwurf

| Panel | Stand |
|---|---|
| Dashboard | Kennzahlen, Spiel-Karte, Server-Karten mit Status, Metriken, Countdown/Startsequenz/Absturz-Banner, Auswahl von Save und Mod-Liste, Aktionen |
| Mods | Liste mit Ladereihenfolge, Status, Größe, Download-Fortschritt, Suche, Sortierung (nur Ansicht), Datei-Menü |
| Serverkonsole | Server-Auswahl, Tabs wie im Original, Quellen-Filter, Log in Hack mit Farben, Senden mit Broadcast-Methode |
| Einstellungen | Theme, Sprache, Menü; **Downloader steamroom/DepotDownloader mit automatischem Umschalten**, Pfad, parallele Downloads; Updates; Verzeichnisse |
| übrige | Leerer Zustand mit den Funktionen, die dort hinkommen |

Alle Daten sind Beispieldaten (`src/demo.rs`). Echte Daten kommen mit den Phasen 1 und 2.

## Ausprobieren und Screenshots

```sh
cargo run -p trebuchet-app -- --theme licht --panel mods          # Fenster
cargo run -p trebuchet-app -- --lang en --folded                    # Englisch, eingeklappte Navigation
cargo run -p trebuchet-app -- --native-frame                        # Titelleiste des Systems
# Screenshot ohne Bildschirm (Linux: Xvfb und libxkbcommon-x11-0):
xvfb-run -a -s "-screen 0 3200x2000x24" target/debug/trebuchet \
  --screenshot docs/rust-port/design/dashboard-schatten.png --theme schatten --panel dashboard [--scale 2]
```

Panels für `--panel`: `dashboard`, `mods`, `gamesaves`, `sync`, `serversaves`, `consoles`, `discord`, `toolbox`, `settings`.
