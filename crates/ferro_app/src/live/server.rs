//! The live server (ADR-0210): a TCP listener on `127.0.0.1`, one thread per connection that
//! reads request lines, checks them and queues the calls for the session. No thread of the
//! server touches the world: the session takes the calls with [`LiveServer::try_job`] between
//! two ticks and answers through each call's [`Reply`].
//!
//! A connection holds one of the [`MAX_CONNECTIONS`] places only while its client is there: it
//! is closed when no request with the token arrives within [`AUTH_WAIT`] of opening it, and a
//! connection waiting for the session's answer stops waiting when its client closes it (the
//! call is then abandoned: [`Reply::is_abandoned`]); a client that closes only its sending side
//! still gets the answer.

use std::io::{self, ErrorKind, Read as _, Write as _};
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::Value;
use thiserror::Error;

use crate::live::info::LiveInfo;
use crate::live::protocol::{
    self, Action, Call, Entry, Id, Incoming, MAX_LINE, PROTOCOL_VERSION, RpcError,
};
use crate::live::token;

/// Connections served at once; one more is answered with an error and closed.
pub const MAX_CONNECTIONS: usize = 8;

/// How long a new connection may stay without a request that carries the token before it is
/// closed, so that a client without the token cannot keep a place.
pub const AUTH_WAIT: Duration = Duration::from_secs(10);

/// How often the acceptor looks for new connections and for the end of the server.
const ACCEPT_POLL: Duration = Duration::from_millis(20);

/// How often a connection waiting for a line, or for the session's answer, looks for the end
/// of the server and for its client leaving.
const READ_POLL: Duration = Duration::from_millis(200);

/// Longest wait to write an answer to a client that does not read.
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);

/// Why the live server cannot start.
#[derive(Debug, Error)]
pub enum ServerError {
    /// The port cannot be listened on (taken by another program).
    #[error("cannot listen on 127.0.0.1:{port}: {source}; leave --port out to use any free port")]
    Bind {
        /// The port asked for.
        port: u16,
        /// What the system said.
        source: io::Error,
    },
    /// `live.json` cannot be written.
    #[error("cannot write `{}`: {source}", path.display())]
    Write {
        /// The file.
        path: PathBuf,
        /// What the system said.
        source: io::Error,
    },
    /// The listener or its thread cannot be set up.
    #[error("cannot start the live server: {0}")]
    Start(io::Error),
}

/// Where the answer of a call goes: to the connection that sent it, or nowhere for a
/// notification.
#[derive(Debug)]
pub struct Reply(Option<ReplyTo>);

/// The connection a [`Reply`] answers.
#[derive(Debug)]
struct ReplyTo {
    sender: Sender<Result<Value, RpcError>>,
    /// Set when the connection stops waiting for the answer.
    abandoned: Arc<AtomicBool>,
}

impl Reply {
    /// A reply and the waiting side of its answer.
    pub(crate) fn channel() -> (Self, Answer) {
        let (sender, receiver) = mpsc::channel();
        let abandoned = Arc::new(AtomicBool::new(false));
        let reply = Self(Some(ReplyTo {
            sender,
            abandoned: Arc::clone(&abandoned),
        }));
        (
            reply,
            Answer {
                receiver,
                abandoned,
            },
        )
    }

    /// The reply of a notification: its answer goes nowhere.
    pub(crate) fn none() -> Self {
        Self(None)
    }

    /// Whether a client waits for the answer (not a notification).
    pub fn expects_answer(&self) -> bool {
        self.0.is_some()
    }

    /// Whether the connection that sent the call no longer waits for its answer: its client
    /// left (or the server stopped). A notification never is: nobody waited for it.
    pub fn is_abandoned(&self) -> bool {
        self.0
            .as_ref()
            .is_some_and(|to| to.abandoned.load(Ordering::SeqCst))
    }

    /// Sends the answer (a connection that closed meanwhile is not an error).
    pub fn send(self, outcome: Result<Value, RpcError>) {
        if let Some(to) = self.0 {
            let _ = to.sender.send(outcome);
        }
    }
}

/// The waiting side of a [`Reply`], held by the connection that sent the call; dropping it
/// abandons the call.
#[derive(Debug)]
pub(crate) struct Answer {
    receiver: Receiver<Result<Value, RpcError>>,
    abandoned: Arc<AtomicBool>,
}

