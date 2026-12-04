# Slingshot - SuL Launcher (sul-launcher)

Einfacher Spieler-Client für das Conan-Exiles-Rollenspielprojekt **Schatten und Licht** (SuL), nur für die
**Enhanced**-Edition. Plug & Play: installieren, **Beitreten** drücken (**Starten** startet Spiel und TeamSpeak ohne Serververbindung). Der Launcher holt die Modliste in
Serverreihenfolge, lädt fehlende oder veraltete Mods (eingebaut oder über steamcmd), schreibt die modlist.txt, startet das Spiel
und verbindet direkt zum Server.

Prototyp in Rust mit Tauri 2. Es wird kein C#-Code von Trebuchet benutzt; das Verhalten ist aus dem Trebuchet-Code
nachgebaut (siehe "Herkunft").

## Bauen

Voraussetzungen: Rust (MSVC), Visual Studio Build Tools (C++), Node.js, WebView2.

Vor dem Bauen die Quelle der Modliste in `src-tauri/modlist-source.txt` eintragen (eine Zeile, `https://…`;
Zeilen mit `#` zählen nicht) oder als Umgebungsvariable `SLINGSHOT_MODLIST_SOURCE` setzen. Die Datei ist nicht im
Repo (.gitignore); ohne sie baut Slingshot mit einer Warnung und kann keine Modliste holen (siehe "Quelle der Modliste").

    cd sul-launcher
    npm install
    npm run build        # = npx tauri build: Release-Exe und NSIS-Installer
    npm run dev          # Entwicklungsstart

Tests (im Ordner src-tauri):

    cargo test                     # Unit-Tests
    cargo test -- --ignored        # zusätzlich Netztests gegen Steam (anonym)
    cargo test --lib -- --ignored live_ --nocapture   # nur die Download-Live-Tests (laden ~1 GB in einen Temp-Ordner)
    cargo clippy --all-targets

