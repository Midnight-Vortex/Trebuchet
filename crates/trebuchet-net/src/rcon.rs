//! Source RCON client of a local server.
//!
//! Port of `TrebuchetLib/Rcon.cs`, `IRcon.cs`, `RConResponse.cs`, `RconPacketType.cs` and `RConTestResult.cs`:
//!
//! * TCP to the server (127.0.0.1 and the RCon port of the save), authenticated with the RCon password.
//! * 15 s timeout for every send and receive; the connection is kept 300 s after its last use, then closed.
//! * Packet: `i32 size, i32 id, i32 type, body, 0, 0` (little endian); the body is UTF-8 and `size` counts bytes.
//!   A received size outside 10–4096 is an "Invalid packet".
//! * Commands can be queued and flushed together ([`Rcon::send_many`]). The queue holds at most 256 commands and a
//!   command not sent within 60 s is dropped; [`Rcon::send_many`] keeps none of its commands after it returned.
//! * A failed connect or authentication closes the connection and releases the lock: the next call tries again. A call
//!   that is cancelled (its future dropped) closes the connection too, so no half-read answer is left behind.
//! * One client per server run: dropping it closes the connection.

use std::collections::VecDeque;
use std::io;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{Arc, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;

use crate::console::{ConsoleLogSource, PlayerSyncSchedule, parse_list_players};

/// Timeout of each send and receive (C# `Rcon.Timeout`, 15 s).
pub const RCON_TIMEOUT: Duration = Duration::from_secs(15);

/// How long an idle connection stays open after its last use (C# `Rcon.KeepAlive`, 300 s).
pub const RCON_KEEP_ALIVE: Duration = Duration::from_secs(300);

/// Longest command in UTF-8 bytes, so that its packet stays within [`MAX_PACKET_SIZE`]. A text never has more UTF-16
/// characters than UTF-8 bytes, so the C# check `data.Length > 4086` is kept as well.
pub const MAX_COMMAND_LENGTH: usize = 4086;

/// Most commands waiting in the queue; more are refused with [`RconError::QueueFull`].
pub const MAX_QUEUED_COMMANDS: usize = 256;

/// A queued command not sent within this time is dropped: a command for a moment that has passed is not sent late.
pub const MAX_QUEUE_AGE: Duration = Duration::from_secs(60);

/// Smallest valid packet size (two i32 and the two terminating zeros).
pub const MIN_PACKET_SIZE: i32 = 10;

/// Largest valid packet size, by the protocol definition.
pub const MAX_PACKET_SIZE: i32 = 4096;

/// Safety limit for the null-terminated body of an answer (the C# reader had none).
const MAX_BODY_BYTES: u64 = 64 * 1024;

/// Packet types of the Source RCON protocol (C# `RconPacketType`; two names share the value 2).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct RconPacketType(pub i32);

impl RconPacketType {
    /// `SERVERDATA_AUTH` (3).
    pub const SERVERDATA_AUTH: Self = Self(3);
    /// `SERVERDATA_AUTH_RESPONSE` (2).
    pub const SERVERDATA_AUTH_RESPONSE: Self = Self(2);
    /// `SERVERDATA_EXECCOMMAND` (2).
    pub const SERVERDATA_EXECCOMMAND: Self = Self(2);
    /// `SERVERDATA_RESPONSE_VALUE` (0).
    pub const SERVERDATA_RESPONSE_VALUE: Self = Self(0);
}

/// Errors of the RCon client; the texts are the C# exception messages where there is one.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum RconError {
    /// The command is longer than [`MAX_COMMAND_LENGTH`] (C# `ArgumentOutOfRangeException`).
    #[error("Data must be less than 4086 characters.")]
    DataTooLong,
    /// [`MAX_QUEUED_COMMANDS`] are already waiting (not in C#, whose queue had no limit).
    #[error("Too many RCon commands are waiting to be sent.")]
    QueueFull,
    /// The answer announced a size outside 10–4096.
    #[error("Invalid packet received (size=10<{0}<4096)")]
    InvalidPacketSize(i32),
    /// The byte after the body was not 0.
    #[error("Invalid packet received ({0})")]
    InvalidPacketTerminator(u8),
    /// The body had no terminating zero within 64 KiB (not in C#, which read without a limit).
    #[error("Invalid packet received (body too long)")]
    BodyTooLong,
    /// The server answered with id -1: wrong password (also for a command, as in C#).
    #[error("Authentication failed.")]
    AuthenticationFailed,
    /// No connection, send or answer within the timeout.
    #[error("The RCon request timed out.")]
    Timeout,
    /// Socket error (connection refused, reset, closed…).
    #[error("{message}")]
    Io {
        /// Kind of the socket error.
        kind: io::ErrorKind,
        /// Message of the socket error.
        message: String,
    },
}

impl From<io::Error> for RconError {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::TimedOut {
            return Self::Timeout;
        }
        Self::Io { kind: error.kind(), message: error.to_string() }
    }
}

/// Answer to one RCon packet (C# `RConResponse`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RconResponse {
    /// Id of the answered packet; -1 when the answer could not be read.
    pub id: i32,
    /// The body, or the error message.
    pub response: String,
    /// The error when the answer could not be read.
    pub error: Option<RconError>,
}