impl Answer {
    /// Waits for the answer: `None` when the client of `peer` left meanwhile
    /// ([`peer_gone`]), since nobody would read it. When the server stops, what the session
    /// did not answer is answered as ended.
    fn wait(&self, peer: &TcpStream, stop: &AtomicBool) -> Option<Result<Value, RpcError>> {
        loop {
            match self.receiver.recv_timeout(READ_POLL) {
                Ok(outcome) => return Some(outcome),
                Err(RecvTimeoutError::Disconnected) => {
                    return Some(Err(RpcError::session_ended()));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if stop.load(Ordering::SeqCst) {
                let last = self.receiver.try_recv();
                return Some(last.unwrap_or_else(|_| Err(RpcError::session_ended())));
            }
            if peer_gone(peer) {
                return None;
            }
        }
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        self.abandoned.store(true, Ordering::SeqCst);
    }
}

/// Whether the client of `stream` is gone, without waiting and without reading what it sent:
/// the connection broke, or the client closed it. A client that closed only its sending side
/// (a half close, as `nc -N` does after its request) still reads its answer: once nothing
/// more can come from the client, every look sends it one space, which JSON allows before a
/// value, and a client that closed the whole connection refuses that byte (its system resets
/// the connection), so a later look fails.
fn peer_gone(stream: &TcpStream) -> bool {
    let mut byte = [0_u8; 1];
    let peeked = stream.set_nonblocking(true).and_then(|()| {
        let peeked = stream.peek(&mut byte);
        // A connection that cannot wait again cannot be served: it counts as gone.
        stream.set_nonblocking(false)?;
        peeked
    });
    match peeked {
        // More requests wait to be read: the client is there.
        Ok(read) if read > 0 => false,
        // Nothing more comes from the client: only a write tells whether it still reads.
        Ok(_) => {
            let mut writer = stream;
            writer
                .write_all(b" ")
                .and_then(|()| writer.flush())
                .is_err()
        }
        Err(error) => !matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted),
    }
}

/// One call for the session and where its answer goes.
#[derive(Debug)]
pub struct JobCall {
    /// What to do.
    pub call: Call,
    /// Where the answer goes.
    pub reply: Reply,
}

/// The calls of one request line (a request, or a batch), applied together between two ticks.
#[derive(Debug)]
pub struct Job {
    /// In the order of the line.
    pub calls: Vec<JobCall>,
}

/// A running live server; it stops (and removes `live.json`) with [`LiveServer::shutdown`] or
/// when dropped.
pub struct LiveServer {
    info: LiveInfo,
    folder: PathBuf,
    jobs: Option<Receiver<Job>>,
    stop: Arc<AtomicBool>,
    acceptor: Option<JoinHandle<()>>,
    connections: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl std::fmt::Debug for LiveServer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LiveServer")
            .field("address", &self.info.address)
            .field("folder", &self.folder)
            .finish_non_exhaustive()
    }
}

impl LiveServer {
    /// Listens on `127.0.0.1:port` (0: a free port the system chooses) for `game` started on
    /// `scene`, and writes `live.json` (address, port, a new token) into `folder`, the output
    /// folder of the run.
    ///
    /// # Errors
    ///
    /// A port that cannot be listened on, a `live.json` that cannot be written, or a thread
    /// that cannot start.
    pub fn start(port: u16, folder: &Path, game: &str, scene: &str) -> Result<Self, ServerError> {
        Self::start_with(port, folder, game, scene, AUTH_WAIT)
    }

