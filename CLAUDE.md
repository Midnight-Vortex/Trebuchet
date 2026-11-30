# Branch `masterinrust`: Trebuchet wird in Rust neu gebaut

- Plan und Phasen: `docs/rust-port/PLAN.md`. Prüfliste: `docs/rust-port/FEATURE-PARITY.md`, Einzelheiten in
  `docs/rust-port/FEATURE-INVENTORY.md`.
- Referenz ist der C#-Code von `master`; in diesem Branch liegt er nicht mehr (aufgeräumt, nur noch Rust). Verhalten,
  Standardwerte und Dateiformate von dort übernehmen; nachsehen mit `git show master:<Pfad>`. Die Mod-API (C#-Teil
  und PHP) steht im Branch `ModAPI` (`git show ModAPI:<Pfad>`), portiert in `crates/trebuchet-modapi`.
- Steam: steamroom ist das primäre Backend, DepotDownloader das sekundäre; beide hinter `ContentBackend`
  (`crates/trebuchet-steam`), umschaltbar und mit Fallback.
- **Parität regelmäßig prüfen:** Nach jeder portierten Funktion die Zeile in `FEATURE-PARITY.md` aktualisieren.
  Am Ende jeder Phase alle Zeilen der Phase gegen die Inventur prüfen. Vor größeren Schritten
  `git fetch origin master && git log --oneline <Commit oben in FEATURE-PARITY.md>..origin/master` ansehen und neue
  Funktionen in Inventur und Prüfliste eintragen.
- Aussehen: `docs/rust-port/DESIGN.md` (Themes Schatten/Licht, Tokens, Bausteine). Neue Panels nur aus den Bausteinen
  in `crates/trebuchet-app/src/widgets.rs` und den Farb-Tokens in `theme.rs` bauen, nie mit festen Farben.
- Vor jedem Commit: `cargo fmt --all`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`.
