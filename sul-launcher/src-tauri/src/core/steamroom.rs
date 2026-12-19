//! Eingebauter Mod-Download über die Bibliothek steamroom (github.com/landaire/steamroom, MIT OR Apache-2.0):
//! anonym, im eigenen Prozess, ohne steamcmd.
//!
//! Ablauf je Runde: Ein Vorbereitungs-Thread meldet sich anonym an, holt Details, Depot-Schlüssel und CDN-Server und
//! dann Mod für Mod das Manifest; jede fertig vorbereitete Mod geht sofort an den Download, der nur noch das CDN (HTTP)
//! braucht. So beginnt der erste Download direkt nach der Anmeldung, nicht erst, wenn alle Manifeste da sind (bei 66
//! Mods waren das über 20 s unter „Anmeldung bei Steam“). Die Steam-Verbindung selbst kann keine parallelen Anfragen
//! (jede Anfrage liest den Kanal und verwirft fremde Antworten), deshalb bleiben die Anfragen dort nacheinander.
//! Fehlgeschlagene Mods bekommen eine zweite Runde mit neuer Anmeldung.
//!
//! Warum die steamroom-CLI nach dem Download hängen blieb: Sie bricht nur das Download-Future ab bzw. lässt es
//! enden und wartet dann auf den Fortschritts-Task, bis dessen Kanal schließt. Den Sender hält aber der DepotJob
//! selbst, der bis zum Ende der Funktion lebt, also schließt der Kanal nie. Hier wird der Job vor jedem Warten
//! verworfen, und jede Phase läuft in einer eigenen Tokio-Laufzeit, die danach mit shutdown_timeout beendet wird:
//! übrig gebliebene Chunk-Tasks (nach Abbrechen oder Stillstand) laufen nicht weiter und halten nichts offen.
use crate::core::download::{BatchResult, DlEvent, ModDownloader, Request};
use crate::core::{log, mods};
use bytes::Bytes;
use std::collections::{HashMap, HashSet};
use std::fmt::Display;
use std::future::Future;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use steamroom::cdn::server::CdnServer;
use steamroom::cdn::{CdnClient, CdnServerPool};
use steamroom::depot::manifest::DepotManifest;
use steamroom::depot::{AppId, CellId, ChunkId, DepotId, DepotKey, ManifestId};
use steamroom_client::download::{BoxError, CdnChunkFetcher, ChunkFetcher, DepotJob, OldChunkLoc};
use steamroom_client::event::DownloadEvent;
use steamroom::client::{LoggedIn, SteamClient};
use steamroom::connection::Protocol;
use steamroom_client::login::LoginBuilder;

/// Conan Exiles; Workshop-Inhalte liegen im Depot mit derselben ID.
pub const APP_ID: u32 = 440900;
/// Arbeitsordner der Bibliothek im Mod-Ordner (Staging-Dateien während des Downloads).
pub const STAGING_DIR: &str = ".DepotDownloader";

#[derive(Debug, Clone)]
pub struct Limits {
    /// Verbinden und Anmelden, je Versuch (ein zweiter Versuch geht an einen anderen Steam-Server).
    pub connect: Duration,
    /// Einzelne Anfrage an Steam oder das CDN (Details, Schlüssel, Manifest).
    pub call: Duration,
    /// So lange ohne jeden Fortschritt gilt der Download einer Mod als hängend.
    pub stall: Duration,
    /// Takt für Abbrechen-Prüfung und Fortschrittsmeldung (höchstens 5-mal pro Sekunde).
    pub tick: Duration,
    /// Gleichzeitige Chunk-Downloads je Mod.
    pub max_downloads: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            connect: Duration::from_secs(12),
            call: Duration::from_secs(30),
            stall: Duration::from_secs(60),
            tick: Duration::from_millis(200),
            max_downloads: 8,
        }
    }
}

#[derive(Debug, Default)]
pub struct Steamroom {
    pub limits: Limits,
}

#[derive(Debug, PartialEq)]
enum Stop {
    Cancelled,
    Failed(String),
}

const CANCELLED: &str = "Abgebrochen.";

/// Führt eine Phase in einer eigenen Laufzeit aus und beendet diese danach, ohne auf übrige Tasks zu warten.
fn in_runtime<T>(fut: impl Future<Output = T>) -> Result<T, String> {
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .max_blocking_threads(8)
        .thread_name("steamroom")
        .enable_all()
        .build()
        .map_err(|e| format!("Download kann nicht gestartet werden: {e}"))?;
    let out = rt.block_on(fut);
    rt.shutdown_timeout(Duration::from_secs(2));
    Ok(out)
}

/// Legt das TLS-Backend fest. Im Abhängigkeitsbaum sind ring und aws-lc-rs aktiv, dann wählt rustls keines selbst
/// und die erste HTTPS-Verbindung (CM-Serverliste, CDN) bricht mit einem Panic ab.
pub fn init_tls() {
    let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
}

/// Wartet auf fut, höchstens limit; endet früher, sobald cancel gesetzt ist.
async fn guarded<T, E: Display>(
    fut: impl Future<Output = Result<T, E>>,
    limit: Duration,
    tick: Duration,
    cancel: &AtomicBool,
    what: &str,
) -> Result<T, Stop> {
    tokio::pin!(fut);
    let deadline = tokio::time::sleep(limit);
    tokio::pin!(deadline);
    let mut iv = tokio::time::interval(tick);
    loop {
        tokio::select! {
            biased;
            r = &mut fut => return r.map_err(|e| Stop::Failed(format!("{what}: {e}"))),
            _ = &mut deadline => {
                return Err(Stop::Failed(format!("{what}: keine Antwort innerhalb von {} s", limit.as_secs())))
            }
            _ = iv.tick() => {
                if cancel.load(Ordering::SeqCst) {
                    return Err(Stop::Cancelled);
                }
            }
        }
    }
}