    /// [`LiveServer::start`] closing connections without the token after `auth_wait`.
    fn start_with(
        port: u16,
        folder: &Path,
        game: &str,
        scene: &str,
        auth_wait: Duration,
    ) -> Result<Self, ServerError> {
        let listener = TcpListener::bind(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port))
            .map_err(|source| ServerError::Bind { port, source })?;
        let address = listener.local_addr().map_err(ServerError::Start)?;
        listener.set_nonblocking(true).map_err(ServerError::Start)?;
        let info = LiveInfo {
            protocol: PROTOCOL_VERSION,
            address: address.to_string(),
            port: address.port(),
            token: token::new_token(),
            pid: std::process::id(),
            game: game.to_owned(),
            scene: scene.to_owned(),
        };
        info.write(folder).map_err(|source| ServerError::Write {
            path: LiveInfo::path(folder),
            source,
        })?;
        let (sender, jobs) = mpsc::channel();
        let stop = Arc::new(AtomicBool::new(false));
        let connections = Arc::new(Mutex::new(Vec::new()));
        let acceptor = {
            let shared = Shared {
                token: Arc::from(info.token.as_str()),
                stop: Arc::clone(&stop),
                connections: Arc::clone(&connections),
                jobs: sender,
                auth_wait,
            };
            thread::Builder::new()
                .name("ferro-live-accept".to_owned())
                .spawn(move || accept(&listener, &shared))
        };
        let acceptor = match acceptor {
            Ok(acceptor) => acceptor,
            Err(error) => {
                info.remove(folder);
                return Err(ServerError::Start(error));
            }
        };
        tracing::info!(
            address = %info.address,
            file = %LiveInfo::path(folder).display(),
            "live protocol served (ADR-0210): `ferro live handshake --out {}`",
            folder.display()
        );
        Ok(Self {
            info,
            folder: folder.to_path_buf(),
            jobs: Some(jobs),
            stop,
            acceptor: Some(acceptor),
            connections,
        })
    }

    /// What `live.json` says.
    pub fn info(&self) -> &LiveInfo {
        &self.info
    }

    /// The output folder with `live.json`.
    pub fn folder(&self) -> &Path {
        &self.folder
    }

    /// The next request line queued for the session, without waiting.
    pub fn try_job(&self) -> Option<Job> {
        self.jobs.as_ref()?.try_recv().ok()
    }

    /// Stops the server: queued calls are answered as ended, the connections close (within
    /// a fraction of a second), and `live.json` is removed. Calls the session holds (pending
    /// screenshots) must be answered first: their connections wait for them.
    pub fn shutdown(mut self) {
        self.stop_now();
    }

    fn stop_now(&mut self) {
        let Some(acceptor) = self.acceptor.take() else {
            return;
        };
        self.stop.store(true, Ordering::SeqCst);
        if let Some(jobs) = self.jobs.take() {
            while let Ok(job) = jobs.try_recv() {
                for call in job.calls {
                    call.reply.send(Err(RpcError::session_ended()));
                }
            }
        }
        if acceptor.join().is_err() {
            tracing::error!("the live acceptor thread panicked");
        }
        let connections = std::mem::take(&mut *lock(&self.connections));
        for connection in connections {
            if connection.join().is_err() {
                tracing::error!("a live connection thread panicked");
            }
        }
        self.info.remove(&self.folder);
        tracing::info!(address = %self.info.address, "live protocol closed");
    }
}

impl Drop for LiveServer {
    fn drop(&mut self) {
        self.stop_now();
    }
}

/// What the threads of a server share.
struct Shared {
    token: Arc<str>,
    stop: Arc<AtomicBool>,
    connections: Arc<Mutex<Vec<JoinHandle<()>>>>,
    jobs: Sender<Job>,
    /// How long a connection may go without a request carrying the token.
    auth_wait: Duration,
}

/// Locks `mutex`, also after a thread panicked holding it (the list stays usable).
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Accepts connections until the server stops.
fn accept(listener: &TcpListener, shared: &Shared) {
    while !shared.stop.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((stream, peer)) => open(stream, peer, shared),
            Err(error) if error.kind() == ErrorKind::WouldBlock => thread::sleep(ACCEPT_POLL),
            Err(error) => {
                tracing::debug!("a live connection could not be accepted: {error}");
                thread::sleep(ACCEPT_POLL);
            }
        }
    }
}

/// Starts serving the connection `stream`, or refuses it when too many are open.
fn open(stream: TcpStream, peer: SocketAddr, shared: &Shared) {
    let mut connections = lock(&shared.connections);
    connections.retain(|connection| !connection.is_finished());
    if connections.len() >= MAX_CONNECTIONS {
        tracing::warn!(%peer, "live connection refused: {MAX_CONNECTIONS} are open");
        refuse(stream);
        return;
    }
    let connection = Connection {
        token: Arc::clone(&shared.token),
        stop: Arc::clone(&shared.stop),
        jobs: shared.jobs.clone(),
        auth_wait: shared.auth_wait,
    };
    let spawned = thread::Builder::new()
        .name("ferro-live-connection".to_owned())
        .spawn(move || connection.serve(stream));
    match spawned {
        Ok(connection) => {
            tracing::debug!(%peer, "live connection opened");
            connections.push(connection);
        }
        Err(error) => tracing::warn!("cannot serve a live connection: {error}"),
    }
}

