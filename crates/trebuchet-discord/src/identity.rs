//! The bot account itself (port of `BotAccountIdentity.cs`): with `BotTakesCommunityIdentity` the bot account takes the
//! name (2 to 32 characters) and the picture of the community log. Only what differs is changed, checked at most every 10
//! minutes, a refused change is not tried again for an hour (Discord allows two name changes an hour), and the hash of the
//! picture is remembered in `.identity`. The picture is fetched from this computer with care ([`HttpBotAvatarSource`]):
//! https on port 443 only, no redirects, no proxy, public addresses only (a name is checked at the connection, an address
//! in the link before), at most 4 MB, and the magic bytes of PNG, JPEG, GIF or WebP.

use crate::discord_log::describe_error;
use crate::interaction::BotError;
use crate::policy::BotPolicy;
use crate::util::{Clock, UtcTime};
use async_trait::async_trait;
use chrono::TimeDelta;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio_util::sync::CancellationToken;

const RETRY_AFTER_FAILURE: TimeDelta = TimeDelta::hours(1);
const RECHECK_AFTER: TimeDelta = TimeDelta::minutes(10);

/// A picture ready to be set (port of `BotAvatarImage`): the bytes and what they are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotAvatarImage {
    /// The bytes.
    pub bytes: Vec<u8>,
    /// `image/png`, `image/jpeg`, `image/gif` or `image/webp`.
    pub content_type: &'static str,
}

/// Why an identity call ended (port of `BotAccountException` plus cancellation). The text is safe for a log.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BotAccountError {
    /// It could not be done.
    #[error("{0}")]
    Failed(String),
    /// The call was cancelled (the connection ended).
    #[error("cancelled")]
    Cancelled,
}

/// The bot account (port of `IBotAccountClient`): one name and one picture for everything it writes.
#[async_trait]
pub trait BotAccountClient: Send + Sync {
    /// The ID of the bot account, 0 while not connected.
    fn user_id(&self) -> u64;
    /// The name of the bot account now, `None` while not connected.
    fn username(&self) -> Option<String>;
    /// Changes the name.
    async fn set_username(&self, name: &str, token: &CancellationToken) -> Result<(), BotError>;
    /// Changes the picture.
    async fn set_avatar(&self, image: &BotAvatarImage, token: &CancellationToken) -> Result<(), BotError>;
}

/// Fetches the picture a link points to (port of `IBotAvatarSource`).
#[async_trait]
pub trait BotAvatarSource: Send + Sync {
    /// The picture, or why not.
    async fn fetch(&self, url: &str, token: &CancellationToken) -> Result<BotAvatarImage, BotAccountError>;
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
struct IdentityState {
    user_id: u64,
    avatar_sha256: Option<String>,
}

/// Remembers which picture the bot account was given (port of `BotAccountIdentityStore`), so a restart does not upload
/// it again. Not a secret: `discord-bot.<edition>.identity` next to the token.
#[derive(Debug, Clone)]
pub struct BotAccountIdentityStore {
    path: PathBuf,
}

impl BotAccountIdentityStore {
    /// A store in `path`.
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into() }
    }

    /// The file.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// The account and the hash of the picture that was set; `(0, "")` when none or unreadable (`Load`).
    pub fn load(&self) -> (u64, String) {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|text| serde_json::from_str::<IdentityState>(&text).ok())
            .map_or((0, String::new()), |s| (s.user_id, s.avatar_sha256.unwrap_or_default()))
    }

    /// Remembers the picture of an account (`Save`).
    pub fn save(&self, user_id: u64, avatar_sha256: &str) -> std::io::Result<()> {
        if let Some(folder) = self.path.parent().filter(|f| !f.as_os_str().is_empty()) {
            std::fs::create_dir_all(folder)?;
        }
        let json = serde_json::to_string(&IdentityState { user_id, avatar_sha256: Some(avatar_sha256.to_string()) })?;
        let mut temp = self.path.as_os_str().to_owned();
        temp.push(".tmp");
        std::fs::write(&temp, json)?;
        std::fs::rename(&temp, &self.path)
    }
}