/// Manifeste kommen vom CDN als Zip (eine Datei); sonst unverändert.
pub fn decompress_manifest(data: &[u8]) -> Result<Vec<u8>, String> {
    if data.len() > 2 && data[0] == 0x50 && data[1] == 0x4B {
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(data)).map_err(|e| format!("Manifest-Zip: {e}"))?;
        if archive.is_empty() {
            return Err("Manifest-Zip ist leer".into());
        }
        let mut file = archive.by_index(0).map_err(|e| format!("Manifest-Zip: {e}"))?;
        let mut buf = Vec::new();
        file.read_to_end(&mut buf).map_err(|e| format!("Manifest-Zip: {e}"))?;
        Ok(buf)
    } else {
        Ok(data.to_vec())
    }
}

/// Löscht im Mod-Ordner alles, was nicht zum Manifest gehört (alte Dateien eines früheren Stands, die sonst als
/// erste .pak erkannt werden könnten), und den Staging-Ordner der Bibliothek. Ergebnis: (entfernt, nicht löschbar).
pub fn prune_extra_files(dir: &Path, keep: &HashSet<PathBuf>) -> (usize, usize) {
    fn walk(base: &Path, dir: &Path, keep: &HashSet<PathBuf>, removed: &mut usize, failed: &mut usize) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for entry in rd.flatten() {
            let path = entry.path();
            let Ok(rel) = path.strip_prefix(base) else { continue };
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                walk(base, &path, keep, removed, failed);
                if !keep.contains(rel) {
                    let _ = std::fs::remove_dir(&path); // nur wenn leer
                }
            } else if !keep.contains(rel) {
                match std::fs::remove_file(&path) {
                    Ok(()) => *removed += 1,
                    Err(_) => *failed += 1,
                }
            }
        }
    }
    let _ = std::fs::remove_dir_all(dir.join(STAGING_DIR));
    let (mut removed, mut failed) = (0, 0);
    if !keep.is_empty() {
        walk(dir, dir, keep, &mut removed, &mut failed);
    }
    (removed, failed)
}

/// Zählt die tatsächlich übers Netz geladenen Bytes.
struct CountingFetcher {
    inner: CdnChunkFetcher,
    bytes: Arc<AtomicU64>,
}

impl ChunkFetcher for CountingFetcher {
    async fn fetch_chunk(&self, depot_id: DepotId, chunk_id: &ChunkId) -> Result<Bytes, BoxError> {
        let r = self.inner.fetch_chunk(depot_id, chunk_id).await;
        if let Ok(b) = &r {
            self.bytes.fetch_add(b.len() as u64, Ordering::Relaxed);
        }
        r
    }
}

struct Prepared {
    id: String,
    title: String,
    manifest_id: u64,
    manifest: DepotManifest,
    /// Entpacktes Manifest wie vom CDN (Dateinamen noch verschlüsselt), für den Zwischenspeicher.
    raw: Vec<u8>,
}

/// Zwischenspeicher der Manifeste im Mod-Ordner: <mods>\manifests\<Mod-ID>_<Manifest-ID>.manifest, je Mod nur das
/// zuletzt installierte. Wie bei Trebuchet (DepotDownloader): Kommt ein Update, wird nur das neue Manifest geladen,
/// und mit dem alten erkennt der Download unveränderte Stücke am Inhalt, auch wenn sie in der Datei verrutscht sind.
/// Wiederverwendet wird nur, was die SHA-1 des Stücks bestätigt; ein falscher Speicher kann also nichts verderben.
pub const MANIFEST_DIR: &str = "manifests";

/// Wie viele vorbereitete Mods höchstens auf ihren Download warten.
const PREP_QUEUE: usize = 16;

fn manifest_file(cache: &Path, id: &str, manifest_id: u64) -> PathBuf {
    cache.join(format!("{id}_{manifest_id}.manifest"))
}

/// Gespeicherte Manifest-IDs einer Mod, neueste Datei zuerst.
fn cached_manifest_ids(cache: &Path, id: &str) -> Vec<u64> {
    let prefix = format!("{id}_");
    let mut found: Vec<(std::time::SystemTime, u64)> = std::fs::read_dir(cache)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let mid = name.strip_prefix(&prefix)?.strip_suffix(".manifest")?.parse::<u64>().ok()?;
            let time = e.metadata().and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
            Some((time, mid))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().map(|(_, mid)| mid).collect()
}

/// Liest, prüft und entschlüsselt ein gespeichertes Manifest; None, wenn es fehlt oder unbrauchbar ist.
fn load_cached_manifest(cache: &Path, id: &str, manifest_id: u64, key: &DepotKey) -> Option<(DepotManifest, Vec<u8>)> {
    let raw = std::fs::read(manifest_file(cache, id, manifest_id)).ok()?;
    let mut m = DepotManifest::parse(&raw).ok()?;
    if m.filenames_encrypted {
        m.decrypt_filenames(key).ok()?;
    }
    Some((m, raw))
}

/// Speichert das Manifest der eben installierten Fassung und verwirft die älteren dieser Mod.
fn store_manifest(cache: &Path, p: &Prepared) {
    // Immer neu schreiben (atomar): eine vorhandene, aber unlesbare Datei gleicher ID wird so ersetzt.
    let path = manifest_file(cache, &p.id, p.manifest_id);
    let same = std::fs::read(&path).is_ok_and(|b| b == p.raw);
    if !same {
        let tmp = path.with_extension("tmp");
        let ok = std::fs::create_dir_all(cache).is_ok()
            && std::fs::write(&tmp, &p.raw).is_ok()
            && std::fs::rename(&tmp, &path).is_ok();
        if !ok {
            let _ = std::fs::remove_file(&tmp);
            log::error(&format!("steamroom: Manifest von Mod {} nicht gespeichert", p.id));
            return;
        }
    }
    for old in cached_manifest_ids(cache, &p.id) {
        if old != p.manifest_id {
            let _ = std::fs::remove_file(manifest_file(cache, &p.id, old));
        }
    }
}