/// Answers a connection refused for being one too many, then closes it.
fn refuse(mut stream: TcpStream) {
    let answer = protocol::response(&Value::Null, Err(RpcError::busy(MAX_CONNECTIONS)));
    let _ = stream
        .set_nonblocking(false)
        .and_then(|()| stream.set_write_timeout(Some(WRITE_TIMEOUT)))
        .and_then(|()| writeln!(stream, "{answer}"));
}

/// What the thread of one connection needs.
struct Connection {
    token: Arc<str>,
    stop: Arc<AtomicBool>,
    jobs: Sender<Job>,
    auth_wait: Duration,
}

impl Connection {
    /// Serves one connection: a line in, its answer out, until the client leaves, the server
    /// stops, or no request with the token arrived in time.
    fn serve(self, stream: TcpStream) {
        let configured = stream
            .set_nonblocking(false)
            .and_then(|()| stream.set_read_timeout(Some(READ_POLL)))
            .and_then(|()| stream.set_write_timeout(Some(WRITE_TIMEOUT)))
            .and_then(|()| stream.set_nodelay(true))
            .and_then(|()| stream.try_clone());
        let mut writer = match configured {
            Ok(writer) => writer,
            Err(error) => {
                tracing::debug!("a live connection cannot be set up: {error}");
                return;
            }
        };
        let deadline = Instant::now() + self.auth_wait;
        let mut authorized = false;
        let mut lines = Lines::new(stream);
        loop {
            let answer = match lines.next(&self.stop, (!authorized).then_some(deadline)) {
                Ok(Line::Text(line)) if line.trim().is_empty() => continue,
                Ok(Line::Text(line)) => {
                    let incoming = protocol::read_line(&line, &self.token);
                    authorized |= incoming.authorized();
                    match self.answer(incoming, &writer) {
                        Some(answer) => answer,
                        // The client left before its answers were ready.
                        None => return,
                    }
                }
                Ok(Line::NotUtf8) => Some(
                    protocol::response(&Value::Null, Err(RpcError::parse("the line is not UTF-8")))
                        .to_string(),
                ),
                Ok(Line::TooLong) => {
                    let error = RpcError::invalid_request(format!(
                        "a request line is at most {MAX_LINE} bytes; the connection is closed"
                    ));
                    let _ = writeln!(writer, "{}", protocol::response(&Value::Null, Err(error)));
                    return;
                }
                Ok(Line::Expired) => {
                    let error = RpcError::unauthorized(format!(
                        "no request with the token of `live.json` within {} s: the connection \
                         is closed",
                        self.auth_wait.as_secs_f64()
                    ));
                    let _ = writeln!(writer, "{}", protocol::response(&Value::Null, Err(error)));
                    return;
                }
                Ok(Line::End) => return,
                Err(error) => {
                    tracing::debug!("a live connection failed: {error}");
                    return;
                }
            };
            if let Some(answer) = answer
                && writeln!(writer, "{answer}")
                    .and_then(|()| writer.flush())
                    .is_err()
            {
                return;
            }
        }
    }

    /// The answer to one request line: `Some(None)` for notifications only, `None` when the
    /// client of `peer` left while its calls waited for the session.
    fn answer(&self, incoming: Incoming, peer: &TcpStream) -> Option<Option<String>> {
        Some(match incoming {
            Incoming::Single(entry) => self
                .run(vec![entry], peer)?
                .pop()
                .flatten()
                .map(|response| response.to_string()),
            Incoming::Batch(entries) => {
                let responses: Vec<Value> =
                    self.run(entries, peer)?.into_iter().flatten().collect();
                (!responses.is_empty()).then(|| Value::Array(responses).to_string())
            }
        })
    }