impl RconResponse {
    /// A read answer.
    pub fn new(id: i32, response: impl Into<String>) -> Self {
        Self { id, response: response.into(), error: None }
    }

    /// A failed answer; its text is the error message.
    pub fn from_error(id: i32, error: RconError) -> Self {
        Self { id, response: error.to_string(), error: Some(error) }
    }

    /// The empty answer (C# `RConResponse.Empty`): id -1 and no text.
    pub fn empty() -> Self {
        Self::new(-1, String::new())
    }

    /// Id -1 and no text (C# `IsEmpty`).
    pub fn is_empty(&self) -> bool {
        self.id == -1 && self.response.is_empty()
    }

    /// Read without error.
    pub fn is_ok(&self) -> bool {
        self.error.is_none()
    }
}

/// Answer of one running server to a test message sent from a server save (C# `RConTestResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RconTestResult {
    /// Server instance.
    pub instance: i32,
    /// The sent command (broadcast method and expanded text).
    pub command: String,
    /// The answer of the server.
    pub response: String,
    /// The error, when the command failed.
    pub error: Option<RconError>,
    /// False when the server runs without RCon (RCon was off when it started).
    pub rcon_connected: bool,
}

/// An RCon answer as the console shows it (C# logs it with `TrebSource=RCon` and the instance).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RconLogEntry {
    /// Server instance (C# `SetContext("instance", …)`).
    pub instance: Option<i32>,
    /// Id of the answered packet (-1 for a failed read).
    pub id: i32,
    /// The answer text or the error message.
    pub message: String,
    /// Logged as error (the answer could not be read).
    pub is_error: bool,
}

impl RconLogEntry {
    /// Console source of these entries.
    pub fn treb_source(&self) -> ConsoleLogSource {
        ConsoleLogSource::RCon
    }
}

/// Receives the answers logged by an [`Rcon`] client.
pub type RconLogSink = Arc<dyn Fn(RconLogEntry) + Send + Sync>;

/// Whether a port number can be used for an endpoint (C# `IsValidPort`: 0–65535).
pub fn is_valid_port(port: i32) -> bool {
    (0..=65_535).contains(&port)
}

struct Packet {
    id: i32,
    kind: RconPacketType,
    body: String,
}

/// A queued command and when it was queued.
struct Queued {
    packet: Packet,
    at: Instant,
}

impl Packet {
    /// Size, id, type, UTF-8 body and two zero bytes; the size counts bytes, not characters.
    fn encode(&self) -> Vec<u8> {
        let body = self.body.as_bytes();
        let mut bytes = Vec::with_capacity(body.len() + 14);
        bytes.extend_from_slice(&(body.len() as i32 + 10).to_le_bytes());
        bytes.extend_from_slice(&self.id.to_le_bytes());
        bytes.extend_from_slice(&self.kind.0.to_le_bytes());
        bytes.extend_from_slice(body);
        bytes.extend_from_slice(&[0, 0]);
        bytes
    }
}

#[derive(Default)]
struct Connection {
    stream: Option<BufReader<TcpStream>>,
    generation: u64,
    keep_alive: Option<CancellationToken>,
}

impl Connection {
    fn close(&mut self) {
        self.stream = None;
        if let Some(timer) = self.keep_alive.take() {
            timer.cancel();
        }
    }
}

/// Holds the connection lock for one call; closes the connection unless the call completed (error, or future dropped).
struct Exchange<'a> {
    connection: tokio::sync::MutexGuard<'a, Connection>,
    completed: bool,
}

impl Drop for Exchange<'_> {
    fn drop(&mut self) {
        if !self.completed {
            self.connection.close();
        }
    }
}

/// Removes the commands of one [`Rcon::send_many`] call from the queue when the call ends, however it ends (error,
/// failed answer, future dropped): what it did not send is never sent by a later flush.
struct Unqueue<'a> {
    queue: &'a std::sync::Mutex<VecDeque<Queued>>,
    ids: &'a [i32],
}

impl Drop for Unqueue<'_> {
    fn drop(&mut self) {
        let mut queue = self.queue.lock().unwrap_or_else(PoisonError::into_inner);
        queue.retain(|queued| !self.ids.contains(&queued.packet.id));
    }
}

/// Source RCON client of one server run (C# `Rcon`, interface `IRcon`).
pub struct Rcon {
    endpoint: SocketAddr,
    password: String,
    timeout: Duration,
    keep_alive: Duration,
    instance: Option<i32>,
    log_sink: Option<RconLogSink>,
    next_id: AtomicI32,
    queue: std::sync::Mutex<VecDeque<Queued>>,
    queue_max_age: Duration,
    connection: Arc<Mutex<Connection>>,
    dropped: CancellationToken,
}

impl Rcon {
    /// A client for `endpoint`; nothing is connected before the first command.
    pub fn new(endpoint: SocketAddr, password: impl Into<String>) -> Self {
        Self {
            endpoint,
            password: password.into(),
            timeout: RCON_TIMEOUT,
            keep_alive: RCON_KEEP_ALIVE,
            instance: None,
            log_sink: None,
            next_id: AtomicI32::new(0),
            queue: std::sync::Mutex::new(VecDeque::new()),
            queue_max_age: MAX_QUEUE_AGE,
            connection: Arc::new(Mutex::new(Connection::default())),
            dropped: CancellationToken::new(),
        }
    }

