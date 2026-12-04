//! Resolution over a transport.

use core::time::Duration;
use std::sync::Arc;

use keri_http::media;
use keri_http::message::{Method, Request, Response};
use keri_http::url::RequestUrl;
use keri_http_client::Transport;
use tokio::task::JoinSet;

use crate::error::OobiError;
use crate::moment::Moment;
use crate::oobiery::{Fetched, Handler, Oobiery};
use crate::record::Cue;
use crate::store::OobiStore;

/// How many OOBIs are fetched at once unless set otherwise.
pub const DEFAULT_CONCURRENCY: usize = 8;

/// Fetches what an [`Oobiery`] asks for and gives it the answers.
#[derive(Debug)]
pub struct Resolver<S, H> {
    oobiery: Oobiery<S>,
    handler: H,
    transport: Arc<dyn Transport>,
    deadline: Option<Duration>,
    response_limit: Option<usize>,
    concurrency: usize,
}

impl<S: OobiStore, H: Handler> Resolver<S, H> {
    /// A resolver for `oobiery`, fetching through `transport` and handing what is served to
    /// `handler`.
    #[must_use]
    pub fn new(oobiery: Oobiery<S>, handler: H, transport: Arc<dyn Transport>) -> Self {
        Self {
            oobiery,
            handler,
            transport,
            deadline: None,
            response_limit: None,
            concurrency: DEFAULT_CONCURRENCY,
        }
    }

    /// Sets each fetch's deadline; the transport's own applies otherwise.
    #[must_use]
    pub const fn deadline(mut self, deadline: Duration) -> Self {
        self.deadline = Some(deadline);
        self
    }

    /// Sets the largest body a fetch may return; the request default applies otherwise.
    #[must_use]
    pub const fn response_limit(mut self, limit: usize) -> Self {
        self.response_limit = Some(limit);
        self
    }

    /// Sets how many OOBIs are fetched at once, at least one.
    #[must_use]
    pub const fn concurrency(mut self, concurrency: usize) -> Self {
        self.concurrency = if concurrency == 0 { 1 } else { concurrency };
        self
    }

    /// The state machine.
    #[must_use]
    pub const fn oobiery(&self) -> &Oobiery<S> {
        &self.oobiery
    }

    /// The handler.
    #[must_use]
    pub const fn handler(&self) -> &H {
        &self.handler
    }

    /// Queues `url` for resolution at `now`.
    ///
    /// # Errors
    ///
    /// [`OobiError::Store`].
    pub fn queue(&mut self, url: &str, alias: Option<&str>, now: Moment) -> Result<(), OobiError> {
        self.oobiery.queue(url, alias, now)
    }

    /// Runs one pass at `now`: fetches every requested OOBI, handles the answers, queues
    /// retries and settles multi-OOBIs. Returns what settled.
    ///
    /// # Errors
    ///
    /// [`OobiError::Store`] or [`OobiError::Handler`]. OOBIs not handled when it happens stay
    /// requested and are fetched again in the next pass.
    pub async fn round(&mut self, now: Moment) -> Result<Vec<Cue>, OobiError> {
        let mut cues = self.oobiery.begin()?;
        let requested = self.oobiery.requested()?;
        for batch in requested.chunks(self.concurrency) {
            let mut fetches = JoinSet::new();
            for url in batch {
                let request = self.request(url);
                let transport = Arc::clone(&self.transport);
                let url = url.clone();
                fetches.spawn(async move {
                    let answer = match request {
                        Some(request) => transport.execute(request).await.map_or(Fetched::Unreachable, fetched),
                        None => refused(),
                    };
                    (url, answer)
                });
            }
            while let Some(joined) = fetches.join_next().await {
                // A fetch that panicked or was cancelled leaves its OOBI requested.
                if let Ok((url, fetched)) = joined {
                    cues.extend(self.oobiery.complete(&url, fetched, &mut self.handler, now)?);
                }
            }
        }
        cues.extend(self.oobiery.retry(now)?);
        cues.extend(self.oobiery.aggregate()?);
        Ok(cues)
    }

    fn request(&self, url: &str) -> Option<Request> {
        let mut builder = Request::builder(Method::Get, RequestUrl::new(url).ok()?);
        if let Some(deadline) = self.deadline {
            builder = builder.deadline(deadline);
        }
        if let Some(limit) = self.response_limit {
            builder = builder.response_limit(limit);
        }
        builder.build().ok()
    }
}

fn fetched(response: Response) -> Fetched {
    let header = |name: &str| response.headers().get(name).map(str::to_owned);
    Fetched::Response {
        status: response.status().as_u16(),
        content_type: header("content-type"),
        aid: header(media::KERI_AID),
        body: response.into_body(),
    }
}

/// What a URL no request can be built for is treated as: an answer that fails the OOBI.
const fn refused() -> Fetched {
    Fetched::Response {
        status: 400,
        content_type: None,
        aid: None,
        body: Vec::new(),
    }
}
