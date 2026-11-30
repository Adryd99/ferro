//! A client of the live protocol (ADR-0210): it connects through `live.json`, adds the token to
//! every request and reads one answer per request. `ferro live` and the tests use it.

use std::io::{self, BufRead as _, BufReader, ErrorKind, Write as _};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::Duration;

use serde_json::{Map, Value, json};
use thiserror::Error;

use crate::live::info::{InfoError, LiveInfo};
use crate::live::protocol::RpcError;

/// Why a call did not get its result.
#[derive(Debug, Error)]
pub enum ClientError {
    /// `live.json` is missing or cannot be used.
    #[error(transparent)]
    Info(#[from] InfoError),
    /// Nothing listens where `live.json` says (the game ended without removing it).
    #[error(
        "nothing listens on {address}, where `live.json` says the game is (it may have \
         ended): {source}"
    )]
    Connect {
        /// The address of `live.json`.
        address: String,
        /// What the system said.
        source: io::Error,
    },
    /// No answer in time.
    #[error(
        "the game did not answer within {seconds} s (a game that is not drawing frames, such as \
         a minimized window, serves no requests)"
    )]
    Timeout {
        /// The timeout.
        seconds: f64,
    },
    /// The connection failed.
    #[error("the connection to the game failed: {0}")]
    Io(io::Error),
    /// The game closed the connection before answering.
    #[error("the game closed the connection before answering")]
    Closed,
    /// The answer is not a JSON-RPC response.
    #[error("the game's answer is not a JSON-RPC response: {0}")]
    BadResponse(String),
    /// The game answered with an error.
    #[error(transparent)]
    Rpc(RpcError),
}

/// A connection to a live game.
#[derive(Debug)]
pub struct LiveClient {
    writer: TcpStream,
    reader: BufReader<TcpStream>,
    /// The start of an answer line that a timeout interrupted: the next read completes it, so
    /// a late answer is always read whole (and skipped by [`LiveClient::call`]).
    partial: Vec<u8>,
    token: String,
    timeout: Duration,
    next_id: u64,
}

impl LiveClient {
    /// Connects to the live game whose `live.json` is in the output folder `folder`; every
    /// wait (connecting, each answer) lasts at most `timeout`.
    ///
    /// # Errors
    ///
    /// A missing or unusable `live.json`, or nothing listening where it says.
    pub fn open(folder: &Path, timeout: Duration) -> Result<Self, ClientError> {
        let info = LiveInfo::read(folder)?;
        Self::connect(&info, timeout)
    }

    /// Connects to the game `info` describes.
    ///
    /// # Errors
    ///
    /// Nothing listening at its address.
    pub fn connect(info: &LiveInfo, timeout: Duration) -> Result<Self, ClientError> {
        let connect = |source: io::Error| ClientError::Connect {
            address: info.address.clone(),
            source,
        };
        let address: SocketAddr = info.address.parse().map_err(|_| {
            connect(io::Error::new(
                ErrorKind::InvalidInput,
                "not an address and port",
            ))
        })?;
        let stream = TcpStream::connect_timeout(&address, timeout).map_err(connect)?;
        stream.set_nodelay(true).map_err(ClientError::Io)?;
        let reader = BufReader::new(stream.try_clone().map_err(ClientError::Io)?);
        let mut client = Self {
            writer: stream,
            reader,
            partial: Vec::new(),
            token: info.token.clone(),
            timeout,
            next_id: 1,
        };
        client.set_timeout(timeout)?;
        Ok(client)
    }

    /// The token this client sends.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Makes every later wait (each answer, each write) last at most `timeout`.
    ///
    /// # Errors
    ///
    /// A zero `timeout`, or a connection that cannot take it.
    pub fn set_timeout(&mut self, timeout: Duration) -> Result<(), ClientError> {
        // Both handles of the connection, as `connect` sets them up.
        for stream in [&self.writer, self.reader.get_ref()] {
            stream
                .set_read_timeout(Some(timeout))
                .and_then(|()| stream.set_write_timeout(Some(timeout)))
                .map_err(ClientError::Io)?;
        }
        self.timeout = timeout;
        Ok(())
    }

