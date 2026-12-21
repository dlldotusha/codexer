use crate::core::{self, Profile, Result, State, Usage, Window};
use crate::daemon::{self, CommandRequest};
use axum::{
    Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Request, State as AxumState},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
    routing::any,
};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    sync::Arc,
    time::Duration,
};
use subtle::ConstantTimeEq;
use tokio::sync::Mutex;
use uuid::Uuid;

const BODY_LIMIT: usize = 64 * 1024 * 1024;
const ERROR_LIMIT: usize = 64 * 1024;
const RETRY_DELAY: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(15);
const RESPONSE_TIMEOUT: Duration = Duration::from_secs(90);
const REFRESH_TIMEOUT: Duration = Duration::from_secs(40);
const REFRESH_FAILURE_TTL: Duration = Duration::from_secs(10);
const OPENAI_UPSTREAM: &str = "https://chatgpt.com/backend-api";

#[derive(Clone)]
struct Context {
    root: PathBuf,
    bearer: String,
    upstream: String,
    client: reqwest::Client,
    pool: Arc<Mutex<Pool>>,
    reports: Arc<Mutex<()>>,
}

#[derive(Default)]
struct Pool {
    active: Option<Uuid>,
    unavailable: HashMap<Uuid, (u64, tokio::time::Instant)>,
    refresh_locks: HashMap<Uuid, Arc<Mutex<()>>>,
    refresh_failures: HashMap<Uuid, (u64, tokio::time::Instant)>,
    pins: HashMap<Uuid, Arc<Mutex<Pin>>>,
}

struct Pin {
    profile: Uuid,
    generation: u64,
    expires: tokio::time::Instant,
}

#[derive(Deserialize)]
struct PinRequest {
    profile: Uuid,
    generation: u64,
}

#[derive(Deserialize)]
struct AuthFile {
    auth_mode: Option<String>,
    tokens: Option<Tokens>,
}

#[derive(Deserialize)]
struct Tokens {
    access_token: String,
    account_id: Option<String>,
    id_token: Option<String>,
}

impl Tokens {
    fn fingerprint(&self) -> Option<String> {
        crate::local::token_fingerprint(self.id_token.as_deref()?, self.account_id.as_deref())
    }
}

pub async fn serve(root: PathBuf, port: u16, bearer: String) -> Result<()> {
    let listener =
        std::net::TcpListener::bind(SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), port))?;
    listener.set_nonblocking(true)?;
    serve_listener(root, listener, bearer).await
}

pub async fn serve_listener(
    root: PathBuf,
    listener: std::net::TcpListener,
    bearer: String,
) -> Result<()> {
    let upstream = upstream_url()?;
    let client = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(CONNECT_TIMEOUT)
        .build()?;
    let context = Context {
        root,
        bearer,
        upstream,
        client,
        pool: Arc::new(Mutex::new(Pool::default())),
        reports: Arc::new(Mutex::new(())),
    };
    let app = Router::new()
        .fallback(any(handle))
        .layer(DefaultBodyLimit::max(BODY_LIMIT))
        .with_state(context);
    let listener = tokio::net::TcpListener::from_std(listener)?;
    axum::serve(listener, app).await?;
    Ok(())
}

fn upstream_url() -> Result<String> {
    let Some(value) = std::env::var_os("CODEXER_TEST_UPSTREAM") else {
        return Ok(OPENAI_UPSTREAM.to_owned());
    };
    let url = reqwest::Url::parse(&value.to_string_lossy())?;
    if url.scheme() != "http"
        || url.host_str() != Some("127.0.0.1")
        || url.port().is_none()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return Err("The test backend must use 127.0.0.1 and an explicit port".into());
    }
    Ok(url.as_str().trim_end_matches('/').to_owned())
}

fn route(method: &Method, path: &str) -> Option<&'static str> {
    match (method.as_str(), path) {
        ("POST", "/responses" | "/v1/responses" | "/codex/responses" | "/v1/codex/responses") => {
            Some("/codex/responses")
        }
        ("GET", "/models" | "/v1/models") => Some("/models"),
        ("POST", "/images/generations" | "/v1/images/generations") => {
            Some("/codex/images/generations")
        }
        ("POST", "/images/edits" | "/v1/images/edits") => Some("/codex/images/edits"),
        ("POST", "/transcribe" | "/v1/transcribe") => Some("/transcribe"),
        ("POST", "/alpha/search" | "/codex/alpha/search") => Some("/codex/alpha/search"),
        ("GET", "/thread/goal/get" | "/codex/thread/goal/get") => Some("/codex/thread/goal/get"),
        ("POST", "/thread/goal/set" | "/codex/thread/goal/set") => Some("/codex/thread/goal/set"),
        _ => None,
    }
}

async fn handle(AxumState(context): AxumState<Context>, request: Request) -> Response {
    let authorization = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    let expected = format!("Bearer {}", context.bearer);
    let local = authorization.is_some_and(|value| {
        value.len() == expected.len() && bool::from(value.as_bytes().ct_eq(expected.as_bytes()))
    });
    let saved_login = !local
        && authorization
            .and_then(|value| value.strip_prefix("Bearer "))
            .is_some_and(|bearer| is_local_login(&context, bearer));
    if !local && !saved_login {
        return (StatusCode::UNAUTHORIZED, "Local authentication failed").into_response();
    }
    let request_path = request.uri().path().to_owned();
    let segments: Vec<_> = request_path.split('/').filter(|s| !s.is_empty()).collect();
    let relay = if segments.first() == Some(&"relay") {
        match segments.get(1).and_then(|s| Uuid::parse_str(s).ok()) {
            Some(id) => Some(id),
            None => return StatusCode::NOT_FOUND.into_response(),
        }
    } else {
        None
    };
    if let Some(session) = relay
        && segments.get(2) == Some(&"pin")
    {
        if !local {
            return StatusCode::UNAUTHORIZED.into_response();
        }
        return handle_pin(&context, session, &segments[3..], request).await;
    }
    if request.headers().get(header::UPGRADE).is_some() {
        return (
            StatusCode::UPGRADE_REQUIRED,
            "This connection requires HTTP",
        )
            .into_response();
    }
    let route_path = if relay.is_some() {
        format!("/{}", segments[2..].join("/"))
    } else {
        request.uri().path().to_owned()
    };
    let Some(path) = route(request.method(), &route_path) else {
        return (StatusCode::NOT_FOUND, "Unsupported route").into_response();
    };
    let query = request
        .uri()
        .query()
        .map(|query| format!("?{query}"))
        .unwrap_or_default();
    let method = request.method().clone();
    let mut inbound = request.headers().clone();
    inbound.remove("x-codexer-retry-exclude");
    let body = match axum::body::to_bytes(request.into_body(), BODY_LIMIT).await {
        Ok(body) => body,
        Err(_) => return (StatusCode::PAYLOAD_TOO_LARGE, "Request too large").into_response(),
    };
    if path == "/codex/responses"
        && crate::local::mark_proxied_thread(&context.root, &inbound).is_err()
    {
        return (StatusCode::BAD_REQUEST, "A valid thread-id is required").into_response();
    }
    match forward(&context, method, path, &query, inbound, body, relay).await {
        Ok(response) => response,
        Err(_) => (StatusCode::BAD_GATEWAY, "Backend connection failed").into_response(),
    }
}

