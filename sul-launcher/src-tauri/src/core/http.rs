//! Gemeinsamer HTTP-Zugang (ureq, ohne Schlüssel, ohne persönliche Daten).
use std::io::Read;
use std::time::Duration;

const USER_AGENT: &str = concat!("Slingshot/", env!("CARGO_PKG_VERSION"));

pub fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(Duration::from_secs(15))
        .timeout_read(Duration::from_secs(60))
        .user_agent(USER_AGENT)
        .build()
}

fn describe(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, _) => format!("Server antwortet mit Fehler {code}"),
        ureq::Error::Transport(t) => format!("Keine Verbindung ({t})"),
    }
}

fn read_limited(resp: ureq::Response, max_bytes: u64) -> Result<String, String> {
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Antwort unvollständig: {e}"))?;
    if bytes.len() as u64 > max_bytes {
        return Err("Antwort ist zu groß.".into());
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// HEAD-Anfrage (nur Kopfzeilen, z. B. ETag/Last-Modified).
pub fn head(url: &str) -> Result<ureq::Response, String> {
    agent().head(url).call().map_err(describe)
}

/// GET-Anfrage; der Aufrufer liest den Inhalt selbst (Streaming mit Fortschritt).
pub fn get(url: &str) -> Result<ureq::Response, String> {
    agent().get(url).call().map_err(describe)
}

/// Lädt höchstens max_bytes; größere Antworten sind ein Fehler.
pub fn get_bytes(url: &str, max_bytes: u64) -> Result<Vec<u8>, String> {
    let resp = get(url)?;
    let mut bytes = Vec::new();
    resp.into_reader()
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Antwort unvollständig: {e}"))?;
    if bytes.len() as u64 > max_bytes {
        return Err("Antwort ist zu groß.".into());
    }
    Ok(bytes)
}

pub fn get_text(url: &str, max_bytes: u64) -> Result<String, String> {
    let resp = agent().get(url).call().map_err(describe)?;
    read_limited(resp, max_bytes)
}

/// GET mit "Accept: application/json" (die Mod-API liefert Browsern sonst eine HTML-Seite).
pub fn get_json_text(url: &str, max_bytes: u64) -> Result<String, String> {
    let resp = agent().get(url).set("Accept", "application/json").call().map_err(describe)?;
    read_limited(resp, max_bytes)
}

pub fn post_form(url: &str, form: &[(String, String)]) -> Result<String, String> {
    let pairs: Vec<(&str, &str)> = form.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
    let resp = agent().post(url).send_form(&pairs).map_err(describe)?;
    read_limited(resp, 32 * 1024 * 1024)
}
