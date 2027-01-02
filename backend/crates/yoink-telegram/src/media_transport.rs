use std::{
    collections::HashSet,
    pin::Pin,
    sync::{LazyLock, Mutex},
    task::{Context, Poll},
    time::Duration,
};

use http_body::Body;
use reqwest::{StatusCode, multipart::Form};
use serde_json::Value;
use teloxide::Bot;
use tokio::{sync::watch, time::Instant};
use uuid::Uuid;
use yoink_application::metrics::{Histogram, Metrics};

#[derive(Clone)]
pub(super) struct MediaClient {
    pub bot: Bot,
    pub metrics: Metrics,
}

impl From<Bot> for MediaClient {
    fn from(bot: Bot) -> Self {
        Self {
            bot,
            metrics: Metrics::default(),
        }
    }
}

pub(super) const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const UPLOAD_IDLE: Duration = Duration::from_secs(30);
const ACK_TIMEOUT: Duration = Duration::from_secs(120);
static AWAITING_ACK: LazyLock<Mutex<HashSet<Uuid>>> = LazyLock::new(Mutex::default);

/// Whether the HTTP client finished consuming this operation's current request body
/// and is waiting for Telegram's response. This does not imply Telegram received it.
pub fn awaiting_ack(operation_id: Uuid) -> bool {
    AWAITING_ACK.lock().unwrap().contains(&operation_id)
}

#[derive(Clone, Copy, Default)]
struct Progress {
    first_poll: Option<Instant>,
    last_bytes: Option<Instant>,
    complete: Option<Instant>,
    bytes: u64,
}

struct WatchedBody {
    body: reqwest::Body,
    progress: watch::Sender<Progress>,
    remaining: Option<u64>,
}

impl Body for WatchedBody {
    type Data = <reqwest::Body as Body>::Data;
    type Error = reqwest::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<http_body::Frame<Self::Data>, Self::Error>>> {
        let now = Instant::now();
        self.progress.send_if_modified(|progress| {
            if progress.first_poll.is_some() {
                return false;
            }
            progress.first_poll = Some(now);
            true
        });
        let result = Pin::new(&mut self.body).poll_frame(cx);
        let bytes = match &result {
            Poll::Ready(Some(Ok(frame))) => frame.data_ref().map_or(0, |bytes| bytes.len() as u64),
            _ => 0,
        };
        if let Some(remaining) = &mut self.remaining {
            *remaining = remaining.saturating_sub(bytes);
        }
        let end = matches!(result, Poll::Ready(None)) || self.remaining == Some(0);
        if bytes != 0 || end {
            self.progress.send_modify(|progress| {
                if bytes != 0 {
                    progress.last_bytes = Some(now);
                    progress.bytes = progress.bytes.saturating_add(bytes);
                }
                if end {
                    progress.complete.get_or_insert(now);
                }
            });
        }
        result
    }

    fn size_hint(&self) -> http_body::SizeHint {
        self.body.size_hint()
    }
}

pub(super) fn request(bot: &Bot, method: &str) -> reqwest::RequestBuilder {
    let mut endpoint = bot.api_url();
    endpoint
        .path_segments_mut()
        .expect("validated Telegram API URL")
        .pop_if_empty()
        .push(&format!("bot{}", bot.token()))
        .push(method);
    endpoint.set_query(None);
    endpoint.set_fragment(None);
    bot.client().post(endpoint)
}

