//! The preview pictures of workshop mods (`PublishedMod.preview_url`), loaded in the background and kept on disk, so
//! that a mod list shows them at once the next time and Steam is asked only for pictures not seen before.
//!
//! The cache is `%LOCALAPPDATA%\totchinuko\trebuchet\mod-previews` (`~/.cache/…` elsewhere): one small PNG per
//! picture, already cut to the size of the row (a few KB instead of the preview of the workshop, often a megabyte or
//! two), named after its address (Steam gives a new address when an author changes the picture). Pictures not used
//! for 120 days are removed after the cache is first used. Until a picture is there, the row shows its initial.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, SystemTime};

/// Side of the stored picture and texture in pixels: the row shows 42 points, so this stays sharp up to about 150 %
/// display scaling (16 KB per picture in memory).
const SIZE: u32 = 64;
/// Keep each slot until the full-size buffers have been dropped.
const LOADS: usize = 4;
/// A preview larger than this is not loaded.
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_PIXELS: u64 = 4 * 1024 * 1024;
const TEXTURE_BUDGET: usize = 4 * 1024 * 1024;
const MAX_TEXTURES: usize = TEXTURE_BUDGET / (SIZE as usize * SIZE as usize * 4);
const TIMEOUT: Duration = Duration::from_secs(20);
/// Age since the file was written.
const KEEP: Duration = Duration::from_secs(120 * 24 * 3600);

enum Slot {
    Loading(u64),
    Ready(egui::TextureHandle, u64),
    Failed,
}

#[derive(Default)]
struct Cache {
    slots: HashMap<String, Slot>,
    ready: usize,
    pass: u64,
}

impl Cache {
    fn trim(&mut self, limit: usize) {
        while self.ready > limit {
            // Protect this pass and the previous one while the UI is still visiting visible rows.
            let oldest = self
                .slots
                .iter()
                .filter_map(|(url, slot)| match slot {
                    Slot::Ready(_, used) if self.pass.saturating_sub(*used) > 1 => Some((url, used)),
                    _ => None,
                })
                .min_by_key(|(_, used)| **used);
            let Some((url, _)) = oldest else { break };
            self.slots.remove(&url.clone());
            self.ready -= 1;
        }
    }
}

/// The pictures of this session and the loader.
#[derive(Clone)]
pub struct Thumbs {
    cache: Arc<Mutex<Cache>>,
    dir: Option<PathBuf>,
    client: Arc<OnceLock<Option<reqwest::Client>>>,
    cleanup: Arc<std::sync::Once>,
    rt: tokio::runtime::Handle,
    permits: Arc<tokio::sync::Semaphore>,
    /// Reading and decoding on blocking threads.
    decodes: Arc<tokio::sync::Semaphore>,
}

impl Thumbs {
    /// The loader with the cache folder of this PC; `None` keeps nothing on disk (sample data).
    pub fn new(rt: tokio::runtime::Handle, dir: Option<PathBuf>) -> Self {
        let cpus = std::thread::available_parallelism().map_or(1, usize::from);
        Self {
            cache: Arc::default(),
            dir,
            client: Arc::default(),
            cleanup: Arc::new(std::sync::Once::new()),
            rt,
            permits: Arc::new(tokio::sync::Semaphore::new(LOADS)),
            decodes: Arc::new(tokio::sync::Semaphore::new(decoders(cpus))),
        }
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
        let pass = ctx.cumulative_pass_nr();
        let mut cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        if pass != cache.pass {
            cache.pass = pass;
            cache.trim(MAX_TEXTURES);
        }
        match cache.slots.get_mut(url) {
            Some(Slot::Ready(texture, used)) => {
                *used = pass;
                return Some(texture.clone());
            }
            Some(Slot::Loading(used)) => {
                *used = pass;
                return None;
            }
            Some(Slot::Failed) => return None,
            None => {}
        }
        // A completion triggers a repaint. Retry only rows still on screen instead of queuing stale jobs.
        let permit = self.permits.clone().try_acquire_owned().ok()?;
        cache.slots.insert(url.to_string(), Slot::Loading(pass));
        drop(cache);
        let (this, url, ctx) = (self.clone(), url.to_string(), ctx.clone());
        self.rt.spawn(async move {
            let loaded = this.load(&ctx, &url).await;
            let mut cache = this.cache.lock().unwrap_or_else(PoisonError::into_inner);
            let Some(Slot::Loading(used)) = cache.slots.get(&url) else { return };
            let used = *used;
            let slot = match loaded {
                Ok(texture) => {
                    cache.ready += 1;
                    Slot::Ready(texture, used)
                }
                Err(e) => {
                    tracing::debug!("mod preview {url} not loaded: {e}");
                    Slot::Failed
                }
            };
            cache.slots.insert(url, slot);
            cache.trim(MAX_TEXTURES);
            drop(cache);
            drop(permit);
            ctx.request_repaint();
        });
        None
    }

