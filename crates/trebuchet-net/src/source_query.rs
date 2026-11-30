//! Source query (A2S_INFO) of a local server: online state, players, server name, map.
//!
//! Port of `TrebuchetLib/SourceQueryReader.cs`. A background task sends `\xFF\xFF\xFF\xFFTSource Engine Query\0` over
//! UDP and keeps the last answer; [`SourceQueryReader::refresh`] parses it at most once per refresh period while the
//! server is online. Strings are null-terminated UTF-8 (a server name with an emoji is read). Like the C# reader it
//! sends no challenge: an `S2C_CHALLENGE` answer counts as offline.

use std::io;
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use tokio::net::UdpSocket;
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

/// The A2S_INFO request (C# `SourceQueryReader.REQUEST`).
pub const A2S_INFO_REQUEST: [u8; 25] = *b"\xFF\xFF\xFF\xFFTSource Engine Query\0";

/// Receive timeout Trebuchet uses for its servers (C# `ConanProcessBuilder`: 1500 ms).
pub const QUERY_TIMEOUT: Duration = Duration::from_millis(1500);

/// Refresh period Trebuchet uses for its servers (C# `ConanProcessBuilder`: 2000 ms).
pub const QUERY_REFRESH_RATE: Duration = Duration::from_millis(2000);

/// Refresh period of the C# constructor when none is given (30 s).
pub const DEFAULT_REFRESH_RATE: Duration = Duration::from_secs(30);

/// Wait after a failed query (C# `Math.Min(rate, 1000)`).
const FAILED_QUERY_DELAY: Duration = Duration::from_millis(1000);

/// Server type byte of the answer (C# `ServerTypeFlags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServerType {
    /// `d`.
    Dedicated,
    /// `l`.
    NonDedicated,
    /// `p`.
    SourceTv,
    /// Any other byte.
    Other(u8),
}

impl ServerType {
    /// The type for an answer byte.
    pub fn from_byte(byte: u8) -> Self {
        match byte {
            0x64 => Self::Dedicated,
            0x6C => Self::NonDedicated,
            0x70 => Self::SourceTv,
            other => Self::Other(other),
        }
    }
}

/// Operating system byte of the answer (C# `EnvironmentFlags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ServerEnvironment {
    /// `l`.
    Linux,
    /// `w`.
    Windows,
    /// `m`.
    Mac,
    /// `o`.
    MacOsX,
    /// Any other byte.
    Other(u8),
}

impl ServerEnvironment {
    /// The environment for an answer byte.
    pub fn from_byte(byte: u8) -> Self {
        match byte {
            0x6C => Self::Linux,
            0x77 => Self::Windows,
            0x6D => Self::Mac,
            0x6F => Self::MacOsX,
            other => Self::Other(other),
        }
    }
}

/// Visibility byte of the answer (C# `VisibilityFlags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Visibility {
    /// 0: no password.
    Public,
    /// 1: password protected.
    Private,
    /// Any other byte.
    Other(u8),
}

impl Visibility {
    /// The visibility for an answer byte.
    pub fn from_byte(byte: u8) -> Self {
        match byte {
            0 => Self::Public,
            1 => Self::Private,
            other => Self::Other(other),
        }
    }
}

/// VAC byte of the answer (C# `VACFlags`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Vac {
    /// 0.
    Unsecured,
    /// 1.
    Secured,
    /// Any other byte.
    Other(u8),
}

impl Vac {
    /// The VAC state for an answer byte.
    pub fn from_byte(byte: u8) -> Self {
        match byte {
            0 => Self::Unsecured,
            1 => Self::Secured,
            other => Self::Other(other),
        }
    }
}