    /// Runs the entries of one line: their calls go to the session as one job, the rest is
    /// answered here. Returns the responses in order (`None` for notifications), or `None`
    /// when the client of `peer` left while they waited (the calls are then abandoned).
    fn run(&self, entries: Vec<Entry>, peer: &TcpStream) -> Option<Vec<Option<Value>>> {
        let mut calls = Vec::new();
        let mut pending = Vec::with_capacity(entries.len());
        for entry in entries {
            match (entry.id, entry.action) {
                (Id::Notification, Action::Call(call)) => {
                    calls.push(JobCall {
                        call,
                        reply: Reply::none(),
                    });
                    pending.push(Pending::Silent);
                }
                (Id::Notification, _) => pending.push(Pending::Silent),
                (Id::Request(id), Action::Version) => {
                    pending.push(Pending::Done(protocol::response(
                        &id,
                        Ok(protocol::version()),
                    )));
                }
                (Id::Request(id), Action::Error(error)) => {
                    pending.push(Pending::Done(protocol::response(&id, Err(error))));
                }
                (Id::Request(id), Action::Call(call)) => {
                    let (reply, answer) = Reply::channel();
                    calls.push(JobCall { call, reply });
                    pending.push(Pending::Waiting(id, answer));
                }
            }
        }
        // A session that is gone drops the job: every call waiting below is answered as ended.
        if !calls.is_empty() {
            let _ = self.jobs.send(Job { calls });
        }
        let mut responses = Vec::with_capacity(pending.len());
        for entry in pending {
            responses.push(match entry {
                Pending::Done(response) => Some(response),
                Pending::Silent => None,
                // Returning drops the answers still waiting: their calls are abandoned.
                Pending::Waiting(id, answer) => {
                    Some(protocol::response(&id, answer.wait(peer, &self.stop)?))
                }
            });
        }
        Some(responses)
    }
}

/// A line of a connection.
enum Line {
    /// A whole line, without its `\n` (and `\r`).
    Text(String),
    /// A line whose bytes are not UTF-8.
    NotUtf8,
    /// A line of more than [`MAX_LINE`] bytes.
    TooLong,
    /// The deadline for a request with the token passed.
    Expired,
    /// The client closed the connection, or the server stops.
    End,
}

/// Reads the lines of a connection with a read timeout, so that a connection waiting for its
/// client still sees the end of the server.
struct Lines {
    stream: TcpStream,
    buffer: Vec<u8>,
}

impl Lines {
    fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            buffer: Vec::new(),
        }
    }

    /// The next line; [`Line::Expired`] once `deadline` passes without one.
    fn next(&mut self, stop: &AtomicBool, deadline: Option<Instant>) -> io::Result<Line> {
        loop {
            if let Some(end) = self.buffer.iter().position(|&byte| byte == b'\n') {
                if end > MAX_LINE {
                    return Ok(Line::TooLong);
                }
                let mut line: Vec<u8> = self.buffer.drain(..=end).collect();
                line.pop();
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                return Ok(text(line));
            }
            if self.buffer.len() > MAX_LINE {
                return Ok(Line::TooLong);
            }
            if stop.load(Ordering::SeqCst) {
                return Ok(Line::End);
            }
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                return Ok(Line::Expired);
            }
            let mut chunk = [0_u8; 8192];
            match self.stream.read(&mut chunk) {
                // A last request without its newline still counts.
                Ok(0) if self.buffer.iter().any(|byte| !byte.is_ascii_whitespace()) => {
                    return Ok(text(std::mem::take(&mut self.buffer)));
                }
                Ok(0) => return Ok(Line::End),
                Ok(read) => self.buffer.extend_from_slice(&chunk[..read]),
                Err(error)
                    if matches!(
                        error.kind(),
                        ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                    ) => {}
                Err(error) => return Err(error),
            }
        }
    }
}

/// The line `bytes` as text.
fn text(bytes: Vec<u8>) -> Line {
    String::from_utf8(bytes).map_or(Line::NotUtf8, Line::Text)
}

/// The answer of one entry, once known.
enum Pending {
    /// Answered here.
    Done(Value),
    /// Waiting for the session.
    Waiting(Value, Answer),
    /// A notification: no answer.
    Silent,
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::{Shutdown, TcpStream};
    use std::thread;
    use std::time::Duration;

    use serde_json::{Value, json};

    use super::{LiveServer, MAX_LINE};
    use crate::live::info::LiveInfo;
    use crate::live::protocol::{Call, code};

    const TIMEOUT: Duration = Duration::from_secs(20);