/// Chunk-Lage jeder Datei des alten Manifests, damit der Download unveränderte Stücke von der Platte nimmt
/// (wie steamroom-cli, commands/download.rs).
fn old_file_layouts(old: &DepotManifest) -> HashMap<String, Vec<OldChunkLoc>> {
    let mut map = HashMap::with_capacity(old.files.len());
    for f in &old.files {
        if f.chunks.is_empty() {
            continue;
        }
        let mut running: u64 = 0;
        let locs = f
            .chunks
            .iter()
            .map(|c| {
                let offset = c.offset.unwrap_or(running);
                running = offset + u64::from(c.uncompressed_size);
                OldChunkLoc { id: c.id.clone(), offset, size: c.uncompressed_size }
            })
            .collect();
        map.insert(f.normalized_path(), locs);
    }
    map
}

/// Meldungen des Vorbereitungs-Threads an den Download.
enum Prep {
    /// Angemeldet; Schlüssel und CDN-Server stehen fest. Kommt vor jeder Mod.
    Ready { key: DepotKey, servers: Vec<CdnServer> },
    /// Eine Mod ist bereit zum Download.
    Mod(Prepared),
    /// Eine Mod kann in dieser Runde nicht geladen werden (ID, Grund).
    Failed(String, String),
}

/// Anonyme Anmeldung; hängt der erste Steam-Server, geht der zweite Versuch über das andere Protokoll an einen
/// anderen Server, statt erst nach der ganzen Runde neu anzufangen.
async fn login(limits: &Limits, cancel: &AtomicBool) -> Result<SteamClient<LoggedIn>, Stop> {
    let mut last = String::new();
    for (attempt, proto) in [Protocol::Tcp, Protocol::WebSocket].into_iter().enumerate() {
        let started = Instant::now();
        let fut = LoginBuilder::new().device_name("Slingshot").prefer_protocol(proto).anonymous().login();
        match guarded(fut, limits.connect, limits.tick, cancel, "Anmeldung bei Steam").await {
            Ok(client) => {
                log::info(&format!("steamroom: anonym bei Steam angemeldet ({:.1} s)", started.elapsed().as_secs_f64()));
                return Ok(client);
            }
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
            Err(Stop::Failed(e)) => {
                log::info(&format!("steamroom: Anmeldeversuch {} fehlgeschlagen: {e}", attempt + 1));
                last = e;
            }
        }
    }
    Err(Stop::Failed(last))
}

/// Eine anonyme Sitzung: holt alles, was die CDN-Downloads brauchen, und schickt jede Mod los, sobald ihr Manifest
/// da ist. Endet die Funktion, wird die Sitzung geschlossen. Jede ID wird genau einmal als Mod oder Failed gemeldet,
/// außer bei einem Fehler vor dem ersten Ready (dann gilt die ganze Runde als fehlgeschlagen).
/// prepared zählt mit, wie viele Mods schon gemeldet sind (für den kleinen Fortschrittsbalken).
async fn prepare(
    ids: &[String],
    limits: &Limits,
    cancel: &AtomicBool,
    tx: &std::sync::mpsc::SyncSender<Prep>,
    prepared: &AtomicUsize,
    cache: &Path,
) -> Result<(), Stop> {
    let started = Instant::now();
    init_tls();
    let client = login(limits, cancel).await?;

    let mut numeric = Vec::new();
    let mut invalid = Vec::new();
    for id in ids {
        match id.parse::<u64>() {
            Ok(n) => numeric.push(n),
            Err(_) => invalid.push(id.clone()),
        }
    }
    let req = steamroom::generated::CPublishedFileGetDetailsRequest {
        publishedfileids: numeric,
        includechildren: Some(false),
        ..Default::default()
    };
    let resp = guarded(
        client.call_service_method("PublishedFile.GetDetails#1", &prost::Message::encode_to_vec(&req)),
        limits.call,
        limits.tick,
        cancel,
        "Mod-Details von Steam",
    )
    .await?;
    let details: steamroom::generated::CPublishedFileGetDetailsResponse =
        resp.decode().map_err(|e| Stop::Failed(format!("Mod-Details von Steam unlesbar: {e}")))?;
    let by_id: HashMap<u64, &steamroom::generated::PublishedFileDetails> =
        details.publishedfiledetails.iter().filter_map(|d| Some((d.publishedfileid?, d))).collect();

    let key = guarded(
        client.get_depot_decryption_key(DepotId(APP_ID), AppId(APP_ID)),
        limits.call,
        limits.tick,
        cancel,
        "Depot-Schlüssel",
    )
    .await?;
    let servers = guarded(client.get_cdn_servers(CellId(0), Some(5)), limits.call, limits.tick, cancel, "CDN-Server").await?;
    if servers.is_empty() {
        return Err(Stop::Failed("Steam nennt keine CDN-Server.".into()));
    }
    let cdn = Arc::new(CdnClient::new().map_err(|e| Stop::Failed(format!("HTTP-Client: {e}")))?);
    let pool = Arc::new(CdnServerPool::new(servers.clone()));
    // Ist der Download schon beendet (Empfänger weg), braucht es keine weitere Vorbereitung.
    let send = |m: Prep| {
        if !matches!(m, Prep::Ready { .. }) {
            prepared.fetch_add(1, Ordering::Relaxed);
        }
        tx.send(m).is_ok()
    };
    if !send(Prep::Ready { key: key.clone(), servers }) {
        return Ok(());
    }
    for id in invalid {
        send(Prep::Failed(id, "ungültige Workshop-ID".into()));
    }

    let (mut ready, mut failed) = (0usize, 0usize);
    let mut inflight: tokio::task::JoinSet<ManifestJob> = tokio::task::JoinSet::new();
    for id in ids {
        let Ok(n) = id.parse::<u64>() else { continue };
        let why = match by_id.get(&n) {
            None => Some("Steam liefert keine Details".to_string()),
            Some(d) if d.result.unwrap_or(1) != 1 => {
                Some(format!("im Workshop nicht verfügbar (Ergebnis {})", d.result.unwrap_or(0)))
            }
            Some(d) if d.consumer_appid.is_some_and(|a| a != APP_ID) => Some("gehört nicht zu Conan Exiles".to_string()),
            Some(d) if d.hcontent_file.unwrap_or(0) == 0 => Some("kein herunterladbarer Inhalt".to_string()),
            Some(_) => None,
        };
        if let Some(why) = why {
            failed += 1;
            send(Prep::Failed(id.clone(), why));
            continue;
        }
        let d = by_id[&n];
        let hcontent = d.hcontent_file.unwrap_or(0);
        let title = d.title.clone().unwrap_or_default();
        // Schon gespeichert (z. B. Reparatur einer unvollständigen Mod): kein Weg über Steam und CDN nötig.
        if let Some((manifest, raw)) = load_cached_manifest(cache, id, hcontent, &key) {
            ready += 1;
            if !send(Prep::Mod(Prepared { id: id.clone(), title, manifest_id: hcontent, manifest, raw })) {
                return Ok(());
            }
            continue;
        }
        // Die Freigabe läuft über die Steam-Verbindung und damit nacheinander; das Manifest selbst kommt vom CDN.
        let code = match guarded(
            client.get_manifest_request_code(AppId(APP_ID), DepotId(APP_ID), ManifestId(hcontent), None, None),
            limits.call,
            limits.tick,
            cancel,
            "Manifest-Freigabe",
        )
        .await
        {
            Ok(code) => code.unwrap_or(0),
            Err(Stop::Cancelled) => return Err(Stop::Cancelled),
            Err(Stop::Failed(e)) => {
                failed += 1;
                if !send(Prep::Failed(id.clone(), e)) {
                    return Ok(());
                }
                continue;
            }
        };
        while inflight.len() >= MANIFESTS_AT_ONCE {
            if !finish_manifest(&mut inflight, limits, cancel, &send, &mut ready, &mut failed).await? {
                return Ok(());
            }
        }
        let (cdn, pool, key, limit) = (cdn.clone(), pool.clone(), key.clone(), limits.call * 2);
        let id = id.clone();
        inflight.spawn(async move {
            let manifest = fetch_manifest(&cdn, &pool, &key, hcontent, code, limit).await;
            ManifestJob { id, title, manifest_id: hcontent, manifest }
        });
    }
    while !inflight.is_empty() {
        if !finish_manifest(&mut inflight, limits, cancel, &send, &mut ready, &mut failed).await? {
            return Ok(());
        }
    }
    drop(client); // schließt die Verbindung zu Steam; für das CDN wird sie nicht mehr gebraucht
    log::info(&format!(
        "steamroom: Sitzung geschlossen nach {:.1} s ({ready} Mods vorbereitet, {failed} fehlgeschlagen)",
        started.elapsed().as_secs_f64()
    ));
    Ok(())
}

