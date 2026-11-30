//! The preview pictures of workshop mods (`PublishedMod.preview_url`), loaded in the background and kept on disk, so
//! that a mod list shows them at once the next time and Steam is asked only for pictures not seen before.
//!
//! The cache is `%LOCALAPPDATA%\totchinuko\trebuchet\mod-previews` (`~/.cache/…` elsewhere): one file per picture,
//! named after its address (Steam gives a new address when an author changes the picture). Pictures not used for
//! 120 days are removed at the start. Until a picture is there, the row shows the coloured initial as before.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

/// Side of the stored texture in pixels (twice the size of the row picture, for high DPI screens).
const SIZE: u32 = 96;
/// Downloads at the same time.
const PARALLEL: usize = 4;
/// A preview larger than this is not loaded.
const MAX_BYTES: usize = 8 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(20);
/// Cached pictures unused for this long are removed at the start.
const KEEP: Duration = Duration::from_secs(120 * 24 * 3600);

#[derive(Clone)]
enum Slot {
    Loading,
    Ready(egui::TextureHandle),
    Failed,
}

/// The pictures of this session and the loader.
#[derive(Clone)]
pub struct Thumbs {
    slots: Arc<Mutex<HashMap<String, Slot>>>,
    dir: Option<PathBuf>,
    client: Option<reqwest::Client>,
    rt: tokio::runtime::Handle,
    permits: Arc<tokio::sync::Semaphore>,
}

impl Thumbs {
    /// The loader with the cache folder of this PC; `None` keeps nothing on disk (sample data).
    pub fn new(rt: tokio::runtime::Handle, dir: Option<PathBuf>) -> Self {
        let client = reqwest::Client::builder().timeout(TIMEOUT).build().ok();
        let thumbs =
            Self { slots: Arc::default(), dir, client, rt, permits: Arc::new(tokio::sync::Semaphore::new(PARALLEL)) };
        if let Some(dir) = thumbs.dir.clone() {
            thumbs.rt.spawn_blocking(move || prune(&dir, KEEP));
        }
        thumbs
    }

    /// The folder of the cache on this PC.
    pub fn default_dir() -> Option<PathBuf> {
        directories::BaseDirs::new().map(|b| b.cache_dir().join("totchinuko").join("trebuchet").join("mod-previews"))
    }

    /// The picture of `url` when it is there; otherwise it starts loading it (from the cache, else from the web) and
    /// asks for a repaint once it arrived.
    pub fn get(&self, ctx: &egui::Context, url: &str) -> Option<egui::TextureHandle> {
        if url.trim().is_empty() {
            return None;
        }
        let mut slots = self.slots.lock().unwrap_or_else(PoisonError::into_inner);
        match slots.get(url) {
            Some(Slot::Ready(texture)) => return Some(texture.clone()),
            Some(Slot::Loading | Slot::Failed) => return None,
            None => {}
        }
        slots.insert(url.to_string(), Slot::Loading);
        drop(slots);
        let (this, url, ctx) = (self.clone(), url.to_string(), ctx.clone());
        self.rt.spawn(async move {
            let slot = match this.load(&ctx, &url).await {
                Ok(texture) => Slot::Ready(texture),
                Err(e) => {
                    tracing::debug!("mod preview {url} not loaded: {e}");
                    Slot::Failed
                }
            };
            this.slots.lock().unwrap_or_else(PoisonError::into_inner).insert(url, slot);
            ctx.request_repaint();
        });
        None
    }

    async fn load(&self, ctx: &egui::Context, url: &str) -> Result<egui::TextureHandle, String> {
        let file = self.dir.as_deref().map(|dir| cache_file(dir, url));
        let cached = match &file {
            Some(file) => {
                let file = file.clone();
                tokio::task::spawn_blocking(move || std::fs::read(file).ok()).await.ok().flatten()
            }
            None => None,
        };
        let bytes = match cached {
            Some(bytes) => bytes,
            None => {
                let bytes = self.download(url).await?;
                if let Some(file) = file {
                    let data = bytes.clone();
                    tokio::task::spawn_blocking(move || store(&file, &data)).await.ok();
                }
                bytes
            }
        };
        let image = tokio::task::spawn_blocking(move || decode(&bytes)).await.map_err(|e| e.to_string())??;
        Ok(ctx.load_texture(format!("mod-preview-{:016x}", fnv1a(url)), image, egui::TextureOptions::LINEAR))
    }

