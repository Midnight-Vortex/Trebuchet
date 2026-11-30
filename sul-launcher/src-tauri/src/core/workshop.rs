//! Mod-Details aus dem Steam-Workshop (GetPublishedFileDetails, ohne API-Schlüssel).
use crate::core::http;
use serde_json::Value;
use std::collections::HashMap;

pub const DETAILS_URL: &str = "https://api.steampowered.com/ISteamRemoteStorage/GetPublishedFileDetails/v1/";

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ModDetails {
    pub id: String,
    pub title: String,
    pub time_updated: i64,
    pub file_size: u64,
    /// hcontent_file: Manifest-ID des aktuellen Inhalts (0 = unbekannt).
    pub manifest_id: u64,
    /// result == 1 (Mod öffentlich verfügbar).
    pub available: bool,
    pub tags: Vec<String>,
}

impl ModDetails {
    /// Ausdrücklich als Legacy gekennzeichnet (Trebuchet lehnt solche Mods für Enhanced ab).
    pub fn is_legacy(&self) -> bool {
        self.tags.iter().any(|t| t.eq_ignore_ascii_case("legacy"))
    }
}

fn num(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64(),
        Value::String(s) => s.trim().parse().ok(),
        _ => None,
    }
}

pub fn parse_details(text: &str) -> Result<Vec<ModDetails>, String> {
    let root: Value = serde_json::from_str(text).map_err(|e| format!("Antwort von Steam unlesbar ({e})."))?;
    let items = root
        .get("response")
        .and_then(|r| r.get("publishedfiledetails"))
        .and_then(Value::as_array)
        .ok_or("Antwort von Steam enthält keine Mod-Details.")?;
    Ok(items
        .iter()
        .filter_map(|item| {
            let id = match item.get("publishedfileid")? {
                Value::String(s) => s.clone(),
                Value::Number(n) => n.to_string(),
                _ => return None,
            };
            Some(ModDetails {
                title: item.get("title").and_then(Value::as_str).unwrap_or_default().to_string(),
                time_updated: num(item.get("time_updated")).unwrap_or(0),
                file_size: num(item.get("file_size")).unwrap_or(0).max(0) as u64,
                manifest_id: match item.get("hcontent_file") {
                    Some(Value::String(s)) => s.trim().parse().unwrap_or(0),
                    Some(Value::Number(n)) => n.as_u64().unwrap_or(0),
                    _ => 0,
                },
                available: num(item.get("result")) == Some(1),
                tags: item
                    .get("tags")
                    .and_then(Value::as_array)
                    .map(|tags| tags.iter().filter_map(|t| t.get("tag")?.as_str().map(String::from)).collect())
                    .unwrap_or_default(),
                id,
            })
        })
        .collect())
}

/// Details für alle IDs, in Paketen zu 100.
pub fn fetch_details(ids: &[String]) -> Result<HashMap<String, ModDetails>, String> {
    let mut out = HashMap::new();
    for chunk in ids.chunks(100) {
        let mut form = vec![("itemcount".to_string(), chunk.len().to_string())];
        for (i, id) in chunk.iter().enumerate() {
            form.push((format!("publishedfileids[{i}]"), id.clone()));
        }
        for d in parse_details(&http::post_form(DETAILS_URL, &form)?)? {
            out.insert(d.id.clone(), d);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_details() {
        let text = r#"{"response":{"result":1,"resultcount":2,"publishedfiledetails":[
            {"publishedfileid":"880454836","result":1,"title":"Pippi","file_size":"123456","time_updated":1700000000,"hcontent_file":"8123456789012345678",
             "tags":[{"tag":"Enhanced"},{"tag":"Utility"}]},
            {"publishedfileid":"1","result":9},
            {"publishedfileid":"2","result":1,"title":"Alt","file_size":5,"time_updated":"17","tags":[{"tag":"legacy"}]}]}}"#;
        let d = parse_details(text).unwrap();
        assert_eq!(d.len(), 3);
        assert_eq!(d[0].title, "Pippi");
        assert_eq!(d[0].file_size, 123456);
        assert_eq!(d[0].time_updated, 1700000000);
        assert_eq!(d[0].manifest_id, 8123456789012345678);
        assert_eq!(d[2].manifest_id, 0);
        assert!(d[0].available && !d[0].is_legacy());
        assert!(!d[1].available);
        assert!(d[2].is_legacy());
        assert_eq!(d[2].time_updated, 17);
        assert!(parse_details("{}").is_err());
    }

    /// Netztest gegen die echte Steam-API: cargo test -- --ignored
    #[test]
    #[ignore]
    fn live_details() {
        let d = fetch_details(&["880454836".to_string()]).unwrap();
        let m = &d["880454836"];
        assert!(m.available);
        assert!(!m.title.is_empty());
        assert!(m.time_updated > 0);
    }
}