    /// A client for the RCon port of a local server (127.0.0.1), or `None` when the port is out of range: the server
    /// is then watched without RCon (C# `ConanProcessBuilder.BuildServer`).
    pub fn for_local_port(port: i32, password: impl Into<String>) -> Option<Self> {
        let port = u16::try_from(port).ok()?;
        Some(Self::new(SocketAddr::from((Ipv4Addr::LOCALHOST, port)), password))
    }

    /// Sets the send and receive timeout (C# `Timeout`, default 15 s).
    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Sets how long an idle connection stays open (C# `KeepAlive`, default 300 s).
    pub fn with_keep_alive(mut self, keep_alive: Duration) -> Self {
        self.keep_alive = keep_alive;
        self
    }

    /// Tags the logged answers with the server instance (C# `SetContext("instance", …)`).
    pub fn with_instance(mut self, instance: i32) -> Self {
        self.instance = Some(instance);
        self
    }

    /// Sends every logged answer to `sink` as well (the console's RCon lines).
    pub fn with_log_sink(mut self, sink: RconLogSink) -> Self {
        self.log_sink = Some(sink);
        self
    }

    /// The server endpoint (C# `EndPoint`).
    pub fn endpoint(&self) -> SocketAddr {
        self.endpoint
    }

    /// The server instance set with [`Self::with_instance`].
    pub fn instance(&self) -> Option<i32> {
        self.instance
    }

    /// Number of queued commands not sent yet (without those waiting longer than [`MAX_QUEUE_AGE`]).
    pub fn queued(&self) -> usize {
        self.pending().len()
    }

    /// Whether a connection is open (it may still turn out closed by the server at the next command).
    pub async fn is_connected(&self) -> bool {
        self.connection.lock().await.stream.is_some()
    }

    /// Sends one command and reads its answer (C# `Send(string)`).
    ///
    /// `Err` when the command is too long or connecting/authenticating failed (C# exceptions); a failed send or
    /// read is an `Ok` answer with [`RconResponse::error`] set, and closes the connection.
    pub async fn send(&self, data: &str) -> Result<RconResponse, RconError> {
        check_command(data)?;
        let packet = self.command_packet(data);
        let mut exchange = self.lock().await;
        self.ensure_connected(&mut exchange.connection).await?;
        let response = self.exchange(&mut exchange.connection, &packet).await;
        if response.error.is_some() {
            exchange.connection.close();
        } else {
            self.schedule_disconnect(&mut exchange.connection);
        }
        exchange.completed = true;
        Ok(response)
    }

    /// Queues a command for [`Self::flush_queue`] and returns its packet id (C# `QueueData`). Refused when
    /// [`MAX_QUEUED_COMMANDS`] are waiting.
    pub fn queue_data(&self, data: &str) -> Result<i32, RconError> {
        check_command(data)?;
        let mut queue = self.pending();
        if queue.len() >= MAX_QUEUED_COMMANDS {
            return Err(RconError::QueueFull);
        }
        let packet = self.command_packet(data);
        let id = packet.id;
        queue.push_back(Queued { packet, at: Instant::now() });
        Ok(id)
    }

    /// Sends the queued commands over one connection (C# `FlushQueue`). Stops at the first failed answer. When
    /// connecting fails the commands stay queued for the next attempt, but no longer than [`MAX_QUEUE_AGE`].
    pub async fn flush_queue(&self) -> Result<Vec<RconResponse>, RconError> {
        if self.pending().is_empty() {
            return Ok(Vec::new());
        }
        let mut exchange = self.lock().await;
        self.ensure_connected(&mut exchange.connection).await?;
        // Commands that waited too long (also for the connection) are dropped now, before anything is sent.
        drop(self.pending());
        let mut responses = Vec::new();
        loop {
            let Some(Queued { packet, .. }) = self.queue().pop_front() else { break };
            let response = self.exchange(&mut exchange.connection, &packet).await;
            let failed = response.error.is_some();
            responses.push(response);
            if failed {
                exchange.connection.close();
                break;
            }
        }
        if exchange.connection.stream.is_some() {
            self.schedule_disconnect(&mut exchange.connection);
        }
        exchange.completed = true;
        Ok(responses)
    }

    /// Queues several commands and flushes them together (C# `Send(IEnumerable<string>)`). Answers are in the order
    /// of the commands; a command without a matching answer (also a failed one, as in C#) gets [`RconResponse::empty`].
    ///
    /// Unlike C#, every command is checked before any is queued, and when the call returns (or is dropped) none of its
    /// commands stays queued: one that was not sent (connection refused, an earlier answer failed) is never sent later,
    /// so a caller that tries again sends each command once.
    pub async fn send_many<I, S>(&self, data: I) -> Result<Vec<RconResponse>, RconError>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<str>,
    {
        let commands: Vec<S> = data.into_iter().collect();
        for command in &commands {
            check_command(command.as_ref())?;
        }
        let ids: Vec<i32> = {
            let mut queue = self.pending();
            if queue.len() + commands.len() > MAX_QUEUED_COMMANDS {
                return Err(RconError::QueueFull);
            }
            let at = Instant::now();
            commands
                .iter()
                .map(|command| {
                    let packet = self.command_packet(command.as_ref());
                    let id = packet.id;
                    queue.push_back(Queued { packet, at });
                    id
                })
                .collect()
        };
        let _unqueue = Unqueue { queue: &self.queue, ids: &ids };
        let responses = self.flush_queue().await?;
        Ok(ids
            .iter()
            .map(|id| responses.iter().find(|r| r.id == *id).cloned().unwrap_or_else(RconResponse::empty))
            .collect())
    }

    /// Connects and authenticates unless connected (C# `Connect`).
    pub async fn connect(&self) -> Result<(), RconError> {
        let mut exchange = self.lock().await;
        self.ensure_connected(&mut exchange.connection).await?;
        exchange.completed = true;
        Ok(())
    }

    /// Closes the connection (C# `Disconnect`); the next command connects again.
    pub async fn disconnect(&self) {
        self.connection.lock().await.close();
    }

    /// Asks the connected players with `ListPlayers` (5 s timeout) and returns their names (C# `SyncPlayersAsync`).
    pub async fn list_players(&self) -> Result<Vec<String>, RconError> {
        let response = tokio::time::timeout(PlayerSyncSchedule::REQUEST_TIMEOUT, self.send("ListPlayers"))
            .await
            .map_err(|_| RconError::Timeout)??;
        match response.error {
            Some(error) => Err(error),
            None => Ok(parse_list_players(&response.response)),
        }
    }

    fn queue(&self) -> MutexGuard<'_, VecDeque<Queued>> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The queue without the commands that waited longer than the maximum age (they are dropped and logged).
    fn pending(&self) -> MutexGuard<'_, VecDeque<Queued>> {
        let mut queue = self.queue();
        let before = queue.len();
        // Commands are queued in time order: the expired ones are at the front.
        while queue.front().is_some_and(|queued| queued.at.elapsed() > self.queue_max_age) {
            queue.pop_front();
        }
        let dropped = before - queue.len();
        if dropped > 0 {
            tracing::warn!(
                treb_source = "RCon",
                instance = ?self.instance,
                "{dropped} queued RCon command(s) dropped: not sent within {} s",
                self.queue_max_age.as_secs()
            );
        }
        queue
    }