#[derive(Default)]
struct IdentityMemory {
    failed: HashMap<String, UtcTime>,
    checked: Option<(String, UtcTime)>,
}

/// Lets the bot account take the name and picture of the community log (port of `BotAccountIdentity`). Never fails and
/// never holds anything up; only a cancellation ends a call early.
pub struct BotAccountIdentity {
    account: Arc<dyn BotAccountClient>,
    avatars: Arc<dyn BotAvatarSource>,
    store: Option<BotAccountIdentityStore>,
    clock: Clock,
    gate: tokio::sync::Mutex<IdentityMemory>,
}

impl BotAccountIdentity {
    /// The identity of `account`, pictures from `avatars`.
    pub fn new(
        account: Arc<dyn BotAccountClient>,
        avatars: Arc<dyn BotAvatarSource>,
        store: Option<BotAccountIdentityStore>,
        clock: Clock,
    ) -> Self {
        Self { account, avatars, store, clock, gate: tokio::sync::Mutex::new(IdentityMemory::default()) }
    }

    /// The bot account takes the name and picture of the community log when the settings ask for it (`ApplyAsync`).
    /// `Err(Cancelled)` when the token ended the call; the next call then does the rest.
    pub async fn apply(&self, policy: &BotPolicy, token: &CancellationToken) -> Result<(), BotAccountError> {
        if !policy.bot_takes_community_identity {
            return Ok(());
        }
        let (name, url) = (policy.community_name.as_str(), policy.community_avatar_url.as_str());
        if name.is_empty() && url.is_empty() {
            return Ok(());
        }
        let mut memory = tokio::select! {
            memory = self.gate.lock() => memory,
            () = token.cancelled() => return Err(BotAccountError::Cancelled),
        };
        if token.is_cancelled() {
            return Err(BotAccountError::Cancelled);
        }
        // Not connected: there is no account to change.
        if self.account.user_id() == 0 {
            return Ok(());
        }
        let now = (self.clock)();
        // The same settings were looked at a moment ago (a reconnect): once is enough.
        let target = format!("{name}\n{url}\n{}", self.account.user_id());
        if memory.checked.as_ref().is_some_and(|(t, at)| *t == target && now - *at < RECHECK_AFTER) {
            return Ok(());
        }
        self.apply_name(&mut memory, name, now, token).await?;
        self.apply_avatar(&mut memory, url, now, token).await?;
        // Only once it was done (or failed on its own): a session that dropped half way must try again.
        memory.checked = Some((target, now));
        Ok(())
    }

    async fn apply_name(
        &self,
        memory: &mut IdentityMemory,
        name: &str,
        now: UtcTime,
        token: &CancellationToken,
    ) -> Result<(), BotAccountError> {
        if name.is_empty() || self.account.username().is_none_or(|current| current == name) {
            return Ok(());
        }
        let key = format!("name:{name}");
        if recently_failed(memory, &key, now) {
            return Ok(());
        }
        match self.account.set_username(name, token).await {
            Ok(()) => tracing::info!("Discord bot: the bot now has the name {name}"),
            Err(_) if token.is_cancelled() => return Err(BotAccountError::Cancelled),
            Err(error) => {
                failed(memory, key, now);
                tracing::warn!(
                    "Discord bot: the name of the bot could not be changed (Discord allows two changes an hour): {error}"
                );
            }
        }
        Ok(())
    }