async fn handle_pin(context: &Context, session: Uuid, tail: &[&str], request: Request) -> Response {
    let method = request.method().clone();
    if method == Method::POST && tail.is_empty() {
        let body = match axum::body::to_bytes(request.into_body(), 4096).await {
            Ok(v) => v,
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        };
        let pin: PinRequest = match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(_) => return StatusCode::BAD_REQUEST.into_response(),
        };
        let state: State = match core::read_json(&context.root.join("state.json")) {
            Ok(v) => v,
            Err(_) => return StatusCode::SERVICE_UNAVAILABLE.into_response(),
        };
        if !state
            .profiles
            .iter()
            .any(|p| p.id == pin.profile && p.signed_in && !p.archived)
        {
            return StatusCode::CONFLICT.into_response();
        }
        let mut pool = context.pool.lock().await;
        pool.pins.retain(|_, v| {
            v.try_lock()
                .map_or(true, |v| v.expires > tokio::time::Instant::now())
        });
        if !pool.pins.contains_key(&session) && pool.pins.len() >= 16384 {
            return StatusCode::TOO_MANY_REQUESTS.into_response();
        }
        pool.pins.insert(
            session,
            Arc::new(Mutex::new(Pin {
                profile: pin.profile,
                generation: pin.generation,
                expires: tokio::time::Instant::now() + Duration::from_secs(6 * 3600),
            })),
        );
        return StatusCode::NO_CONTENT.into_response();
    }
    if method == Method::DELETE && tail.is_empty() {
        let mut pool = context.pool.lock().await;
        pool.pins.remove(&session);
        return StatusCode::NO_CONTENT.into_response();
    }
    if method == Method::GET && tail.is_empty() {
        let pin = context.pool.lock().await.pins.get(&session).cloned();
        if let Some(pin) = pin {
            // A response can hold the account lock until its first event.
            // Let the heartbeat retry without waiting for the upstream server.
            let Ok(mut pin) = pin.try_lock() else {
                return StatusCode::NO_CONTENT.into_response();
            };
            if pin.expires > tokio::time::Instant::now() {
                pin.expires = tokio::time::Instant::now() + Duration::from_secs(6 * 3600);
                return axum::Json(
                    serde_json::json!({"profile":pin.profile,"generation":pin.generation}),
                )
                .into_response();
            }
        }
        return StatusCode::NOT_FOUND.into_response();
    }
    StatusCode::BAD_REQUEST.into_response()
}

fn is_local_login(context: &Context, bearer: &str) -> bool {
    if bearer.is_empty() {
        return false;
    }
    let matches = |token: Tokens| {
        token.access_token.len() == bearer.len()
            && bool::from(token.access_token.as_bytes().ct_eq(bearer.as_bytes()))
    };
    // The installed CLI may send its ordinary login. Accept it only as a
    // local credential; forwarding candidates come exclusively from State.
    if core::ordinary_codex_home()
        .ok()
        .and_then(|home| read_token(&home))
        .is_some_and(matches)
    {
        return true;
    }
    let Ok(state) = core::read_json::<State>(&context.root.join("state.json")) else {
        return false;
    };
    state
        .profiles
        .iter()
        .filter(|profile| !profile.archived)
        .any(|profile| load_token(context, profile).is_some_and(matches))
}

async fn forward(
    context: &Context,
    method: Method,
    path: &str,
    query: &str,
    headers: HeaderMap,
    body: Bytes,
    relay: Option<Uuid>,
) -> Result<Response> {
    let state: State = core::read_json(&context.root.join("state.json"))?;
    let pin = if let Some(session) = relay
        && path == "/codex/responses"
    {
        let pin = context.pool.lock().await.pins.get(&session).cloned();
        let Some(pin) = pin else {
            return Ok((StatusCode::CONFLICT, "No account is pinned to this turn").into_response());
        };
        Some(pin)
    } else {
        None
    };
    let mut pinned = match &pin {
        Some(pin) => Some(pin.lock().await),
        None => None,
    };
    if pinned
        .as_ref()
        .is_some_and(|p| p.expires <= tokio::time::Instant::now())
    {
        return Ok((
            StatusCode::CONFLICT,
            "The account pin for this turn has expired",
        )
            .into_response());
    }
    let active = {
        let mut pool = context.pool.lock().await;
        let now = tokio::time::Instant::now();
        pool.unavailable.retain(|_, (_, until)| *until > now);
        pool.refresh_failures.retain(|_, (_, until)| *until > now);
        pinned
            .as_ref()
            .map(|p| p.profile)
            .or(state.active)
            .or(pool.active)
    };
    let mut profiles: Vec<_> = state
        .profiles
        .iter()
        .filter(|profile| {
            let excluded = headers
                .get("x-codexer-retry-exclude")
                .and_then(|v| v.to_str().ok())
                .is_some_and(|ids| {
                    ids.split(',')
                        .any(|id| Uuid::parse_str(id).ok() == Some(profile.id))
                });
            profile.signed_in && !profile.archived && !excluded
        })
        .collect();
    let order_time = core::now();
    profiles.sort_by_cached_key(|profile| {
        let valid = profile.login_fingerprint.is_some()
            && load_token(context, profile).and_then(|token| token.fingerprint())
                == profile.login_fingerprint;
        (
            Some(profile.id) != active,
            if valid {
                profile.reset_order(order_time)
            } else {
                (u64::MAX, u64::MAX)
            },
        )
    });
    let mut last_rejection = None;
    for profile in profiles {
        let Some(mut token) = load_token(context, profile) else {
            continue;
        };
        if profile.usage.ordinary_allowed == Some(false)
            && profile
                .usage
                .limit_reset_at
                .is_some_and(|reset| reset > core::now())
            && profile.login_fingerprint.is_some()
            && profile.login_fingerprint == token.fingerprint()
        {
            continue;
        }
        // A fresh zero in either window blocks usage even if the server's
        // broader ordinary-usage flag has not yet been updated.
        if profile.login_fingerprint.is_some()
            && profile.login_fingerprint == token.fingerprint()
            && [profile.usage.session, profile.usage.weekly]
                .iter()
                .any(|window| window.current_remaining(order_time) == Some(0))
        {
            continue;
        }
        if context
            .pool
            .lock()
            .await
            .unavailable
            .get(&profile.id)
            .is_some_and(|(key, until)| {
                *key == token_fingerprint(&token.access_token)
                    && *until > tokio::time::Instant::now()
            })
        {
            continue;
        }
        if token_expired(&token.access_token) {
            let Some(reloaded) = refreshed_token(context, profile, &token.access_token).await
            else {
                continue;
            };
            if token_expired(&reloaded.access_token) {
                continue;
            }
            token = reloaded;
        }
        let mut outgoing = reqwest::header::HeaderMap::new();
        for (name, value) in &headers {
            if !is_hop_header(name.as_str())
                && !connection_header(&headers, name.as_str())
                && name != header::AUTHORIZATION
                && name != header::COOKIE
                && name.as_str() != "chatgpt-account-id"
                && name.as_str() != "x-codexer-retry-exclude"
            {
                outgoing.append(name.clone(), value.clone());
            }
        }
        let auth = format!("Bearer {}", token.access_token);
        let Ok(auth) = HeaderValue::from_str(&auth) else {
            continue;
        };
        outgoing.insert(header::AUTHORIZATION, auth);
        if let Some(account) = &token.account_id {
            let Ok(account) = HeaderValue::from_str(account) else {
                continue;
            };
            outgoing.insert("chatgpt-account-id", account);
        }
        let url = format!("{}{path}{query}", context.upstream);
        let mut response = tokio::time::timeout(
            RESPONSE_TIMEOUT,
            context
                .client
                .request(method.clone(), &url)
                .headers(outgoing.clone())
                .body(body.clone())
                .send(),
        )
        .await??;
        if response.status() == StatusCode::UNAUTHORIZED
            && let Some(reloaded) = refreshed_token(context, profile, &token.access_token).await
            && reloaded.access_token != token.access_token
            && !token_expired(&reloaded.access_token)
        {
            let auth = format!("Bearer {}", reloaded.access_token);
            if let Ok(value) = HeaderValue::from_str(&auth) {
                outgoing.insert(header::AUTHORIZATION, value);
                outgoing.remove("chatgpt-account-id");
                if let Some(account) = &reloaded.account_id
                    && let Ok(value) = HeaderValue::from_str(account)
                {
                    outgoing.insert("chatgpt-account-id", value);
                }
                response = tokio::time::timeout(
                    RESPONSE_TIMEOUT,
                    context
                        .client
                        .request(method.clone(), &url)
                        .headers(outgoing)
                        .body(body.clone())
                        .send(),
                )
                .await??;
                token = reloaded;
            }
        }
        if path == "/codex/responses"
            && (response.status().is_success()
                || response.status() == StatusCode::TOO_MANY_REQUESTS)
            && let Some(usage) = quota_headers(response.headers())
            && let Some(fingerprint) = token.fingerprint()
        {
            let observed_at = core::now();
            let _order = context.reports.lock().await;
            report(
                &context.root,
                CommandRequest::Quota(profile.id, usage, observed_at, fingerprint),
            )
            .await;
        }
        if response.status() == StatusCode::TOO_MANY_REQUESTS {
            let status = response.status();
            let headers = response.headers().clone();
            let bytes = read_error(response).await?;
            if bytes.len() <= ERROR_LIMIT && usage_limit(&bytes) {
                let metadata = serde_json::from_slice::<serde_json::Value>(&bytes).ok();
                let reset = metadata.as_ref().and_then(limit_reset);
                report_limit_window(context, profile, &token, metadata.as_ref()).await;
                mark_limited(context, profile, &token, reset).await;
                last_rejection = Some((status, headers, bytes));
                continue;
            }
            return response_from_bytes(status, headers, bytes);
        }
        let is_sse = response.status().is_success()
            && path == "/codex/responses"
            && response
                .headers()
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .is_none_or(|value| value.to_ascii_lowercase().starts_with("text/event-stream"));
        if is_sse {
            let status = response.status();
            let response_headers = response.headers().clone();
            let (prefix, rest, limited) = first_event(response).await?;
            if !response_headers.contains_key(header::CONTENT_TYPE) && !frame_has_data(&prefix) {
                if let Some(pin) = pinned.as_mut() {
                    pin.profile = profile.id;
                }
                mark_routed(
                    context,
                    profile,
                    &token,
                    pinned
                        .as_ref()
                        .map_or(state.selection_generation, |pin| pin.generation),
                )
                .await;
                let stream =
                    futures_util::stream::once(async move { Ok::<_, std::io::Error>(prefix) })
                        .chain(rest.map_err(std::io::Error::other));
                return make_response(status, response_headers, Body::from_stream(stream));
            }
            if limited {
                let metadata = stream_limit_metadata(&prefix);
                let reset = metadata.as_ref().and_then(limit_reset);
                report_limit_window(context, profile, &token, metadata.as_ref()).await;
                mark_limited(context, profile, &token, reset).await;
                last_rejection = Some((
                    StatusCode::TOO_MANY_REQUESTS,
                    HeaderMap::new(),
                    Bytes::from_static(b"{\"error\":{\"type\":\"usage_limit_reached\"}}"),
                ));
                continue;
            }
            if let Some(pin) = pinned.as_mut() {
                pin.profile = profile.id;
            }
            mark_routed(
                context,
                profile,
                &token,
                pinned
                    .as_ref()
                    .map_or(state.selection_generation, |p| p.generation),
            )
            .await;
            if relay.is_some() {
                let mut response_headers = response_headers;
                response_headers.remove(header::CONTENT_LENGTH);
                response_headers.remove(header::CONTENT_ENCODING);
                response_headers.insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("text/event-stream"),
                );
                let initial = futures_util::stream::once(async move { Ok(prefix) })
                    .chain(rest)
                    .boxed();
                let response_body = replayable_stream(
                    context.clone(),
                    RetryRequest {
                        method: method.clone(),
                        path: path.to_owned(),
                        query: query.to_owned(),
                        headers: headers.clone(),
                        body: body.clone(),
                        relay,
                    },
                    profile.clone(),
                    token,
                    initial,
                );
                return make_response(status, response_headers, response_body);
            }
            let stream = futures_util::stream::once(async move { Ok::<_, std::io::Error>(prefix) })
                .chain(rest.map_err(std::io::Error::other));
            let server = context.clone();
            let profile_id = profile.id;
            let identity = token.fingerprint();
            let mut observer = StreamQuota::default();
            let stream = stream
                .map(move |chunk| {
                    let usage = identity
                        .as_ref()
                        .and_then(|_| chunk.as_ref().ok())
                        .and_then(|bytes| observer.read(bytes));
                    let observation = usage.zip(identity.clone());
                    observer.report_tokens(&server, profile_id, identity.as_deref());
                    let server = server.clone();
                    async move {
                        if let Some((usage, identity)) = observation {
                            let at = core::now();
                            let _order = server.reports.lock().await;
                            report(
                                &server.root,
                                CommandRequest::Quota(profile_id, usage, at, identity),
                            )
                            .await;
                        }
                        chunk
                    }
                })
                .buffered(1);
            return make_response(status, response_headers, Body::from_stream(stream));
        }
        if response.status().is_success() {
            if let Some(pin) = pinned.as_mut() {
                pin.profile = profile.id;
            }
            mark_routed(
                context,
                profile,
                &token,
                pinned
                    .as_ref()
                    .map_or(state.selection_generation, |p| p.generation),
            )
            .await;
        }
        let status = response.status();
        let response_headers = response.headers().clone();
        let stream = response.bytes_stream().map_err(std::io::Error::other);
        return make_response(status, response_headers, Body::from_stream(stream));
    }
    if let Some((status, headers, body)) = last_rejection {
        return response_from_bytes(status, headers, body);
    }
    Ok((StatusCode::SERVICE_UNAVAILABLE, "No accounts available").into_response())
}