    /// Calls `method` with `params` (the token is added) and returns its result. The late
    /// answers of earlier calls of this client that timed out are skipped (a connection
    /// answers in order).
    ///
    /// # Errors
    ///
    /// The game's error ([`ClientError::Rpc`], also for a problem of the connection that the
    /// game answers without an id) or a failed exchange.
    pub fn call(&mut self, method: &str, params: Map<String, Value>) -> Result<Value, ClientError> {
        let mut params = params;
        params.insert("token".to_owned(), Value::String(self.token.clone()));
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        self.send(&request.to_string())?;
        let mut response = loop {
            let response = self.answer()?;
            let Value::Object(response) = response else {
                return Err(ClientError::BadResponse(response.to_string()));
            };
            match response.get("id") {
                Some(Value::Number(number)) if number.as_u64() == Some(id) => break response,
                Some(Value::Number(number)) if number.as_u64().is_some_and(|late| late < id) => {}
                // The connection's own problem (it closes it): no request has its id.
                Some(Value::Null) if response.contains_key("error") => break response,
                _ => {
                    return Err(ClientError::BadResponse(format!(
                        "an answer for another request: {}",
                        Value::Object(response)
                    )));
                }
            }
        };
        if let Some(error) = response.remove("error") {
            let error: RpcError = serde_json::from_value(error)
                .map_err(|error| ClientError::BadResponse(error.to_string()))?;
            return Err(ClientError::Rpc(error));
        }
        response
            .remove("result")
            .ok_or_else(|| ClientError::BadResponse("neither `result` nor `error`".to_owned()))
    }

    /// Sends the raw line `line` and reads the one line of its answer, as JSON.
    ///
    /// # Errors
    ///
    /// A failed exchange, or an answer that is not JSON.
    pub fn exchange(&mut self, line: &str) -> Result<Value, ClientError> {
        self.send(line)?;
        self.answer()
    }

    /// Reads the next answer line, as JSON. The bytes of a line cut by the timeout stay for the
    /// next read (`read_until` keeps what it read before an error).
    fn answer(&mut self) -> Result<Value, ClientError> {
        match self.reader.read_until(b'\n', &mut self.partial) {
            Ok(_) if self.partial.last() == Some(&b'\n') => {
                let line = std::mem::take(&mut self.partial);
                let answer = String::from_utf8_lossy(&line);
                serde_json::from_str(answer.trim_end())
                    .map_err(|error| ClientError::BadResponse(format!("{error}: {answer}")))
            }
            // The game closed the connection, maybe in the middle of an answer.
            Ok(_) => {
                self.partial.clear();
                Err(ClientError::Closed)
            }
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                Err(ClientError::Timeout {
                    seconds: self.timeout.as_secs_f64(),
                })
            }
            Err(error) => Err(ClientError::Io(error)),
        }
    }

    /// Sends the raw line `line` without reading an answer (a notification).
    ///
    /// # Errors
    ///
    /// A failed write.
    pub fn send(&mut self, line: &str) -> Result<(), ClientError> {
        writeln!(self.writer, "{line}")
            .and_then(|()| self.writer.flush())
            .map_err(ClientError::Io)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead as _, BufReader, Write as _};
    use std::net::TcpListener;
    use std::thread;
    use std::time::Duration;

    use serde_json::{Map, Value, json};

    use super::{ClientError, LiveClient};
    use crate::live::info::LiveInfo;
    use crate::live::protocol::PROTOCOL_VERSION;

    #[test]
    fn a_late_answer_cut_by_the_timeout_is_skipped_whole() {
        let listener = TcpListener::bind("127.0.0.1:0").expect("a port");
        let address = listener.local_addr().expect("an address");
        // A game that sends half of the first answer, then the rest after the client's
        // timeout, then the answer of the second request.
        let game = thread::spawn(move || {
            let (mut writer, _) = listener.accept().expect("the client");
            let mut reader = BufReader::new(writer.try_clone().expect("clone"));
            let mut request = String::new();
            reader.read_line(&mut request).expect("the first request");
            let late = json!({"jsonrpc": "2.0", "id": 1, "result": {"late": true}}).to_string();
            let (head, tail) = late.split_at(late.len() / 2);
            write!(writer, "{head}")
                .and_then(|()| writer.flush())
                .expect("half");
            thread::sleep(Duration::from_millis(400));
            writeln!(writer, "{tail}").expect("the rest");
            request.clear();
            reader.read_line(&mut request).expect("the second request");
            let id = serde_json::from_str::<Value>(&request).expect("JSON")["id"].clone();
            let answer = json!({"jsonrpc": "2.0", "id": id, "result": {"second": true}});
            writeln!(writer, "{answer}").expect("the answer");
        });
        let info = LiveInfo {
            protocol: PROTOCOL_VERSION,
            address: address.to_string(),
            port: address.port(),
            token: "0".repeat(32),
            pid: 0,
            game: "demo".to_owned(),
            scene: "scenes/a.ron".to_owned(),
        };
        let mut client = LiveClient::connect(&info, Duration::from_millis(150)).expect("connect");
        assert!(matches!(
            client.call("handshake", Map::new()),
            Err(ClientError::Timeout { .. })
        ));
        client
            .set_timeout(Duration::from_secs(20))
            .expect("a timeout");
        assert_eq!(
            client
                .call("handshake", Map::new())
                .expect("the second answer"),
            json!({"second": true})
        );
        game.join().expect("the game");
    }
}
