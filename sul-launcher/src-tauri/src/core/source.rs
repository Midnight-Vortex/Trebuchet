//! Fest eingebaute Quelle der Modliste. Sie kommt beim Bauen aus src-tauri/modlist-source.txt (nicht im Repo) und
//! steht verschleiert in der Exe. Spieler sehen und ändern sie nicht: keine Einstellung, nicht in settings.json oder
//! state.json, nicht in Meldungen und Protokollen.
use sha2::{Digest, Sha256};

include!(concat!(env!("OUT_DIR"), "/modlist_source.rs"));

/// Die eingebaute Adresse; leer, wenn beim Bauen keine angegeben war.
pub fn url() -> String {
    // black_box: Ohne ihn rechnet der Optimierer (Release, LTO) das XOR schon beim Bauen aus und legt die Adresse
    // im Klartext in die Exe (2026-11-30 im Release-Build gefunden).
    let data: &[u8] = std::hint::black_box(&SOURCE_DATA[..]);
    let key: &[u8] = std::hint::black_box(&SOURCE_KEY[..]);
    let bytes: Vec<u8> = data.iter().zip(key.iter()).map(|(d, k)| d ^ k).collect();
    String::from_utf8(bytes).unwrap_or_default()
}

pub fn is_set() -> bool {
    !SOURCE_DATA.is_empty()
}

/// Kennung einer Quelle für state.json (Wechsel der Quelle erkennen), ohne die Adresse zu verraten.
pub fn fingerprint(url: &str) -> String {
    let url = url.trim();
    if url.is_empty() {
        return String::new();
    }
    Sha256::digest(url.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect()
}

/// Entfernt Adresse, Host und Pfad der Quelle aus einem Text (Fehlermeldungen von HTTP und Parser).
pub fn redact(text: &str, url: &str) -> String {
    let url = url.trim();
    let mut out = text.to_string();
    if url.is_empty() {
        return out;
    }
    let mut parts = vec![url.to_string(), url.trim_end_matches('/').to_string()];
    if let Ok(parsed) = url::Url::parse(url) {
        parts.push(parsed.as_str().to_string());
        if let Some(host) = parsed.host_str() {
            parts.push(host.to_string());
        }
        let path = parsed.path().trim_matches('/');
        if !path.is_empty() {
            parts.push(path.to_string());
        }
    }
    parts.sort_by_key(|p| std::cmp::Reverse(p.len()));
    for p in parts.iter().filter(|p| p.len() >= 4) {
        out = out.replace(p.as_str(), "[Quelle]");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_what_the_build_embedded() {
        let u = url();
        assert_eq!(is_set(), !u.is_empty());
        if is_set() {
            assert!(u.starts_with("https://"), "eingebaute Quelle ist keine https-Adresse");
        }
    }

    #[test]
    fn fingerprint_hides_the_address() {
        let f = fingerprint("https://example.org/modapi/?server=sul");
        assert_eq!(f.len(), 16);
        assert!(!f.contains("example"));
        assert_eq!(f, fingerprint(" https://example.org/modapi/?server=sul "));
        assert_ne!(f, fingerprint("https://example.org/modapi/?server=b"));
        assert_eq!(fingerprint(""), "");
    }

    #[test]
    fn redact_removes_url_host_and_path() {
        let url = "https://tools.example.org/modapi/?server=sul";
        let e = "https://tools.example.org/modapi/?server=sul: Dns Failed: tools.example.org nicht gefunden (modapi)";
        let r = redact(e, url);
        assert!(!r.contains("example") && !r.contains("modapi"), "{r}");
        assert!(r.contains("Dns Failed"), "{r}");
        assert_eq!(redact("Fehler 404", url), "Fehler 404");
        assert_eq!(redact("x", ""), "x");
    }
}
