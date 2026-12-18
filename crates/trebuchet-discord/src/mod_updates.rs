//! The mod update log (port of `BotModUpdateLog.cs`): tells the players when a mod of the server mod lists got an update,
//! with the notes of its author (BBCode turned into Markdown, links neutralised, at most 700 characters), through a webhook
//! of its own (any Discord server). An update is a new file version (`ContentId`) not told yet that the servers still have
//! to install or that appeared since the last look and is newer. The first look only remembers, at most 10 messages per
//! look (then one with the names of the others), nothing older than 48 h, a note counts only within 30 min of the update,
//! at most 500 mods are remembered (`.mod-versions`).

use crate::actions::{BotModUpdates, BotModVersion, WorkshopChange};
use crate::audit_feed::{PolicySource, WebhookCache};
use crate::render::cut;
use crate::secrets::WebhookSource;
use crate::send_queue::SendQueue;
use crate::texts::BotModUpdateTexts;
use crate::util::{Clock, cut_utf16, format_template, from_unix, utf16_len};
use crate::webhook::{ANY_SERVER, BotWebhookClient, BotWebhookEmbed, BotWebhookMessage, send_within};
use chrono::TimeDelta;
use regex::{Captures, Regex};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, Weak};
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;
use tokio_util::sync::CancellationToken;

/// More than this waiting at once: the oldest are dropped (`QueueLimit`).
pub const MOD_QUEUE_LIMIT: usize = 50;
/// An update older than this is no news (`MaxAge`).
pub const MAX_AGE: TimeDelta = TimeDelta::hours(48);
/// A note counts for an update only within this time of it (`NoteTolerance`).
pub const NOTE_TOLERANCE: TimeDelta = TimeDelta::minutes(30);
/// How long a note is waited for (`NoteWait`).
pub const NOTE_WAIT: Duration = Duration::from_secs(20);
/// At most this many messages per look (`MaxPerLook`).
pub const MAX_PER_LOOK: usize = 10;

/// How often an update whose message the webhook refused is told again (at the next looks), new in Rust: the version
/// counted as told already when it was queued.
pub const RETELL_TRIES: u8 = 3;

/// A message of the log and the mod versions it tells (`(mod, content)`), so a refused message can be told again.
struct Outgoing {
    embed: BotWebhookEmbed,
    told: Vec<(u64, u64)>,
}
/// More mods than this are not kept in mind (`MaxRemembered`).
pub const MAX_REMEMBERED: usize = 500;
/// The longest note shown (`MaxNoteLength`).
pub const MAX_NOTE_LENGTH: usize = 700;
const GOLD: u32 = 0xF1A33B;

macro_rules! pattern {
    ($name:ident, $re:expr) => {
        static $name: LazyLock<Regex> = LazyLock::new(|| Regex::new(concat!("(?is)", $re)).expect(stringify!($name)));
    };
}

pattern!(HEADLINE, r"\[h[1-6]\](.*?)\[/h[1-6]\]");
pattern!(BOLD, r"\[b\](.*?)\[/b\]");
pattern!(ITALIC, r"\[i\](.*?)\[/i\]");
pattern!(UNDERLINE, r"\[u\](.*?)\[/u\]");
pattern!(STRIKE, r"\[strike\](.*?)\[/strike\]");
pattern!(CODE, r"\[(?:code|noparse)\](.*?)\[/(?:code|noparse)\]");
pattern!(LINK_WITH_TEXT, r"\[url=([^\]\s]+)\](.*?)\[/url\]");
pattern!(LINK_ONLY, r"\[url\](.*?)\[/url\]");
pattern!(IMAGES, r"\[img[^\]]*\].*?\[/img\]|\[previewyoutube=[^\]]*\]\[/previewyoutube\]|\[hr\]");
pattern!(LIST_ITEM, r"\[\*\]\s*");
pattern!(
    ANY_TAG,
    r"\[/?(?:h[1-6]|b|i|u|strike|spoiler|noparse|hr|url|list|olist|quote|code|table|tr|th|td|tbody|img|previewyoutube|p|center|left|right|dynamiclink|steamgroup)(?:=[^\]]*)?\]"
);
pattern!(MASKED_LINK, r"\]\(");
// A link written out (`https://…`, any scheme): Discord would make it clickable by itself.
pattern!(BARE_LINK, r"[a-z][a-z0-9+.\-]*://\S*");
pattern!(EXTRA_LINES, r"\n{3,}");

/// Steam's BBCode to Discord's Markdown (port of `BotModNotes.ToMarkdown`). Links are shown as text and domain, never as
/// links, also one written out without BBCode (only its domain is left, which Discord does not link); only the beginning
/// (four times the length shown) is worked on; at most `max_length` characters, cut with "…".
pub fn notes_to_markdown(notes: Option<&str>, max_length: usize) -> String {
    let Some(notes) = notes.filter(|n| !n.trim().is_empty()) else {
        return String::new();
    };
    let notes = cut_utf16(notes, max_length * 4);
    let mut text = html_escape::decode_html_entities(notes).replace("\r\n", "\n").replace('\r', "\n");
    text = HEADLINE.replace_all(&text, "**$1**").into_owned();
    text = BOLD.replace_all(&text, "**$1**").into_owned();
    text = ITALIC.replace_all(&text, "*$1*").into_owned();
    text = UNDERLINE.replace_all(&text, "__${1}__").into_owned();
    text = STRIKE.replace_all(&text, "~~$1~~").into_owned();
    text = CODE.replace_all(&text, "`$1`").into_owned();
    // A link is shown as its text and the domain it goes to: nothing to click in a message that a mod author wrote.
    text = LINK_WITH_TEXT
        .replace_all(&text, |c: &Captures| match domain_of(&c[1]) {
            Some(domain) => format!("{} [{domain}]", &c[2]),
            None => c[2].to_string(),
        })
        .into_owned();
    text = LINK_ONLY.replace_all(&text, |c: &Captures| domain_of(&c[1]).unwrap_or_default()).into_owned();
    text = IMAGES.replace_all(&text, "").into_owned();
    text = LIST_ITEM.replace_all(&text, "• ").into_owned();
    text = ANY_TAG.replace_all(&text, "").into_owned();
    // A link an author wrote in Markdown is not one here either.
    text = MASKED_LINK.replace_all(&text, "]\\(").into_owned();
    // Not in C#: a link written out stayed a link there.
    text = BARE_LINK.replace_all(&text, |c: &Captures| without_link(&c[0])).into_owned();
    text = EXTRA_LINES.replace_all(&text, "\n\n").into_owned();
    let text = text.split('\n').map(str::trim_end).collect::<Vec<_>>().join("\n");
    shorten(text.trim(), max_length)
}