    async fn apply_avatar(
        &self,
        memory: &mut IdentityMemory,
        url: &str,
        now: UtcTime,
        token: &CancellationToken,
    ) -> Result<(), BotAccountError> {
        let key = format!("avatar:{url}");
        if url.is_empty() || recently_failed(memory, &key, now) {
            return Ok(());
        }
        let result: Result<bool, BotAccountError> = async {
            let image = self.avatars.fetch(url, token).await?;
            let hash: String = Sha256::digest(&image.bytes).iter().map(|b| format!("{b:02X}")).collect();
            let user = self.account.user_id();
            if let Some(store) = &self.store {
                let (known_user, known_hash) = store.load();
                if known_user == user && known_hash == hash {
                    return Ok(false);
                }
            }
            self.account.set_avatar(&image, token).await.map_err(|e| BotAccountError::Failed(e.0))?;
            if let Some(store) = &self.store {
                let _ = store.save(user, &hash);
            }
            Ok(true)
        }
        .await;
        match result {
            Ok(true) => tracing::info!("Discord bot: the bot now has the picture of the community log"),
            Ok(false) => {}
            Err(_) if token.is_cancelled() => return Err(BotAccountError::Cancelled),
            Err(error) => {
                failed(memory, key, now);
                // The link itself stays out of the message: only what went wrong.
                tracing::warn!("Discord bot: the picture of the bot could not be set: {error}");
            }
        }
        Ok(())
    }
}

fn recently_failed(memory: &IdentityMemory, key: &str, now: UtcTime) -> bool {
    memory.failed.get(key).is_some_and(|at| now - *at < RETRY_AFTER_FAILURE)
}

fn failed(memory: &mut IdentityMemory, key: String, now: UtcTime) {
    if memory.failed.len() > 16 {
        memory.failed.clear();
    }
    memory.failed.insert(key, now);
}

/// The most bytes of a picture (`MaxBytes`).
pub const MAX_AVATAR_BYTES: usize = 4 * 1024 * 1024;
const FETCH_TIMEOUT: Duration = Duration::from_secs(15);

/// The picture behind an https link, fetched from this computer (port of `HttpBotAvatarSource`).
pub struct HttpBotAvatarSource {
    http: reqwest::Client,
}

/// Resolves a name and keeps only the addresses on the internet: only those are connected to. A link with an address
/// instead of a name never reaches a resolver: [`check_avatar_link`] checks that address.
struct PublicResolver;

impl reqwest::dns::Resolve for PublicResolver {
    fn resolve(&self, name: reqwest::dns::Name) -> reqwest::dns::Resolving {
        let host = name.as_str().to_string();
        Box::pin(async move {
            let addresses = tokio::task::spawn_blocking(move || {
                (host.as_str(), 443).to_socket_addrs().map(|a| a.collect::<Vec<_>>())
            })
            .await
            .map_err(|e| Box::new(e) as Box<dyn std::error::Error + Send + Sync>)??;
            let allowed: Vec<SocketAddr> = addresses.into_iter().filter(|a| is_public_address(a.ip())).collect();
            if allowed.is_empty() {
                return Err("The address is not on the internet.".into());
            }
            Ok(Box::new(allowed.into_iter()) as reqwest::dns::Addrs)
        })
    }
}

impl HttpBotAvatarSource {
    /// A source with its own client: no redirects, no proxy, only public addresses.
    pub fn new() -> Result<Self, BotAccountError> {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .no_proxy()
            .dns_resolver(Arc::new(PublicResolver))
            .build()
            .map_err(|e| BotAccountError::Failed(describe_error(&e)))?;
        Ok(Self { http })
    }