    async fn load(&self, ctx: &egui::Context, url: &str) -> Result<egui::TextureHandle, String> {
        self.cleanup.call_once(|| {
            if let Some(dir) = self.dir.clone() {
                self.rt.spawn(async move {
                    tokio::time::sleep(Duration::from_secs(30)).await;
                    let _ = tokio::task::spawn_blocking(move || prune(&dir, KEEP)).await;
                });
            }
        });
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
        let client = self
            .client
            .get_or_init(|| reqwest::Client::builder().timeout(TIMEOUT).build().ok())
            .as_ref()
            .ok_or("no HTTP client")?;
        let mut response =
            client.get(url).send().await.map_err(|e| e.to_string())?.error_for_status().map_err(|e| e.to_string())?;
        let length = response.content_length().unwrap_or(0);
        if length > MAX_BYTES as u64 {
            return Err("picture too large".into());
        }
        let mut bytes = Vec::with_capacity(length as usize);
        while let Some(chunk) = response.chunk().await.map_err(|e| e.to_string())? {
            if chunk.len() > MAX_BYTES - bytes.len() {
                return Err("picture too large".into());
            }
            if bytes.len() + chunk.len() > bytes.capacity() && bytes.capacity() > MAX_BYTES / 2 {
                bytes.reserve_exact(MAX_BYTES - bytes.len());
            }
            bytes.extend_from_slice(&chunk);
        }
        Ok(bytes)
    }
}

fn decoders(cpus: usize) -> usize {
    (cpus / 2).clamp(1, 2)
}