    async fn download(&self, url: &str) -> Result<Vec<u8>, String> {
        let client = self.client.as_ref().ok_or("no HTTP client")?;
        let _permit = self.permits.acquire().await.map_err(|e| e.to_string())?;
        let response =
            client.get(url).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?;
        if response.content_length().is_some_and(|len| len as usize > MAX_BYTES) {
            return Err("picture too large".into());
        }
        let bytes = response.bytes().await.map_err(|e| e.to_string())?;
        if bytes.len() > MAX_BYTES {
            return Err("picture too large".into());
        }
        Ok(bytes.to_vec())
    }
}

/// The cache file of a picture address.
fn cache_file(dir: &Path, url: &str) -> PathBuf {
    dir.join(format!("{:016x}.img", fnv1a(url)))
}

/// Writes a picture into the cache (through a temporary file, so a broken write never leaves half a picture).
fn store(file: &Path, data: &[u8]) {
    let result = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
        let temp = file.with_extension("tmp");
        std::fs::write(&temp, data)?;
        std::fs::rename(&temp, file)
    });
    if let Err(e) = result {
        tracing::debug!("mod preview not cached in {}: {e}", file.display());
    }
}

/// A picture (JPEG, PNG, GIF or WebP) cut to a square of [`SIZE`] pixels.
fn decode(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    let image = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let square = image.resize_to_fill(SIZE, SIZE, image::imageops::FilterType::Triangle).into_rgba8();
    let (w, h) = square.dimensions();
    Ok(egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], square.as_raw()))
}

/// Removes cached pictures whose file was not written for `keep` (the cache is written once per picture, so this
/// is the time since it was loaded from Steam).
fn prune(dir: &Path, keep: Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| now.duration_since(t).ok())
            .is_some_and(|age| age > keep);
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// FNV-1a: a stable name for an address (the same in every version, unlike the standard hasher).
fn fnv1a(text: &str) -> u64 {
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png(w: u32, h: u32) -> Vec<u8> {
        let image = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 40, 30, 255]));
        let mut out = std::io::Cursor::new(Vec::new());
        image.write_to(&mut out, image::ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn pictures_become_squares() {
        let image = decode(&png(300, 150)).unwrap();
        assert_eq!(image.size, [SIZE as usize, SIZE as usize]);
        assert!(decode(b"not a picture").is_err());
    }

    #[test]
    fn the_cache_is_named_after_the_address_and_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let a = cache_file(dir.path(), "https://images.steamusercontent.com/ugc/1/A/");
        assert_eq!(a, cache_file(dir.path(), "https://images.steamusercontent.com/ugc/1/A/"));
        assert_ne!(a, cache_file(dir.path(), "https://images.steamusercontent.com/ugc/1/B/"));
        store(&a, &png(4, 4));
        assert!(a.is_file());
        prune(dir.path(), Duration::from_secs(3600));
        assert!(a.is_file(), "a fresh picture stays");
        prune(dir.path(), Duration::ZERO);
        assert!(!a.is_file(), "an old picture goes");
    }

    #[test]
    fn a_cached_picture_loads_without_the_web() {
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let url = "https://example.invalid/preview.png";
        store(&cache_file(dir.path(), url), &png(20, 20));
        let thumbs = Thumbs::new(rt.handle().clone(), Some(dir.path().to_path_buf()));
        let ctx = egui::Context::default();
        let texture = rt.block_on(thumbs.load(&ctx, url)).unwrap();
        assert_eq!(texture.size(), [SIZE as usize, SIZE as usize]);
    }

    #[test]
    fn a_new_picture_is_downloaded_once_and_cached() {
        use std::io::{Read, Write};
        let body = png(64, 32);
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = body.clone();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let head = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: image/png\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                served.len()
            );
            stream.write_all(head.as_bytes()).unwrap();
            stream.write_all(&served).unwrap();
        });
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let mut thumbs = Thumbs::new(rt.handle().clone(), Some(dir.path().to_path_buf()));
        thumbs.client = reqwest::Client::builder().no_proxy().timeout(TIMEOUT).build().ok();
        let url = format!("http://127.0.0.1:{port}/preview.png");
        let ctx = egui::Context::default();
        let texture = rt.block_on(thumbs.load(&ctx, &url)).unwrap();
        assert_eq!(texture.size(), [SIZE as usize, SIZE as usize]);
        server.join().unwrap();
        assert_eq!(std::fs::read(cache_file(dir.path(), &url)).unwrap(), body, "kept for the next start");
        // The server is gone: the second load comes from the cache.
        assert!(rt.block_on(thumbs.load(&ctx, &url)).is_ok());
    }
}