#[derive(Default)]
struct StreamQuota {
    frame: Vec<u8>,
    discard_frame: bool,
    line_has_data: bool,
    tokens: Option<crate::history::Tokens>,
    recorded: bool,
}

impl StreamQuota {
    fn report_tokens(&mut self, server: &Context, id: Uuid, identity: Option<&str>) {
        if let Some((tokens, login)) = self.tokens.take().zip(identity) {
            let root = server.root.clone();
            let event = CommandRequest::Tokens(id, tokens, core::now(), login.to_owned());
            // History must never hold up delivery of the final response.
            tokio::spawn(async move {
                report(&root, event).await;
            });
        }
    }

    fn read(&mut self, bytes: &[u8]) -> Option<Usage> {
        let mut latest = Usage::default();
        for line in bytes.split_inclusive(|byte| *byte == b'\n') {
            if !self.discard_frame {
                if self.frame.len() + line.len() <= ERROR_LIMIT {
                    self.frame.extend_from_slice(line);
                } else {
                    self.frame.clear();
                    self.discard_frame = true;
                }
            }
            self.line_has_data |= line.iter().any(|byte| !matches!(byte, b'\r' | b'\n'));
            if line.ends_with(b"\n") {
                if !self.line_has_data {
                    if !self.discard_frame
                        && let Some(update) = quota_event(&self.frame)
                    {
                        if update.session.remaining.is_some() {
                            latest.session = update.session;
                        }
                        if update.weekly.remaining.is_some() {
                            latest.weekly = update.weekly;
                        }
                    }
                    if !self.recorded
                        && !self.discard_frame
                        && self.frame.windows(7).any(|s| s == b"\"usage\"")
                        && let Some(v) = sse_json(&self.frame)
                        && matches!(
                            v["type"].as_str(),
                            Some("response.completed" | "response.incomplete")
                        )
                    {
                        self.tokens = crate::history::Tokens::parse(&v["response"]["usage"]);
                        self.recorded = self.tokens.is_some();
                    }
                    self.frame.clear();
                    self.discard_frame = false;
                }
                self.line_has_data = false;
            }
        }
        (latest.session.remaining.is_some() || latest.weekly.remaining.is_some()).then_some(latest)
    }
}

fn quota_event(frame: &[u8]) -> Option<Usage> {
    if !frame
        .windows(b"codex.rate_limits".len())
        .any(|part| part == b"codex.rate_limits")
    {
        return None;
    }
    let data = std::str::from_utf8(frame)
        .ok()?
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(|line| line.strip_prefix(' ').unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n");
    let event: serde_json::Value = serde_json::from_str(&data).ok()?;
    if event["type"] != "codex.rate_limits"
        || event["metered_limit_name"]
            .as_str()
            .or_else(|| event["limit_name"].as_str())
            .is_some_and(|id| !id.trim().eq_ignore_ascii_case("codex"))
    {
        return None;
    }
    let mut usage = Usage::default();
    for window in [
        &event["rate_limits"]["primary"],
        &event["rate_limits"]["secondary"],
    ] {
        let Some(used) = window["used_percent"]
            .as_f64()
            .filter(|used| (0.0..=100.0).contains(used))
        else {
            continue;
        };
        let value = Window {
            remaining: Some((100.0 - used).ceil() as u8),
            reset: window["reset_at"].as_u64(),
        };
        match window["window_minutes"].as_u64() {
            Some(300) => usage.session = value,
            Some(10080) => usage.weekly = value,
            _ => {}
        }
    }
    Some(usage)
}

fn quota_headers(headers: &HeaderMap) -> Option<Usage> {
    let mut usage = Usage::default();
    for name in ["primary", "secondary"] {
        let value = |suffix: &str| {
            headers
                .get(format!("x-codex-{name}-{suffix}"))
                .and_then(|v| v.to_str().ok())
        };
        let Some(used) = value("used-percent")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|v| v.is_finite() && (0.0..=100.0).contains(v))
        else {
            continue;
        };
        let Some(minutes) = value("window-minutes").and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        let window = Window {
            remaining: Some((100.0 - used).ceil() as u8),
            reset: value("reset-at").and_then(|v| v.parse::<u64>().ok()),
        };
        match minutes {
            300 => usage.session = window,
            10080 => usage.weekly = window,
            _ => (),
        }
    }
    (usage.session.remaining.is_some() || usage.weekly.remaining.is_some()).then_some(usage)
}