/// The fields of an A2S_INFO answer the C# reader exposes (the extra data flags were never read there).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceQueryInfo {
    /// Header byte (`I` for an info answer).
    pub header: u8,
    /// Protocol version.
    pub protocol: u8,
    /// Server name.
    pub name: String,
    /// Map.
    pub map: String,
    /// Game folder.
    pub folder: String,
    /// Game name.
    pub game: String,
    /// Steam application id (16 bit).
    pub id: i16,
    /// Players online.
    pub players: u8,
    /// Player slots.
    pub max_players: u8,
    /// Bots.
    pub bots: u8,
    /// Server type.
    pub server_type: ServerType,
    /// Operating system.
    pub environment: ServerEnvironment,
    /// Password protection.
    pub visibility: Visibility,
    /// VAC.
    pub vac: Vac,
    /// Game version.
    pub version: String,
}

impl Default for SourceQueryInfo {
    /// The values of the C# `ResetResponse`.
    fn default() -> Self {
        Self {
            header: 0,
            protocol: 0,
            name: String::new(),
            map: String::new(),
            folder: String::new(),
            game: String::new(),
            id: 0,
            players: 0,
            max_players: 0,
            bots: 0,
            server_type: ServerType::Dedicated,
            environment: ServerEnvironment::Windows,
            visibility: Visibility::Public,
            vac: Vac::Unsecured,
            version: String::new(),
        }
    }
}

struct Cursor<'a> {
    bytes: &'a [u8],
    position: usize,
}

impl Cursor<'_> {
    fn byte(&mut self) -> Option<u8> {
        let byte = *self.bytes.get(self.position)?;
        self.position += 1;
        Some(byte)
    }

    fn i16(&mut self) -> Option<i16> {
        Some(i16::from_le_bytes([self.byte()?, self.byte()?]))
    }

    /// A null-terminated UTF-8 string read byte by byte (C# `ReadNullTerminatedUtf8`).
    fn string(&mut self) -> Option<String> {
        let rest = self.bytes.get(self.position..)?;
        let end = rest.iter().position(|&b| b == 0)?;
        self.position += end + 1;
        Some(String::from_utf8_lossy(&rest[..end]).into_owned())
    }
}

/// Parses an A2S_INFO answer (C# `ReadResponse`); the first four bytes (`0xFFFFFFFF`) are skipped unchecked.
/// `None` when the answer is too short.
pub fn parse_info_response(bytes: &[u8]) -> Option<SourceQueryInfo> {
    let mut cursor = Cursor { bytes, position: 4 };
    Some(SourceQueryInfo {
        header: cursor.byte()?,
        protocol: cursor.byte()?,
        name: cursor.string()?,
        map: cursor.string()?,
        folder: cursor.string()?,
        game: cursor.string()?,
        id: cursor.i16()?,
        players: cursor.byte()?,
        max_players: cursor.byte()?,
        bots: cursor.byte()?,
        server_type: ServerType::from_byte(cursor.byte()?),
        environment: ServerEnvironment::from_byte(cursor.byte()?),
        visibility: Visibility::from_byte(cursor.byte()?),
        vac: Vac::from_byte(cursor.byte()?),
        version: cursor.string()?,
    })
}

/// Queries a server in the background and exposes its state (C# `SourceQueryReader`).
pub struct SourceQueryReader {
    endpoint: SocketAddr,
    timeout: Duration,
    refresh_rate: Duration,
    answer: Arc<Mutex<Vec<u8>>>,
    running: Option<(CancellationToken, JoinHandle<()>)>,
    last_update: Option<Instant>,
    last_update_utc: Option<SystemTime>,
    online: bool,
    info: SourceQueryInfo,
}

impl SourceQueryReader {
    /// A reader for `endpoint` with a receive timeout and a refresh period; the period is at least the timeout plus
    /// 500 ms (C# constructor). Nothing is sent before [`Self::start`].
    pub fn new(endpoint: SocketAddr, timeout: Duration, refresh_rate: Duration) -> Self {
        Self {
            endpoint,
            timeout,
            refresh_rate: refresh_rate.max(timeout + Duration::from_millis(500)),
            answer: Arc::new(Mutex::new(Vec::new())),
            running: None,
            last_update: None,
            last_update_utc: None,
            online: false,
            info: SourceQueryInfo::default(),
        }
    }