    async fn download(&self, url: url::Url) -> Result<BotAvatarImage, BotAccountError> {
        let failure = |e: reqwest::Error| {
            BotAccountError::Failed(format!(
                "The picture could not be fetched: {}",
                if e.is_timeout() { "timeout" } else { "no connection" }
            ))
        };
        let mut response = self.http.get(url).send().await.map_err(failure)?;
        let status = response.status();
        if !status.is_success() {
            return Err(BotAccountError::Failed(format!(
                "The picture could not be fetched (HTTP {}).",
                status.as_u16()
            )));
        }
        if response.content_length().is_some_and(|l| l > MAX_AVATAR_BYTES as u64) {
            return Err(BotAccountError::Failed("The picture is too big (4 MB at most).".into()));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(failure)? {
            if bytes.len() + chunk.len() > MAX_AVATAR_BYTES {
                return Err(BotAccountError::Failed("The picture is too big (4 MB at most).".into()));
            }
            bytes.extend_from_slice(&chunk);
        }
        let content_type = image_type(&bytes)
            .ok_or_else(|| BotAccountError::Failed("The link is no picture (PNG, JPEG, GIF or WebP).".into()))?;
        Ok(BotAvatarImage { bytes, content_type })
    }
}

#[async_trait]
impl BotAvatarSource for HttpBotAvatarSource {
    async fn fetch(&self, url: &str, token: &CancellationToken) -> Result<BotAvatarImage, BotAccountError> {
        let parsed = check_avatar_link(url)?;
        tokio::select! {
            result = tokio::time::timeout(FETCH_TIMEOUT, self.download(parsed)) => match result {
                Ok(result) => result,
                Err(_) => Err(BotAccountError::Failed("The picture was not delivered in time.".into())),
            },
            () = token.cancelled() => Err(BotAccountError::Cancelled),
        }
    }
}

/// An https link on port 443 without a user part (the first check of `FetchAsync`), whose host is a name or an address
/// on the internet.
pub fn check_avatar_link(url: &str) -> Result<url::Url, BotAccountError> {
    let refused = || {
        BotAccountError::Failed("The picture link must be an https link without a user part and without a port.".into())
    };
    let parsed = url::Url::parse(url).map_err(|_| refused())?;
    let ok = parsed.scheme() == "https"
        && parsed.port_or_known_default() == Some(443)
        && parsed.username().is_empty()
        && parsed.password().is_none()
        && parsed.host_str().is_some_and(|h| !h.is_empty());
    if !ok {
        return Err(refused());
    }
    if !is_public_host(&parsed) {
        return Err(BotAccountError::Failed(
            "The picture could not be fetched: the address is not on the internet.".into(),
        ));
    }
    Ok(parsed)
}

/// Whether the host of a link may be on the internet: a name (checked when it is resolved), or an address that
/// [`is_public_address`]. An address in the link is connected to without asking a resolver, so it is checked here.
pub fn is_public_host(url: &url::Url) -> bool {
    match url.host() {
        Some(url::Host::Domain(name)) => !name.is_empty(),
        Some(url::Host::Ipv4(address)) => is_public_address(IpAddr::V4(address)),
        Some(url::Host::Ipv6(address)) => is_public_address(IpAddr::V6(address)),
        None => false,
    }
}

/// What the first bytes say the picture is (`ImageType`), `None` for anything Discord does not take.
pub fn image_type(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    None
}

/// An address on the internet: not this computer, not the network at home, not reserved (`IsPublicAddress`). Forms of
/// IPv6 that carry an IPv4 address are judged by that address or refused.
pub fn is_public_address(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => is_public_v4(v4),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(mapped) => is_public_v4(mapped),
            None => is_public_v6(v6),
        },
    }
}

fn is_public_v4(address: Ipv4Addr) -> bool {
    let b = address.octets();
    !(b[0] == 0
        || b[0] == 10
        || b[0] == 127
        || b[0] >= 224
        || (b[0] == 100 && (64..=127).contains(&b[1]))
        || (b[0] == 169 && b[1] == 254)
        || (b[0] == 172 && (16..=31).contains(&b[1]))
        || (b[0] == 192 && b[1] == 168)
        || (b[0] == 192 && b[1] == 0 && b[2] == 0)
        || (b[0] == 198 && (b[1] == 18 || b[1] == 19)))
}

