//! Map presets of the server save, `maps.json` next to Trebuchet (port of `Tools.GetMapList`; the file of
//! `Trebuchet/maps.json` is embedded).

use crate::json::read_text;
use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use std::fmt;
use std::path::Path;

/// `maps.json` as shipped with Trebuchet 0.9.39.
pub const EMBEDDED_MAPS_JSON: &str = include_str!("../assets/maps.json");

/// A map preset: the name shown and the map path given to the server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MapPreset {
    /// Name shown in the list ("Exile Land").
    pub name: String,
    /// Map path ("/Game/Maps/ConanSandbox/ConanSandbox").
    pub path: String,
}

struct MapList(Vec<MapPreset>);

impl<'de> Deserialize<'de> for MapList {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct MapVisitor;
        impl<'de> Visitor<'de> for MapVisitor {
            type Value = MapList;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("an object of map names and paths")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<MapList, A::Error> {
                let mut list: Vec<MapPreset> = Vec::new();
                while let Some((name, path)) = access.next_entry::<String, String>()? {
                    // Dictionary<string, string>: a repeated name keeps its last path at its first place.
                    match list.iter_mut().find(|m| m.name == name) {
                        Some(existing) => existing.path = path,
                        None => list.push(MapPreset { name, path }),
                    }
                }
                Ok(MapList(list))
            }
        }
        deserializer.deserialize_map(MapVisitor)
    }
}

/// Reads a `maps.json` text (`{ "display name": "map path", ... }`) in the order of the file.
pub fn parse_map_list(json: &str) -> Result<Vec<MapPreset>, serde_json::Error> {
    serde_json::from_str::<MapList>(json).map(|list| list.0)
}

/// The presets of the embedded `maps.json`.
pub fn default_map_list() -> Vec<MapPreset> {
    parse_map_list(EMBEDDED_MAPS_JSON).unwrap_or_default()
}

/// Port of `Tools.GetMapList`: `maps.json` in `app_folder`; when it is missing or unreadable the embedded list is used
/// (C# threw "Map list file is missing.").
pub fn load_map_list(app_folder: &Path) -> Vec<MapPreset> {
    let path = app_folder.join(trebuchet_core::constants::FILE_MAP_JSON);
    read_text(&path).ok().and_then(|json| parse_map_list(&json).ok()).unwrap_or_else(default_map_list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_presets_in_file_order() {
        let maps = default_map_list();
        let names: Vec<&str> = maps.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            ["Exile Land", "Siptah", "Savage Wild", "Sapphire Exile", "MagMell", "Wolves Beyond the Border"]
        );
        assert_eq!(maps[0].path, crate::ServerProfile::MAP_DEFAULT);
        assert_eq!(maps[1].path, "/Game/DLC_EXT/DLC_Siptah/Maps/DLC_Isle_of_Siptah");
    }

    #[test]
    fn loads_the_file_next_to_the_app() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_map_list(dir.path()), default_map_list());
        std::fs::write(dir.path().join("maps.json"), r#"{"B":"/b","A":"/a","B":"/b2"}"#).unwrap();
        let maps = load_map_list(dir.path());
        assert_eq!(
            maps,
            [MapPreset { name: "B".into(), path: "/b2".into() }, MapPreset { name: "A".into(), path: "/a".into() }]
        );
    }
}