    /// The reader Trebuchet uses for a local server: 127.0.0.1, 1500 ms timeout, 2000 ms period. A port out of range
    /// becomes 0, and port 0 is never queried: the server is watched without query (C# `ConanProcessBuilder`).
    pub fn for_local_port(port: i32) -> Self {
        let port = u16::try_from(port).unwrap_or(0);
        Self::new(SocketAddr::from((Ipv4Addr::LOCALHOST, port)), QUERY_TIMEOUT, QUERY_REFRESH_RATE)
    }

    /// Starts the background queries (C# `StartQueryThread`). Does nothing when already started, for port 0, or
    /// outside a tokio runtime (logged).
    pub fn start(&mut self) {
        if self.running.is_some() || self.endpoint.port() == 0 {
            return;
        }
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            tracing::warn!(endpoint = %self.endpoint, "The source query needs a tokio runtime");
            return;
        };
        let cancel = CancellationToken::new();
        let task = runtime.spawn(poll(
            self.endpoint,
            self.timeout,
            self.refresh_rate,
            Arc::clone(&self.answer),
            cancel.clone(),
        ));
        self.running = Some((cancel, task));
    }

    /// Stops the background queries (C# `StopQueryThread`).
    pub fn stop(&mut self) {
        if let Some((cancel, _)) = self.running.take() {
            cancel.cancel();
        }
    }

    /// Whether the background queries run.
    pub fn is_running(&self) -> bool {
        self.running.as_ref().is_some_and(|(_, task)| !task.is_finished())
    }

    /// Takes the last answer into the exposed state (C# `Refresh`). While online, at most once per refresh period;
    /// no answer, or an unreadable one, means offline (the other values keep their last state, as in C#).
    pub fn refresh(&mut self) {
        // Monotonic time: on the switch back from summer time local time repeats an hour and froze the player count.
        let now = Instant::now();
        if self.online && self.last_update.is_some_and(|last| now.duration_since(last) < self.refresh_rate) {
            return;
        }
        self.last_update = Some(now);
        self.last_update_utc = Some(SystemTime::now());
        let answer = self.answer.lock().unwrap_or_else(PoisonError::into_inner).clone();
        match parse_info_response(&answer) {
            Some(info) => {
                self.info = info;
                self.online = true;
            }
            None => self.online = false,
        }
    }

    /// The queried endpoint.
    pub fn endpoint(&self) -> SocketAddr {
        self.endpoint
    }

    /// The refresh period in use.
    pub fn refresh_rate(&self) -> Duration {
        self.refresh_rate
    }

    /// The server answered the last query (C# `Online`).
    pub fn online(&self) -> bool {
        self.online
    }

    /// Players online (C# `Players`).
    pub fn players(&self) -> i32 {
        i32::from(self.info.players)
    }

    /// Player slots (C# `MaxPlayers`).
    pub fn max_players(&self) -> i32 {
        i32::from(self.info.max_players)
    }

    /// Server name (C# `Name`).
    pub fn name(&self) -> &str {
        &self.info.name
    }

    /// Map (C# `Map`).
    pub fn map(&self) -> &str {
        &self.info.map
    }

    /// Every field of the last read answer (C# `Header`, `Protocol`, `Folder`, `Game`, `ID`, `Bots`, `ServerType`,
    /// `Environment`, `Visibility`, `VAC`, `Version`…).
    pub fn info(&self) -> &SourceQueryInfo {
        &self.info
    }

    /// When [`Self::refresh`] last read the answer, in UTC system time.
    pub fn last_update_utc(&self) -> Option<SystemTime> {
        self.last_update_utc
    }
}

impl Drop for SourceQueryReader {
    fn drop(&mut self) {
        self.stop();
    }
}