/// A written-out link as its domain (nothing for another scheme than http and https), with the punctuation it ended in
/// kept. The whole word goes, so what is left can not join to a new link.
fn without_link(word: &str) -> String {
    let link = word.trim_end_matches(['.', ',', ':', ';', '!', '?', '\'', '"', ')', ']', '}', '>', '*', '_', '~', '|']);
    format!("{}{}", domain_of(link).unwrap_or_default(), &word[link.len()..])
}

fn domain_of(link: &str) -> Option<String> {
    let url = url::Url::parse(link.trim()).ok()?;
    matches!(url.scheme(), "http" | "https").then(|| url.host_str().map(str::to_string)).flatten()
}

fn shorten(text: &str, max: usize) -> String {
    if utf16_len(text) <= max {
        return text.to_string();
    }
    let mut cut = cut_utf16(text, max);
    // At a break when there is one near the end.
    if let Some(at) = cut.rfind(['\n', ' '])
        && utf16_len(&cut[..at]) > max * 2 / 3
    {
        cut = &cut[..at];
    }
    format!("{}…", cut.trim_end())
}

/// What was seen of a mod (port of `BotModSeen`): its version, when it was updated, and the version the players were told
/// about (0: none yet).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct BotModSeen {
    /// The file version.
    pub content: u64,
    /// When it was updated (unix seconds).
    pub time: u64,
    /// The version told.
    #[serde(default)]
    pub told: u64,
}

/// Remembers which version of each mod was seen last, to survive a restart (port of `BotModUpdateStore`). Not a secret.
#[derive(Debug, Clone)]
pub struct BotModUpdateStore {
    path: Option<PathBuf>,
}

impl BotModUpdateStore {
    /// A store in `path` (`None`: in memory only).
    pub fn new(path: Option<PathBuf>) -> Self {
        Self { path }
    }

    /// The file.
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// `None` when nothing was remembered yet: the first look is the baseline (`Load`).
    pub fn load(&self) -> Option<HashMap<u64, BotModSeen>> {
        let path = self.path.as_ref()?;
        let text = std::fs::read_to_string(path).ok()?;
        let raw: Option<BTreeMap<String, BotModSeen>> = serde_json::from_str(&text).ok()?;
        raw.map(|map| map.into_iter().filter_map(|(k, v)| k.parse::<u64>().ok().map(|id| (id, v))).collect())
    }

    /// False when it could not be written (`Save`).
    pub fn save(&self, versions: &HashMap<u64, BotModSeen>) -> bool {
        let Some(path) = &self.path else { return true };
        let sorted: BTreeMap<String, BotModSeen> = versions.iter().map(|(k, v)| (k.to_string(), *v)).collect();
        let Ok(json) = serde_json::to_string(&sorted) else { return false };
        let write = || -> std::io::Result<()> {
            if let Some(folder) = path.parent().filter(|f| !f.as_os_str().is_empty()) {
                std::fs::create_dir_all(folder)?;
            }
            let mut temp = path.as_os_str().to_owned();
            temp.push(".tmp");
            std::fs::write(&temp, json)?;
            std::fs::rename(&temp, path)
        };
        write().is_ok()
    }
}

#[derive(Default)]
struct LookState {
    known: Option<HashMap<u64, BotModSeen>>,
    loaded: bool,
    not_told_logged: HashSet<(u64, u64)>,
    /// Versions whose message was not delivered: mod → (content, tries left).
    retell: HashMap<u64, (u64, u8)>,
}

/// The mod update log (port of `BotModUpdateLog`).
pub struct BotModUpdateLog {
    updates: Arc<dyn BotModUpdates>,
    client: Arc<dyn BotWebhookClient>,
    webhook: WebhookCache,
    policy: PolicySource,
    store: BotModUpdateStore,
    clock: Clock,
    gate: tokio::sync::Mutex<LookState>,
    queue: SendQueue<Outgoing>,
    spacing: Duration,
    send_budget: Duration,
    note_timeout: Mutex<Duration>,
    failing: AtomicBool,
    running: AtomicUsize,
    listening: AtomicBool,
    cancel: CancellationToken,
}