async fn mark_limited(context: &Context, profile: &Profile, token: &Tokens, reset: Option<u64>) {
    let _report_order = context.reports.lock().await;
    if !load_token(context, profile)
        .is_some_and(|current| current.access_token == token.access_token)
    {
        return;
    }
    let id = profile.id;
    {
        let mut pool = context.pool.lock().await;
        let delay = reset
            .map(|at| {
                Duration::from_secs(at.saturating_sub(core::now()).clamp(1, 30 * 24 * 60 * 60))
            })
            .unwrap_or(RETRY_DELAY);
        pool.unavailable.insert(
            id,
            (
                token_fingerprint(&token.access_token),
                tokio::time::Instant::now() + delay,
            ),
        );
        if pool.active == Some(id) {
            pool.active = None;
        }
    }
    if let Some(identity) = token.fingerprint() {
        report(&context.root, CommandRequest::Limited(id, identity, reset)).await;
    }
}

async fn mark_routed(context: &Context, profile: &Profile, token: &Tokens, generation: u64) {
    let _report_order = context.reports.lock().await;
    if !load_token(context, profile)
        .is_some_and(|current| current.access_token == token.access_token)
    {
        return;
    }
    let id = profile.id;
    {
        let mut pool = context.pool.lock().await;
        if pool.unavailable.get(&id).is_some_and(|(key, until)| {
            *key == token_fingerprint(&token.access_token) && *until > tokio::time::Instant::now()
        }) {
            return;
        }
        pool.active = Some(id);
    }
    if let Some(identity) = token.fingerprint() {
        report(
            &context.root,
            CommandRequest::Routed(id, identity, generation),
        )
        .await;
    }
}

// Serialize token refreshes for one profile, then re-read the token in case
// another request already refreshed it while this request was waiting.
async fn refreshed_token(context: &Context, profile: &Profile, previous: &str) -> Option<Tokens> {
    let lock = {
        let mut pool = context.pool.lock().await;
        pool.refresh_locks.entry(profile.id).or_default().clone()
    };
    let _refresh = lock.lock().await;
    let _file_lock = core::lock_profile(&context.root, profile.id, Duration::from_secs(10))
        .await
        .ok()?;
    let current = load_token(context, profile)?;
    if current.access_token != previous && !token_expired(&current.access_token) {
        return Some(current);
    }
    let fingerprint = token_fingerprint(&current.access_token);
    {
        let pool = context.pool.lock().await;
        if refresh_failure_cached(&pool, profile.id, fingerprint, tokio::time::Instant::now()) {
            return None;
        }
    }
    let result = if refresh(context, profile).await.is_ok() {
        load_token(context, profile)
            .filter(|token| token.access_token != previous && !token_expired(&token.access_token))
    } else {
        None
    };
    let mut pool = context.pool.lock().await;
    if result.is_some() {
        pool.refresh_failures.remove(&profile.id);
    } else {
        pool.refresh_failures.insert(
            profile.id,
            (
                fingerprint,
                tokio::time::Instant::now() + REFRESH_FAILURE_TTL,
            ),
        );
    }
    result
}