fn is_public_v6(address: Ipv6Addr) -> bool {
    let b = address.octets();
    let zeros = |from: usize, to: usize| b[from..to].iter().all(|x| *x == 0);
    // ::, ::1, fe80::/10 link local, fec0::/10 site local, ff00::/8 multicast, fc00::/7 unique local.
    if address.is_unspecified()
        || address.is_loopback()
        || (b[0] == 0xFE && b[1] & 0xC0 == 0x80)
        || (b[0] == 0xFE && b[1] & 0xC0 == 0xC0)
    {
        return false;
    }
    if b[0] == 0xFF || b[0] & 0xFE == 0xFC {
        return false;
    }
    // ::/96 (IPv4 compatible), ::ffff:0:0/96 left over, ::ffff:0:a.b.c.d (translated).
    if zeros(0, 12)
        || (zeros(0, 8) && b[8] == 0 && b[9] == 0 && b[10] == 0xFF && b[11] == 0xFF)
        || (zeros(0, 8) && b[8] == 0xFF && b[9] == 0xFF && zeros(10, 12))
    {
        return false;
    }
    // 64:ff9b::/96 NAT64 and 64:ff9b:1::/48: only the well-known prefix with a public address inside.
    if b[0] == 0x00 && b[1] == 0x64 && b[2] == 0xFF && b[3] == 0x9B {
        return zeros(4, 12) && is_public_v4(Ipv4Addr::new(b[12], b[13], b[14], b[15]));
    }
    // 2002::/16 6to4.
    if b[0] == 0x20 && b[1] == 0x02 {
        return is_public_v4(Ipv4Addr::new(b[2], b[3], b[4], b[5]));
    }
    // 2001::/32 Teredo, 2001:db8::/32 documentation, 100::/64 discard.
    if (b[0] == 0x20 && b[1] == 0x01 && b[2] == 0 && b[3] == 0)
        || (b[0] == 0x20 && b[1] == 0x01 && b[2] == 0x0D && b[3] == 0xB8)
    {
        return false;
    }
    !(b[0] == 0x01 && zeros(1, 8))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakes::TestClock;
    use crate::handler_tests::{config, policy};
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicU64, Ordering};

    const PNG: [u8; 12] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];
    const OTHER_PNG: [u8; 13] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 9, 9, 9, 9, 9];
    const LINK: &str = "https://example.org/logo.png";

    #[derive(Default)]
    struct FakeAccount {
        user: AtomicU64,
        name: Mutex<Option<String>>,
        calls: Mutex<Vec<String>>,
        name_failure: Mutex<bool>,
        avatar_failure: bool,
    }

    impl FakeAccount {
        fn new(name: &str) -> Arc<Self> {
            let account = Self::default();
            account.user.store(900_000_000_000_000_009, Ordering::SeqCst);
            *account.name.lock().unwrap() = Some(name.into());
            Arc::new(account)
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().unwrap().clone()
        }
    }

    #[async_trait]
    impl BotAccountClient for FakeAccount {
        fn user_id(&self) -> u64 {
            self.user.load(Ordering::SeqCst)
        }

        fn username(&self) -> Option<String> {
            self.name.lock().unwrap().clone()
        }

        async fn set_username(&self, name: &str, _: &CancellationToken) -> Result<(), BotError> {
            if *self.name_failure.lock().unwrap() {
                return Err(BotError::new("You are changing your username too fast"));
            }
            self.calls.lock().unwrap().push(format!("name {name}"));
            *self.name.lock().unwrap() = Some(name.into());
            Ok(())
        }

        async fn set_avatar(&self, image: &BotAvatarImage, _: &CancellationToken) -> Result<(), BotError> {
            if self.avatar_failure {
                return Err(BotError::new("Invalid image"));
            }
            self.calls.lock().unwrap().push(format!("avatar {}", image.bytes.len()));
            Ok(())
        }
    }

    #[derive(Default)]
    struct FakeAvatars {
        bytes: Mutex<Vec<u8>>,
        fetched: Mutex<usize>,
        failure: bool,
        drop: Mutex<Option<CancellationToken>>,
    }

    #[async_trait]
    impl BotAvatarSource for FakeAvatars {
        async fn fetch(&self, _: &str, token: &CancellationToken) -> Result<BotAvatarImage, BotAccountError> {
            *self.fetched.lock().unwrap() += 1;
            if let Some(dropping) = self.drop.lock().unwrap().take() {
                dropping.cancel();
                return Err(if token.is_cancelled() {
                    BotAccountError::Cancelled
                } else {
                    BotAccountError::Failed("x".into())
                });
            }
            if self.failure {
                return Err(BotAccountError::Failed("The link is no picture (PNG, JPEG, GIF or WebP).".into()));
            }
            let bytes = self.bytes.lock().unwrap().clone();
            Ok(BotAvatarImage { content_type: image_type(&bytes).unwrap_or("image/png"), bytes })
        }
    }

    fn avatars(bytes: &[u8]) -> Arc<FakeAvatars> {
        let a = FakeAvatars::default();
        *a.bytes.lock().unwrap() = bytes.to_vec();
        Arc::new(a)
    }

    fn take(name: &str, avatar: &str) -> BotPolicy {
        policy(&config(|c| {
            c.bot_takes_community_identity = true;
            c.community_name = name.into();
            c.community_avatar_url = avatar.into();
        }))
    }

    #[tokio::test]
    async fn the_bot_takes_the_name_and_picture_once() {
        let folder = tempfile::tempdir().unwrap();
        let clock = TestClock::start();
        let account = FakeAccount::new("Trebuchet");
        let pictures = avatars(&PNG);
        let store = BotAccountIdentityStore::new(folder.path().join("a.identity"));
        let identity = BotAccountIdentity::new(account.clone(), pictures.clone(), Some(store.clone()), clock.clock());
        let t = CancellationToken::new();
        let policy = take("Schatten und Licht Server", LINK);
        identity
            .apply(&crate::handler_tests::policy(&config(|c| c.community_name = "Schatten".into())), &t)
            .await
            .unwrap();
        identity.apply(&take("", ""), &t).await.unwrap();
        account.user.store(0, Ordering::SeqCst);
        identity.apply(&policy, &t).await.unwrap();
        assert!(account.calls().is_empty() && *pictures.fetched.lock().unwrap() == 0);
        account.user.store(900_000_000_000_000_009, Ordering::SeqCst);
        identity.apply(&policy, &t).await.unwrap();
        assert_eq!(account.calls(), ["name Schatten und Licht Server".to_string(), format!("avatar {}", PNG.len())]);
        identity.apply(&policy, &t).await.unwrap();
        assert!(account.calls().len() == 2 && *pictures.fetched.lock().unwrap() == 1, "A reconnect changes nothing");
        clock.advance(TimeDelta::minutes(11));
        identity.apply(&policy, &t).await.unwrap();
        assert!(
            account.calls().len() == 2 && *pictures.fetched.lock().unwrap() == 2,
            "The same picture is not set again"
        );
        let restarted = BotAccountIdentity::new(account.clone(), pictures.clone(), Some(store.clone()), clock.clock());
        restarted.apply(&policy, &t).await.unwrap();
        assert_eq!(account.calls().len(), 2, "A restart does not upload the same picture again");
        *pictures.bytes.lock().unwrap() = OTHER_PNG.to_vec();
        clock.advance(TimeDelta::minutes(11));
        identity.apply(&policy, &t).await.unwrap();
        assert_eq!(account.calls()[2], format!("avatar {}", OTHER_PNG.len()));
        account.user.store(900_000_000_000_000_010, Ordering::SeqCst);
        clock.advance(TimeDelta::minutes(11));
        identity.apply(&policy, &t).await.unwrap();
        assert!(
            account.calls().len() == 4 && account.calls()[3].starts_with("avatar"),
            "Another account gets the picture too"
        );
        let (user, hash) = store.load();
        assert!(user == 900_000_000_000_000_010 && hash.len() == 64 && hash == hash.to_uppercase());
    }

    #[tokio::test]
    async fn refusals_wait_an_hour_and_cancels_are_done_again() {
        let clock = TestClock::start();
        let t = CancellationToken::new();
        let failing = FakeAccount::new("Old");
        *failing.name_failure.lock().unwrap() = true;
        let identity = BotAccountIdentity::new(failing.clone(), avatars(&PNG), None, clock.clock());
        let name_only = take("Neuer Name", "");
        identity.apply(&name_only, &t).await.unwrap();
        clock.advance(TimeDelta::minutes(11));
        identity.apply(&name_only, &t).await.unwrap();
        assert!(failing.calls().is_empty());
        *failing.name_failure.lock().unwrap() = false;
        clock.advance(TimeDelta::minutes(61));
        identity.apply(&name_only, &t).await.unwrap();
        assert_eq!(failing.calls(), ["name Neuer Name"]);

        let no_picture = FakeAccount::new("Old");
        let broken = Arc::new(FakeAvatars { failure: true, ..Default::default() });
        BotAccountIdentity::new(no_picture.clone(), broken, None, clock.clock())
            .apply(&take("Schatten", LINK), &t)
            .await
            .unwrap();
        assert_eq!(no_picture.calls(), ["name Schatten"]);

        let dropped = CancellationToken::new();
        let account = FakeAccount::new("Old");
        let dropping = avatars(&PNG);
        *dropping.drop.lock().unwrap() = Some(dropped.clone());
        let identity = BotAccountIdentity::new(account.clone(), dropping, None, clock.clock());
        assert_eq!(identity.apply(&take("Schatten", LINK), &dropped).await, Err(BotAccountError::Cancelled));
        assert_eq!(account.calls(), ["name Schatten"]);
        clock.advance(TimeDelta::minutes(1));
        identity.apply(&take("Schatten", LINK), &t).await.unwrap();
        assert!(
            account.calls().len() == 2 && account.calls()[1].starts_with("avatar"),
            "An interrupted look is done again"
        );

        let cancelled = CancellationToken::new();
        cancelled.cancel();
        let quiet = FakeAccount::new("Old");
        let result = BotAccountIdentity::new(quiet.clone(), avatars(&PNG), None, clock.clock())
            .apply(&take("Schatten", LINK), &cancelled)
            .await;
        assert!(result == Err(BotAccountError::Cancelled) && quiet.calls().is_empty());
    }

    #[test]
    fn the_store_of_the_picture() {
        let folder = tempfile::tempdir().unwrap();
        let store = BotAccountIdentityStore::new(folder.path().join("x.identity"));
        assert_eq!(store.load(), (0, String::new()));
        store.save(900_000_000_000_000_009, "ABCDEF").unwrap();
        assert_eq!(store.load(), (900_000_000_000_000_009, "ABCDEF".to_string()));
        assert_eq!(
            std::fs::read_to_string(store.path()).unwrap(),
            r#"{"UserId":900000000000000009,"AvatarSha256":"ABCDEF"}"#
        );
        std::fs::write(store.path(), "broken").unwrap();
        assert_eq!(store.load(), (0, String::new()));
    }

    #[test]
    fn addresses_links_and_magic_bytes() {
        for address in [
            "127.0.0.1",
            "127.5.5.5",
            "::1",
            "10.0.0.5",
            "172.16.0.1",
            "172.31.255.255",
            "192.168.1.1",
            "169.254.1.1",
            "100.64.0.1",
            "100.127.255.255",
            "0.0.0.0",
            "0.1.2.3",
            "224.0.0.1",
            "239.255.255.255",
            "255.255.255.255",
            "198.18.0.1",
            "198.19.0.1",
            "192.0.0.1",
            "::ffff:10.0.0.1",
            "::ffff:127.0.0.1",
            "fe80::1",
            "fc00::1",
            "fd12:3456::1",
            "ff02::1",
            "::",
            "64:ff9b::a00:5",
            "64:ff9b::7f00:1",
            "64:ff9b::c0a8:101",
            "64:ff9b:1::1",
            "2002:0a00:0005::1",
            "2002:7f00:0001::1",
            "2002:c0a8:0101::1",
            "::10.0.0.5",
            "::7f00:1",
            "::ffff:0:10.0.0.5",
            "2001:0:4136:e378:8000:63bf:3fff:fdd2",
            "2001:db8::1",
            "100::1",
            "fec0::1",
        ] {
            assert!(!is_public_address(address.parse().unwrap()), "Not on the internet: {address}");
        }
        for address in [
            "8.8.8.8",
            "1.1.1.1",
            "172.15.0.1",
            "172.32.0.1",
            "192.169.0.1",
            "100.63.255.255",
            "100.128.0.1",
            "198.17.0.1",
            "198.20.0.1",
            "2606:4700:4700::1111",
            "::ffff:8.8.8.8",
            "64:ff9b::808:808",
            "2002:0808:0808::1",
        ] {
            assert!(is_public_address(address.parse().unwrap()), "On the internet: {address}");
        }
        assert!(
            image_type(&[]).is_none()
                && image_type(&[0x89, 0x50]).is_none()
                && image_type(b"RIFF\0\0\0\0WAVE").is_none()
        );
        assert!(image_type(b"GIF90a").is_none());
        assert_eq!(image_type(&PNG), Some("image/png"));
        assert_eq!(image_type(&[0xFF, 0xD8, 0xFF, 0xE0]), Some("image/jpeg"));
        assert_eq!(image_type(b"GIF89a.."), Some("image/gif"));
        assert_eq!(image_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        for bad in [
            "http://example.org/a.png",
            "https://example.org:8443/a.png",
            "https://user:pw@example.org/a.png",
            "nonsense",
            "ftp://x/y",
        ] {
            assert!(check_avatar_link(bad).is_err(), "{bad}");
        }
        assert!(check_avatar_link("https://example.org:443/a.png").is_ok() && check_avatar_link(LINK).is_ok());
    }

    #[test]
    fn links_with_an_address_must_name_one_on_the_internet() {
        // An address in the link is connected to without a resolver: the check of the resolver never sees it.
        for private in [
            "https://127.0.0.1/a.png",
            "https://192.168.1.1/a.png",
            "https://10.0.0.5/a.png",
            "https://[::1]/a.png",
            "https://[::ffff:127.0.0.1]/a.png",
            "https://[fe80::1]/a.png",
            "https://0.0.0.0/a.png",
            "https://2130706433/a.png",
            "https://0x7f.1/a.png",
        ] {
            let refused = check_avatar_link(private);
            assert!(
                matches!(&refused, Err(BotAccountError::Failed(m)) if m.contains("not on the internet")),
                "{private}: {refused:?}"
            );
        }
        for public in ["https://8.8.8.8/a.png", "https://[2606:4700:4700::1111]/a.png", "https://example.org/a.png"] {
            assert!(check_avatar_link(public).is_ok(), "{public}");
        }
    }

    #[tokio::test]
    async fn the_real_source_refuses_bad_links_without_asking() {
        let source = HttpBotAvatarSource::new().unwrap();
        let result = source.fetch("http://127.0.0.1/a.png", &CancellationToken::new()).await;
        assert!(matches!(result, Err(BotAccountError::Failed(_))));
        for private in ["https://127.0.0.1/a.png", "https://192.168.1.1/a.png", "https://[::1]/a.png"] {
            let result = source.fetch(private, &CancellationToken::new()).await;
            assert!(
                matches!(&result, Err(BotAccountError::Failed(m)) if m.contains("not on the internet")),
                "{result:?}"
            );
        }
        use reqwest::dns::Resolve;
        let result = PublicResolver.resolve("localhost".parse().unwrap()).await;
        assert!(result.is_err(), "localhost is not on the internet");
    }
}
