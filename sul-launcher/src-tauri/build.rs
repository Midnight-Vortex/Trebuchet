use std::path::Path;
use std::{env, fs};

/// Datei mit der Quelle der Modliste (eine Zeile, nicht im Repo, siehe .gitignore).
const SOURCE_FILE: &str = "modlist-source.txt";
/// Alternativ als Umgebungsvariable beim Bauen (z. B. für automatische Builds).
const SOURCE_ENV: &str = "SLINGSHOT_MODLIST_SOURCE";

fn main() {
    embed_modlist_source();
    tauri_build::build()
}

/// Legt die Quelle der Modliste verschleiert in die Exe (kein Klartext in der Datei). Spieler sehen und ändern sie
/// nicht; es gibt dafür keine Einstellung.
fn embed_modlist_source() {
    println!("cargo:rerun-if-env-changed={SOURCE_ENV}");
    println!("cargo:rerun-if-changed={SOURCE_FILE}");
    let raw = env::var(SOURCE_ENV).ok().or_else(|| fs::read_to_string(SOURCE_FILE).ok()).unwrap_or_default();
    let url = raw
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or_default()
        .to_string();
    if url.is_empty() {
        println!("cargo:warning=Keine Quelle der Modliste ({SOURCE_FILE} oder {SOURCE_ENV}): diese Exe kann keine Modliste holen.");
    } else if !url.starts_with("https://") {
        panic!("Die Quelle der Modliste muss mit https:// beginnen.");
    }
    // Schlüssel aus der Adresse abgeleitet: gleiche Eingabe, gleiche Ausgabe (kein unnötiges Neubauen).
    let mut seed = url.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |h, b| (h ^ u64::from(b)).wrapping_mul(0x1000_0000_01b3)) | 1;
    let key: Vec<u8> = (0..url.len())
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 29) as u8
        })
        .collect();
    let data: Vec<u8> = url.bytes().zip(&key).map(|(b, k)| b ^ k).collect();
    let code = format!(
        "static SOURCE_KEY: [u8; {n}] = {key:?};\nstatic SOURCE_DATA: [u8; {n}] = {data:?};\n",
        n = url.len()
    );
    let out = Path::new(&env::var("OUT_DIR").expect("OUT_DIR")).join("modlist_source.rs");
    if fs::read_to_string(&out).ok().as_deref() != Some(code.as_str()) {
        fs::write(&out, code).expect("modlist_source.rs schreiben");
    }
}