// Used only to invalidate the short-lived failure cache when credentials change.
// The credential itself is never retained in the pool or logged.
fn token_fingerprint(token: &str) -> u64 {
    use std::hash::{DefaultHasher, Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    token.hash(&mut hasher);
    hasher.finish()
}

fn refresh_failure_cached(
    pool: &Pool,
    id: Uuid,
    fingerprint: u64,
    now: tokio::time::Instant,
) -> bool {
    pool.refresh_failures
        .get(&id)
        .is_some_and(|(key, until)| *key == fingerprint && *until > now)
}

async fn report(root: &std::path::Path, event: CommandRequest) {
    let root = root.to_path_buf();
    let _ = tokio::task::spawn_blocking(move || daemon::send(&root, event)).await;
}

fn usage_limit(bytes: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(bytes)
        .ok()
        .is_some_and(|value| {
            value["error"]["type"] == "usage_limit_reached"
                || value["error"]["code"] == "usage_limit_reached"
        })
}

fn limit_error(value: &serde_json::Value) -> &serde_json::Value {
    value
        .get("error")
        .filter(|error| error.is_object())
        .unwrap_or(&value["response"]["error"])
}

fn limit_reset(value: &serde_json::Value) -> Option<u64> {
    limit_error(value)["resets_at"]
        .as_u64()
        .filter(|reset| *reset > core::now())
}

async fn report_limit_window(
    context: &Context,
    profile: &Profile,
    token: &Tokens,
    value: Option<&serde_json::Value>,
) {
    let Some(value) = value else { return };
    let Some(reset) = limit_reset(value) else {
        return;
    };
    let mut usage = Usage::default();
    let window = Window {
        remaining: Some(0),
        reset: Some(reset),
    };
    match limit_error(value)["limit_window_minutes"].as_u64() {
        Some(300) => usage.session = window,
        Some(10080) => usage.weekly = window,
        _ => return,
    }
    if let Some(identity) = token.fingerprint() {
        let _order = context.reports.lock().await;
        report(
            &context.root,
            CommandRequest::Quota(profile.id, usage, core::now(), identity),
        )
        .await;
    }
}

fn stream_limit_metadata(bytes: &[u8]) -> Option<serde_json::Value> {
    let mut start = 0;
    while let Some((end, separator_len)) = frame_end(&bytes[start..]) {
        let end = start + end;
        let frame = &bytes[start..end];
        if frame_has_data(frame) {
            let text = std::str::from_utf8(frame).ok()?;
            let data = text
                .lines()
                .filter_map(|line| line.strip_prefix("data:"))
                .map(str::trim)
                .collect::<Vec<_>>()
                .join("\n");
            return serde_json::from_str(&data).ok();
        }
        start = end + separator_len;
    }
    None
}

fn stream_usage_limit(bytes: &[u8]) -> bool {
    let end = bytes
        .windows(2)
        .position(|w| w == b"\n\n")
        .into_iter()
        .chain(bytes.windows(4).position(|w| w == b"\r\n\r\n"))
        .min();
    let Some(end) = end else {
        return false;
    };
    let Ok(text) = std::str::from_utf8(&bytes[..end]) else {
        return false;
    };
    let data = text
        .lines()
        .filter_map(|line| line.strip_prefix("data:"))
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n");
    serde_json::from_str::<serde_json::Value>(&data)
        .ok()
        .is_some_and(|value| {
            (value["type"] == "error" || value["type"] == "response.failed")
                && (value["error"]["type"] == "usage_limit_reached"
                    || value["error"]["code"] == "usage_limit_reached"
                    || value["response"]["error"]["code"] == "usage_limit_reached"
                    || value["response"]["error"]["type"] == "usage_limit_reached")
        })
}

type EventStream = futures_util::stream::BoxStream<'static, reqwest::Result<Bytes>>;

// Reassemble SSE events before inspecting them. Network chunks can split both
// JSON and the empty line that terminates an event.
struct SseFrames {
    stream: futures_util::stream::BoxStream<'static, Result<Bytes>>,
    pending: Vec<u8>,
}

struct RetryRequest {
    method: Method,
    path: String,
    query: String,
    headers: HeaderMap,
    body: Bytes,
    relay: Option<Uuid>,
}

fn replayable_stream(
    context: Context,
    request: RetryRequest,
    profile: Profile,
    token: Tokens,
    initial: EventStream,
) -> Body {
    let RetryRequest {
        method,
        path,
        query,
        headers,
        body,
        relay,
    } = request;
    let (sender, receiver) = tokio::sync::mpsc::channel::<std::io::Result<Bytes>>(16);
    tokio::spawn(async move {
        let run = async {
            let mut frames = SseFrames {
                stream: initial.map_err(|error| error.into()).boxed(),
                pending: Vec::new(),
            };
            let mut boundary = RetryBoundary::default();
            let mut observer = StreamQuota::default();
            let mut pending_message: Option<Bytes> = None;
            loop {
                let next = tokio::select! {
                    _ = sender.closed() => return Ok(()),
                    result = frames.next() => result?,
                };
                let Some(mut frame) = next else { break };
                if let Some(usage) = observer.read(&frame)
                    && let Some(identity) = token.fingerprint()
                {
                    let _order = context.reports.lock().await;
                    report(
                        &context.root,
                        CommandRequest::Quota(profile.id, usage, core::now(), identity),
                    )
                    .await;
                }
                if observer.tokens.is_some() {
                    observer.report_tokens(&context, profile.id, token.fingerprint().as_deref());
                }
                if stream_usage_limit(&frame) {
                    let metadata = stream_limit_metadata(&frame);
                    report_limit_window(&context, &profile, &token, metadata.as_ref()).await;
                    mark_limited(
                        &context,
                        &profile,
                        &token,
                        metadata.as_ref().and_then(limit_reset),
                    )
                    .await;
                    if !boundary.can_replace() {
                        if let Some(item) = pending_message.take() {
                            sender
                                .send(Ok(item))
                                .await
                                .map_err(|_| "Client disconnected")?;
                        }
                        sender
                            .send(Ok(frame))
                            .await
                            .map_err(|_| "Client disconnected")?;
                        return Ok(());
                    }
                    let mut retry_headers = headers.clone();
                    let mut excluded = retry_headers
                        .get("x-codexer-retry-exclude")
                        .and_then(|v| v.to_str().ok())
                        .unwrap_or_default()
                        .to_owned();
                    if !excluded.is_empty() {
                        excluded.push(',');
                    }
                    excluded.push_str(&profile.id.to_string());
                    retry_headers
                        .insert("x-codexer-retry-exclude", HeaderValue::from_str(&excluded)?);
                    let retry = tokio::select! {
                        _ = sender.closed() => return Ok(()),
                        result = retry_forward(
                        &context,
                        method.clone(),
                        &path,
                        &query,
                        retry_headers,
                        body.clone(),
                        relay,
                        ) => result,
                    };
                    let replacement = if let Ok(response) = retry
                        && response.status().is_success()
                    {
                        tokio::select! {
                            _ = sender.closed() => return Ok(()),
                            result = tokio::time::timeout(RESPONSE_TIMEOUT, collect_replacement(response, &boundary)) => result.ok().and_then(Result::ok),
                        }
                    } else {
                        None
                    };
                    if let Some(replacement) = replacement {
                        for item in replacement {
                            sender
                                .send(Ok(item))
                                .await
                                .map_err(|_| "Client disconnected")?;
                        }
                        return Ok(());
                    }
                    if let Some(item) = pending_message.take() {
                        sender
                            .send(Ok(item))
                            .await
                            .map_err(|_| "Client disconnected")?;
                    }
                    sender
                        .send(Ok(frame))
                        .await
                        .map_err(|_| "Client disconnected")?;
                    return Ok(());
                }
                if let Some(mut value) = sse_json(&frame) {
                    if value["type"] == "response.output_item.done"
                        && value["item"]["type"] == "message"
                        && pending_message.is_none()
                        && boundary.can_replace()
                    {
                        if value["item"]["id"].as_str().is_none() {
                            value["item"]["id"] =
                                boundary.item_id.clone().ok_or("Missing message ID")?.into();
                            frame = format!("data: {value}\n\n").into();
                        }
                        pending_message = Some(frame);
                        continue;
                    }
                    if pending_message.is_some()
                        && matches!(
                            value["type"].as_str(),
                            Some(
                                "response.completed"
                                    | "response.failed"
                                    | "response.incomplete"
                                    | "error"
                                    | "response.output_item.added"
                            )
                        )
                    {
                        if let Some(item) = pending_message.take() {
                            sender
                                .send(Ok(item))
                                .await
                                .map_err(|_| "Client disconnected")?;
                        }
                        boundary.unsafe_event = true;
                    }
                    if value["type"] == "response.output_item.added"
                        && value["item"]["type"] == "message"
                        && value["item"]["id"].as_str().is_none()
                    {
                        value["item"]["id"] =
                            format!("msg_codexer_{}", Uuid::new_v4().simple()).into();
                        frame = format!("data: {value}\n\n").into();
                    }
                    boundary.observe(&value);
                }
                sender
                    .send(Ok(frame))
                    .await
                    .map_err(|_| "Client disconnected")?;
            }
            if let Some(item) = pending_message {
                sender
                    .send(Ok(item))
                    .await
                    .map_err(|_| "Client disconnected")?;
            }
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        };
        if let Err(error) = run.await {
            let _ = sender.send(Err(std::io::Error::other(error))).await;
        }
    });
    Body::from_stream(futures_util::stream::unfold(
        receiver,
        |mut receiver| async move { receiver.recv().await.map(|frame| (frame, receiver)) },
    ))
}

fn retry_forward<'a>(
    context: &'a Context,
    method: Method,
    path: &'a str,
    query: &'a str,
    headers: HeaderMap,
    body: Bytes,
    relay: Option<Uuid>,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Response>> + Send + 'a>> {
    Box::pin(forward(context, method, path, query, headers, body, relay))
}

async fn collect_replacement(response: Response, boundary: &RetryBoundary) -> Result<Vec<Bytes>> {
    let mut frames = SseFrames {
        stream: response
            .into_body()
            .into_data_stream()
            .map_err(|error| error.into())
            .boxed(),
        pending: Vec::new(),
    };
    let mut replacement = None;
    while let Some(frame) = frames.next().await? {
        let Some(mut value) = sse_json(&frame) else {
            continue;
        };
        match value["type"].as_str() {
            Some("response.output_item.done") if value["item"]["type"] == "message" => {
                if replacement.is_some() {
                    return Err("The retry returned multiple messages".into());
                }
                value["item"]["id"] = boundary.item_id.clone().ok_or("Missing message ID")?.into();
                replacement = Some(Bytes::from(format!("data: {value}\n\n")));
            }
            Some("response.output_item.added" | "response.output_item.done")
                if !matches!(
                    value["item"]["type"].as_str(),
                    Some("message" | "reasoning")
                ) =>
            {
                return Err("The retry returned a tool call".into());
            }
            Some("response.completed") => {
                let item = replacement.ok_or("The retry completed without text")?;
                if let Some(output) = value["response"]["output"].as_array_mut() {
                    let mut messages = 0;
                    for entry in output {
                        match entry["type"].as_str() {
                            Some("message") => {
                                messages += 1;
                                entry["id"] =
                                    boundary.item_id.clone().ok_or("Missing message ID")?.into();
                            }
                            Some("reasoning") => {}
                            _ => return Err("The retry returned a tool call".into()),
                        }
                    }
                    if messages > 1 {
                        return Err("The retry returned multiple messages".into());
                    }
                }
                value["response"]["id"] = boundary
                    .response_id
                    .clone()
                    .ok_or("Missing response ID")?
                    .into();
                return Ok(vec![
                    item,
                    Bytes::from(format!("data: {value}\n\n")),
                    Bytes::from_static(b"data: [DONE]\n\n"),
                ]);
            }
            Some("error" | "response.failed" | "response.incomplete") => {
                return Err("The retry failed".into());
            }
            _ => {}
        }
    }
    Err("The retry was interrupted".into())
}

impl SseFrames {
    async fn next(&mut self) -> Result<Option<Bytes>> {
        loop {
            if let Some((end, separator)) = frame_end(&self.pending) {
                return Ok(Some(
                    self.pending
                        .drain(..end + separator)
                        .collect::<Vec<_>>()
                        .into(),
                ));
            }
            match self.stream.next().await {
                Some(chunk) => self.pending.extend_from_slice(&chunk?),
                None if self.pending.is_empty() => return Ok(None),
                None => return Err("Incomplete SSE event".into()),
            }
            if self.pending.len() > BODY_LIMIT {
                return Err("SSE event too large".into());
            }
        }
    }
}