    async fn lock(&self) -> Exchange<'_> {
        Exchange { connection: self.connection.lock().await, completed: false }
    }

    /// A command packet with the next id; the command must have passed [`check_command`].
    fn command_packet(&self, data: &str) -> Packet {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        Packet { id, kind: RconPacketType::SERVERDATA_EXECCOMMAND, body: data.to_owned() }
    }

    async fn ensure_connected(&self, connection: &mut Connection) -> Result<(), RconError> {
        if connection.stream.is_some() {
            return Ok(());
        }
        connection.close();
        let stream = tokio::time::timeout(self.timeout, TcpStream::connect(self.endpoint))
            .await
            .map_err(|_| RconError::Timeout)??;
        let _ = stream.set_nodelay(true);
        connection.stream = Some(BufReader::new(stream));
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        let auth = Packet { id, kind: RconPacketType::SERVERDATA_AUTH, body: self.password.clone() };
        match self.exchange(connection, &auth).await.error {
            Some(error) => Err(error),
            None => Ok(()),
        }
    }

    /// Writes a packet and reads one answer; every result is logged (C# `RConSend` + `RConReceive`).
    async fn exchange(&self, connection: &mut Connection, packet: &Packet) -> RconResponse {
        let response = match connection.stream.as_mut() {
            None => RconResponse::from_error(
                -1,
                RconError::Io { kind: io::ErrorKind::NotConnected, message: "Not connected".to_owned() },
            ),
            Some(stream) => {
                let bytes = packet.encode();
                let write = tokio::time::timeout(self.timeout, async {
                    stream.write_all(&bytes).await?;
                    stream.flush().await
                })
                .await;
                match write {
                    Err(_) => RconResponse::from_error(-1, RconError::Timeout),
                    Ok(Err(error)) => RconResponse::from_error(-1, error.into()),
                    Ok(Ok(())) => match tokio::time::timeout(self.timeout, read_packet(stream)).await {
                        Err(_) => RconResponse::from_error(-1, RconError::Timeout),
                        Ok(Err(error)) => RconResponse::from_error(-1, error),
                        Ok(Ok(response)) => response,
                    },
                }
            }
        };
        self.log_response(&response);
        response
    }

    /// Closes the connection when it stays unused for the keep-alive time (C# `AutoDisconnect`).
    fn schedule_disconnect(&self, connection: &mut Connection) {
        if let Some(previous) = connection.keep_alive.take() {
            previous.cancel();
        }
        connection.generation = connection.generation.wrapping_add(1);
        let generation = connection.generation;
        let timer = self.dropped.child_token();
        connection.keep_alive = Some(timer.clone());
        let shared = Arc::downgrade(&self.connection);
        let keep_alive = self.keep_alive;
        tokio::spawn(async move {
            tokio::select! {
                () = timer.cancelled() => {}
                () = tokio::time::sleep(keep_alive) => {
                    if let Some(shared) = shared.upgrade() {
                        let mut connection = shared.lock().await;
                        if connection.generation == generation {
                            connection.close();
                        }
                    }
                }
            }
        });
    }

    fn log_response(&self, response: &RconResponse) {
        if response.is_empty() {
            return;
        }
        match &response.error {
            Some(error) => tracing::error!(
                treb_source = "RCon",
                instance = ?self.instance,
                %error,
                "{}",
                response.response
            ),
            None => tracing::info!(treb_source = "RCon", instance = ?self.instance, "{}", response.response),
        }
        if let Some(sink) = &self.log_sink {
            sink(RconLogEntry {
                instance: self.instance,
                id: response.id,
                message: response.response.clone(),
                is_error: response.error.is_some(),
            });
        }
    }
}