fn read_picture(path: &Path) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len > MAX_BYTES as u64 {
        return None;
    }
    let mut bytes = Vec::with_capacity(len as usize);
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut bytes).ok()?;
    (bytes.len() <= MAX_BYTES).then_some(bytes)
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
    if let Some(bytes) = read_picture(&small) {
        match decode(&bytes) {
            Ok(image) => return Some(image),
            Err(e) => tracing::debug!("cached mod preview {} unreadable: {e}", small.display()),
        }
    }
    let full = full_cache_file(dir, url);
    let image = decode(&read_picture(&full)?).ok();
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
    use image::{GenericImageView, ImageDecoder};
    let mut reader =
        image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format().map_err(|e| e.to_string())?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder().map_err(|e| e.to_string())?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err("invalid picture dimensions".into());
    }
    let image = image::DynamicImage::from_decoder(decoder).map_err(|e| e.to_string())?;
    let square = if image.width() == SIZE && image.height() == SIZE {
        image.into_rgba8()
    } else {
        // Crop a view first: scaling a very thin image to fill can create a huge intermediate.
        let side = w.min(h);
        let center = image.view((w - side) / 2, (h - side) / 2, side, side);
        image::imageops::resize(&*center, SIZE, SIZE, image::imageops::FilterType::Triangle)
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
    fn work_is_bounded_even_when_the_runtime_is_busy() {
        assert_eq!([1, 2, 3, 4, 32].map(decoders), [1, 1, 1, 2, 2]);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let thumbs = Thumbs::new(rt.handle().clone(), None);
        let ctx = egui::Context::default();
        for i in 0..1000 {
            thumbs.get(&ctx, &format!("http://example.invalid/{i}"));
        }
        assert_eq!(thumbs.cache.lock().unwrap().slots.len(), LOADS);
        assert_eq!(thumbs.permits.available_permits(), 0);
        assert!(thumbs.client.get().is_none());
    }

    #[test]
    fn texture_budget_evicts_oldest_and_keeps_visible_and_loading() {
        let ctx = egui::Context::default();
        let image = decode(&png(4, 4)).unwrap();
        let texture = ctx.load_texture("test", image, egui::TextureOptions::LINEAR);
        let mut cache = Cache { pass: 10, ready: 4, ..Default::default() };
        for (name, pass) in [("current", 10), ("last", 9), ("recent", 6), ("old", 2)] {
            cache.slots.insert(name.into(), Slot::Ready(texture.clone(), pass));
        }
        cache.slots.insert("loading".into(), Slot::Loading(1));
        cache.trim(3);
        assert!(!cache.slots.contains_key("old"));
        assert!(cache.slots.contains_key("recent"));
        cache.trim(1);
        assert_eq!(cache.ready, 2);
        assert!(["current", "last", "loading"].iter().all(|key| cache.slots.contains_key(*key)));
        cache.pass += 1;
        cache.trim(1);
        assert!(cache.slots.contains_key("current"));
        assert_eq!(cache.ready, 1);
    }

    #[test]
    fn reject_oversized_cache_files_and_pixels_before_decoding() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("large.img");
        std::fs::File::create(&file).unwrap().set_len(MAX_BYTES as u64 + 1).unwrap();
        assert!(read_picture(&file).is_none());
        // A single pixel on a 4096 x 4096 logical canvas.
        let mut gif = std::io::Cursor::new(Vec::new());
        image::RgbaImage::new(1, 1).write_to(&mut gif, image::ImageFormat::Gif).unwrap();
        gif.get_mut()[6..10].copy_from_slice(&[0, 16, 0, 16]);
        assert_eq!(decode(gif.get_ref()).unwrap_err(), "invalid picture dimensions");
    }

    #[test]
    fn a_response_without_content_length_is_bounded_while_reading() {
        use std::io::Write;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0u8; 1024]);
            stream.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n").unwrap();
            std::io::copy(&mut std::io::repeat(0).take(MAX_BYTES as u64 + 1), &mut stream).unwrap();
        });
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let thumbs = Thumbs::new(rt.handle().clone(), None);
        thumbs.client.set(reqwest::Client::builder().no_proxy().timeout(TIMEOUT).build().ok()).unwrap();
        assert_eq!(rt.block_on(thumbs.download(&format!("http://{address}/"))).unwrap_err(), "picture too large");
        server.join().unwrap();
    }

    #[test]
    fn pictures_become_squares() {
        let image = decode(&png(300, 150)).unwrap();
        assert_eq!(image.resolution(), [SIZE as usize, SIZE as usize]);
        assert_eq!(decode(&png(1, 8192)).unwrap().resolution(), image.resolution());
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
        assert!(!thumbs.cleanup.is_completed());
        let ctx = egui::Context::default();
        let texture = rt.block_on(thumbs.load(&ctx, url)).unwrap();
        assert!(thumbs.cleanup.is_completed());
        assert!(thumbs.client.get().is_none());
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
        let thumbs = Thumbs::new(rt.handle().clone(), Some(dir.path().to_path_buf()));
        thumbs.client.set(reqwest::Client::builder().no_proxy().timeout(TIMEOUT).build().ok()).unwrap();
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