impl BotModUpdateLog {
    /// A log of the versions `updates` reports, written through `client` to the webhook of `webhook`.
    pub fn new(
        updates: Arc<dyn BotModUpdates>,
        client: Arc<dyn BotWebhookClient>,
        webhook: WebhookSource,
        policy: PolicySource,
        store: BotModUpdateStore,
        clock: Clock,
        spacing: Duration,
    ) -> Arc<Self> {
        Arc::new(Self {
            updates,
            client,
            webhook: WebhookCache::new(Some(webhook), Duration::from_secs(5)),
            policy,
            store,
            clock,
            gate: tokio::sync::Mutex::new(LookState::default()),
            queue: SendQueue::new(MOD_QUEUE_LIMIT),
            spacing,
            send_budget: Duration::from_secs(15),
            note_timeout: Mutex::new(NOTE_WAIT),
            failing: AtomicBool::new(false),
            running: AtomicUsize::new(0),
            listening: AtomicBool::new(false),
            cancel: CancellationToken::new(),
        })
    }

    /// How long the note of a mod is waited for (`NoteTimeout`, 20 s).
    pub fn set_note_timeout(&self, timeout: Duration) {
        if let Ok(mut t) = self.note_timeout.lock() {
            *t = timeout;
        }
    }

    /// How long the webhook read from its protected file is used (`WebhookCacheTime`, 5 s).
    pub fn set_webhook_cache_time(&self, cache_time: Duration) {
        self.webhook.set_cache_time(cache_time);
    }

    /// The log listens to the checks for updates (`Listeners`).
    pub fn is_listening(&self) -> bool {
        self.listening.load(Ordering::SeqCst)
    }

    /// Starts sending and listening to the checks for updates (`Start`).
    pub fn start(self: &Arc<Self>) {
        if self.listening.swap(true, Ordering::SeqCst) {
            return;
        }
        let weak: Weak<Self> = Arc::downgrade(self);
        self.queue.start(self.spacing, move |out: Outgoing, token: CancellationToken| {
            let weak = weak.clone();
            async move {
                if let Some(log) = weak.upgrade() {
                    let delivered = log.send(out.embed, &token).await;
                    if !token.is_cancelled() {
                        log.delivered(&out.told, delivered).await;
                    }
                }
            }
        });
        let mut receiver = self.updates.subscribe_mod_versions();
        let weak = Arc::downgrade(self);
        let cancel = self.cancel.clone();
        tokio::spawn(async move {
            loop {
                let versions = tokio::select! {
                    received = receiver.recv() => match received {
                        Ok(versions) => versions,
                        Err(RecvError::Lagged(_)) => continue,
                        Err(RecvError::Closed) => break,
                    },
                    () = cancel.cancelled() => break,
                };
                let Some(log) = weak.upgrade() else { break };
                log.running.fetch_add(1, Ordering::SeqCst);
                let look = log.clone();
                tokio::spawn(async move {
                    let token = look.cancel.clone();
                    look.look(&versions, &token).await;
                    look.running.fetch_sub(1, Ordering::SeqCst);
                });
            }
            if let Some(log) = weak.upgrade() {
                log.listening.store(false, Ordering::SeqCst);
            }
        });
    }

    /// One look at the versions: remembers them and tells the updates since the last look (`LookAsync`). Never fails.
    pub async fn look(&self, versions: &[BotModVersion], token: &CancellationToken) {
        let mut state = tokio::select! {
            state = self.gate.lock() => state,
            () = token.cancelled() => return,
        };
        let policy = (self.policy)();
        if !state.loaded {
            state.known = self.store.load();
            state.loaded = true;
        }
        let known = state.known.clone();
        let enabled = policy.as_ref().is_some_and(|p| p.mod_updates_enabled) && self.webhook.get().is_some();
        let now = (self.clock)();
        // What was seen before stays (a mod missing from one answer is not forgotten), what is seen now replaces it.
        let mut current = known.clone().unwrap_or_default();
        let mut news: Vec<BotModVersion> = Vec::new();
        for m in versions {
            // No file from Steam says nothing about a new version.
            if m.id == 0 || m.content_id == 0 || m.time_updated == 0 {
                continue;
            }
            let before = known.as_ref().and_then(|k| k.get(&m.id)).copied();
            let told = before.map_or(0, |b| b.told);
            let mut seen = BotModSeen { content: m.content_id, time: m.time_updated, told };
            if let Some(before) = before.filter(|b| m.time_updated < b.time) {
                // An older answer of Steam is no new version, and what was seen stays.
                seen = before;
            } else if m.content_id != told
                && now - from_unix(m.time_updated) <= MAX_AGE
                && (m.needs_update || before.is_some_and(|b| m.content_id != b.content && m.time_updated > b.time))
                || enabled && state.retell.get(&m.id).is_some_and(|(content, _)| *content == m.content_id)
            {
                if enabled {
                    news.push(m.clone());
                    seen.told = m.content_id;
                    // Told again now: a further refusal counts down from what is left.
                    if let Some((_, left)) = state.retell.get_mut(&m.id) {
                        *left = left.saturating_sub(1);
                    }
                } else if state.not_told_logged.insert((m.id, m.content_id)) {
                    tracing::info!(
                        "Discord bot: the update of mod {} ({}) is not told: the mod update log is off, has no webhook, or the bot is stopped",
                        clean_title(&m.title),
                        m.id
                    );
                }
            }
            current.insert(m.id, seen);
        }
        if current.len() > MAX_REMEMBERED {
            let mut by_time: Vec<(u64, u64)> = current.iter().map(|(k, v)| (v.time, *k)).collect();
            by_time.sort();
            for (_, id) in by_time.into_iter().take(current.len() - MAX_REMEMBERED) {
                current.remove(&id);
            }
        }
        // What is remembered is what was seen: also while the log is off.
        if known.as_ref() != Some(&current) {
            if !self.store.save(&current) {
                tracing::debug!("Discord bot: the versions of the mods could not be remembered");
            }
            state.known = Some(current);
        }
        let Some(policy) = policy.filter(|_| !news.is_empty()) else { return };
        let texts = BotModUpdateTexts::for_language(Some(&policy.language));
        news.sort_by_key(|m| m.time_updated);
        for m in news.iter().take(MAX_PER_LOOK) {
            if token.is_cancelled() {
                return;
            }
            tracing::info!(
                "Discord bot: tells the players about the update of mod {} ({})",
                clean_title(&m.title),
                m.id
            );
            let note = self.note_of(m, token).await;
            self.queue.push(Outgoing { embed: compose(m, note.as_ref(), texts), told: vec![(m.id, m.content_id)] });
        }
        if news.len() > MAX_PER_LOOK {
            let rest: Vec<String> = news.iter().skip(MAX_PER_LOOK).map(|m| clean_title(&m.title)).collect();
            self.queue.push(Outgoing {
                embed: BotWebhookEmbed::new(texts.more_title, cut(&rest.join(", "), 1500), GOLD, None),
                told: news.iter().skip(MAX_PER_LOOK).map(|m| (m.id, m.content_id)).collect(),
            });
        }
    }

