//! Record of the installed manifests, compatible with `.DepotDownloader/depot.config` of the C# version.
//!
//! The C# `DepotConfigStore` is serialized with protobuf-net and written through a raw deflate stream:
//!
//! ```text
//! message DepotConfigStore {
//!   map<uint32, uint64> InstalledManifestIDs    = 1;  // depot -> manifest
//!   map<uint64, uint64> InstalledUGCManifestIDs = 2;  // published file -> manifest
//! }
//! ```
//!
//! A manifest of `u64::MAX` (`INVALID_MANIFEST_ID`) marks a download that started and never finished.

use prost::Message;
use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use tracing::warn;

/// `ContentDownloader.INVALID_MANIFEST_ID` of the C# version.
pub const INVALID_MANIFEST_ID: u64 = u64::MAX;
/// `ContentDownloader.CONFIG_DIR`.
pub const CONFIG_DIR: &str = ".DepotDownloader";
/// `ContentDownloader.DEPOT_CONFIG`.
pub const DEPOT_CONFIG: &str = "depot.config";

#[derive(Clone, PartialEq, Message)]
struct DepotConfigProto {
    #[prost(map = "uint32, uint64", tag = "1")]
    installed_manifest_ids: HashMap<u32, u64>,
    #[prost(map = "uint64, uint64", tag = "2")]
    installed_ugc_manifest_ids: HashMap<u64, u64>,
}

/// State of an installed workshop item compared with its current manifest (`UGCStatus` of the C# version).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum UgcStatus {
    UpToDate,
    Updatable,
    Missing,
    Corrupted,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DepotConfigStore {
    path: PathBuf,
    pub installed_manifest_ids: HashMap<u32, u64>,
    pub installed_ugc_manifest_ids: HashMap<u64, u64>,
}

impl DepotConfigStore {
    /// Loads the store. A missing file gives an empty store; so does a corrupt one (truncated by a crash),
    /// like the C# version: the entries that are missing then are verified again.
    pub fn load(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let mut store = Self { path, ..Default::default() };
        match fs::read(&store.path) {
            Ok(bytes) => match decode(&bytes) {
                Ok(proto) => {
                    store.installed_manifest_ids = proto.installed_manifest_ids;
                    store.installed_ugc_manifest_ids = proto.installed_ugc_manifest_ids;
                }
                Err(e) => warn!("depot config {} is corrupt, starting with an empty one: {e}", store.path.display()),
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => warn!("cannot read depot config {}: {e}", store.path.display()),
        }
        store
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Writes a temporary file and swaps it in, so a crash never leaves a truncated store.
    pub fn save(&self) -> io::Result<()> {
        if let Some(dir) = self.path.parent() {
            fs::create_dir_all(dir)?;
        }
        let proto = DepotConfigProto {
            installed_manifest_ids: self.installed_manifest_ids.clone(),
            installed_ugc_manifest_ids: self.installed_ugc_manifest_ids.clone(),
        };
        let mut tmp_name = self.path.as_os_str().to_owned();
        tmp_name.push(".tmp");
        let tmp = PathBuf::from(tmp_name);
        {
            let file = File::create(&tmp)?;
            let mut encoder = flate2::write::DeflateEncoder::new(file, flate2::Compression::default());
            encoder.write_all(&proto.encode_to_vec())?;
            let file = encoder.finish()?;
            file.sync_all()?;
        }
        fs::rename(&tmp, &self.path)
    }

    /// Status of each item against its current manifest (`Steam.GetUpdatedUGCFileIDs`).
    pub fn ugc_status(&self, published_file_id: u64, current_manifest: u64) -> UgcStatus {
        match self.installed_ugc_manifest_ids.get(&published_file_id) {
            None => UgcStatus::Missing,
            Some(&m) if m == current_manifest => UgcStatus::UpToDate,
            Some(&INVALID_MANIFEST_ID) => UgcStatus::Corrupted,
            Some(_) => UgcStatus::Updatable,
        }
    }

    pub fn mark_ugc_started(&mut self, published_file_id: u64) {
        self.installed_ugc_manifest_ids.insert(published_file_id, INVALID_MANIFEST_ID);
    }

    pub fn set_ugc_manifest(&mut self, published_file_id: u64, manifest_id: u64) {
        self.installed_ugc_manifest_ids.insert(published_file_id, manifest_id);
    }

    pub fn remove_ugc(&mut self, published_file_id: u64) {
        self.installed_ugc_manifest_ids.remove(&published_file_id);
    }
}

fn decode(bytes: &[u8]) -> Result<DepotConfigProto, String> {
    let mut raw = Vec::new();
    flate2::read::DeflateDecoder::new(bytes).read_to_end(&mut raw).map_err(|e| e.to_string())?;
    DepotConfigProto::decode(raw.as_slice()).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Bytes as protobuf-net writes them for `InstalledUGCManifestIDs = { 880454836: 5 }` and
    /// `InstalledManifestIDs = { 443031: 7 }`, built by hand from the wire format.
    fn csharp_style_bytes() -> Vec<u8> {
        fn varint(mut v: u64, out: &mut Vec<u8>) {
            while v >= 0x80 {
                out.push((v as u8) | 0x80);
                v >>= 7;
            }
            out.push(v as u8);
        }
        fn entry(field: u8, key: u64, value: u64, out: &mut Vec<u8>) {
            let mut body = vec![0x08];
            varint(key, &mut body);
            body.push(0x10);
            varint(value, &mut body);
            out.push((field << 3) | 2);
            varint(body.len() as u64, out);
            out.extend(body);
        }
        let mut raw = Vec::new();
        entry(1, 443_031, 7, &mut raw);
        entry(2, 880_454_836, 5, &mut raw);
        let mut enc = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(&raw).unwrap();
        enc.finish().unwrap()
    }

    #[test]
    fn reads_csharp_layout() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_DIR).join(DEPOT_CONFIG);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, csharp_style_bytes()).unwrap();
        let store = DepotConfigStore::load(&path);
        assert_eq!(store.installed_manifest_ids.get(&443_031), Some(&7));
        assert_eq!(store.ugc_status(880_454_836, 5), UgcStatus::UpToDate);
        assert_eq!(store.ugc_status(880_454_836, 6), UgcStatus::Updatable);
        assert_eq!(store.ugc_status(1, 6), UgcStatus::Missing);
    }

    #[test]
    fn round_trip_and_invalid_marker() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_DIR).join(DEPOT_CONFIG);
        let mut store = DepotConfigStore::load(&path);
        store.mark_ugc_started(42);
        store.set_ugc_manifest(43, 99);
        store.installed_manifest_ids.insert(443_031, 12);
        store.save().unwrap();
        assert!(!path.with_extension("config.tmp").exists());

        let loaded = DepotConfigStore::load(&path);
        assert_eq!(loaded, store);
        assert_eq!(loaded.ugc_status(42, 1), UgcStatus::Corrupted);
        assert_eq!(loaded.ugc_status(43, 99), UgcStatus::UpToDate);
    }

    #[test]
    fn corrupt_file_gives_empty_store() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DEPOT_CONFIG);
        fs::write(&path, b"\x01\x02 not deflate").unwrap();
        let store = DepotConfigStore::load(&path);
        assert!(store.installed_ugc_manifest_ids.is_empty());
        assert!(store.installed_manifest_ids.is_empty());
    }
}