    fn server() -> (tempfile::TempDir, LiveServer) {
        let dir = tempfile::tempdir().expect("folder");
        let server = LiveServer::start(0, dir.path(), "demo", "scenes/a.ron").expect("start");
        (dir, server)
    }

    /// A raw connection and a reader of its answer lines.
    fn connect(server: &LiveServer) -> (TcpStream, BufReader<TcpStream>) {
        let address = server.info().address.parse().expect("an address");
        let stream = TcpStream::connect_timeout(&address, TIMEOUT).expect("connect");
        stream.set_read_timeout(Some(TIMEOUT)).expect("timeout");
        let reader = BufReader::new(stream.try_clone().expect("clone"));
        (stream, reader)
    }

    fn answer(reader: &mut BufReader<TcpStream>) -> Value {
        let mut line = String::new();
        reader.read_line(&mut line).expect("an answer");
        serde_json::from_str(&line).expect("JSON")
    }

    fn version(token: &str) -> String {
        json!({"jsonrpc": "2.0", "id": 1, "method": "version", "params": {"token": token}})
            .to_string()
    }

    #[test]
    fn lines_end_with_lf_or_crlf_and_the_last_one_may_lack_it() {
        let (_dir, server) = server();
        let token = server.info().token.clone();
        let (mut stream, mut reader) = connect(&server);
        write!(stream, "{}\r\n\n", version(&token)).expect("write");
        assert_eq!(answer(&mut reader)["result"]["protocol"], 1);
        write!(stream, "{}", version(&token)).expect("write");
        stream.shutdown(Shutdown::Write).expect("half close");
        assert_eq!(
            answer(&mut reader)["id"],
            1,
            "a last line without its newline"
        );
    }

    #[test]
    fn lines_that_are_not_utf8_or_too_long_are_answered() {
        let (_dir, server) = server();
        let (mut stream, mut reader) = connect(&server);
        stream.write_all(b"\xff\xfe\n").expect("write");
        assert_eq!(answer(&mut reader)["error"]["code"], code::PARSE_ERROR);
        // One byte more than a line may hold: the server reads all of it before it answers and
        // closes, so no unread byte turns the close into a reset that loses the answer.
        let long = vec![b'a'; MAX_LINE + 1];
        stream.write_all(&long).expect("write");
        let too_long = answer(&mut reader);
        assert_eq!(too_long["error"]["code"], code::INVALID_REQUEST);
        let mut rest = String::new();
        assert_eq!(
            reader.read_line(&mut rest).expect("closed"),
            0,
            "then it closes"
        );
    }

    #[test]
    fn calls_wait_for_the_session_and_are_answered_as_ended_without_it() {
        let (dir, server) = server();
        let token = server.info().token.clone();
        let (mut stream, mut reader) = connect(&server);
        let client = thread::spawn(move || {
            let call = |stream: &mut TcpStream, reader: &mut BufReader<TcpStream>| {
                let line = json!({"jsonrpc": "2.0", "id": 7, "method": "handshake",
                                  "params": {"token": token}});
                writeln!(stream, "{line}").expect("write");
                answer(reader)
            };
            (
                call(&mut stream, &mut reader),
                call(&mut stream, &mut reader),
            )
        });
        let mut served = 0;
        while served < 2 {
            let Some(job) = server.try_job() else {
                thread::sleep(Duration::from_millis(1));
                continue;
            };
            for call in job.calls {
                assert_eq!(call.call, Call::Handshake);
                assert!(call.reply.expects_answer());
                if served == 0 {
                    call.reply.send(Ok(json!({"served": true})));
                }
                // The second reply is dropped: the session is gone.
                served += 1;
            }
        }
        let (first, second) = client.join().expect("the client");
        assert_eq!(
            first,
            json!({"jsonrpc": "2.0", "id": 7, "result": {"served": true}})
        );
        assert_eq!(second["error"]["code"], code::SESSION_ENDED);
        assert!(LiveInfo::path(dir.path()).exists());
        server.shutdown();
        assert!(
            !LiveInfo::path(dir.path()).exists(),
            "removed by the shutdown"
        );
    }