fn sse_json(frame: &[u8]) -> Option<serde_json::Value> {
    let data = std::str::from_utf8(frame)
        .ok()?
        .lines()
        .filter_map(|line| line.strip_prefix("data:").map(str::trim_start))
        .collect::<Vec<_>>()
        .join("\n");
    serde_json::from_str(&data).ok()
}

// Only an unfinished assistant message can be replaced without replaying a
// tool call already delivered to Codex. The original response and item IDs
// are needed to keep completion correlated with the visible stream.
#[derive(Default, Debug)]
struct RetryBoundary {
    response_id: Option<String>,
    item_id: Option<String>,
    text_started: bool,
    unsafe_event: bool,
    completed: bool,
}

impl RetryBoundary {
    fn observe(&mut self, value: &serde_json::Value) {
        match value["type"].as_str() {
            Some("response.created") => {
                self.response_id = value["response"]["id"].as_str().map(str::to_owned);
            }
            Some("response.output_item.added") => match value["item"]["type"].as_str() {
                Some("message") if self.item_id.is_none() => {
                    self.item_id = value["item"]["id"].as_str().map(str::to_owned);
                }
                Some("reasoning") => {}
                _ => self.unsafe_event = true,
            },
            Some("response.output_text.delta") => {
                self.text_started = true;
                if let Some(id) = value["item_id"].as_str() {
                    if self
                        .item_id
                        .as_deref()
                        .is_some_and(|existing| existing != id)
                    {
                        self.unsafe_event = true;
                    } else if self.item_id.is_none() {
                        self.item_id = Some(id.to_owned());
                    }
                }
            }
            Some("response.output_item.done") => {
                if value["item"]["type"] != "reasoning" {
                    self.unsafe_event = true;
                }
            }
            Some("response.completed") => self.completed = true,
            Some(kind) if kind.contains("function_call") || kind.contains("tool_call") => {
                self.unsafe_event = true;
            }
            _ => {}
        }
    }

    fn can_replace(&self) -> bool {
        self.text_started
            && !self.unsafe_event
            && !self.completed
            && self.response_id.is_some()
            && self.item_id.is_some()
    }
}

async fn first_event(response: reqwest::Response) -> Result<(Bytes, EventStream, bool)> {
    inspect_first_event(response.bytes_stream().boxed(), RESPONSE_TIMEOUT).await
}

async fn inspect_first_event(
    mut stream: EventStream,
    timeout: Duration,
) -> Result<(Bytes, EventStream, bool)> {
    tokio::time::timeout(timeout, async move {
        let mut prefix = Vec::new();
        let mut frame_start = 0;
        loop {
            let Some(chunk) = stream.next().await else {
                return Ok((Bytes::from(prefix), stream, false));
            };
            let chunk = chunk?;
            let take = (ERROR_LIMIT - prefix.len()).min(chunk.len());
            prefix.extend_from_slice(&chunk[..take]);
            if take < chunk.len() {
                let remainder = chunk.slice(take..);
                stream = futures_util::stream::once(async move { Ok(remainder) })
                    .chain(stream)
                    .boxed();
            }
            while let Some((end, separator_len)) = frame_end(&prefix[frame_start..]) {
                let end = frame_start + end;
                let frame = &prefix[frame_start..end];
                let next = end + separator_len;
                if frame_has_data(frame) {
                    let limited = stream_usage_limit(&prefix[frame_start..next]);
                    return Ok((Bytes::from(prefix), stream, limited));
                }
                frame_start = next;
            }
            if prefix.len() == ERROR_LIMIT {
                return Ok((Bytes::from(prefix), stream, false));
            }
        }
    })
    .await?
}

fn frame_end(bytes: &[u8]) -> Option<(usize, usize)> {
    bytes
        .windows(2)
        .position(|w| w == b"\n\n")
        .map(|i| (i, 2))
        .into_iter()
        .chain(
            bytes
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map(|i| (i, 4)),
        )
        .min_by_key(|(i, _)| *i)
}

fn frame_has_data(frame: &[u8]) -> bool {
    frame.split(|b| *b == b'\n').any(|line| {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        line == b"data" || line.starts_with(b"data:")
    })
}

fn load_token(context: &Context, profile: &Profile) -> Option<Tokens> {
    let home = profile
        .watched_home
        .clone()
        .unwrap_or_else(|| core::profile_home(&context.root, profile.id));
    read_token(&home)
}

fn read_token(home: &std::path::Path) -> Option<Tokens> {
    let auth: AuthFile = core::read_json(&home.join("auth.json")).ok()?;
    if auth
        .auth_mode
        .as_deref()
        .is_some_and(|mode| mode != "chatgpt")
    {
        return None;
    }
    auth.tokens.filter(|tokens| !tokens.access_token.is_empty())
}

fn token_expired(token: &str) -> bool {
    let Some(payload) = token.split('.').nth(1) else {
        return false;
    };
    let Ok(decoded) = URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')) else {
        return false;
    };
    let Ok(claims) = serde_json::from_slice::<serde_json::Value>(&decoded) else {
        return false;
    };
    claims["exp"]
        .as_u64()
        .is_some_and(|expiry| expiry <= core::now().saturating_add(60))
}

async fn refresh(context: &Context, profile: &Profile) -> Result<()> {
    let home = profile
        .watched_home
        .clone()
        .unwrap_or_else(|| core::profile_home(&context.root, profile.id));
    let response = crate::codex::app_server_call(
        &home,
        "account/read",
        serde_json::json!({"refreshToken": true}),
        REFRESH_TIMEOUT,
    )
    .await?;
    if response["account"]["type"] != "chatgpt" {
        return Err("Login refresh was not confirmed".into());
    }
    Ok(())
}

pub(crate) async fn read_profile_quota(root: &std::path::Path, id: Uuid) -> Result<()> {
    let _file_lock = core::lock_profile(root, id, Duration::from_secs(10)).await?;
    let home = core::profile_home(root, id);
    let token = read_token(&home).ok_or("Login data is unavailable")?;
    let identity = token
        .fingerprint()
        .ok_or("Could not identify the account owner")?;
    let at = core::now();
    let result = crate::codex::app_server_call(
        &home,
        "account/rateLimits/read",
        serde_json::json!({"excludeResetCreditDetails": true}),
        Duration::from_secs(20),
    )
    .await?;
    if result["accountId"]
        .as_str()
        .is_some_and(|account| token.account_id.as_deref() != Some(account))
    {
        return Err("Codex returned the quota for a different workspace".into());
    }
    let quota =
        parse_account_quota(&result).ok_or("Codex did not return the 5-hour or weekly quota")?;
    let response = daemon::send(root, CommandRequest::AccountQuota(id, quota, at, identity))?;
    if response != "ok" {
        return Err("The login or quota snapshot changed during the refresh".into());
    }
    Ok(())
}

/// A selection and its credentials, protected from concurrent Codex refreshes.
pub(crate) struct RelayLogin {
    pub id: Uuid,
    pub generation: u64,
    pub identity: String,
    pub account: String,
    pub access_token: String,
    pub home: std::path::PathBuf,
    pub _lock: std::fs::File,
}

pub(crate) async fn prepare_relay_login(
    root: &std::path::Path,
    id: Uuid,
    generation: u64,
) -> Result<RelayLogin> {
    relay_login(root, id, generation, false).await
}

pub(crate) async fn refresh_relay_login(
    root: &std::path::Path,
    id: Uuid,
    generation: u64,
) -> Result<RelayLogin> {
    relay_login(root, id, generation, true).await
}

// A refresh belongs to the login already applied to the running turn.  A new
// panel selection must not prevent that turn from refreshing its credentials.
fn relay_profile(
    state: &State,
    id: Uuid,
    generation: u64,
    refreshing_applied: bool,
) -> Result<&Profile> {
    if !refreshing_applied && (state.active != Some(id) || state.selection_generation != generation)
    {
        return Err("The selected account changed".into());
    }
    state
        .profiles
        .iter()
        .find(|p| p.id == id && p.signed_in && !p.archived && p.watched_home.is_none())
        .ok_or_else(|| "The selected account is unavailable".into())
}