    /// After a message was sent: delivered, its versions are done; not delivered, they are told again at the next
    /// looks, [`RETELL_TRIES`] times at most.
    async fn delivered(&self, told: &[(u64, u64)], delivered: bool) {
        let mut state = self.gate.lock().await;
        if delivered {
            for (id, content) in told {
                if state.retell.get(id).is_some_and(|(same, _)| same == content) {
                    state.retell.remove(id);
                }
            }
            return;
        }
        for &(id, content) in told {
            let left = match state.retell.get(&id) {
                Some((same, left)) if *same == content => *left,
                _ => RETELL_TRIES,
            };
            if left == 0 {
                state.retell.remove(&id);
                tracing::warn!("Discord bot: the update of mod {id} could not be told, given up");
            } else {
                state.retell.insert(id, (content, left));
            }
        }
    }

    // The note of the update: None when Steam could not be asked, a note without text when the author wrote none for it.
    async fn note_of(&self, m: &BotModVersion, token: &CancellationToken) -> Option<WorkshopChange> {
        let timeout = self.note_timeout.lock().map(|t| *t).unwrap_or(NOTE_WAIT);
        let wait = token.child_token();
        let change = tokio::select! {
            change = self.updates.change_of(m.id, &wait) => change,
            () = tokio::time::sleep(timeout) => {
                wait.cancel();
                None
            }
            () = token.cancelled() => None,
        }?;
        let updated = from_unix(m.time_updated);
        let off = (change.at - updated).abs();
        Some(if off <= NOTE_TOLERANCE { change } else { WorkshopChange { at: updated, notes: String::new() } })
    }

    /// Waits until every look under way is done and everything queued was sent or dropped (`FlushAsync`).
    pub async fn flush(&self, timeout: Duration) -> bool {
        self.queue.flush(timeout, || self.running.load(Ordering::SeqCst) > 0).await
    }

    /// `true`: delivered.
    async fn send(&self, embed: BotWebhookEmbed, token: &CancellationToken) -> bool {
        let policy = (self.policy)();
        let (Some(policy), Some(url)) = (policy.filter(|p| p.mod_updates_enabled), self.webhook.get()) else {
            return false;
        };
        let message = BotWebhookMessage {
            username: Some(policy.mod_updates_name.clone()).filter(|n| !n.trim().is_empty()),
            avatar_url: Some(policy.mod_updates_avatar_url.clone()).filter(|n| !n.trim().is_empty()),
            text: None,
            embed: Some(embed),
        };
        match send_within(self.client.as_ref(), &url, &message, ANY_SERVER, self.send_budget, token).await {
            Ok(()) => {
                self.failing.store(false, Ordering::SeqCst);
                true
            }
            Err(crate::webhook::BotWebhookError::Cancelled) => false,
            Err(error) => {
                if !self.failing.swap(true, Ordering::SeqCst) {
                    tracing::warn!("Discord bot: the mod update webhook refused a message: {error}");
                }
                false
            }
        }
    }

    /// Ends the log: it stops listening and sends nothing more (`Dispose`).
    pub fn dispose(&self) {
        self.cancel.cancel();
        self.queue.dispose();
    }
}

/// The message of an update (`Compose`).
pub fn compose(m: &BotModVersion, change: Option<&WorkshopChange>, texts: &BotModUpdateTexts) -> BotWebhookEmbed {
    let mut body = format_template(texts.updated, &[&m.time_updated.to_string()]);
    body.push_str("\n\n");
    if let Some(change) = change {
        let notes = notes_to_markdown(Some(&change.notes), MAX_NOTE_LENGTH);
        if notes.is_empty() {
            body.push_str(texts.no_notes);
        } else {
            body.push_str(texts.notes_header);
            body.push('\n');
            body.push_str(&notes);
        }
        body.push_str("\n\n");
    }
    body.push_str(&format_template(
        texts.all_notes,
        &[&format!("https://steamcommunity.com/sharedfiles/filedetails/changelog/{}", m.id)],
    ));
    let thumbnail = url::Url::parse(&m.preview_url).ok().filter(|u| u.scheme() == "https").map(|u| u.to_string());
    BotWebhookEmbed {
        title: format_template(texts.title, &[&clean_title(&m.title)]),
        description: body,
        color: GOLD,
        timestamp: None,
        url: Some(format!("https://steamcommunity.com/sharedfiles/filedetails/?id={}", m.id)),
        thumbnail_url: thumbnail,
    }
}

