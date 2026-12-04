//! A minimal HTTP/1.1 server on an ephemeral loopback port, scripted per connection.

use std::error::Error;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;

/// One step the server takes after reading a request.
#[derive(Clone, Debug)]
pub(crate) enum Step {
    /// Write these bytes.
    Write(Vec<u8>),
    /// Wait this long.
    Pause(Duration),
    /// Wait until the test calls [`Loopback::release`].
    AwaitRelease,
    /// Read until the client closes the connection, then signal [`Loopback::closed`].
    AwaitClose,
    /// Keep the connection open without writing.
    Hold,
}

/// What the server does with each request on a connection.
#[derive(Clone, Debug)]
pub(crate) struct Behaviour {
    steps: Vec<Step>,
    keep_alive: bool,
}

impl Behaviour {
    /// Writes one complete response and keeps the connection for the next request.
    pub(crate) fn reply(status: &str, headers: &[(&str, &str)], body: &[u8]) -> Self {
        let mut head = format!("HTTP/1.1 {status}\r\n");
        for (name, value) in headers {
            let _ = write!(head, "{name}: {value}\r\n");
        }
        let _ = write!(head, "Content-Length: {}\r\n\r\n", body.len());
        let mut bytes = head.into_bytes();
        bytes.extend_from_slice(body);
        Self {
            steps: vec![Step::Write(bytes)],
            keep_alive: true,
        }
    }

    /// Runs the steps, then closes the connection.
    pub(crate) const fn steps(steps: Vec<Step>) -> Self {
        Self {
            steps,
            keep_alive: false,
        }
    }
}

/// The head of a chunked `200` response with the given content type.
pub(crate) fn chunked_head(content_type: &str) -> Step {
    Step::Write(
        format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nTransfer-Encoding: chunked\r\n\r\n").into_bytes(),
    )
}

/// One chunk in chunked transfer encoding.
pub(crate) fn chunk(data: &[u8]) -> Step {
    let mut bytes = format!("{:x}\r\n", data.len()).into_bytes();
    bytes.extend_from_slice(data);
    bytes.extend_from_slice(b"\r\n");
    Step::Write(bytes)
}

/// The end of a chunked body.
pub(crate) fn last_chunk() -> Step {
    Step::Write(b"0\r\n\r\n".to_vec())
}

/// One request as the server saw it on the wire.
#[derive(Clone, Debug, Default)]
pub(crate) struct Seen {
    pub(crate) request_line: String,
    pub(crate) headers: Vec<(String, String)>,
    pub(crate) body: Vec<u8>,
}

impl Seen {
    /// The first value of a header, matched case-insensitively.
    pub(crate) fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(existing, _)| existing.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// State shared between the test and the server tasks.
#[derive(Default)]
struct Shared {
    seen: Mutex<Vec<Seen>>,
    accepted: AtomicUsize,
    release: Notify,
    closed: Notify,
}

/// A running loopback server.
pub(crate) struct Loopback {
    port: u16,
    shared: Arc<Shared>,
}

impl Loopback {
    /// Binds a listener and serves `behaviour` on every connection.
    pub(crate) async fn start(behaviour: Behaviour) -> Result<Self, Box<dyn Error>> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let port = listener.local_addr()?.port();
        let shared = Arc::new(Shared::default());

        let state = Arc::clone(&shared);
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                state.accepted.fetch_add(1, Ordering::SeqCst);
                let behaviour = behaviour.clone();
                let state = Arc::clone(&state);
                tokio::spawn(async move {
                    // Some tests fail connections on purpose; the client side asserts it.
                    let _outcome = serve(stream, &behaviour, &state).await;
                });
            }
        });
        Ok(Self { port, shared })
    }

    /// An `http` URL on this server.
    pub(crate) fn url(&self, path: &str) -> String {
        format!("http://127.0.0.1:{}{path}", self.port)
    }

    /// Every request seen so far.
    pub(crate) fn seen(&self) -> Vec<Seen> {
        self.shared.seen.lock().unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// How many connections were accepted.
    pub(crate) fn accepted(&self) -> usize {
        self.shared.accepted.load(Ordering::SeqCst)
    }

    /// Lets a connection waiting at [`Step::AwaitRelease`] continue.
    pub(crate) fn release(&self) {
        self.shared.release.notify_one();
    }

    /// Waits until a connection at [`Step::AwaitClose`] sees the client close.
    pub(crate) async fn closed(&self) {
        self.shared.closed.notified().await;
    }
}

/// Serves requests on one connection.
async fn serve(mut stream: TcpStream, behaviour: &Behaviour, shared: &Shared) -> Result<(), std::io::Error> {
    let mut pending = Vec::new();
    loop {
        let Some(seen) = read_request(&mut stream, &mut pending).await? else {
            return Ok(());
        };
        shared.seen.lock().unwrap_or_else(PoisonError::into_inner).push(seen);

        for step in &behaviour.steps {
            match step {
                Step::Write(bytes) => {
                    stream.write_all(bytes).await?;
                    stream.flush().await?;
                }
                Step::Pause(duration) => tokio::time::sleep(*duration).await,
                Step::AwaitRelease => shared.release.notified().await,
                Step::AwaitClose => {
                    let mut scratch = [0_u8; 256];
                    while stream.read(&mut scratch).await? != 0 {}
                    shared.closed.notify_one();
                    return Ok(());
                }
                Step::Hold => tokio::time::sleep(Duration::from_mins(1)).await,
            }
        }
        if !behaviour.keep_alive {
            return Ok(());
        }
    }
}

/// Reads one request, `None` when the client closed first.
async fn read_request(stream: &mut TcpStream, buffer: &mut Vec<u8>) -> Result<Option<Seen>, std::io::Error> {
    let mut chunk = [0_u8; 4096];
    let header_end = loop {
        if let Some(offset) = buffer.windows(4).position(|window| window == b"\r\n\r\n") {
            break offset;
        }
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            return Ok(None);
        }
        buffer.extend_from_slice(chunk.get(..read).unwrap_or_default());
    };

    let head = String::from_utf8_lossy(buffer.get(..header_end).unwrap_or_default()).into_owned();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default().to_owned();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_owned(), value.trim().to_owned()))
        .collect();

    let declared: usize = headers
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    let body_start = header_end.saturating_add(4);
    while buffer.len() < body_start.saturating_add(declared) {
        let read = stream.read(&mut chunk).await?;
        if read == 0 {
            break;
        }
        buffer.extend_from_slice(chunk.get(..read).unwrap_or_default());
    }
    let body_end = body_start.saturating_add(declared).min(buffer.len());
    let body = buffer.get(body_start..body_end).unwrap_or_default().to_vec();
    buffer.drain(..body_end);

    Ok(Some(Seen {
        request_line,
        headers,
        body,
    }))
}