async fn relay_login(
    root: &std::path::Path,
    id: Uuid,
    generation: u64,
    force_refresh: bool,
) -> Result<RelayLogin> {
    let lock = core::lock_profile(root, id, Duration::from_secs(10)).await?;
    let current: State = core::read_json(&root.join("state.json"))?;
    let profile = relay_profile(&current, id, generation, force_refresh)?;
    let home = core::profile_home(root, id);
    let mut token = read_token(&home).ok_or("Login data is unavailable")?;
    let identity = token
        .fingerprint()
        .ok_or("Could not identify the account owner")?;
    if profile.login_fingerprint.as_deref() != Some(identity.as_str()) {
        return Err("Account owner changed".into());
    }
    if force_refresh || token_expired(&token.access_token) {
        let account = crate::codex::app_server_call(
            &home,
            "account/read",
            serde_json::json!({"refreshToken": true}),
            REFRESH_TIMEOUT,
        )
        .await?;
        if account["account"]["type"] != "chatgpt" {
            return Err("Login refresh was not confirmed".into());
        }
        token = read_token(&home).ok_or("The refreshed login is unavailable")?;
        if token.fingerprint().as_deref() != Some(identity.as_str())
            || token_expired(&token.access_token)
        {
            return Err("The refreshed login belongs to a different account".into());
        }
    }
    let latest: State = core::read_json(&root.join("state.json"))?;
    let latest_profile = relay_profile(&latest, id, generation, force_refresh)?;
    if latest_profile.login_fingerprint.as_deref() != Some(identity.as_str()) {
        return Err("Account owner changed".into());
    }
    Ok(RelayLogin {
        id,
        generation,
        identity,
        account: token.account_id.ok_or("Missing workspace")?,
        access_token: token.access_token,
        home,
        _lock: lock,
    })
}

fn parse_account_quota(result: &serde_json::Value) -> Option<Usage> {
    let snapshot = result["rateLimitsByLimitId"]
        .get("codex")
        .filter(|item| item.is_object())
        .unwrap_or(&result["rateLimits"]);
    if snapshot["limitId"].as_str().is_some_and(|id| id != "codex") {
        return None;
    }
    let mut usage = Usage {
        ordinary_allowed: result["ordinaryUsageAllowed"].as_bool(),
        ..Usage::default()
    };
    for window in [&snapshot["primary"], &snapshot["secondary"]] {
        let Some(used) = window["usedPercent"]
            .as_f64()
            .filter(|used| (0.0..=100.0).contains(used))
        else {
            continue;
        };
        let item = Window {
            remaining: Some((100.0 - used).ceil() as u8),
            reset: window["resetsAt"].as_u64(),
        };
        match window["windowDurationMins"].as_u64() {
            Some(300) => usage.session = item,
            Some(10080) => usage.weekly = item,
            _ => {}
        }
    }
    (usage.session.remaining.is_some() || usage.weekly.remaining.is_some()).then_some(usage)
}

pub(crate) fn observe_account_quota(
    root: &std::path::Path,
    home: &std::path::Path,
    fingerprint: &str,
    at: u64,
    result: &serde_json::Value,
) {
    let Some(token) = read_token(home) else {
        return;
    };
    if token.fingerprint().as_deref() != Some(fingerprint)
        || result["accountId"]
            .as_str()
            .is_some_and(|id| token.account_id.as_deref() != Some(id))
    {
        return;
    }
    let Some(usage) = parse_account_quota(result) else {
        return;
    };
    let Ok(state) = core::read_json::<State>(&root.join("state.json")) else {
        return;
    };
    for profile in state.profiles.iter().filter(|profile| {
        profile.signed_in
            && !profile.archived
            && profile.watched_home.is_none()
            && profile.login_fingerprint.as_deref() == Some(fingerprint)
    }) {
        let _ = daemon::send(
            root,
            CommandRequest::AccountQuota(profile.id, usage.clone(), at, fingerprint.to_owned()),
        );
    }
}
async fn read_error(mut response: reqwest::Response) -> Result<Bytes> {
    let mut data = Vec::new();
    while let Some(chunk) = tokio::time::timeout(RESPONSE_TIMEOUT, response.chunk()).await?? {
        if data.len().saturating_add(chunk.len()) > ERROR_LIMIT {
            return Err("The error response exceeded the size limit".into());
        }
        data.extend_from_slice(&chunk);
    }
    Ok(Bytes::from(data))
}
fn connection_header(headers: &HeaderMap, name: &str) -> bool {
    headers
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(','))
        .any(|token| token.trim().eq_ignore_ascii_case(name))
}

fn is_hop_header(name: &str) -> bool {
    matches!(
        name,
        "host"
            | "connection"
            | "keep-alive"
            | "proxy-authenticate"
            | "proxy-authorization"
            | "te"
            | "trailer"
            | "transfer-encoding"
            | "upgrade"
            | "content-length"
            | "x-api-key"
            | "x-openai-actor-authorization"
    )
}

fn response_from_bytes(status: StatusCode, headers: HeaderMap, body: Bytes) -> Result<Response> {
    make_response(status, headers, Body::from(body))
}

fn make_response(status: StatusCode, headers: HeaderMap, body: Body) -> Result<Response> {
    let mut response = Response::builder().status(status);
    for (name, value) in &headers {
        if !is_hop_header(name.as_str())
            && !connection_header(&headers, name.as_str())
            && name != header::SET_COOKIE
        {
            response = response.header(name, value);
        }
    }
    Ok(response.body(body)?)
}