/// So viele Manifeste werden gleichzeitig vom CDN geladen.
const MANIFESTS_AT_ONCE: usize = 3;

/// Ein Manifest-Download, der parallel zu den anderen läuft.
struct ManifestJob {
    id: String,
    title: String,
    manifest_id: u64,
    manifest: Result<(DepotManifest, Vec<u8>), String>,
}

/// Lädt, entpackt und entschlüsselt ein Manifest vom CDN.
async fn fetch_manifest(
    cdn: &CdnClient,
    pool: &CdnServerPool,
    key: &DepotKey,
    manifest_id: u64,
    code: u64,
    limit: Duration,
) -> Result<(DepotManifest, Vec<u8>), String> {
    let data = tokio::time::timeout(limit, cdn.download_manifest_pooled(pool, DepotId(APP_ID), ManifestId(manifest_id), code, None))
        .await
        .map_err(|_| format!("Manifest: keine Antwort innerhalb von {} s", limit.as_secs()))?
        .map_err(|e| format!("Manifest: {e}"))?;
    let bytes = decompress_manifest(&data)?;
    let mut m = DepotManifest::parse(&bytes).map_err(|e| format!("Manifest unlesbar: {e}"))?;
    if m.filenames_encrypted {
        m.decrypt_filenames(key).map_err(|e| format!("Manifest nicht entschlüsselbar: {e}"))?;
    }
    Ok((m, bytes))
}

/// Wartet auf den nächsten fertigen Manifest-Download und meldet die Mod weiter. false: Empfänger ist weg.
async fn finish_manifest(
    inflight: &mut tokio::task::JoinSet<ManifestJob>,
    limits: &Limits,
    cancel: &AtomicBool,
    send: &impl Fn(Prep) -> bool,
    ready: &mut usize,
    failed: &mut usize,
) -> Result<bool, Stop> {
    let next = async { Ok::<_, String>(inflight.join_next().await) };
    // Jeder Download hat sein eigenes Zeitlimit; das hier fängt nur ein Hängen darüber hinaus ab.
    let Some(joined) = guarded(next, limits.call * 3, limits.tick, cancel, "Manifest").await? else {
        return Ok(true);
    };
    let Ok(job) = joined else {
        // Abgestürzter Task: die Mod bleibt ungemeldet und kommt in die nächste Runde.
        return Ok(true);
    };
    Ok(match job.manifest {
        Ok((manifest, raw)) => {
            *ready += 1;
            send(Prep::Mod(Prepared { id: job.id, title: job.title, manifest_id: job.manifest_id, manifest, raw }))
        }
        Err(e) => {
            *failed += 1;
            send(Prep::Failed(job.id, e))
        }
    })
}

