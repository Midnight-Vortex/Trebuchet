//! The preview pictures of workshop mods (`PublishedMod.preview_url`), loaded in the background and kept on disk, so
//! that a mod list shows them at once the next time and Steam is asked only for pictures not seen before.
//!
//! The cache is `%LOCALAPPDATA%\totchinuko\trebuchet\mod-previews` (`~/.cache/…` elsewhere): one small PNG per
//! picture, already cut to the size of the row (a few KB instead of the preview of the workshop, often a megabyte or
//! two), named after its address (Steam gives a new address when an author changes the picture). Pictures not used
//! for 120 days are removed at the start. Until a picture is there, the row shows the coloured initial as before.
//!
//! Reading and decoding run one per core, 4 to 8 at a time ([`decoders`]): a long mod list opened at once decoded
//! every preview in full size at the same time (and on as many threads).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, SystemTime};

/// Side of the stored picture and texture in pixels: the row shows 42 points, so this stays sharp up to about 150 %
/// display scaling (16 KB per picture in memory).
const SIZE: u32 = 64;
/// Pictures downloaded at the same time.
const DOWNLOADS: usize = 6;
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
    /// Reading and decoding (on blocking threads), [`decoders`] at a time.
    decodes: Arc<tokio::sync::Semaphore>,
}

impl Thumbs {
    /// The loader with the cache folder of this PC; `None` keeps nothing on disk (sample data).
    pub fn new(rt: tokio::runtime::Handle, dir: Option<PathBuf>) -> Self {
        let client = reqwest::Client::builder().timeout(TIMEOUT).build().ok();
        let thumbs = Self {
            slots: Arc::default(),
            dir,
            client,
            rt,
            permits: Arc::new(tokio::sync::Semaphore::new(DOWNLOADS)),
            decodes: Arc::new(tokio::sync::Semaphore::new(decoders())),
        };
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
        let dir = self.dir.clone();
        let key = url.to_string();
        // From the cache: the small picture, else a full preview of an older version (made small and kept so).
        let cached = self.blocking(move || dir.and_then(|dir| from_cache(&dir, &key))).await?;
        let image = match cached {
            Some(image) => image,
            None => {
                let bytes = self.download(url).await?;
                let dir = self.dir.clone();
                let key = url.to_string();
                self.blocking(move || {
                    let image = decode(&bytes)?;
                    if let Some(dir) = dir {
                        store(&cache_file(&dir, &key), &image);
                    }
                    Ok::<_, String>(image)
                })
                .await??
            }
        };
        Ok(ctx.load_texture(format!("mod-preview-{:016x}", fnv1a(url)), image, egui::TextureOptions::LINEAR))
    }

    /// Runs `work` on a blocking thread, [`decoders`] at a time.
    async fn blocking<T: Send + 'static>(&self, work: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
        let _permit = self.decodes.acquire().await.map_err(|e| e.to_string())?;
        tokio::task::spawn_blocking(work).await.map_err(|e| e.to_string())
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

/// Pictures read and decoded at the same time: one per core, at least 4 and at most 8 (a whole workshop preview takes
/// 10 to 15 MB while it is decoded; from the cache of small pictures it is a few KB).
fn decoders() -> usize {
    std::thread::available_parallelism().map_or(4, usize::from).clamp(4, 8)
}

/// The cache file of a picture address: the picture cut to [`SIZE`], as PNG.
fn cache_file(dir: &Path, url: &str) -> PathBuf {
    dir.join(format!("{:016x}.png", fnv1a(url)))
}

/// Where versions before 0.10.1 kept the whole preview as it came from Steam.
fn full_cache_file(dir: &Path, url: &str) -> PathBuf {
    dir.join(format!("{:016x}.img", fnv1a(url)))
}

/// The picture of `url` from the cache. A whole preview of an older version is made small, kept so and removed.
fn from_cache(dir: &Path, url: &str) -> Option<egui::ColorImage> {
    let small = cache_file(dir, url);
    if let Ok(bytes) = std::fs::read(&small) {
        match decode(&bytes) {
            Ok(image) => return Some(image),
            Err(e) => tracing::debug!("cached mod preview {} unreadable: {e}", small.display()),
        }
    }
    let full = full_cache_file(dir, url);
    let image = decode(&std::fs::read(&full).ok()?).ok();
    if let Some(image) = &image {
        store(&small, image);
    }
    let _ = std::fs::remove_file(&full);
    image
}

/// Writes a picture into the cache as PNG (through a temporary file, so a broken write never leaves half a picture).
fn store(file: &Path, image: &egui::ColorImage) {
    let result = file.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| {
        let [w, h] = image.resolution();
        let rgba: Vec<u8> = image.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
        let mut png = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_raw(w as u32, h as u32, rgba)
            .ok_or_else(|| std::io::Error::other("picture of an unexpected size"))?
            .write_to(&mut png, image::ImageFormat::Png)
            .map_err(std::io::Error::other)?;
        let temp = file.with_extension("tmp");
        std::fs::write(&temp, png.into_inner())?;
        std::fs::rename(&temp, file)
    });
    if let Err(e) = result {
        tracing::debug!("mod preview not cached in {}: {e}", file.display());
    }
}