impl std::fmt::Debug for SourceQueryReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SourceQueryReader")
            .field("endpoint", &self.endpoint)
            .field("online", &self.online)
            .field("info", &self.info)
            .finish_non_exhaustive()
    }
}

/// The background loop (C# `ThreadLoop`): one query per period, the answer is kept; after a failure the answer is
/// cleared and the next query follows within a second.
async fn poll(
    endpoint: SocketAddr,
    timeout: Duration,
    rate: Duration,
    answer: Arc<Mutex<Vec<u8>>>,
    cancel: CancellationToken,
) {
    let local: SocketAddr =
        if endpoint.is_ipv4() { (Ipv4Addr::UNSPECIFIED, 0).into() } else { (Ipv6Addr::UNSPECIFIED, 0).into() };
    // Connected: only answers of the queried server are accepted.
    let socket = match UdpSocket::bind(local).await {
        Ok(socket) => match socket.connect(endpoint).await {
            Ok(()) => socket,
            Err(error) => {
                tracing::warn!(%endpoint, %error, "Could not start the source query");
                return;
            }
        },
        Err(error) => {
            tracing::warn!(%endpoint, %error, "Could not start the source query");
            return;
        }
    };
    let mut buffer = vec![0u8; 65_536];
    loop {
        if cancel.is_cancelled() {
            return;
        }
        let delay = match query(&socket, &mut buffer, timeout).await {
            Ok(length) => {
                *answer.lock().unwrap_or_else(PoisonError::into_inner) = buffer[..length].to_vec();
                rate
            }
            Err(_) => {
                answer.lock().unwrap_or_else(PoisonError::into_inner).clear();
                rate.min(FAILED_QUERY_DELAY)
            }
        };
        tokio::select! {
            () = cancel.cancelled() => return,
            () = tokio::time::sleep(delay) => {}
        }
    }
}