// The name of a mod is typed by its author: one line, no control characters.
fn clean_title(title: &str) -> String {
    let line: String = title.chars().map(|c| if crate::input_rules::is_control(c) { ' ' } else { c }).collect();
    let line = line.trim();
    if line.is_empty() { "?".into() } else { line.to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fakes::{FakeWebhooks, TestClock};
    use crate::handler_tests::{config, policy};
    use crate::policy::BotPolicy;
    use crate::util::UtcTime;
    use async_trait::async_trait;
    use chrono::{TimeZone, Utc};
    use tokio::sync::broadcast;

    const URL: &str = "https://discord.com/api/webhooks/223456789012345678/WebhookPartOfTheModUpdateLog_7";

    #[test]
    fn notes_become_markdown_without_links() {
        let md = |text: &str, max| notes_to_markdown(Some(text), max);
        assert!(notes_to_markdown(None, 100).is_empty() && md("  \n ", 100).is_empty());
        assert_eq!(
            md("[h1]Version 2.1[/h1]\n[b]Fixes[/b] and [i]more[/i] [u]stuff[/u] [strike]old[/strike]", 500),
            "**Version 2.1**\n**Fixes** and *more* __stuff__ ~~old~~"
        );
        assert_eq!(
            md("[list]\n[*] Fixed the crash\n[*] Added a hat\n[/list]", 500),
            "• Fixed the crash\n• Added a hat"
        );
        assert_eq!(
            md("See [url=https://apiconan.totchinuko.fr/docs?x=1]Patch Note[/url] now", 500),
            "See Patch Note [apiconan.totchinuko.fr] now"
        );
        assert_eq!(md("[url]https://example.org/a[/url]", 500), "example.org");
        assert_eq!(md("[url=javascript:alert(1)]click[/url] [url=ftp://x/y]ftp[/url]", 500), "click ftp");
        assert_eq!(md("[url=https://a.com]t[/url](https://evil.example)", 500), "t [a.com]\\(evil.example)");
        assert_eq!(md("see [here](https://evil.example) now", 500), "see [here]\\(evil.example) now");
        assert_eq!(md("[url=https://a.com]https://evil.example/x[/url]", 500), "evil.example [a.com]");
        let started = std::time::Instant::now();
        let heavy = md(&"[b]".repeat(40000), 700);
        assert!(started.elapsed() < Duration::from_secs(2) && utf16_len(&heavy) <= 701);
        assert!(md(&format!("[b]{}[/b]", "x".repeat(3500)), 700).starts_with("xxx"));
        assert!(md(&format!("[b]{}[/b]", "x".repeat(2000)), 700).starts_with("**xxx"));
        assert_eq!(md("[img]https://example.org/a.png[/img]Text[hr]", 500), "Text");
        assert_eq!(md("[Fix] the crash, [WIP] hats", 500), "[Fix] the crash, [WIP] hats");
        assert_eq!(md("[quote=Someone]Said this[/quote] &amp; that &lt;3", 500), "Said this & that <3");
        assert_eq!(md("a\n\n\n\n\nb   \nc", 500), "a\n\nb\nc");
        let long = md(&format!("{} {}", "x".repeat(50), "y".repeat(50)), 80);
        assert!(long.ends_with('…') && utf16_len(&long) <= 81 && long.starts_with(&"x".repeat(50)));
        let faces = md(&"😀".repeat(100), 51);
        assert!(!faces.is_empty() && utf16_len(&faces) <= 52 && faces.ends_with('…'));
    }

    #[test]
    fn written_out_links_are_not_clickable() {
        let md = |text: &str| notes_to_markdown(Some(text), 500);
        assert_eq!(md("Download at https://example.org/files/v2.zip now."), "Download at example.org now.");
        assert_eq!(
            md("Wiki: HTTPS://Example.ORG/wiki, forum: http://forum.example.net."),
            "Wiki: example.org, forum: forum.example.net."
        );
        assert_eq!(md("(see https://example.org/a_b)"), "(see example.org)");
        assert_eq!(md("**https://example.org/x**"), "**example.org**");
        assert_eq!(md("<https://example.org/x>"), "<example.org>");
        assert_eq!(md("a https://a.com/x)https://evil.example b"), "a a.com b", "One word, one domain");
        assert_eq!(md("steam://connect/1.2.3.4:7777 and ftp://files.example/x"), "and");
        // Taking a link out never puts the halves of another one together.
        for tricky in ["https:/x://https://evil.example", "https:/x:///evil.example", "hthttps://tps://evil.example"] {
            let text = md(tricky);
            assert!(!text.contains("://"), "{tricky} -> {text}");
        }
        assert_eq!(md("Version 2.1: fixed a::b and 10:30 times"), "Version 2.1: fixed a::b and 10:30 times");
        assert!(md(&format!("{} https://example.org/end", "x".repeat(40))).ends_with(" example.org"));
    }

    #[test]
    fn the_message_of_an_update() {
        let updated = Utc.with_ymd_and_hms(2026, 10, 25, 6, 47, 0).unwrap();
        let unix = updated.timestamp() as u64;
        let m = BotModVersion {
            id: 3_412_345_678,
            title: "Schatten und Licht - Servermod".into(),
            time_updated: unix,
            content_id: 9001,
            preview_url: "https://images.steamusercontent.com/ugc/abc/def/".into(),
            needs_update: false,
        };
        let change = WorkshopChange { at: updated, notes: "[b]Fixed[/b] the hats".into() };
        let embed = compose(&m, Some(&change), &BotModUpdateTexts::GERMAN);
        assert_eq!(embed.title, "🔄 Update für Mod: Schatten und Licht - Servermod");
        assert_eq!(embed.url.as_deref(), Some("https://steamcommunity.com/sharedfiles/filedetails/?id=3412345678"));
        assert_eq!(embed.thumbnail_url.as_deref(), Some("https://images.steamusercontent.com/ugc/abc/def/"));
        let none = compose(&m, Some(&WorkshopChange { at: updated, notes: String::new() }), &BotModUpdateTexts::GERMAN);
        assert_eq!(
            none.description,
            format!(
                "Aktualisiert <t:{unix}:f> (<t:{unix}:R>)\n\n*Der Autor hat keine Patch-Notes hinterlegt.*\n\n[Alle Änderungsnotizen](https://steamcommunity.com/sharedfiles/filedetails/changelog/3412345678)"
            )
        );
        let unknown = compose(&m, None, &BotModUpdateTexts::GERMAN);
        assert!(
            !unknown.description.contains("Patch-Notes")
                && unknown.description.starts_with(&format!("Aktualisiert <t:{unix}:f>"))
        );
        let english = compose(&m, Some(&change), &BotModUpdateTexts::ENGLISH);
        assert!(english.title == "🔄 Update for mod: Schatten und Licht - Servermod");
        assert!(
            english
                .description
                .starts_with(&format!("Updated <t:{unix}:f> (<t:{unix}:R>)\n\n**Patch notes:**\n**Fixed**"))
        );
        let odd = compose(
            &BotModVersion {
                title: "Line one\n two".into(),
                preview_url: "http://insecure.example/a.png".into(),
                ..m.clone()
            },
            None,
            &BotModUpdateTexts::GERMAN,
        );
        assert!(odd.title == "🔄 Update für Mod: Line one  two" && odd.thumbnail_url.is_none());
        assert_eq!(
            compose(&BotModVersion { title: "  ".into(), ..m }, None, &BotModUpdateTexts::GERMAN).title,
            "🔄 Update für Mod: ?"
        );
    }

    #[derive(Default)]
    struct FakeUpdates {
        notes: Mutex<HashMap<u64, Option<WorkshopChange>>>,
        asked: Mutex<Vec<u64>>,
        hang: AtomicBool,
        sender: Mutex<Option<broadcast::Sender<Arc<Vec<BotModVersion>>>>>,
    }

    #[async_trait]
    impl BotModUpdates for FakeUpdates {
        fn subscribe_mod_versions(&self) -> broadcast::Receiver<Arc<Vec<BotModVersion>>> {
            self.sender.lock().unwrap().get_or_insert_with(|| broadcast::channel(8).0).subscribe()
        }

        async fn change_of(&self, mod_id: u64, token: &CancellationToken) -> Option<WorkshopChange> {
            self.asked.lock().unwrap().push(mod_id);
            if self.hang.load(Ordering::SeqCst) {
                token.cancelled().await;
                return None;
            }
            self.notes.lock().unwrap().get(&mod_id).cloned().flatten()
        }
    }

    fn version(id: u64, title: &str, at: UtcTime) -> BotModVersion {
        let time = at.timestamp() as u64;
        BotModVersion {
            id,
            title: title.into(),
            time_updated: time,
            content_id: time,
            preview_url: format!("https://images.steamusercontent.com/ugc/{id}/"),
            needs_update: false,
        }
    }

    struct Rig {
        updates: Arc<FakeUpdates>,
        hooks: Arc<FakeWebhooks>,
        policy: Arc<Mutex<Option<Arc<BotPolicy>>>>,
        url: Arc<Mutex<Option<String>>>,
        log: Arc<BotModUpdateLog>,
    }

    fn rig(store: BotModUpdateStore, clock: &TestClock, updates: Arc<FakeUpdates>, hooks: Arc<FakeWebhooks>) -> Rig {
        let policy_slot = Arc::new(Mutex::new(Some(Arc::new(policy(&config(|c| {
            c.mod_updates_enabled = true;
            c.mod_updates_name = "Mod Watcher".into();
            c.mod_updates_avatar_url = "https://example.org/watcher.png".into();
        }))))));
        let url = Arc::new(Mutex::new(Some(URL.to_string())));
        let (p, u) = (policy_slot.clone(), url.clone());
        let log = BotModUpdateLog::new(
            updates.clone(),
            hooks.clone(),
            Arc::new(move || u.lock().unwrap().clone()),
            Arc::new(move || p.lock().unwrap().clone()),
            store,
            clock.clock(),
            Duration::ZERO,
        );
        log.set_webhook_cache_time(Duration::ZERO);
        log.set_note_timeout(Duration::from_millis(300));
        log.start();
        Rig { updates, hooks, policy: policy_slot, url, log }
    }

    impl Rig {
        async fn look(&self, versions: Vec<BotModVersion>) {
            self.log.look(&versions, &CancellationToken::new()).await;
            self.log.flush(Duration::from_secs(5)).await;
        }

        fn embeds(&self) -> Vec<BotWebhookEmbed> {
            self.hooks.sent().into_iter().filter_map(|s| s.1.embed).collect()
        }
    }

    // The version counted as told when it was queued: a refused webhook lost the news for good.
    #[tokio::test]
    async fn an_update_the_webhook_refused_is_told_again_a_few_times() {
        let folder = tempfile::tempdir().unwrap();
        let clock = TestClock::at(Utc.with_ymd_and_hms(2026, 10, 25, 8, 0, 0).unwrap());
        let now = clock.now();
        let store = BotModUpdateStore::new(Some(folder.path().join("r.mod-versions")));
        let r = rig(store, &clock, Arc::new(FakeUpdates::default()), Arc::new(FakeWebhooks::default()));
        tokio::task::yield_now().await;
        r.look(vec![version(1001, "Servermod", now - TimeDelta::hours(1))]).await;
        let update = version(1001, "Servermod", now - TimeDelta::minutes(2));
        *r.hooks.refuse.lock().unwrap() = true;
        r.look(vec![update.clone()]).await;
        assert!(r.embeds().is_empty(), "refused");
        *r.hooks.refuse.lock().unwrap() = false;
        r.look(vec![update.clone()]).await;
        assert_eq!(r.embeds().len(), 1, "told again at the next look");
        r.look(vec![update.clone()]).await;
        assert_eq!(r.embeds().len(), 1, "delivered: done");

        let later = version(1001, "Servermod", now - TimeDelta::minutes(1));
        *r.hooks.refuse.lock().unwrap() = true;
        for _ in 0..(RETELL_TRIES + 3) {
            r.look(vec![later.clone()]).await;
        }
        *r.hooks.refuse.lock().unwrap() = false;
        r.look(vec![later]).await;
        assert_eq!(r.embeds().len(), 1, "given up after {RETELL_TRIES} more tries");
    }

    #[tokio::test]
    async fn every_update_is_told_once_and_nothing_old() {
        let folder = tempfile::tempdir().unwrap();
        let clock = TestClock::at(Utc.with_ymd_and_hms(2026, 10, 25, 8, 0, 0).unwrap());
        let now = clock.now();
        let store = BotModUpdateStore::new(Some(folder.path().join("a.mod-versions")));
        let r = rig(store.clone(), &clock, Arc::new(FakeUpdates::default()), Arc::new(FakeWebhooks::default()));
        tokio::task::yield_now().await;
        assert!(r.log.is_listening());
        let hour_ago = now - TimeDelta::hours(1);
        let hud = version(1002, "Enhanced HUD", hour_ago);
        r.look(vec![version(1001, "Servermod", hour_ago), hud.clone()]).await;
        assert!(r.embeds().is_empty() && store.load().is_some_and(|s| s.len() == 2), "The first look only remembers");
        r.look(vec![version(1001, "Servermod", hour_ago), hud.clone()]).await;
        assert!(r.embeds().is_empty() && r.updates.asked.lock().unwrap().is_empty());

        let new_time = now - TimeDelta::minutes(2);
        r.updates
            .notes
            .lock()
            .unwrap()
            .insert(1001, Some(WorkshopChange { at: new_time + TimeDelta::seconds(3), notes: "Hotfixes usw".into() }));
        r.look(vec![version(1001, "Servermod", new_time), hud.clone()]).await;
        let told = r.embeds();
        assert!(
            told.len() == 1
                && told[0].title == "🔄 Update für Mod: Servermod"
                && told[0].description.contains("**Patch-Notes:**\nHotfixes usw")
        );
        assert_eq!(told[0].thumbnail_url.as_deref(), Some("https://images.steamusercontent.com/ugc/1001/"));
        let sent = r.hooks.sent();
        assert!(
            sent[0].0 == URL
                && sent[0].2 == ANY_SERVER
                && sent[0].1.username.as_deref() == Some("Mod Watcher")
                && sent[0].1.text.is_none()
        );
        r.look(vec![version(1001, "Servermod", new_time), hud.clone()]).await;
        assert_eq!(r.embeds().len(), 1, "once");
        let again = rig(
            BotModUpdateStore::new(store.path().map(Path::to_path_buf)),
            &clock,
            r.updates.clone(),
            r.hooks.clone(),
        );
        again.look(vec![version(1001, "Servermod", new_time), hud.clone()]).await;
        assert_eq!(r.embeds().len(), 1, "A restart of the bot does not tell it again");
        again.log.dispose();

        r.updates
            .notes
            .lock()
            .unwrap()
            .insert(1002, Some(WorkshopChange { at: hour_ago - TimeDelta::days(3), notes: "Old news".into() }));
        r.look(vec![version(1001, "Servermod", new_time), version(1002, "Enhanced HUD", now - TimeDelta::minutes(1))])
            .await;
        let e = r.embeds();
        assert!(
            e.len() == 2 && e[1].description.contains("keine Patch-Notes") && !e[1].description.contains("Old news")
        );
        r.updates.notes.lock().unwrap().remove(&1002);
        r.look(vec![version(1001, "Servermod", new_time), version(1002, "Enhanced HUD", now)]).await;
        let e = r.embeds();
        assert!(
            e.len() == 3
                && !e[2].description.contains("Patch-Notes")
                && e[2].description.contains("Alle Änderungsnotizen")
        );
        r.updates.hang.store(true, Ordering::SeqCst);
        let started = std::time::Instant::now();
        r.look(vec![version(1001, "Servermod", new_time), version(1002, "Enhanced HUD", now + TimeDelta::seconds(30))])
            .await;
        assert!(
            r.embeds().len() == 4 && started.elapsed() < Duration::from_secs(4),
            "A note that never comes is given up"
        );
        r.updates.hang.store(false, Ordering::SeqCst);

        let before = r.embeds().len();
        let current = |extra: BotModVersion| {
            vec![
                version(1001, "Servermod", new_time),
                version(1002, "Enhanced HUD", now + TimeDelta::seconds(30)),
                extra,
            ]
        };
        r.look(current(version(1003, "Late", now - TimeDelta::days(9)))).await;
        r.look(current(version(1003, "Late", now - TimeDelta::days(5)))).await;
        assert_eq!(r.embeds().len(), before, "An update that is days old is no news");

        *r.policy.lock().unwrap() = Some(Arc::new(policy(&config(|c| c.mod_updates_enabled = false))));
        let pair = |a: i64| {
            vec![
                version(1001, "Servermod", now + TimeDelta::seconds(a)),
                version(1002, "Enhanced HUD", now + TimeDelta::seconds(30)),
            ]
        };
        r.look(pair(60)).await;
        *r.policy.lock().unwrap() = Some(Arc::new(policy(&config(|c| {
            c.mod_updates_enabled = true;
            c.language = "en".into();
        }))));
        r.look(pair(60)).await;
        assert!(
            r.embeds().len() == before
                && store.load().unwrap()[&1001].time == (now + TimeDelta::seconds(60)).timestamp() as u64
        );
        r.look(pair(90)).await;
        let sent = r.hooks.sent();
        let last = sent.last().unwrap();
        assert!(r.embeds().len() == before + 1 && r.embeds().last().unwrap().title == "🔄 Update for mod: Servermod");
        assert!(last.1.username.is_none() && last.1.avatar_url.is_none());

        let before = r.embeds().len();
        *r.url.lock().unwrap() = None;
        r.look(pair(120)).await;
        *r.url.lock().unwrap() = Some(URL.into());
        r.look(pair(120)).await;
        assert_eq!(r.embeds().len(), before, "Without a webhook nothing is told, and it is not told later either");

        let before = r.embeds().len();
        let batch: Vec<BotModVersion> =
            (0..14).map(|i| version(2000 + i, &format!("Mod {i}"), now - TimeDelta::days(1))).collect();
        r.look(batch.clone()).await;
        let base = (now - TimeDelta::minutes(5)).timestamp() as u64;
        r.look(
            batch
                .into_iter()
                .map(|m| BotModVersion { time_updated: base + m.id - 2000, content_id: base + m.id - 2000, ..m })
                .collect(),
        )
        .await;
        let many: Vec<BotWebhookEmbed> = r.embeds().into_iter().skip(before).collect();
        assert!(many.len() == MAX_PER_LOOK + 1 && many.last().unwrap().title == "🔄 More mod updates");
        assert_eq!(many.last().unwrap().description, "Mod 10, Mod 11, Mod 12, Mod 13");

        // A new picture or text is no update; an older answer of Steam is none either.
        let before = r.embeds().len();
        let picture = BotModVersion {
            time_updated: (now + TimeDelta::seconds(500)).timestamp() as u64,
            ..version(1002, "Enhanced HUD", now + TimeDelta::seconds(30))
        };
        r.look(vec![picture]).await;
        assert_eq!(r.embeds().len(), before);
        let newer = version(1002, "Enhanced HUD", now + TimeDelta::seconds(600));
        r.look(vec![newer.clone()]).await;
        r.look(vec![version(1002, "Enhanced HUD", now + TimeDelta::seconds(400))]).await;
        r.look(vec![newer]).await;
        assert_eq!(r.embeds().len(), before + 1, "told once, also when Steam answers with an older version in between");
        r.look(vec![BotModVersion { content_id: 0, ..version(1002, "Enhanced HUD", now + TimeDelta::seconds(900)) }])
            .await;
        assert!(
            r.embeds().len() == before + 1
                && store.load().unwrap()[&1002].time == (now + TimeDelta::seconds(600)).timestamp() as u64
        );

        // An outdated mod is told at the very first look, a mod that is only new in the list is not.
        let fresh = rig(
            BotModUpdateStore::new(Some(folder.path().join("fresh.mod-versions"))),
            &clock,
            r.updates.clone(),
            r.hooks.clone(),
        );
        let before = r.embeds().len();
        let pending = BotModVersion { needs_update: true, ..version(3001, "Pending", now - TimeDelta::minutes(10)) };
        let newcomer = version(3002, "Newcomer", now - TimeDelta::minutes(10));
        fresh.look(vec![pending.clone(), newcomer]).await;
        assert!(r.embeds().len() == before + 1 && r.embeds().last().unwrap().title.ends_with("Pending"));
        fresh.look(vec![pending.clone()]).await;
        assert_eq!(r.embeds().len(), before + 1, "once");
        assert_eq!(
            BotModUpdateStore::new(Some(folder.path().join("fresh.mod-versions"))).load().unwrap()[&3001].told,
            pending.content_id
        );

        // The check of the launcher reaches the log through the subscription.
        let before = r.embeds().len();
        let sender = r.updates.sender.lock().unwrap().clone().unwrap();
        let _ = sender.send(Arc::new(vec![version(1001, "Servermod", now + TimeDelta::seconds(1000))]));
        tokio::time::sleep(Duration::from_millis(50)).await;
        r.log.flush(Duration::from_secs(5)).await;
        assert!(r.embeds().len() > before, "The check of the launcher reaches the log");
        r.log.dispose();
        fresh.log.dispose();
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert!(!r.log.is_listening(), "A log that is ended stops listening");
    }

    #[test]
    fn the_store_of_versions() {
        let folder = tempfile::tempdir().unwrap();
        let legacy = folder.path().join("legacy.mod-versions");
        std::fs::write(&legacy, r#"{"7":{"Content":5,"Time":6}}"#).unwrap();
        assert_eq!(
            BotModUpdateStore::new(Some(legacy)).load().unwrap()[&7],
            BotModSeen { content: 5, time: 6, told: 0 }
        );
        let other = BotModUpdateStore::new(Some(folder.path().join("sub").join("x.mod-versions")));
        assert!(other.load().is_none());
        assert!(other.save(&HashMap::from([(1, BotModSeen { content: 3, time: 2, told: 0 })])));
        assert_eq!(other.load().unwrap()[&1], BotModSeen { content: 3, time: 2, told: 0 });
        let text = std::fs::read_to_string(other.path().unwrap()).unwrap();
        assert_eq!(text, r#"{"1":{"Content":3,"Time":2,"Told":0}}"#);
        std::fs::write(other.path().unwrap(), "broken").unwrap();
        assert!(other.load().is_none(), "A broken file is a first look");
        assert!(BotModUpdateStore::new(None).save(&HashMap::new()));
    }
}