/// Lädt eine Mod über das CDN. Ergebnis: übers Netz geladene Bytes.
async fn download_one(
    p: &Prepared,
    old: Option<&DepotManifest>,
    key: &DepotKey,
    servers: &[CdnServer],
    dir: &Path,
    limits: &Limits,
    cancel: &AtomicBool,
    on_event: &mut dyn FnMut(&DlEvent),
) -> Result<u64, Stop> {
    std::fs::create_dir_all(dir).map_err(|e| Stop::Failed(format!("Ordner {} kann nicht angelegt werden: {e}", dir.display())))?;
    let _ = std::fs::remove_dir_all(dir.join(STAGING_DIR)); // Reste eines abgebrochenen Laufs

    let fetched = Arc::new(AtomicU64::new(0));
    let cdn = CdnClient::new().map_err(|e| Stop::Failed(format!("HTTP-Client: {e}")))?;
    let fetcher = Arc::new(CountingFetcher {
        inner: CdnChunkFetcher::new(cdn, CdnServerPool::new(servers.to_vec()), None),
        bytes: fetched.clone(),
    });
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let mut builder = DepotJob::builder()
        .depot_id(DepotId(APP_ID))
        .depot_key(key.clone())
        .install_dir(dir.to_path_buf())
        .verify(true) // vorhandene, passende Dateien werden geprüft und übersprungen
        .max_downloads(limits.max_downloads)
        .event_sender(tx);
    if let Some(old) = old {
        builder = builder.old_file_layouts(old_file_layouts(old));
    }
    let job = builder
        .build()
        .map_err(|e| Stop::Failed(format!("Download-Auftrag: {e}")))?;

    let sizes: HashMap<&str, u64> = p.manifest.files.iter().map(|f| (f.filename.as_str(), f.size)).collect();
    let mut total: u64 = p.manifest.files.iter().map(|f| f.size).sum();
    let mut done: u64 = 0;
    let mut last_progress = Instant::now();
    let result = {
        let fut = job.download(&p.manifest, fetcher);
        tokio::pin!(fut);
        let mut iv = tokio::time::interval(limits.tick);
        iv.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                r = &mut fut => break r.map(|_| ()).map_err(|e| Stop::Failed(format!("{e}"))),
                _ = iv.tick() => {
                    if cancel.load(Ordering::SeqCst) {
                        break Err(Stop::Cancelled);
                    }
                    if last_progress.elapsed() > limits.stall {
                        break Err(Stop::Failed(format!("kein Fortschritt seit {} s", limits.stall.as_secs())));
                    }
                    on_event(&DlEvent::Bytes { id: p.id.clone(), done: done.min(total), total });
                }
                Some(ev) = rx.recv() => {
                    last_progress = Instant::now();
                    match ev {
                        DownloadEvent::DownloadStarted { total_bytes, .. } => total = total_bytes,
                        DownloadEvent::ChunkCompleted { bytes } => done += bytes,
                        DownloadEvent::FileSkipped { filename } => done += sizes.get(filename.as_str()).copied().unwrap_or(0),
                        _ => {}
                    }
                }
            }
        }
    };
    // Job (hält den Sender) und Empfänger verwerfen, bevor irgendetwas gewartet wird.
    drop(job);
    drop(rx);
    result?;

    let keep: HashSet<PathBuf> = p
        .manifest
        .files
        .iter()
        .flat_map(|f| {
            let rel = PathBuf::from(f.normalized_path());
            let mut parts: Vec<PathBuf> = rel.ancestors().filter(|a| !a.as_os_str().is_empty()).map(PathBuf::from).collect();
            parts.push(rel);
            parts
        })
        .collect();
    let (removed, failed) = prune_extra_files(dir, &keep);
    if removed > 0 {
        log::info(&format!("steamroom: Mod {}: {removed} alte Dateien entfernt", p.id));
    }
    if failed > 0 {
        // Sonst könnte eine alte .pak vor der neuen liegen und gestartet werden; die Mod bleibt "unvollständig".
        return Err(Stop::Failed(format!("{failed} alte Datei(en) im Mod-Ordner lassen sich nicht löschen (in Benutzung?)")));
    }
    Ok(fetched.load(Ordering::Relaxed))
}

