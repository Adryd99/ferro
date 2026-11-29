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
        stream
            .set_read_timeout(Some(timeout))
            .and_then(|()| stream.set_write_timeout(Some(timeout)))
            .and_then(|()| stream.set_nodelay(true))
            .map_err(ClientError::Io)?;
        let reader = BufReader::new(stream.try_clone().map_err(ClientError::Io)?);
        Ok(Self {
            writer: stream,
            reader,
            token: info.token.clone(),
            timeout,
            next_id: 1,
        })
    }

    /// The token this client sends.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Calls `method` with `params` (the token is added) and returns its result.
    ///
    /// # Errors
    ///
    /// The game's error ([`ClientError::Rpc`]) or a failed exchange.
    pub fn call(&mut self, method: &str, params: Map<String, Value>) -> Result<Value, ClientError> {
        let mut params = params;
        params.insert("token".to_owned(), Value::String(self.token.clone()));
        let id = self.next_id;
        self.next_id += 1;
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let response = self.exchange(&request.to_string())?;
        let Value::Object(mut response) = response else {
            return Err(ClientError::BadResponse(response.to_string()));
        };
        if response.get("id") != Some(&json!(id)) {
            return Err(ClientError::BadResponse(format!(
                "an answer for another request: {}",
                Value::Object(response)
            )));
        }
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
        let mut answer = String::new();
        match self.reader.read_line(&mut answer) {
            Ok(0) => Err(ClientError::Closed),
            Ok(_) => serde_json::from_str(answer.trim_end())
                .map_err(|error| ClientError::BadResponse(format!("{error}: {answer}"))),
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