use futures_util::{StreamExt, TryStreamExt};

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn replacement_rejects_replayed_tool_call() {
        let body = concat!(
            "data: {\"type\":\"response.output_item.added\",\"item\":{\"type\":\"function_call\"}}\n\n",
            "data: {\"type\":\"response.completed\",\"response\":{\"id\":\"retry\"}}\n\n"
        );
        let response = Response::new(Body::from(body));
        let state = RetryBoundary {
            response_id: Some("first".into()),
            item_id: Some("message".into()),
            text_started: true,
            ..Default::default()
        };
        assert!(collect_replacement(response, &state).await.is_err());
    }

    #[test]
    fn retry_boundary_requires_an_open_identified_text_item_and_no_tool_calls() {
        use serde_json::json;
        let mut state = RetryBoundary::default();
        state.observe(&json!({"type":"response.created","response":{"id":"resp-a"}}));
        state.observe(
            &json!({"type":"response.output_item.added","item":{"id":"msg-a","type":"message"}}),
        );
        assert!(!state.can_replace());
        state.observe(
            &json!({"type":"response.output_text.delta","item_id":"msg-a","delta":"partial"}),
        );
        assert!(state.can_replace());
        state.observe(&json!({"type":"response.output_item.added","item":{"id":"call-a","type":"function_call"}}));
        assert!(!state.can_replace());

        let mut missing_id = RetryBoundary::default();
        missing_id.observe(&json!({"type":"response.created","response":{"id":"resp-a"}}));
        missing_id.observe(&json!({"type":"response.output_text.delta","delta":"partial"}));
        assert!(!missing_id.can_replace());
    }

    #[tokio::test]
    async fn sse_frames_reassemble_split_events_and_preserve_bytes() {
        let parts = vec![
            Bytes::from_static(b"data: {\"type\":\"response.output_text."),
            Bytes::from_static(b"delta\",\"delta\":\"hello\"}\r\n\r"),
            Bytes::from_static(
                b"\ndata: {\"type\":\"error\",\"error\":{\"code\":\"usage_limit_reached\"}}\n\n",
            ),
        ];
        let mut frames = SseFrames {
            stream: chunks(parts).map_err(|error| error.into()).boxed(),
            pending: Vec::new(),
        };
        let first = frames.next().await.unwrap().unwrap();
        assert_eq!(sse_json(&first).unwrap()["delta"], "hello");
        let second = frames.next().await.unwrap().unwrap();
        assert!(stream_usage_limit(&second));
        assert!(frames.next().await.unwrap().is_none());
    }

    #[test]
    fn refresh_of_applied_login_survives_selection_change_but_not_removal() {
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let mut state = State {
            active: Some(b),
            manual_selection: false,
            selection_generation: 8,
            profiles: vec![Profile {
                id: a,
                signed_in: true,
                login_fingerprint: Some("owner-a".into()),
                ..Default::default()
            }],
        };
        assert!(relay_profile(&state, a, 7, false).is_err());
        assert_eq!(relay_profile(&state, a, 7, true).unwrap().id, a);
        state.profiles[0].archived = true;
        assert!(relay_profile(&state, a, 7, true).is_err());
        state.profiles[0].archived = false;
        state.profiles[0].signed_in = false;
        assert!(relay_profile(&state, a, 7, true).is_err());
        state.profiles.clear();
        assert!(relay_profile(&state, a, 7, true).is_err());
    }

    #[tokio::test]
    async fn relay_credentials_require_current_generation_and_owner() {
        let dir = tempfile::tempdir().unwrap();
        let id = Uuid::new_v4();
        let home = core::profile_home(dir.path(), id);
        std::fs::create_dir_all(&home).unwrap();
        let claims = serde_json::json!({"https://api.openai.com/auth":{
            "chatgpt_user_id":"owner", "chatgpt_account_id":"workspace"}});
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&claims).unwrap());
        let id_token = format!("fixture.{payload}.fixture");
        let identity = crate::local::token_fingerprint(&id_token, Some("workspace")).unwrap();
        core::write_json(
            &home.join("auth.json"),
            &serde_json::json!({
                "auth_mode":"chatgpt", "tokens":{"access_token":"synthetic", "id_token":id_token,
                                                  "account_id":"workspace"}
            }),
        )
        .unwrap();
        let mut state = State {
            active: Some(id),
            manual_selection: false,
            selection_generation: 5,
            profiles: vec![Profile {
                id,
                signed_in: true,
                login_fingerprint: Some(identity.clone()),
                ..Default::default()
            }],
        };
        core::write_json(&dir.path().join("state.json"), &state).unwrap();
        assert!(prepare_relay_login(dir.path(), id, 4).await.is_err());
        let login = prepare_relay_login(dir.path(), id, 5).await.unwrap();
        assert_eq!(login.id, id);
        assert_eq!(login.generation, 5);
        assert_eq!(login.identity, identity);
        assert_eq!(login.account, "workspace");
        assert_eq!(login.access_token, "synthetic");
        assert_eq!(login.home, home);
        drop(login);
        state.profiles[0].login_fingerprint = Some("different".into());
        core::write_json(&dir.path().join("state.json"), &state).unwrap();
        assert!(prepare_relay_login(dir.path(), id, 5).await.is_err());
    }

    #[test]
    fn account_quota_uses_codex_bucket_and_matching_window_durations() {
        let value = serde_json::json!({
            "rateLimits": {"limitId":"other","primary":{"usedPercent":1,"windowDurationMins":300}},
            "rateLimitsByLimitId":{"codex":{"limitId":"codex",
                "primary":{"usedPercent":87,"windowDurationMins":300,"resetsAt":2000000000},
                "secondary":{"usedPercent":70,"windowDurationMins":10080,"resetsAt":2000001000}}}
        });
        let usage = parse_account_quota(&value).unwrap();
        assert_eq!(usage.session.remaining, Some(13));
        assert_eq!(usage.weekly.remaining, Some(30));
        assert_eq!(usage.session.reset, Some(2000000000));
    }

    #[test]
    fn quota_observer_recovers_after_oversized_frame_and_split_delimiter() {
        let mut observer = StreamQuota::default();
        let oversized = vec![b'x'; ERROR_LIMIT + 1];
        assert!(observer.read(&oversized).is_none());
        assert!(observer.read(b"\r\n\r").is_none());
        let event = b"\ndata: {\"type\":\"codex.rate_limits\",\"rate_limits\":{\"primary\":{\"used_percent\":87,\"window_minutes\":300}}}\r\n\r";
        assert!(observer.read(event).is_none());
        let usage = observer.read(b"\n").unwrap();
        assert_eq!(usage.session.remaining, Some(13));
    }

    #[test]
    fn quota_headers_map_by_duration_and_reject_invalid_values() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-codex-primary-used-percent",
            HeaderValue::from_static("12.5"),
        );
        headers.insert(
            "x-codex-primary-window-minutes",
            HeaderValue::from_static("10080"),
        );
        headers.insert(
            "x-codex-primary-reset-at",
            HeaderValue::from_static("1704069000"),
        );
        headers.insert(
            "x-codex-secondary-used-percent",
            HeaderValue::from_static("NaN"),
        );
        headers.insert(
            "x-codex-secondary-window-minutes",
            HeaderValue::from_static("300"),
        );
        let usage = quota_headers(&headers).unwrap();
        assert_eq!(usage.weekly.remaining, Some(88));
        assert_eq!(usage.weekly.reset, Some(1704069000));
        assert_eq!(usage.session.remaining, None);
        headers.remove("x-codex-primary-used-percent");
        assert!(quota_headers(&headers).is_none());
    }

    #[test]
    fn refresh_failure_expires_and_is_invalidated_by_new_credentials() {
        let id = Uuid::new_v4();
        let now = tokio::time::Instant::now();
        let mut pool = Pool::default();
        let fingerprint = token_fingerprint("test credential");
        pool.refresh_failures
            .insert(id, (fingerprint, now + REFRESH_FAILURE_TTL));
        assert!(refresh_failure_cached(&pool, id, fingerprint, now));
        assert!(!refresh_failure_cached(
            &pool,
            id,
            token_fingerprint("replacement"),
            now
        ));
        assert!(!refresh_failure_cached(
            &pool,
            id,
            fingerprint,
            now + REFRESH_FAILURE_TTL
        ));
        assert!(!refresh_failure_cached(
            &pool,
            Uuid::new_v4(),
            fingerprint,
            now
        ));
    }

    fn chunks(parts: Vec<Bytes>) -> EventStream {
        futures_util::stream::iter(parts.into_iter().map(Ok)).boxed()
    }

    #[tokio::test]
    async fn heartbeat_before_limit_is_detected_across_chunks() {
        let parts = vec![
            Bytes::from_static(b": ping\r\n\r\ndata: {\"type\":\"error\","),
            Bytes::from_static(b"\"error\":{\"code\":\"usage_limit_reached\"}}\r\n\r\n"),
        ];
        let (prefix, _, limited) = inspect_first_event(chunks(parts), RESPONSE_TIMEOUT)
            .await
            .unwrap();
        assert!(limited);
        assert!(prefix.starts_with(b": ping"));
    }

    #[test]
    fn limit_reset_is_read_after_sse_heartbeat() {
        let reset = core::now() + 3600;
        let data = format!(
            ": ping\n\ndata: {{\"type\":\"error\",\"error\":{{\"code\":\"usage_limit_reached\",\"resets_at\":{reset}}}}}\n\n"
        );
        let metadata = stream_limit_metadata(data.as_bytes()).unwrap();
        assert_eq!(limit_reset(&metadata), Some(reset));
        assert_eq!(
            limit_reset(&serde_json::json!({"error":{"resets_at": 0}})),
            None
        );
    }

    #[tokio::test]
    async fn application_event_prevents_later_limit_retry() {
        let bytes = Bytes::from_static(b"data: {\"type\":\"response.created\"}\n\ndata: {\"type\":\"error\",\"error\":{\"code\":\"usage_limit_reached\"}}\n\n");
        let (_, _, limited) = inspect_first_event(chunks(vec![bytes]), RESPONSE_TIMEOUT)
            .await
            .unwrap();
        assert!(!limited);
    }

    #[tokio::test]
    async fn large_chunk_is_preserved_without_buffering_it() {
        let bytes = Bytes::from(vec![b'x'; ERROR_LIMIT * 3]);
        let (prefix, mut rest, limited) =
            inspect_first_event(chunks(vec![bytes.clone()]), RESPONSE_TIMEOUT)
                .await
                .unwrap();
        assert_eq!(prefix.len(), ERROR_LIMIT);
        assert!(!limited);
        assert_eq!(
            rest.next().await.unwrap().unwrap(),
            bytes.slice(ERROR_LIMIT..)
        );
    }

    #[tokio::test]
    async fn heartbeat_stream_has_overall_deadline() {
        let stream = futures_util::stream::unfold((), |_| async {
            tokio::time::sleep(Duration::from_millis(5)).await;
            Some((Ok(Bytes::from_static(b": ping\n\n")), ()))
        })
        .boxed();
        assert!(
            inspect_first_event(stream, Duration::from_millis(30))
                .await
                .is_err()
        );
    }
}