impl ModDownloader for Steamroom {
    fn name(&self) -> &'static str {
        "steamroom (eingebaut)"
    }

    fn download(&self, req: &Request, on_event: &mut dyn FnMut(&DlEvent)) -> BatchResult {
        let limits = &self.limits;
        let content = mods::content_dir(req.mods_root);
        let cache = req.mods_root.join(MANIFEST_DIR);
        let mut result = BatchResult::default();
        let mut reasons: HashMap<String, String> = HashMap::new();
        let mut pending: Vec<String> = req.ids.to_vec();
        let abort = |mut r: BatchResult, why: String| {
            r.aborted = Some(why);
            r
        };

        for round in 0..2 {
            if pending.is_empty() {
                break;
            }
            if round > 0 {
                log::info(&format!("steamroom: zweiter Versuch mit neuer Anmeldung für {} Mods", pending.len()));
            }
            on_event(&DlEvent::Status("Anmeldung bei Steam …".into()));
            // Begrenzte Warteschlange: Während eine große Mod lädt, liegen höchstens so viele fertige Manifeste
            // im Speicher; die Vorbereitung wartet dann. drop(rx) unten löst ein wartendes Senden beim Abbruch.
            let (tx, rx) = std::sync::mpsc::sync_channel::<Prep>(PREP_QUEUE);
            let ids = pending.clone();
            let mut seen: HashSet<String> = HashSet::new();
            let mut next: Vec<String> = Vec::new();
            let prep_count = AtomicUsize::new(0);
            let (cancelled, prepared) = std::thread::scope(|scope| {
                let cancel = req.cancel;
                let total = ids.len();
                let counter = &prep_count;
                let cache_ref: &Path = &cache;
                let producer = scope.spawn(move || in_runtime(prepare(&ids, limits, cancel, &tx, counter, cache_ref)));
                // Meldet vor jedem Ereignis den Stand der Vorbereitung, sobald er sich geändert hat; die Byte-Meldungen
                // der Downloads sorgen dafür, dass das auch während eines langen Downloads läuft.
                let mut last_prep = usize::MAX;
                let mut emit = |ev: &DlEvent| {
                    let n = counter.load(Ordering::Relaxed).min(total);
                    if n != last_prep {
                        last_prep = n;
                        on_event(&DlEvent::Prepared { done: n, total });
                    }
                    on_event(ev);
                };
                let mut session: Option<(DepotKey, Vec<CdnServer>)> = None;
                let mut cancelled = false;
                for msg in rx.iter() {
                    let p = match msg {
                        Prep::Ready { key, servers } => {
                            session = Some((key, servers));
                            emit(&DlEvent::Status("Mods werden vorbereitet …".into()));
                            continue;
                        }
                        Prep::Failed(id, why) => {
                            log::error(&format!("steamroom: Mod {id} fehlgeschlagen: {why}"));
                            reasons.insert(id.clone(), why);
                            seen.insert(id.clone());
                            next.push(id);
                            continue;
                        }
                        Prep::Mod(p) => p,
                    };
                    seen.insert(p.id.clone());
                    let Some((key, servers)) = &session else { continue }; // Ready kommt immer zuerst
                    if req.cancel.load(Ordering::SeqCst) {
                        cancelled = true;
                        break;
                    }
                    let started = Instant::now();
                    log::info(&format!("steamroom: Mod {} ({}) wird geladen", p.id, p.title));
                    emit(&DlEvent::Started(p.id.clone()));
                    let dir = content.join(&p.id);
                    // Altes Manifest dieser Mod (vorige Fassung), damit nur geänderte Stücke übers Netz kommen.
                    let old = cached_manifest_ids(&cache, &p.id)
                        .into_iter()
                        .filter(|mid| *mid != p.manifest_id)
                        .find_map(|mid| load_cached_manifest(&cache, &p.id, mid, key))
                        .map(|(m, _)| m);
                    if old.is_some() {
                        log::info(&format!("steamroom: Mod {}: altes Manifest gefunden, unveränderte Teile werden übernommen", p.id));
                    }
                    match in_runtime(download_one(&p, old.as_ref(), key, servers, &dir, limits, req.cancel, &mut emit)) {
                        Ok(Ok(fetched)) => {
                            store_manifest(&cache, &p);
                            log::info(&format!(
                                "steamroom: Mod {} fertig in {:.1} s, {:.1} MB übers Netz geladen",
                                p.id,
                                started.elapsed().as_secs_f64(),
                                fetched as f64 / 1_048_576.0
                            ));
                            emit(&DlEvent::Finished { id: p.id.clone(), manifest_id: p.manifest_id, fetched });
                            reasons.remove(&p.id);
                            result.succeeded.push((p.id.clone(), p.manifest_id));
                        }
                        Ok(Err(Stop::Cancelled)) => {
                            log::info(&format!("steamroom: Mod {} abgebrochen", p.id));
                            cancelled = true;
                            break;
                        }
                        Ok(Err(Stop::Failed(e))) | Err(e) => {
                            log::error(&format!("steamroom: Mod {} fehlgeschlagen: {e}", p.id));
                            reasons.insert(p.id.clone(), e);
                            next.push(p.id.clone());
                        }
                    }
                }
                drop(rx); // die Vorbereitung hört beim nächsten Senden auf
                let prepared = producer.join().unwrap_or_else(|_| Err("Vorbereitung abgestürzt".to_string()));
                (cancelled, prepared)
            });
            if cancelled {
                return abort(result, CANCELLED.into());
            }
            match &prepared {
                Err(e) => return abort(result, e.clone()),
                Ok(Err(Stop::Cancelled)) => return abort(result, CANCELLED.into()),
                Ok(Err(Stop::Failed(e))) => log::error(&format!("steamroom: {e}")),
                Ok(Ok(())) => {}
            }
            // Was die Vorbereitung nicht mehr gemeldet hat (Anmeldung oder Anfrage gescheitert), kommt in die nächste Runde.
            let why = match &prepared {
                Ok(Err(Stop::Failed(e))) => e.clone(),
                _ => "nicht vorbereitet".to_string(),
            };
            for id in &pending {
                if !seen.contains(id) {
                    reasons.insert(id.clone(), why.clone());
                    next.push(id.clone());
                }
            }
            pending = next;
        }
        result.failed = pending
            .into_iter()
            .map(|id| {
                let why = reasons.remove(&id).unwrap_or_else(|| "unbekannter Fehler".into());
                (id, why)
            })
            .collect();
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn manifest_passthrough_and_zip() {
        assert_eq!(decompress_manifest(b"roh").unwrap(), b"roh");
        let mut buf = Vec::new();
        {
            use std::io::Write;
            let mut w = zip::ZipWriter::new(std::io::Cursor::new(&mut buf));
            let opt = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
            w.start_file("z", opt).unwrap();
            w.write_all(b"manifest-bytes").unwrap();
            w.finish().unwrap();
        }
        assert_eq!(decompress_manifest(&buf).unwrap(), b"manifest-bytes");
        assert!(decompress_manifest(b"PK kaputt").is_err());
    }

    #[test]
    fn prunes_only_what_the_manifest_does_not_know() {
        let tmp = tempfile::tempdir().unwrap();
        let d = tmp.path();
        fs::create_dir_all(d.join("sub")).unwrap();
        fs::create_dir_all(d.join("alt")).unwrap();
        fs::create_dir_all(d.join(STAGING_DIR).join("staging")).unwrap();
        fs::write(d.join("Neu.pak"), b"n").unwrap();
        fs::write(d.join("Alt.pak"), b"a").unwrap();
        fs::write(d.join("sub").join("x.txt"), b"x").unwrap();
        fs::write(d.join("alt").join("y.txt"), b"y").unwrap();
        fs::write(d.join(STAGING_DIR).join("staging").join("Neu.pak"), b"halb").unwrap();
        let keep: HashSet<PathBuf> = ["Neu.pak", "sub", "sub/x.txt"].iter().map(PathBuf::from).collect();
        assert_eq!(prune_extra_files(d, &keep), (2, 0));
        assert!(d.join("Neu.pak").is_file() && d.join("sub").join("x.txt").is_file());
        assert!(!d.join("Alt.pak").exists() && !d.join("alt").exists() && !d.join(STAGING_DIR).exists());
        assert_eq!(crate::core::mods::resolve_mod_file(d), Some(d.join("Neu.pak")));

        // Leeres Manifest: nichts löschen (nur den Staging-Ordner).
        fs::write(d.join("Alt.pak"), b"a").unwrap();
        assert_eq!(prune_extra_files(d, &HashSet::new()), (0, 0));
        assert!(d.join("Alt.pak").exists());
    }

    #[test]
    fn guarded_honours_timeout_and_cancel() {
        let cancel = AtomicBool::new(false);
        let tick = Duration::from_millis(20);
        let r = in_runtime(guarded(
            std::future::pending::<Result<(), String>>(),
            Duration::from_millis(100),
            tick,
            &cancel,
            "Test",
        ))
        .unwrap();
        assert!(matches!(r, Err(Stop::Failed(ref m)) if m.contains("keine Antwort")));

        cancel.store(true, Ordering::SeqCst);
        let started = Instant::now();
        let r = in_runtime(guarded(std::future::pending::<Result<(), String>>(), Duration::from_secs(60), tick, &cancel, "Test"))
            .unwrap();
        assert_eq!(r, Err(Stop::Cancelled));
        assert!(started.elapsed() < Duration::from_secs(5));

        let ok = in_runtime(guarded(async { Ok::<_, String>(5) }, Duration::from_secs(1), tick, &cancel, "Test")).unwrap();
        assert_eq!(ok, Ok(5));
    }

    // ---------- Live-Tests gegen Steam (anonym). Einzeln: cargo test -- --ignored live_ --nocapture ----------

    const SMALL: &str = "3790768223"; // teamspeak.pak, 0,5 MB
    const BIG: &str = "3721991191"; // Shanis-Stuff.pak, gut 1 GB
    const REF_DIR: &str = r"D:\Trebuchet SuL-Edition\data\mods\steamapps\workshop\content\440900";

    fn sha256(path: &Path) -> String {
        use sha2::Digest;
        let mut f = fs::File::open(path).unwrap();
        let mut h = sha2::Sha256::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = f.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        h.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    struct Live {
        result: BatchResult,
        elapsed: Duration,
        /// Zeit vom Setzen von cancel bis zur Rückkehr.
        cancel_to_return: Option<Duration>,
        fetched: Option<u64>,
    }

    /// Lädt eine Mod in einem eigenen Faden; hartes Zeitlimit, damit ein Hänger den Test scheitern lässt.
    fn run_live(root: &Path, id: &str, cancel_after_start: Option<Duration>, hard_limit: Duration) -> Live {
        let root = root.to_path_buf();
        let id = id.to_string();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let cancel = Arc::new(AtomicBool::new(false));
            let cancelled_at: Arc<std::sync::Mutex<Option<Instant>>> = Arc::default();
            let ids = vec![id.clone()];
            let sizes = HashMap::new();
            let req = Request { mods_root: &root, ids: &ids, sizes: &sizes, cancel: &cancel };
            let started = Instant::now();
            let mut fetched = None;
            let result = crate::core::download::run(&Steamroom::default(), &req, &mut |e| match e {
                DlEvent::Started(_) => {
                    if let Some(after) = cancel_after_start {
                        let (c, at) = (cancel.clone(), cancelled_at.clone());
                        std::thread::spawn(move || {
                            std::thread::sleep(after);
                            *at.lock().unwrap() = Some(Instant::now());
                            c.store(true, Ordering::SeqCst);
                        });
                    }
                }
                DlEvent::Finished { fetched: f, .. } => fetched = Some(*f),
                _ => {}
            });
            let cancel_to_return = cancelled_at.lock().unwrap().map(|t| t.elapsed());
            let _ = tx.send(Live { result, elapsed: started.elapsed(), cancel_to_return, fetched });
        });
        rx.recv_timeout(hard_limit).expect("Download kehrt nicht zurück (hängt)")
    }

    /// Misst die Vorbereitung für viele Mods ohne Download: wann die erste Mod bereit ist und wann alle.
    /// Aufruf: LIVE_MODLIST=<modlist.txt> cargo test --lib live_e_prepare_many -- --ignored --nocapture
    #[test]
    #[ignore = "braucht Internet und eine Modliste"]
    fn live_e_prepare_many() {
        let list = std::fs::read_to_string(std::env::var("LIVE_MODLIST").expect("LIVE_MODLIST fehlt")).unwrap();
        let ids: Vec<String> = list
            .lines()
            .filter_map(|l| l.replace('\\', "/").split('/').rev().nth(1).map(str::to_string))
            .filter(|id| id.parse::<u64>().is_ok())
            .collect();
        let (tx, rx) = std::sync::mpsc::sync_channel(PREP_QUEUE);
        let cancel = AtomicBool::new(false);
        let count = AtomicUsize::new(0);
        let count = &count;
        let started = Instant::now();
        let (mut first, mut mods, mut failed) = (None, 0, 0);
        std::thread::scope(|s| {
            let (ids, cancel) = (&ids, &cancel);
                        let h = s.spawn(move || in_runtime(prepare(ids, &Limits::default(), cancel, &tx, count, Path::new("nicht-vorhanden"))));
            for m in rx.iter() {
                match m {
                    Prep::Ready { .. } => println!("angemeldet nach {:.1} s", started.elapsed().as_secs_f64()),
                    Prep::Mod(_) => {
                        first.get_or_insert(started.elapsed());
                        mods += 1;
                        if mods == ids.len() - failed {
                            break;
                        }
                    }
                    Prep::Failed(id, why) => {
                        failed += 1;
                        println!("fehlgeschlagen {id}: {why}");
                    }
                }
            }
            drop(rx);
            h.join().unwrap().unwrap().unwrap();
        });
        println!(
            "{} Mods: erste bereit nach {:.1} s, alle nach {:.1} s, {failed} fehlgeschlagen",
            ids.len(),
            first.unwrap().as_secs_f64(),
            started.elapsed().as_secs_f64()
        );
        assert_eq!(mods + failed, ids.len());
    }

    fn check_against_reference(content: &Path, id: &str, file: &str) {
        let got = content.join(id).join(file);
        assert!(got.is_file(), "{} fehlt", got.display());
        let reference = Path::new(REF_DIR).join(id).join(file);
        if reference.is_file() {
            assert_eq!(sha256(&got), sha256(&reference), "SHA-256 weicht von der steamcmd-Fassung ab");
            eprintln!("SHA-256 gleich: {}", sha256(&got));
        } else {
            let d = crate::core::workshop::fetch_details(&[id.to_string()]).unwrap();
            assert_eq!(fs::metadata(&got).unwrap().len(), d[id].file_size, "Größe laut Steam-Web-API");
            eprintln!("Vergleichsdatei fehlt, Größe stimmt mit der Steam-Web-API überein");
        }
    }

    #[test]
    #[ignore]
    fn live_a_small_mod_and_b_update_path() {
        let tmp = tempfile::tempdir().unwrap();
        let content = mods::content_dir(tmp.path());
        let first = run_live(tmp.path(), SMALL, None, Duration::from_secs(120));
        assert!(first.result.aborted.is_none() && first.result.failed.is_empty(), "{:?}", first.result);
        assert_eq!(first.result.succeeded.len(), 1);
        assert!(first.result.succeeded[0].1 != 0, "Manifest-ID gemerkt");
        assert!(!mods::is_incomplete(&content, SMALL));
        eprintln!("a) {:.1} s, {:?} Bytes übers Netz", first.elapsed.as_secs_f64(), first.fetched);
        check_against_reference(&content, SMALL, "teamspeak.pak");
        let hash = sha256(&content.join(SMALL).join("teamspeak.pak"));

        // b) Gleich noch einmal: nichts mehr übers Netz, Datei unverändert.
        let second = run_live(tmp.path(), SMALL, None, Duration::from_secs(120));
        assert!(second.result.aborted.is_none() && second.result.failed.is_empty(), "{:?}", second.result);
        eprintln!("b) {:.1} s, {:?} Bytes übers Netz", second.elapsed.as_secs_f64(), second.fetched);
        assert_eq!(second.fetched, Some(0), "Update-Pfad lädt nichts neu");
        assert_eq!(sha256(&content.join(SMALL).join("teamspeak.pak")), hash);
        assert!(!content.join(SMALL).join(STAGING_DIR).exists());

        // Zwischenspeicher: genau ein Manifest dieser Mod, das der installierten Fassung.
        let cache = tmp.path().join(MANIFEST_DIR);
        let mid = first.result.succeeded[0].1;
        assert_eq!(cached_manifest_ids(&cache, SMALL), vec![mid]);

        // c) Update simulieren: das gespeicherte Manifest gilt als „alte Fassung“. Das neue kommt wieder vom CDN,
        //    das alte wird beim Download genutzt und danach verworfen.
        std::fs::rename(manifest_file(&cache, SMALL, mid), manifest_file(&cache, SMALL, 1)).unwrap();
        let third = run_live(tmp.path(), SMALL, None, Duration::from_secs(120));
        assert!(third.result.aborted.is_none() && third.result.failed.is_empty(), "{:?}", third.result);
        eprintln!("c) {:.1} s, {:?} Bytes übers Netz", third.elapsed.as_secs_f64(), third.fetched);
        assert_eq!(third.fetched, Some(0));
        assert_eq!(cached_manifest_ids(&cache, SMALL), vec![mid], "alte Fassung verworfen, neue gespeichert");
        assert_eq!(sha256(&content.join(SMALL).join("teamspeak.pak")), hash);
    }

    #[test]
    #[ignore]
    fn live_c_cancel_big_mod() {
        let tmp = tempfile::tempdir().unwrap();
        let content = mods::content_dir(tmp.path());
        let live = run_live(tmp.path(), BIG, Some(Duration::from_secs(2)), Duration::from_secs(120));
        assert_eq!(live.result.aborted.as_deref(), Some(CANCELLED), "{:?}", live.result);
        let back = live.cancel_to_return.expect("abgebrochen");
        eprintln!("c) Rückkehr {:.2} s nach Abbrechen (gesamt {:.1} s)", back.as_secs_f64(), live.elapsed.as_secs_f64());
        assert!(back < Duration::from_secs(10));
        assert!(mods::is_incomplete(&content, BIG));
        let state = crate::core::state::State::default();
        assert!(mods::needs_update(BIG, None, &state, &content), "muss neu geladen werden");
        assert!(mods::usable_mod_file(&content, BIG).is_none(), "kommt nicht in die modlist.txt");
    }

    #[test]
    #[ignore]
    fn live_d_big_mod_complete() {
        let tmp = tempfile::tempdir().unwrap();
        let content = mods::content_dir(tmp.path());
        let live = run_live(tmp.path(), BIG, None, Duration::from_secs(900));
        assert!(live.result.aborted.is_none() && live.result.failed.is_empty(), "{:?}", live.result);
        let size = fs::metadata(content.join(BIG).join("Shanis-Stuff.pak")).unwrap().len();
        let secs = live.elapsed.as_secs_f64();
        eprintln!(
            "d) {:.1} MB in {secs:.1} s = {:.1} MB/s ({:?} Bytes übers Netz)",
            size as f64 / 1_048_576.0,
            size as f64 / 1_048_576.0 / secs,
            live.fetched
        );
        check_against_reference(&content, BIG, "Shanis-Stuff.pak");
    }

    #[test]
    fn runtime_does_not_wait_for_leftover_tasks() {
        let started = Instant::now();
        in_runtime(async {
            tokio::spawn(async { std::future::pending::<()>().await });
        })
        .unwrap();
        assert!(started.elapsed() < Duration::from_secs(5));
    }
}