impl Drop for Rcon {
    fn drop(&mut self) {
        // Ends the keep-alive timers; the connection closes with the last reference to it.
        self.dropped.cancel();
    }
}

impl std::fmt::Debug for Rcon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Rcon")
            .field("endpoint", &self.endpoint)
            .field("timeout", &self.timeout)
            .field("keep_alive", &self.keep_alive)
            .field("instance", &self.instance)
            .finish_non_exhaustive()
    }
}

/// Refuses a command whose packet would be larger than the protocol allows: more than [`MAX_COMMAND_LENGTH`] UTF-8
/// bytes (the packet carries UTF-8). This also refuses everything C# refused (more than 4086 UTF-16 characters), since
/// a text never has more UTF-16 characters than UTF-8 bytes.
fn check_command(data: &str) -> Result<(), RconError> {
    if data.len() > MAX_COMMAND_LENGTH {
        return Err(RconError::DataTooLong);
    }
    Ok(())
}

/// Reads one answer packet (C# `EvaluateRconResponse`): size, id, type, null-terminated UTF-8 body, terminator.
async fn read_packet<R>(reader: &mut BufReader<R>) -> Result<RconResponse, RconError>
where
    R: AsyncRead + Unpin,
{
    let size = reader.read_i32_le().await?;
    // A packet can never be larger than 4096 bytes and never smaller than 10, by the protocol definition.
    if !(MIN_PACKET_SIZE..=MAX_PACKET_SIZE).contains(&size) {
        return Err(RconError::InvalidPacketSize(size));
    }
    let id = reader.read_i32_le().await?;
    let _kind = reader.read_i32_le().await?;
    let mut body = Vec::new();
    (&mut *reader).take(MAX_BODY_BYTES + 1).read_until(0, &mut body).await?;
    match body.last() {
        Some(0) => {
            body.pop();
        }
        _ if body.len() as u64 > MAX_BODY_BYTES => return Err(RconError::BodyTooLong),
        _ => return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into()),
    }
    let code = reader.read_u8().await?;
    if code != 0 {
        return Err(RconError::InvalidPacketTerminator(code));
    }
    if id == -1 {
        return Err(RconError::AuthenticationFailed);
    }
    Ok(RconResponse::new(id, String::from_utf8_lossy(&body)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex as StdMutex;
    use tokio::net::TcpListener;

    /// Reads one packet as a server: (id, type, body).
    async fn read_raw(stream: &mut TcpStream) -> io::Result<(i32, i32, String)> {
        let size = stream.read_i32_le().await?;
        let mut packet = vec![0u8; size as usize];
        stream.read_exact(&mut packet).await?;
        let id = i32::from_le_bytes(packet[0..4].try_into().unwrap());
        let kind = i32::from_le_bytes(packet[4..8].try_into().unwrap());
        assert_eq!(&packet[packet.len() - 2..], &[0, 0]);
        Ok((id, kind, String::from_utf8(packet[8..packet.len() - 2].to_vec()).unwrap()))
    }

    async fn write_raw(stream: &mut TcpStream, id: i32, kind: i32, body: &str) {
        let packet = Packet { id, kind: RconPacketType(kind), body: body.to_owned() };
        stream.write_all(&packet.encode()).await.unwrap();
    }

    /// Accepts one connection, authenticates it and answers every command with `answer(body)`.
    async fn serve(listener: &TcpListener, answer: impl Fn(&str) -> String) -> TcpStream {
        let (mut stream, _) = listener.accept().await.unwrap();
        let (id, kind, password) = read_raw(&mut stream).await.unwrap();
        assert_eq!((kind, password.as_str()), (3, "secret"));
        write_raw(&mut stream, id, 2, "").await;
        while let Ok((id, kind, body)) = read_raw(&mut stream).await {
            assert_eq!(kind, 2);
            write_raw(&mut stream, id, 0, &answer(&body)).await;
        }
        stream
    }

    /// Keeps a local port reserved without listening: connections are refused, no real server is contacted.
    fn reserved_port() -> (tokio::net::TcpSocket, SocketAddr) {
        let socket = tokio::net::TcpSocket::new_v4().unwrap();
        socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
        let address = socket.local_addr().unwrap();
        (socket, address)
    }

    #[test]
    fn packets_count_utf8_bytes() {
        let packet = Packet { id: 7, kind: RconPacketType::SERVERDATA_EXECCOMMAND, body: "Grüße 😀".to_owned() };
        let bytes = packet.encode();
        let body_len = "Grüße 😀".len();
        assert_eq!(i32::from_le_bytes(bytes[0..4].try_into().unwrap()), body_len as i32 + 10);
        assert_eq!(bytes.len(), body_len + 14);
        assert_eq!(&bytes[4..8], &7i32.to_le_bytes());
        assert_eq!(&bytes[8..12], &2i32.to_le_bytes());
        assert_eq!(&bytes[bytes.len() - 2..], &[0, 0]);
    }

    #[test]
    fn ports_out_of_range_give_no_client() {
        // ConsoleHotkeyChecks: "A server with a query or RCon port out of range is watched without them".
        assert!(Rcon::for_local_port(99_999, "x").is_none());
        assert!(Rcon::for_local_port(-1, "x").is_none());
        let rcon = Rcon::for_local_port(25_575, "x").unwrap();
        assert_eq!(rcon.endpoint(), "127.0.0.1:25575".parse().unwrap());
        assert!(is_valid_port(0) && is_valid_port(65_535) && !is_valid_port(65_536));
    }

    #[tokio::test]
    async fn too_long_commands_are_refused() {
        let rcon = Rcon::new("127.0.0.1:1".parse().unwrap(), "x");
        assert_eq!(rcon.send(&"x".repeat(4087)).await, Err(RconError::DataTooLong));
        assert_eq!(rcon.queue_data(&"😀".repeat(2044)), Err(RconError::DataTooLong), "4088 UTF-16 units");
        assert_eq!(rcon.queued(), 0);
    }

    #[tokio::test]
    async fn command_length_counts_utf8_bytes() {
        let rcon = Rcon::new("127.0.0.1:1".parse().unwrap(), "x");
        // 2044 UTF-16 characters (the C# check let them pass) but 4088 UTF-8 bytes: the packet would be too large.
        assert_eq!(rcon.send(&"ü".repeat(2044)).await, Err(RconError::DataTooLong));
        assert_eq!(rcon.queue_data(&"ü".repeat(2044)), Err(RconError::DataTooLong));
        assert_eq!(rcon.queue_data(&"€".repeat(1400)), Err(RconError::DataTooLong), "4200 bytes");
        assert_eq!(rcon.queued(), 0);
        for longest in ["ü".repeat(2043), "x".repeat(4086), "😀".repeat(1021)] {
            assert!(rcon.queue_data(&longest).is_ok(), "{} bytes", longest.len());
            assert!(longest.len() as i32 + 10 <= MAX_PACKET_SIZE);
        }
        assert_eq!(rcon.queued(), 3);
    }

    #[tokio::test]
    async fn send_many_checks_every_command_before_queueing() {
        let rcon = Rcon::new("127.0.0.1:1".parse().unwrap(), "x");
        let too_long = "x".repeat(4087);
        assert_eq!(rcon.send_many(["a", too_long.as_str()]).await, Err(RconError::DataTooLong));
        assert_eq!(rcon.queued(), 0, "\"a\" is not left behind for the next flush");
    }

    #[tokio::test]
    async fn send_many_leaves_nothing_queued_when_the_server_is_unreachable() {
        let (_holder, address) = reserved_port();
        let rcon = Rcon::new(address, "test");
        rcon.queue_data("queued before").unwrap();
        for _ in 0..3 {
            let result = tokio::time::timeout(Duration::from_secs(4), rcon.send_many(["a", "b"])).await.unwrap();
            assert!(matches!(result, Err(RconError::Io { kind: io::ErrorKind::ConnectionRefused, .. })), "{result:?}");
            assert_eq!(rcon.queued(), 1, "A retrying caller does not pile up duplicates; queue_data keeps its command");
        }
    }

    #[tokio::test]
    async fn send_many_drops_what_a_failed_flush_did_not_send() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let received = Arc::new(StdMutex::new(Vec::new()));
        let seen = Arc::clone(&received);
        tokio::spawn(async move {
            let (mut first, _) = listener.accept().await.unwrap();
            let (auth, _, _) = read_raw(&mut first).await.unwrap();
            write_raw(&mut first, auth, 2, "").await;
            let (id, _, body) = read_raw(&mut first).await.unwrap();
            seen.lock().unwrap().push(body.clone());
            write_raw(&mut first, id, 0, &body.to_uppercase()).await;
            let (_, _, body) = read_raw(&mut first).await.unwrap();
            seen.lock().unwrap().push(body);
            first.write_all(&5i32.to_le_bytes()).await.unwrap();
            serve(&listener, move |body| {
                seen.lock().unwrap().push(body.to_owned());
                "fine".to_owned()
            })
            .await;
        });
        let rcon = Rcon::new(address, "secret").with_timeout(Duration::from_secs(5));
        let answers = rcon.send_many(["first", "second", "third"]).await.unwrap();
        assert_eq!(answers[0].response, "FIRST");
        assert!(answers[1].is_empty() && answers[2].is_empty(), "{answers:?}");
        assert_eq!(rcon.queued(), 0, "\"third\" was reported as not answered and is not sent later");
        assert_eq!(rcon.send("fourth").await.unwrap().response, "fine");
        assert!(rcon.flush_queue().await.unwrap().is_empty());
        assert_eq!(*received.lock().unwrap(), ["first", "second", "fourth"]);
    }

    #[tokio::test]
    async fn the_queue_has_a_size_and_an_age_limit() {
        let mut rcon = Rcon::new("127.0.0.1:1".parse().unwrap(), "x");
        rcon.queue_max_age = Duration::from_millis(100);
        rcon.queue_data("stale").unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(rcon.queued(), 0, "A command that waited too long is dropped");

        rcon.queue_max_age = MAX_QUEUE_AGE;
        for index in 0..MAX_QUEUED_COMMANDS {
            rcon.queue_data(&format!("command {index}")).unwrap();
        }
        assert_eq!(rcon.queue_data("one more"), Err(RconError::QueueFull));
        assert_eq!(rcon.send_many(["more"]).await, Err(RconError::QueueFull));
        assert_eq!(rcon.queued(), MAX_QUEUED_COMMANDS);
    }

    #[tokio::test]
    async fn stale_commands_are_not_sent_by_a_later_flush() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let received = Arc::new(StdMutex::new(Vec::new()));
        let seen = Arc::clone(&received);
        tokio::spawn(async move {
            serve(&listener, move |body| {
                seen.lock().unwrap().push(body.to_owned());
                "ok".to_owned()
            })
            .await
        });
        let mut rcon = Rcon::new(address, "secret");
        rcon.queue_max_age = Duration::from_millis(100);
        rcon.queue_data("stale").unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        rcon.queue_data("fresh").unwrap();
        let answers = rcon.flush_queue().await.unwrap();
        assert_eq!(answers.len(), 1);
        assert_eq!(*received.lock().unwrap(), ["fresh"]);
    }

    // ModListDisplayChecks --console-checks, RunIo: refused connections release the lock.
    #[tokio::test]
    async fn refused_connections_release_the_lock_and_keep_the_queue() {
        let (_holder, address) = reserved_port();
        let rcon = Rcon::new(address, "test");
        for _ in 0..2 {
            let result = tokio::time::timeout(Duration::from_secs(4), rcon.send("test")).await.unwrap();
            assert!(
                matches!(result, Err(RconError::Io { kind: io::ErrorKind::ConnectionRefused, .. })),
                "Failed RCON connection releases lock for retry: {result:?}"
            );
        }
        rcon.queue_data("test").unwrap();
        for _ in 0..2 {
            let result = tokio::time::timeout(Duration::from_secs(4), rcon.flush_queue()).await.unwrap();
            assert!(result.is_err(), "Failed queued RCON connection releases lock");
            assert_eq!(rcon.queued(), 1, "...and retains pending commands");
        }
        assert!(!rcon.is_connected().await);
    }

    // ModListDisplayChecks --console-checks, RunIo: a refused authentication, then a successful retry.
    #[tokio::test]
    async fn authentication_failure_then_retry() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let server = tokio::spawn(async move {
            {
                let (mut rejected, _) = listener.accept().await.unwrap();
                read_raw(&mut rejected).await.unwrap();
                write_raw(&mut rejected, -1, 2, "").await;
            }
            let (mut accepted, _) = listener.accept().await.unwrap();
            let (auth, _, _) = read_raw(&mut accepted).await.unwrap();
            write_raw(&mut accepted, auth, 2, "").await;
            let (id, _, body) = read_raw(&mut accepted).await.unwrap();
            assert_eq!(body, "ListPlayers", "Wrong RCON command payload");
            write_raw(&mut accepted, id, 0, "Test player").await;
        });
        let rcon = Rcon::new(address, "test").with_timeout(Duration::from_secs(2));
        let rejected = rcon.send("ListPlayers").await;
        assert_eq!(rejected, Err(RconError::AuthenticationFailed));
        assert_eq!(RconError::AuthenticationFailed.to_string(), "Authentication failed.");
        let reply = rcon.send("ListPlayers").await.unwrap();
        assert!(reply.is_ok() && reply.response == "Test player", "Retry reconnects and authenticates: {reply:?}");
        tokio::time::timeout(Duration::from_secs(8), server).await.unwrap().unwrap();
    }

    // ConsoleHotkeyChecks (CrashLauncherChecks): an answer naming a player with an emoji is read.
    #[tokio::test]
    async fn utf8_answers_and_commands() {
        const PLAYERS: &str = "Idx | Char name | Player name\n0 | Conan | Bob 🔥\n";
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let received = Arc::new(StdMutex::new(Vec::new()));
        let seen = Arc::clone(&received);
        let server = tokio::spawn(async move {
            serve(&listener, move |body| {
                seen.lock().unwrap().push(body.to_owned());
                if body == "ListPlayers" { PLAYERS.to_owned() } else { format!("echo {body}") }
            })
            .await;
        });
        let rcon = Rcon::new(address, "secret").with_timeout(Duration::from_secs(5));
        let response = rcon.send("ListPlayers").await.unwrap();
        assert!(response.is_ok() && response.response == PLAYERS, "{response:?}");
        let greeting = rcon.send("broadcast Grüße 😀").await.unwrap();
        assert_eq!(greeting.response, "echo broadcast Grüße 😀");
        assert_eq!(rcon.list_players().await.unwrap(), ["Bob 🔥"]);
        assert_eq!(received.lock().unwrap().len(), 3, "One connection serves every command");
        drop(rcon);
        tokio::time::timeout(Duration::from_secs(5), server).await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn queued_commands_are_flushed_together() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { serve(&listener, |body| body.to_uppercase()).await });
        let entries = Arc::new(StdMutex::new(Vec::new()));
        let log = Arc::clone(&entries);
        let rcon = Rcon::new(address, "secret")
            .with_instance(2)
            .with_log_sink(Arc::new(move |entry: RconLogEntry| log.lock().unwrap().push(entry)));
        let answers = rcon.send_many(["first", "second", "third"]).await.unwrap();
        let texts: Vec<&str> = answers.iter().map(|a| a.response.as_str()).collect();
        assert_eq!(texts, ["FIRST", "SECOND", "THIRD"]);
        assert_eq!(answers[0].id, 0);
        assert!(rcon.flush_queue().await.unwrap().is_empty());
        let entries = entries.lock().unwrap();
        assert_eq!(entries.len(), 4, "The authentication answer and every command answer are logged");
        assert!(entries.iter().all(|e| e.instance == Some(2) && !e.is_error));
        assert_eq!(entries[3].message, "THIRD");
    }

    #[tokio::test]
    async fn invalid_packets_close_the_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut first, _) = listener.accept().await.unwrap();
            let (auth, _, _) = read_raw(&mut first).await.unwrap();
            write_raw(&mut first, auth, 2, "").await;
            read_raw(&mut first).await.unwrap();
            first.write_all(&5i32.to_le_bytes()).await.unwrap();
            let mut second = serve(&listener, |_| "fine".to_owned()).await;
            let _ = second.shutdown().await;
        });
        let rcon = Rcon::new(address, "secret");
        let bad = rcon.send("one").await.unwrap();
        assert_eq!(bad.error, Some(RconError::InvalidPacketSize(5)));
        assert_eq!(bad.response, "Invalid packet received (size=10<5<4096)");
        assert_eq!(bad.id, -1);
        assert!(!rcon.is_connected().await);
        assert_eq!(rcon.send("two").await.unwrap().response, "fine", "The next command connects again");
    }

    #[tokio::test]
    async fn bad_terminator_and_timeout() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (auth, _, _) = read_raw(&mut stream).await.unwrap();
            write_raw(&mut stream, auth, 2, "").await;
            let (id, _, _) = read_raw(&mut stream).await.unwrap();
            let mut packet = Packet { id, kind: RconPacketType(0), body: "x".to_owned() }.encode();
            *packet.last_mut().unwrap() = 7;
            stream.write_all(&packet).await.unwrap();
            let (mut silent, _) = listener.accept().await.unwrap();
            let (auth, _, _) = read_raw(&mut silent).await.unwrap();
            write_raw(&mut silent, auth, 2, "").await;
            // Never answers the command.
            let _ = read_raw(&mut silent).await;
            tokio::time::sleep(Duration::from_secs(5)).await;
        });
        let rcon = Rcon::new(address, "secret").with_timeout(Duration::from_millis(300));
        assert_eq!(rcon.send("one").await.unwrap().error, Some(RconError::InvalidPacketTerminator(7)));
        let started = std::time::Instant::now();
        assert_eq!(rcon.send("two").await.unwrap().error, Some(RconError::Timeout));
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(!rcon.is_connected().await);
    }

    #[tokio::test]
    async fn idle_connections_close_after_the_keep_alive() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let (closed_tx, closed_rx) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            let stream = serve(&listener, |_| "ok".to_owned()).await;
            let _ = closed_tx.send(());
            drop(stream);
        });
        let rcon = Rcon::new(address, "secret").with_keep_alive(Duration::from_millis(300));
        rcon.send("one").await.unwrap();
        tokio::time::sleep(Duration::from_millis(150)).await;
        rcon.send("two").await.unwrap();
        assert!(rcon.is_connected().await, "Each use restarts the keep-alive time");
        tokio::time::timeout(Duration::from_secs(3), closed_rx).await.unwrap().unwrap();
        assert!(!rcon.is_connected().await, "The idle connection was closed");
    }

    #[tokio::test]
    async fn cancelled_calls_close_the_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let (mut slow, _) = listener.accept().await.unwrap();
            let (auth, _, _) = read_raw(&mut slow).await.unwrap();
            write_raw(&mut slow, auth, 2, "").await;
            let _ = read_raw(&mut slow).await;
            tokio::time::sleep(Duration::from_secs(5)).await;
            drop(slow);
        });
        let rcon = Rcon::new(address, "secret");
        let cancelled = tokio::time::timeout(Duration::from_millis(200), rcon.send("slow")).await;
        assert!(cancelled.is_err());
        assert!(!rcon.is_connected().await, "A dropped call leaves no half-read answer behind");
        rcon.disconnect().await;
    }
}
