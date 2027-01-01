# Slingshot – SuL Launcher: Changelog

## Slingshot Ballista 0.7.0 (Fassung mit Ballista statt TeamSpeak)

- Statt TeamSpeak startet Slingshot vor dem Spiel den Sprachchat Ballista, wenn er nicht schon läuft. Ballista meldet sich mit Discord an und verbindet sich selbst mit dem Server des Projekts.
- Optional lässt sich in den Einstellungen ein Verbindungslink (ballista://…) für „Beitreten“ eintragen. Ballista fragt dann, ob es in diesen Kanal wechseln soll.
- Ein Charaktername wird nicht mehr abgefragt, Ballista nimmt den Discord-Namen.
- Die Ballista-Fassung wird getrennt installiert („Slingshot Ballista - SuL Launcher“) und aktualisiert sich nur auf neue Ballista-Fassungen. Mods und Einstellungen teilt sie mit dem normalen Slingshot.

## 0.7.0

- Viele kleine Fehler behoben, Slingshot läuft dadurch stabiler.
- Wird ein Mod-Update abgebrochen, steht die Mod in der Liste jetzt als „unvollständig“ statt „geladen“.
- Lässt sich bei einem Mod-Update eine alte Datei nicht löschen, startet das Spiel nicht mehr mit dem alten Stand. Die Mod wird beim nächsten Mal neu geladen.
- TeamSpeak-Plugin: Ein abgebrochenes oder fehlgeschlagenes Update lässt kein halbes Plugin mehr zurück, der alte Stand wird wiederhergestellt.
- „Starten“ ändert die zuletzt gespeicherte Serververbindung im Spiel nicht mehr, nur „Beitreten“ tut das.
- Einstellungen von Conan Exiles in ungewöhnlicher Kodierung werden nicht mehr beschädigt. Slingshot lässt sie dann unverändert und zeigt einen Hinweis.
- Bei der Ersteinrichtung geht der Charaktername nicht mehr verloren.
- Die Ja/Nein-Abfragen gehen jetzt auch mit der Tastatur (Escape = Nein).
- Vor dem Wechsel des Datenordners fragt Slingshot nach und speichert deine Eingaben.
- Die Meldung zum Mod-Mismatch zeigt jetzt mehr Details (Server, Uhrzeit, übersprungene Einträge).
- Slingshot braucht im Leerlauf weniger Rechenleistung.
- Alle Programmbausteine sind auf dem neuesten Stand.

## 0.6.0

- Slingshot speichert die Mod-Infos von Steam (Manifeste) wie Trebuchet zwischen. Bei einem Mod-Update werden nur noch die geänderten Teile geladen, der Rest wird von der Platte übernommen.
- Du kannst wieder vom SteamCMD-Download auf den eingebauten Download zurückstellen (Launchereinstellungen).

## 0.5.0

- Mod-Downloads starten deutlich schneller: Die erste Mod lädt schon nach etwa 2 Sekunden, statt erst nachdem alle Mods vorbereitet sind.
- Unter dem großen Fortschrittsbalken zeigt ein kleiner Balken „Vorbereitung x / y“. Das ist die Zahl der Mods, die ein Update oder einen Download brauchen.
- Bleibt die Anmeldung bei Steam hängen, versucht Slingshot nach 12 Sekunden automatisch einen anderen Weg.

---

**Update:** Einfach Slingshot starten, das Update wird angezeigt und installiert sich selbst. Einstellungen und Mods bleiben erhalten.