/// A picture (JPEG, PNG, GIF or WebP) cut to a square of [`SIZE`] pixels (one of that size as it is).
fn decode(bytes: &[u8]) -> Result<egui::ColorImage, String> {
    let image = image::load_from_memory(bytes).map_err(|e| e.to_string())?;
    let square = if image.width() == SIZE && image.height() == SIZE {
        image.into_rgba8()
    } else {
        image.resize_to_fill(SIZE, SIZE, image::imageops::FilterType::Triangle).into_rgba8()
    };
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
        assert_eq!(image.resolution(), [SIZE as usize, SIZE as usize]);
        assert!(decode(b"not a picture").is_err());
    }

    #[test]
    fn the_cache_is_named_after_the_address_and_pruned() {
        let dir = tempfile::tempdir().unwrap();
        let a = cache_file(dir.path(), "https://images.steamusercontent.com/ugc/1/A/");
        assert_eq!(a, cache_file(dir.path(), "https://images.steamusercontent.com/ugc/1/A/"));
        assert_ne!(a, cache_file(dir.path(), "https://images.steamusercontent.com/ugc/1/B/"));
        store(&a, &decode(&png(4, 4)).unwrap());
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
        store(&cache_file(dir.path(), url), &decode(&png(20, 20)).unwrap());
        let thumbs = Thumbs::new(rt.handle().clone(), Some(dir.path().to_path_buf()));
        let ctx = egui::Context::default();
        let texture = rt.block_on(thumbs.load(&ctx, url)).unwrap();
        assert_eq!(texture.resolution(), [SIZE as usize, SIZE as usize]);
    }

    // Older versions kept the whole preview: it is made small, kept so and the large file goes.
    #[test]
    fn a_full_preview_of_an_older_version_is_made_small() {
        let dir = tempfile::tempdir().unwrap();
        let url = "https://images.steamusercontent.com/ugc/2/C/";
        let full = full_cache_file(dir.path(), url);
        std::fs::write(&full, png(640, 360)).unwrap();
        let image = from_cache(dir.path(), url).expect("the old preview");
        assert_eq!(image.resolution(), [SIZE as usize, SIZE as usize]);
        assert!(!full.exists(), "the large file is gone");
        let small = std::fs::read(cache_file(dir.path(), url)).unwrap();
        assert!(small.len() < 40_000, "{} bytes", small.len());
        assert_eq!(from_cache(dir.path(), url).unwrap().pixels(), image.pixels(), "read back as it was");
    }

    #[test]
    fn a_new_picture_is_downloaded_once_and_cached() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let served = png(64, 32);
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
        assert_eq!(texture.resolution(), [SIZE as usize, SIZE as usize]);
        server.join().unwrap();
        let kept = from_cache(dir.path(), &url).expect("kept for the next start");
        assert_eq!(kept.resolution(), [SIZE as usize, SIZE as usize]);
        // The server is gone: the second load comes from the cache.
        assert!(rt.block_on(thumbs.load(&ctx, &url)).is_ok());
    }
}