    #[test]
    fn connections_without_the_token_are_closed_after_the_deadline() {
        let dir = tempfile::tempdir().expect("folder");
        let server = LiveServer::start_with(
            0,
            dir.path(),
            "demo",
            "scenes/a.ron",
            Duration::from_secs(1),
        )
        .expect("start");
        let token = server.info().token.clone();
        let closed = |reader: &mut BufReader<TcpStream>| {
            let mut rest = String::new();
            reader.read_line(&mut rest).expect("closed") == 0
        };
        // Silent: closed with an answer that says why.
        let (_silent, mut reader) = connect(&server);
        let expired = answer(&mut reader);
        assert_eq!(expired["error"]["code"], code::UNAUTHORIZED, "{expired}");
        assert!(
            expired["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("within 1 s")),
            "{expired}"
        );
        assert!(closed(&mut reader));
        // A wrong token is answered, and does not keep the connection open.
        let (mut wrong, mut reader) = connect(&server);
        writeln!(wrong, "{}", version("00000000000000000000000000000000")).expect("write");
        assert_eq!(answer(&mut reader)["error"]["code"], code::UNAUTHORIZED);
        assert_eq!(answer(&mut reader)["id"], Value::Null, "the deadline");
        assert!(closed(&mut reader));
        // With the token the connection may then stay idle.
        let (mut client, mut reader) = connect(&server);
        writeln!(client, "{}", version(&token)).expect("write");
        assert_eq!(answer(&mut reader)["result"]["protocol"], 1);
        thread::sleep(Duration::from_millis(1_500));
        writeln!(client, "{}", version(&token)).expect("write");
        assert_eq!(answer(&mut reader)["id"], 1, "still served");
    }

    #[test]
    fn a_call_whose_client_leaves_is_abandoned() {
        let (_dir, server) = server();
        let token = server.info().token.clone();
        let (mut stream, reader) = connect(&server);
        let line = json!({"jsonrpc": "2.0", "id": 3, "method": "screenshot",
                          "params": {"token": token}});
        writeln!(stream, "{line}").expect("write");
        let job = loop {
            if let Some(job) = server.try_job() {
                break job;
            }
            thread::sleep(Duration::from_millis(1));
        };
        let call = job.calls.into_iter().next().expect("a call");
        assert!(!call.reply.is_abandoned(), "its client waits");
        drop((stream, reader));
        let waited = std::time::Instant::now();
        while !call.reply.is_abandoned() {
            assert!(waited.elapsed() < TIMEOUT, "the connection never noticed");
            thread::sleep(Duration::from_millis(5));
        }
        // Answering an abandoned call goes nowhere.
        call.reply.send(Ok(json!({"late": true})));
        assert!(
            !super::Reply::none().is_abandoned(),
            "nobody waits for a notification"
        );
    }

    #[test]
    fn a_client_that_closed_its_sending_side_after_its_request_gets_a_late_answer() {
        let (_dir, server) = server();
        let token = server.info().token.clone();
        let line = json!({"jsonrpc": "2.0", "id": 4, "method": "handshake",
                          "params": {"token": token}});
        // The last request with its newline (as `nc -N` sends it) and without, then the
        // sending side closes.
        for ending in ["\n", ""] {
            let (mut stream, mut reader) = connect(&server);
            write!(stream, "{line}{ending}").expect("write");
            stream.shutdown(Shutdown::Write).expect("half close");
            let job = loop {
                if let Some(job) = server.try_job() {
                    break job;
                }
                thread::sleep(Duration::from_millis(1));
            };
            // Longer than a few looks of the connection: it keeps waiting.
            thread::sleep(Duration::from_millis(700));
            let call = job.calls.into_iter().next().expect("a call");
            assert!(
                !call.reply.is_abandoned(),
                "{ending:?}: the client still reads"
            );
            call.reply.send(Ok(json!({"served": true})));
            // The spaces of the looks come first: still one JSON value on the line.
            let answer = answer(&mut reader);
            assert_eq!(answer["result"]["served"], true, "{ending:?}: {answer}");
        }
    }

    #[test]
    fn a_port_in_use_cannot_be_listened_on() {
        let (dir, server) = server();
        let error = LiveServer::start(server.info().port, dir.path(), "demo", "scenes/a.ron")
            .expect_err("the port is taken");
        assert!(error.to_string().contains("leave --port out"), "{error}");
        assert!(
            LiveInfo::path(dir.path()).exists(),
            "the first server's file stays"
        );
    }
}