Ergebnis: src-tauri/target/release/sul-launcher.exe und src-tauri/target/release/bundle/nsis/*-setup.exe.
Der Installer installiert pro Benutzer (keine Adminrechte), der Zielordner ist wählbar.

## Ordneraufbau

    sul-launcher/
      package.json              Tauri-CLI (npm), keine Bundler
      ui/                       Oberfläche: index.html, style.css, app.js (window.__TAURI__)
      src-tauri/
        defaults.json           Vorgaben des Projekts, in die Exe eingebettet (Server, Links, TeamSpeak)
        modlist-source.txt      Quelle der Modliste, NICHT im Repo; build.rs legt sie verschleiert in die Exe
        tauri.conf.json         Fenster 900x560, NSIS per-user, identifier de.schattenundlicht.launcher
        src/app.rs              Tauri-Befehle und Ereignisse (progress, finished, game-exited)
        src/core/               Logik ohne Tauri, mit Unit-Tests:
          steam_paths.rs, vdf.rs    A  Spielordner über Registry, libraryfolders.vdf, appmanifest_440900.acf
          source.rs                 B  eingebaute Quelle (entschleiern, Kennung, Adresse aus Meldungen entfernen)
          modlist_source.rs         B  Modliste: Trebuchet-Mod-API / Sync-JSON oder Steam-Sammlung (sortorder)
          server_status.rs          B  Serverstatus und Hinweise aus der Mod-API für die Hauptansicht
          state.rs                  B/E Stand: Liste, Mod-Stände, Liste aus Mismatch
          workshop.rs               C  GetPublishedFileDetails (Titel, time_updated, file_size)
          download.rs               C  gemeinsame Schnittstelle der Download-Wege, Markierung "unvollständig"
          steamroom.rs              C  eingebauter Download (Bibliothek steamroom), Standard
          steamcmd.rs               C  Ausweichweg steamcmd: Aufruf, Auswertung, Wiederholung
          mods.rs                   C  Mod-Datei auflösen, "muss geladen werden?"
          ini.rs, launch.rs         D  Engine.ini/Game.ini schonend, modlist.txt, Spielstart
          mismatch.rs               E  Mod-Mismatch im Spiel-Log (Port von ModMismatchLog.cs)
          teamspeak.rs              F  TeamSpeak 3: erkennen, Plugin, starten/verbinden, Installer
          pipeline.rs               Ablauf "Beitreten" / "Starten" / "Nur aktualisieren"
          config.rs, datadir.rs, log.rs, procs.rs, http.rs, fsutil.rs

Datenordner (neben der Exe, sonst %LOCALAPPDATA%\SuL-Launcher, in den Einstellungen änderbar):

    data\settings.json   Einstellungen (enthält das Serverpasswort, sonst nirgends geschrieben)
    data\state.json      zuletzt geholte Liste, Stand je Mod, Kennzeichen "Liste aus Mismatch"
    data\modlist.txt     an das Spiel übergebene Liste (volle Pfade der Mod-Dateien, CRLF)
    data\steamcmd\       steamcmd (nur beim Ausweichweg, wird beim ersten Bedarf von Valve geladen)
    data\mods\           steamapps\workshop\content\440900\<id>\ (beide Download-Wege)
                         <id>.incomplete daneben: Download dieser Mod nicht abgeschlossen
    data\logs\           launcher.log (ohne Passwort)
    data\downloads\      TeamSpeak-3-Installer (nur nach Klick auf "TeamSpeak 3 installieren")
    data\datenordner.txt nur bei eigenem Datenordner: Pfad dorthin

Im Debug-Lauf liegt der Datenordner unter src-tauri\target\debug\data.

## Verhalten (Enhanced, wie Trebuchet)

- Start: ConanSandbox\Binaries\Win64\ConanSandbox-Win64-Shipping.exe (mit BattlEye: ConanSandbox_BE.exe),
  Arbeitsordner Binaries\Win64, Argumente -modlist="<data>\modlist.txt", mit Server zusätzlich -continuesession (ein Bindestrich: Enhanced erkennt die Schreibweise mit zwei Bindestrichen nicht).
- Direkt-Join: Game.ini [SavedServers] LastConnected=<ip>:<port>, LastPassword=<pw>,
  [SavedCoopData] StartedListenServerSession=False (wie WriteLastConnection).
- Mods direkt einbinden (Standard an): Engine.ini [SystemSettings] dw.MountModsInPlace=1, aus = Zeile entfernen.
- Der Saved-Ordner wird nicht umgehängt. INI-Dateien unter ConanSandbox\Saved\Config\Windows\ werden zeilengenau
  bearbeitet (Rest, Kodierung und Zeilenenden bleiben); vor der ersten Änderung entsteht einmalig *.ini.sul-backup.
- Mod-Datei: erste *.pak, sonst bei *.ucas + *.utoc die erste Datei des Ordners.
- Läuft das Spiel, sind Beitreten, Starten und Aktualisieren gesperrt. Läuft Steam nicht, gibt es einen Hinweis und einen
  Knopf "Steam starten" (steam://).
- Mismatch: Beim Start des Launchers und nach Spielende werden die 10 neuesten ConanSandbox*.log gelesen. Ist der
  letzte Mismatch neuer als der letzte Abruf und weicht seine Liste ab, wird "Übernehmen und neu laden" angeboten.
  Die übernommene Liste gilt, bis die Quelle sich ändert oder dieselbe Liste liefert.

## Mod-Download: zwei Wege

Einstellung "Download über" (settings.json: `download_backend`):

- **Eingebaut (Standard, `steamroom`)**: lädt im eigenen Prozess mit der Rust-Bibliothek
  [steamroom](https://github.com/landaire/steamroom) 0.3.0, anonym, ohne Steam-Konto und ohne Zusatzprogramm.
  Je Runde eine anonyme Anmeldung für alle Mods: Details (inkl. Manifest-ID `hcontent_file`), Depot-Schlüssel,
  CDN-Server und Manifeste holen, Sitzung schließen; danach lädt jede Mod nur noch über das CDN. Vorhandene Dateien
  werden per SHA-1 geprüft und übersprungen, geänderte Dateien nutzen unveränderte Teile der alten Datei weiter
  (Update statt Neuladen). Dateien, die nicht mehr zum Manifest gehören, werden aus dem Mod-Ordner entfernt.
  Zeitlimit 30 s für Anmelden/Anfragen, Stillstand nach 60 s ohne Fortschritt bricht die Mod ab, fehlgeschlagene
  Mods bekommen eine zweite Runde mit neuer Anmeldung. Abbrechen wirkt innerhalb von etwa 0,2 s.
- **steamcmd (Ausweichweg, `steamcmd`)**: wie bisher; steamcmd wird beim ersten Bedarf von Valve geladen.
  Schlägt der eingebaute Weg dauerhaft fehl, nennt die Fehlermeldung diesen Ausweichweg. Es wird nie automatisch
  umgeschaltet.

Beide Wege laden in denselben Ordner; schon geladene Mods gelten nach einem Wechsel weiter. Während des Downloads
liegt `<id>.incomplete` neben dem Mod-Ordner; erst nach Erfolg wird die Markierung gelöscht. Nach Abbruch, Fehler
oder Absturz gilt die Mod dadurch als "muss geladen werden" und kommt nicht in die modlist.txt.
In state.json wird je Mod zusätzlich die Manifest-ID gespeichert (`manifest_id`, 0 = unbekannt).

Gemessen (Debug-Build, 2026-11-30): Mod 3721991191 (1047 MB) in 24 s (43 MB/s), bitgenau gleich der
steamcmd-Fassung; zweiter Lauf einer schon geladenen Mod lädt 0 Bytes.

Bekannte Grenzen des eingebauten Wegs:

- steamroom ist jung (0.x); die Version ist fest eingetragen (`=0.3.0`), ein Update muss neu getestet werden.
- Die Steam-Sitzung sendet keine Heartbeats; darum werden alle Anfragen an Steam am Anfang gebündelt und die
  Sitzung vor den CDN-Downloads geschlossen.
- Die Mods werden nacheinander geladen (je Mod 8 Chunks gleichzeitig).
- Die steamroom-CLI (`steamroom workshop`) hängt nach dem Download, weil sie auf das Ende des Ereignis-Kanals
  wartet, dessen Sender der noch lebende DepotJob hält. Der Launcher nutzt nur die Bibliothek und vermeidet das
  (Job vor dem Warten verwerfen, eigene Tokio-Laufzeit je Phase mit `shutdown_timeout`).

## TeamSpeak 3 (Sprachchat nach Nähe)

Einstellungen (settings.json): `ts_enabled` (Standard an), `ts_autostart` (an), `ts_autoconnect` (an), `ts_dir`
(leer = automatisch erkennen). Ist `ts_enabled` aus, passiert nichts davon und es gibt keine Hinweise.
Vorgaben in defaults.json: `ts3_server`, `ts3_plugin_url`, `ts3_installer_url`, `ts3_installer_sha256`,
`ts3_installer_size`; ein leerer Wert schaltet den jeweiligen Teil ab.

- Erkennen: Einstellung, sonst Registry `SOFTWARE\TeamSpeak 3 Client` (HKCU, HKLM 64 und 32 Bit), sonst
  `ts3server`-Protokoll, sonst Standardordner; gültig mit `ts3client_win64.exe`. Einstellungsordner nach
  `ConfigLocation` (1 = `<Programm>\config`, sonst `%APPDATA%\TS3Client`; fehlt der Wert und gibt es nur
  `<Programm>\config\settings.db`, gilt die portable Ablage). Plugins: `<Einstellungsordner>\plugins`.
  settings.db von TeamSpeak wird nie verändert.
- Plugin: beim Start des Launchers (nur Anzeige, HEAD) und im Ablauf "Beitreten"/"Starten"/"Nur aktualisieren" vor dem
  Spielstart. ETag/Last-Modified werden mit state.json (`teamspeak`) verglichen; neu geladen wird, wenn sie sich
  ändern, wenn noch nichts gemerkt ist oder die installierten Dateien nicht mehr zu Größe/SHA-256 passen (ohne
  ETag/Last-Modified entscheidet die Prüfsumme des Pakets). Paket höchstens 30 MB; `package.ini` muss Version und
  `win64` nennen; entpackt wird nur unter `plugins/`, ohne Pfade nach außen; Dateien erst als `*.sul-new`, dann
  ersetzt. Läuft TeamSpeak und eine Datei muss ersetzt werden, fragt der Launcher; bei Ja wird TeamSpeak per
  Fenster-Schließen beendet (taskkill ohne /F, bis 15 s), aktualisiert und wieder gestartet (mit Verbindung, wenn
  eingestellt). Bei Nein, Server nicht erreichbar oder Fehlern: Warnung, das Spiel startet trotzdem.
  Nach der ersten Installation einmalig der Hinweis, das Plugin unter Extras → Optionen → Addons zu prüfen.
- Charaktername: Einstellung `character_name`, einmalige Abfrage beim ersten Start, änderbar in den Einstellungen und
  über den Namen oben rechts. Beim Beitreten geht er als `nickname` in den Link
  `ts3server://<server>?port=9987&nickname=<prozentkodiert>`.
- Start: beim Spielen, wenn TeamSpeak nicht läuft und `ts_autostart` an ist, `ts3client_win64.exe
  ts3server://<ts3_server>` (Adresse nur aus Buchstaben, Ziffern, `.`, `-`, `:`). Läuft TeamSpeak schon,
  passiert nichts (keine neue Verbindung). Es wird nicht auf TeamSpeak gewartet.
- Fehlt TeamSpeak: Hinweis in der Hauptansicht mit Knopf "TeamSpeak 3 installieren". Der offizielle Installer wird
  nach `data\downloads\` geladen (Fortschritt, Abbrechen), gegen Größe und SHA-256 aus defaults.json geprüft
  (Abweichung: Datei wird gelöscht, nicht gestartet) und sichtbar gestartet; der Spieler klickt selbst durch.
  Wird TeamSpeak danach erkannt, installiert der Launcher das Plugin.

Live-Test des Plugins (lädt nur das Plugin in einen Temp-Ordner):

    cargo test --lib live_teamspeak -- --ignored --nocapture

## Quelle der Modliste

Fest in die Exe eingebaut, keine Einstellung: Spieler sehen und ändern die Adresse nicht. Sie kommt beim Bauen aus
`src-tauri/modlist-source.txt` oder `SLINGSHOT_MODLIST_SOURCE` (siehe "Bauen"), muss mit `https://` beginnen und wird
von build.rs verschleiert eingebettet (kein Klartext in der Exe). Sie steht nicht in settings.json oder state.json
(dort nur eine Kennung aus SHA-256, um einen Wechsel der Quelle zu erkennen), nicht in der Oberfläche und nicht in
Meldungen oder Protokollen (Fehlertexte werden von Adresse, Host und Pfad bereinigt). Ein `source_url` aus älteren
settings.json/state.json wird ignoriert und beim nächsten Speichern entfernt.

Mögliche Quellen:

- **Trebuchet-Mod-API** (empfohlen): `https://<host>/modapi/?server=<id>` (Ordner `ModAPI` im Trebuchet-Repo,
  Branch ModAPI). Liefert das Sync-Format unten plus Serverstatus und Mod-Stände; Slingshot fragt den Status beim
  Start und danach jede Minute ab und zeigt über dem Beitreten-Knopf:
  - Status mit Spielerzahl und geplantem Neustart/Update/Abschaltung (`Status`: State, Players, MaxPlayers,
    StartedUtc, Pending, PendingAtUtc, PausedUntilUtc, Countdown). Bei `Stale: true` oder unbekanntem State:
    "Serverstatus unbekannt".
  - Hinweis, wenn Mods `NeedsUpdate` haben (der Server hat die neue Workshop-Fassung noch nicht, ein Mod-Mismatch ist
    bis zu seinem Update möglich), und wenn `LocalMods` > 0 ist (lokale Paks des Servers, für Slingshot nicht ladbar).
  - `UpdatedUtc`, `ModlistChangedUtc` und `Name` im Tooltip der Statuszeile.
  Alle Zusatzfelder sind optional; unbekannte oder fehlerhafte Werte werden ausgelassen, die Modliste gilt trotzdem.
- JSON im Trebuchet-Sync-Format: {"Modlist": ["<workshop-id>", ...], "ClientConnections": [{"Name", "IpAddress",
  "Port", "Password"}]} (Groß-/Kleinschreibung egal). Eine enthaltene Verbindung wird als Server übernommen.
- Link einer Steam-Sammlung (steamcommunity.com/...?id=<id>); Reihenfolge nach sortorder. Kein Serverstatus.

Einträge ohne Workshop-ID (lokale Paks) werden im Prototyp übersprungen und gemeldet.

Grenzen des Verbergens: Eine Adresse, die ein Programm selbst aufruft, lässt sich nicht vollständig geheim halten. Der
Host-Name ist über DNS/SNI sichtbar; wer die Exe zerlegt oder ihren Speicher ausliest, findet auch den Pfad. Ein
HTTPS-Mitleseproxy (z. B. Fiddler mit eigenem Stammzertifikat) hilft dagegen nicht: Slingshot vertraut nur den
eingebauten Mozilla-Stammzertifikaten (rustls/webpki-roots) und nimmt keinen Proxy aus der Umgebung. Die Mod-API ist
ohnehin lesend öffentlich und liefert nur, was Spieler sowieso bekommen; der Schlüssel zum Schreiben (push.php) liegt
nur bei Trebuchet und gehört nie in Slingshot. Das Serverpasswort in der Mod-API ("Send the server password") bleibt
am besten aus.

## Offene Punkte

- TeamSpeak live ungetestet (auf dem Entwicklungsrechner nicht installiert): Installation ins echte TeamSpeak,
  Aktivierung des Plugins, Start mit automatischem Verbinden, Schließen-und-Aktualisieren, Installer-Download und
  -Start. Ob TeamSpeak ein hineinkopiertes Plugin von selbst aktiviert, ist ungeklärt.
- Live ungetestet (nur Unit-Tests): Laden von steamcmd, Download vieler Mods über die Oberfläche, Spielstart,
  Direkt-Join, Schreiben in Saved, BattlEye-Start. Der Live-Test erfolgt durch den Nutzer. Der eingebaute Download
  ist mit zwei Mods live getestet (siehe oben).
- Die Mod-API ist noch nicht live (Stand 2026-11-30); bis dahin meldet Slingshot "Serverstatus nicht abrufbar" und
  benutzt die zuletzt geholte Liste (bei einer neuen Installation ohne Liste startet es nicht).
- Beim Ausweichweg steamcmd schätzt die Fortschrittsanzeige über die Größe von
  steamapps\workshop\downloads\440900\<id>; steamcmd puffert seine Ausgabe evtl., dann springt der Balken.
  Der eingebaute Weg meldet echte Bytes.
- Platzhalter-Icon (src-tauri/app-icon.png, selbst erzeugt).
- Kein Ordner-Auswahldialog (Pfade als Text), keine automatische Aktualisierung des Launchers selbst.

## Herkunft und Lizenz

Das Verhalten folgt Trebuchet (TrebuchetLib: ClientProfile, Launcher, YuuIniClientFiles, AppSyncFiles,
ModMismatchLog, Constants). Trebuchet steht unter der GNU General Public License v2, darum steht auch
sul-launcher unter der **GPL v2** (siehe LICENSE.txt im Hauptordner des Repositorys).

Der eingebaute Download nutzt die Crates `steamroom` und `steamroom-client` von Lander Brandt
(https://github.com/landaire/steamroom), lizenziert unter **MIT OR Apache-2.0**; die MIT-Lizenz ist mit der GPL v2
vereinbar. Die Lizenztexte stehen im Repository von steamroom (die Crate-Pakete selbst enthalten keine).

## Updates von Slingshot

- Quelle: `launcher_update_url` in `defaults.json`, die Verzeichnisanzeige des Download-Ordners auf dem Projekt-Server.
  Die Version steht im Dateinamen des Setups (`..._0.4.0_x64-setup.exe`); das höchste Setup, das neuer ist als die
  laufende Fassung, gilt als Update (`src\core\selfupdate.rs`).
- Ablauf: Suche beim Start, Rückfrage an den Spieler, Download nach `data\downloads`, Setup starten, Slingshot beenden.
- Eine Prüfsumme veröffentlicht der Server nicht; geprüft werden HTTPS, Größe und der Kopf der Programmdatei.
- Neue Fassung veröffentlichen: Setup mit höherer Version in den Download-Ordner hochladen, mehr ist nicht nötig.
- TeamSpeak-Plugin von Hand installiert: Slingshot vergleicht die Dateien mit dem Paket auf dem Server und übernimmt
  das Plugin als installiert oder meldet ein Update.