async fn query(socket: &UdpSocket, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
    socket.send(&A2S_INFO_REQUEST).await?;
    tokio::time::timeout(timeout, socket.recv(buffer)).await.map_err(|_| io::Error::from(io::ErrorKind::TimedOut))?
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An A2S_INFO answer as the C# check builds it (`CrashLauncherChecks.InfoAnswer`).
    fn info_answer(name: &str, players: u8, max_players: u8) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xFF, 0xFF, 0xFF, 0x49, 0x11];
        for text in [name, "ConanSandbox", "ConanSandbox", "Conan Exiles"] {
            bytes.extend_from_slice(text.as_bytes());
            bytes.push(0);
        }
        bytes.extend_from_slice(&0i16.to_le_bytes());
        bytes.extend_from_slice(&[players, max_players, 0, b'd', b'w', 0, 0]);
        bytes.extend_from_slice(b"1.0.0.0\0");
        bytes
    }

    async fn responder(answer: Vec<u8>) -> (SocketAddr, CancellationToken) {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        let stop = CancellationToken::new();
        let stopped = stop.clone();
        tokio::spawn(async move {
            let mut buffer = [0u8; 1500];
            loop {
                tokio::select! {
                    () = stopped.cancelled() => return,
                    received = socket.recv_from(&mut buffer) => {
                        let (length, from) = received.unwrap();
                        assert_eq!(&buffer[..length], &A2S_INFO_REQUEST);
                        socket.send_to(&answer, from).await.unwrap();
                    }
                }
            }
        });
        (address, stop)
    }

    #[test]
    fn request_bytes() {
        assert_eq!(&A2S_INFO_REQUEST[..5], &[0xFF, 0xFF, 0xFF, 0xFF, 0x54]);
        assert_eq!(&A2S_INFO_REQUEST[5..24], b"Source Engine Query");
        assert_eq!(A2S_INFO_REQUEST[24], 0);
    }

    #[test]
    fn parses_info_answers() {
        let info = parse_info_response(&info_answer("Exiles 🔥 Grüße", 3, 40)).unwrap();
        assert_eq!((info.header, info.protocol), (0x49, 0x11));
        assert_eq!(info.name, "Exiles 🔥 Grüße");
        assert_eq!(
            (info.map.as_str(), info.folder.as_str(), info.game.as_str()),
            ("ConanSandbox", "ConanSandbox", "Conan Exiles")
        );
        assert_eq!((info.players, info.max_players, info.bots), (3, 40, 0));
        assert_eq!((info.server_type, info.environment), (ServerType::Dedicated, ServerEnvironment::Windows));
        assert_eq!((info.visibility, info.vac, info.version.as_str()), (Visibility::Public, Vac::Unsecured, "1.0.0.0"));

        let full = info_answer("x", 1, 2);
        assert!(parse_info_response(&full[..full.len() - 1]).is_none(), "A cut answer is unreadable");
        assert!(parse_info_response(&[]).is_none());
        // A challenge answer (not handled, as in C#) is unreadable too.
        assert!(parse_info_response(&[0xFF, 0xFF, 0xFF, 0xFF, 0x41, 1, 2, 3, 4]).is_none());
        assert_eq!(ServerType::from_byte(b'x'), ServerType::Other(b'x'));
    }

    #[test]
    fn refresh_period_covers_the_timeout() {
        let reader =
            SourceQueryReader::new("127.0.0.1:1".parse().unwrap(), Duration::from_millis(1500), Duration::ZERO);
        assert_eq!(reader.refresh_rate(), Duration::from_millis(2000));
        assert_eq!(SourceQueryReader::for_local_port(27_015).refresh_rate(), QUERY_REFRESH_RATE);
    }

    // ConsoleHotkeyChecks (CrashLauncherChecks): a server named with an emoji answers and shows online.
    #[tokio::test]
    async fn emoji_server_name_shows_online() {
        let name = "Exiles 🔥 Grüße";
        let (address, stop) = responder(info_answer(name, 3, 40)).await;
        let mut query = SourceQueryReader::for_local_port(i32::from(address.port()));
        query.start();
        assert!(query.is_running());
        for _ in 0..50 {
            if query.online() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            query.refresh();
        }
        assert!(query.online(), "A server named with an emoji answers the query and shows online");
        assert_eq!((query.players(), query.max_players(), query.map(), query.name()), (3, 40, "ConanSandbox", name));
        assert!(query.last_update_utc().is_some());
        stop.cancel();
        query.stop();
        assert!(!query.is_running());
    }

    #[tokio::test]
    async fn silent_server_goes_offline() {
        let (address, stop) = responder(info_answer("x", 1, 10)).await;
        let mut query = SourceQueryReader::new(address, Duration::from_millis(100), Duration::from_millis(200));
        query.start();
        for _ in 0..50 {
            query.refresh();
            if query.online() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        assert!(query.online());
        stop.cancel();
        let mut offline = false;
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_millis(50)).await;
            query.refresh();
            if !query.online() {
                offline = true;
                break;
            }
        }
        assert!(offline, "No answer means offline");
        assert_eq!(query.players(), 1, "The last values stay, as in C#");
    }

    // ConsoleHotkeyChecks: a query port out of range is tolerated, the server is watched without query.
    #[tokio::test]
    async fn invalid_ports_are_never_queried() {
        let mut query = SourceQueryReader::for_local_port(270_150);
        assert_eq!(query.endpoint().port(), 0);
        query.start();
        assert!(!query.is_running());
        query.refresh();
        assert!(!query.online());

        // A closed port: no answer, offline, no crash.
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        drop(socket);
        let mut closed = SourceQueryReader::new(
            SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            Duration::from_millis(100),
            Duration::from_millis(1000),
        );
        closed.start();
        tokio::time::sleep(Duration::from_millis(300)).await;
        closed.refresh();
        assert!(!closed.online() && closed.is_running());
    }

    #[test]
    fn start_outside_a_runtime_does_nothing() {
        let mut query = SourceQueryReader::for_local_port(27_015);
        query.start();
        assert!(!query.is_running());
    }
}