#[derive(Debug)]
pub(super) struct Failure(pub(super) &'static str);

// Deserialize the envelope directly: parsing to Value first silently accepts
// duplicate keys, including contradictory success and retry instructions.
#[derive(serde::Deserialize)]
pub(super) struct Reply {
    ok: bool,
    pub result: Option<Value>,
    pub description: Option<String>,
    error_code: Option<u16>,
    parameters: Option<Parameters>,
}

#[derive(serde::Deserialize)]
struct Parameters {
    retry_after: Option<i64>,
}

impl Reply {
    pub fn success(&self, status: StatusCode) -> bool {
        status.is_success() && self.ok && self.error_code.is_none() && self.result.is_some()
    }

    pub fn rejection(&self, status: StatusCode) -> bool {
        !self.ok
            && self.result.is_none()
            && self.error_code.is_some_and(|code| {
                (400..500).contains(&code) && (status.is_success() || status.as_u16() == code)
            })
    }

    pub fn retry_after(&self, status: StatusCode) -> Option<Duration> {
        if !self.rejection(status) || self.error_code != Some(429) {
            return None;
        }
        self.parameters
            .as_ref()?
            .retry_after
            .filter(|seconds| (1..=i64::from(i32::MAX)).contains(seconds))
            .map(|seconds| Duration::from_secs(seconds as u64))
    }
}

fn network(error: reqwest::Error) -> Failure {
    if error.is_connect() && error.is_timeout() {
        Failure("connect_timeout")
    } else if error.is_connect() {
        Failure("connect")
    } else {
        Failure("transport")
    }
}

struct Attempt {
    metrics: Metrics,
    method: &'static str,
    operation_id: Option<Uuid>,
    started: Instant,
    progress: watch::Receiver<Progress>,
    awaiting: bool,
    outcome: &'static str,
}

impl Attempt {
    fn mark_awaiting(&mut self) {
        self.awaiting = true;
        if let Some(id) = self.operation_id {
            AWAITING_ACK.lock().unwrap().insert(id);
        }
    }
}

impl Drop for Attempt {
    fn drop(&mut self) {
        if self.awaiting
            && let Some(id) = self.operation_id
        {
            AWAITING_ACK.lock().unwrap().remove(&id);
        }
        let progress = *self.progress.borrow();
        let now = Instant::now();
        if let Some(start) = progress.first_poll {
            self.metrics.observe(
                Histogram::TelegramUpload,
                (progress.complete.unwrap_or(now) - start).as_secs_f64(),
            );
        }
        if let Some(end) = progress.complete {
            self.metrics
                .observe(Histogram::TelegramAck, (now - end).as_secs_f64());
        }
        // The first body poll is a transport milestone, not a TCP handshake timestamp.
        tracing::info!(
            method = self.method,
            operation_id = ?self.operation_id,
            outcome = self.outcome,
            body_bytes = progress.bytes,
            before_body_ms = (progress.first_poll.unwrap_or(now) - self.started).as_millis() as u64,
            upload_ms = progress.first_poll.map(|start| (progress.complete.unwrap_or(now) - start).as_millis() as u64),
            ack_ms = progress.complete.map(|end| (now - end).as_millis() as u64),
            elapsed_ms = (now - self.started).as_millis() as u64,
            "Telegram media transport finished"
        );
    }
}

async fn deadline(
    attempt: &mut Attempt,
    streaming: bool,
    upload_idle: Duration,
    ack_timeout: Duration,
) -> Failure {
    loop {
        let progress = *attempt.progress.borrow_and_update();
        let limit = if let Some(complete) = progress.complete {
            if !attempt.awaiting {
                attempt.mark_awaiting();
            }
            Some((complete + ack_timeout, Failure("ack_timeout")))
        } else if streaming {
            progress
                .last_bytes
                .or(progress.first_poll)
                .map(|last| (last + upload_idle, Failure("upload_idle")))
        } else {
            Some((attempt.started + ack_timeout, Failure("ack_timeout")))
        };
        if let Some((at, failure)) = limit {
            tokio::select! {
                biased;
                _ = attempt.progress.changed() => {},
                _ = tokio::time::sleep_until(at) => return failure,
            }
        } else {
            let _ = attempt.progress.changed().await;
        }
    }
}

pub(super) async fn send<T>(
    client: &MediaClient,
    method: &'static str,
    form: Form,
    streaming: bool,
    operation_id: Option<Uuid>,
    response_limit: usize,
    decode: impl FnOnce(StatusCode, Reply, bool) -> T,
) -> Result<T, Failure> {
    let bot = &client.bot;
    let mut request = request(bot, method)
        .multipart(form)
        .build()
        .map_err(network)?;
    let (progress_tx, progress_rx) = watch::channel(Progress::default());
    let mut attempt = Attempt {
        metrics: client.metrics.clone(),
        method,
        operation_id,
        started: Instant::now(),
        progress: progress_rx,
        awaiting: false,
        outcome: "interrupted",
    };
    if let Some(body) = request.body_mut().take() {
        // Hyper may stop polling at Content-Length without asking for EOF.
        // Reqwest's multipart stream itself does not advertise an exact size.
        let remaining = request
            .headers()
            .get(reqwest::header::CONTENT_LENGTH)
            .and_then(|length| length.to_str().ok()?.parse().ok())
            .or_else(|| body.size_hint().exact());
        *request.body_mut() = Some(reqwest::Body::wrap(WatchedBody {
            body,
            progress: progress_tx.clone(),
            remaining,
        }));
    }
    // Keep the sender open until both branches finish so a dropped body cannot
    // wake the deadline loop repeatedly.
    let response = async {
        let mut response = bot.client().execute(request).await.map_err(network)?;
        let status = response.status();
        if response
            .content_length()
            .is_some_and(|n| n > response_limit as u64)
        {
            return Err(Failure("response_limit"));
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(network)? {
            if bytes.len().saturating_add(chunk.len()) > response_limit {
                return Err(Failure("response_limit"));
            }
            bytes.extend_from_slice(&chunk);
        }
        let value: Reply =
            serde_json::from_slice(&bytes).map_err(|_| Failure("invalid_response"))?;
        Ok::<_, Failure>((status, value))
    };
    let result = tokio::select! {
        biased;
        result = response => result,
        failure = deadline(&mut attempt, streaming, UPLOAD_IDLE, ACK_TIMEOUT) => Err(failure),
    };
    drop(progress_tx);
    attempt.outcome = match &result {
        Ok((status, value)) if value.success(*status) => "acknowledged",
        Ok((status, value)) if value.rejection(*status) => "telegram_error",
        Ok(_) => "invalid_response",
        Err(failure) => failure.0,
    };
    let body_complete = attempt.progress.borrow().complete.is_some();
    result.map(|(status, value)| decode(status, value, body_complete))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attempt() -> (watch::Sender<Progress>, Attempt, Uuid) {
        let id = Uuid::new_v4();
        let (tx, rx) = watch::channel(Progress::default());
        (
            tx,
            Attempt {
                metrics: Metrics::default(),
                method: "test",
                operation_id: Some(id),
                started: Instant::now(),
                progress: rx,
                awaiting: false,
                outcome: "test",
            },
            id,
        )
    }

    #[tokio::test(start_paused = true)]
    async fn idle_limit_only_runs_during_streaming_and_moving_bytes_reset_it() {
        let (tx, mut attempt, id) = attempt();
        let idle = Duration::from_secs(3);
        let timer = deadline(&mut attempt, true, idle, Duration::from_secs(20));
        tokio::pin!(timer);
        assert!(futures::poll!(&mut timer).is_pending());
        tokio::time::advance(Duration::from_secs(4)).await;
        assert!(futures::poll!(&mut timer).is_pending());
        tx.send_modify(|p| p.first_poll = Some(Instant::now()));
        for bytes in 1..=4 {
            assert!(futures::poll!(&mut timer).is_pending());
            tokio::time::advance(Duration::from_secs(2)).await;
            tx.send_modify(|p| {
                p.last_bytes = Some(Instant::now());
                p.bytes = bytes;
            });
        }
        assert!(!awaiting_ack(id));
        assert!(futures::poll!(&mut timer).is_pending());
        tokio::time::advance(idle).await;
        assert_eq!(timer.await.0, "upload_idle");
    }

    #[tokio::test(start_paused = true)]
    async fn completed_body_gets_separate_ack_limit_and_registry_cleans_up() {
        let (tx, mut attempt, id) = attempt();
        let idle = Duration::from_secs(3);
        let ack = Duration::from_secs(15);
        let now = Instant::now();
        tx.send_modify(|p| {
            p.first_poll = Some(now);
            p.last_bytes = Some(now);
            p.complete = Some(now);
        });
        {
            let timer = deadline(&mut attempt, true, idle, ack);
            tokio::pin!(timer);
            assert!(futures::poll!(&mut timer).is_pending());
            assert!(awaiting_ack(id));
            tokio::time::advance(idle * 2).await;
            assert!(futures::poll!(&mut timer).is_pending());
            assert_eq!(timer.await.0, "ack_timeout");
        }
        drop(attempt);
        assert!(!awaiting_ack(id));
    }

    #[tokio::test]
    async fn multipart_enters_ack_phase_before_the_wire_response() {
        use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bot = Bot::with_client(
            "123:fixture",
            reqwest::Client::builder().no_proxy().build().unwrap(),
        )
        .set_api_url(
            format!("http://{}", listener.local_addr().unwrap())
                .parse()
                .unwrap(),
        );
        let id = Uuid::new_v4();
        let server = async {
            let (socket, _) = listener.accept().await.unwrap();
            let mut socket = BufReader::new(socket);
            let mut length: usize = 0;
            loop {
                let mut line = String::new();
                assert_ne!(socket.read_line(&mut line).await.unwrap(), 0);
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
            }
            let mut body = vec![0; length];
            socket.read_exact(&mut body).await.unwrap();
            assert!(
                String::from_utf8(body)
                    .unwrap()
                    .contains("fixture media bytes")
            );
            while !awaiting_ack(id) {
                tokio::task::yield_now().await;
            }
            let response = r#"{"ok":true,"result":true}"#;
            socket.get_mut().write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}", response.len())
                    .as_bytes(),
            ).await.unwrap();
        };
        let client = MediaClient::from(bot);
        let upload = send(
            &client,
            "sendDocument",
            Form::new().part(
                "document",
                reqwest::multipart::Part::bytes(b"fixture media bytes".to_vec()),
            ),
            true,
            Some(id),
            1024,
            |status, value, complete| {
                value.success(status) && value.result == Some(Value::Bool(true)) && complete
            },
        );
        let (result, ()) = tokio::time::timeout(Duration::from_secs(3), async {
            tokio::join!(upload, server)
        })
        .await
        .unwrap();
        assert!(result.unwrap());
        let observations = client.metrics.snapshot().histograms;
        assert_eq!(observations["telegram_upload_seconds"].count, 1);
        assert_eq!(observations["telegram_ack_seconds"].count, 1);
        assert!(!awaiting_ack(id));
    }

    #[test]
    fn contradictory_or_duplicate_responses_never_authorize_retry() {
        for raw in [
            r#"{"ok":true,"ok":false,"error_code":429,"parameters":{"retry_after":1}}"#,
            r#"{"ok":false,"error_code":500,"error_code":429,"parameters":{"retry_after":1}}"#,
            r#"{"ok":false,"error_code":429,"parameters":{"retry_after":30,"retry_after":1}}"#,
        ] {
            assert!(serde_json::from_str::<Reply>(raw).is_err());
        }
    }

    #[test]
    fn only_a_positive_explicit_telegram_429_supplies_a_retry_delay() {
        use serde_json::json;
        let reply = |value| serde_json::from_value::<Reply>(value).unwrap();
        for (ok, code, seconds) in [
            (true, 429, 1),
            (false, 500, 1),
            (false, 429, 0),
            (false, 429, -1),
            (false, 429, i64::from(i32::MAX) + 1),
        ] {
            let value =
                reply(json!({"ok":ok,"error_code":code,"parameters":{"retry_after":seconds}}));
            assert_eq!(value.retry_after(StatusCode::TOO_MANY_REQUESTS), None);
        }
        let limited = reply(json!({"ok":false,"error_code":429,"parameters":{"retry_after":20}}));
        assert_eq!(limited.retry_after(StatusCode::BAD_GATEWAY), None);
        assert_eq!(limited.retry_after(StatusCode::BAD_REQUEST), None);
        let mixed =
            reply(json!({"ok":false,"error_code":429,"parameters":{"retry_after":1},"result":{}}));
        assert_eq!(mixed.retry_after(StatusCode::OK), None);
        assert_eq!(
            limited.retry_after(StatusCode::TOO_MANY_REQUESTS),
            Some(Duration::from_secs(20))
        );
    }
}
