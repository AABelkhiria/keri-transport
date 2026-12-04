//! A destination that records what it is handed.

use std::future::{Future, ready};
use std::sync::{Arc, Mutex};

use keri_http_server::Refusal;
use keri_http_server::ingest::{Destinations, Reply, Sink};

/// Records every resolved destination and delivered stream; refuses the destination `unknown`.
#[derive(Clone, Default)]
pub(crate) struct Recorder {
    destinations: Arc<Mutex<Vec<Option<String>>>>,
    streams: Arc<Mutex<Vec<Vec<u8>>>>,
}

impl Recorder {
    /// The destinations resolved so far.
    pub(crate) fn destinations(&self) -> Vec<Option<String>> {
        self.destinations.lock().map(|held| held.clone()).unwrap_or_default()
    }

    /// The streams delivered so far.
    pub(crate) fn streams(&self) -> Vec<Vec<u8>> {
        self.streams.lock().map(|held| held.clone()).unwrap_or_default()
    }
}

impl Destinations for Recorder {
    type Sink = Self;

    fn resolve(&self, destination: Option<&str>) -> impl Future<Output = Result<Self, Refusal>> + Send {
        if destination == Some("unknown") {
            return ready(Err(Refusal::not_found("unknown destination")));
        }
        if let Ok(mut held) = self.destinations.lock() {
            held.push(destination.map(str::to_owned));
        }
        ready(Ok(self.clone()))
    }
}

impl Sink for Recorder {
    fn deliver(self, stream: Vec<u8>) -> impl Future<Output = Result<Reply, Refusal>> + Send {
        if stream.starts_with(b"refuse") {
            return ready(Err(Refusal::bad_request("not a CESR stream")));
        }
        if let Ok(mut held) = self.streams.lock() {
            held.push(stream);
        }
        ready(Ok(Reply::Accepted))
    }
}
