use crate::{codex, core::Result, daemon, gateway};
use axum::{
    Router,
    extract::{
        State,
        ws::{Message, WebSocket, WebSocketUpgrade},
    },
    http::{HeaderMap, StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use futures_util::{SinkExt, StreamExt};
use serde_json::Value;
use std::{
    collections::{HashMap, VecDeque},
    net::Ipv4Addr,
    path::{Path, PathBuf},
    process::{ExitStatus, Stdio},
    sync::Arc,
};
use subtle::ConstantTimeEq;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use uuid::Uuid;

const MAX_RPC_BYTES: usize = 32 * 1024 * 1024;
const MAX_PENDING: usize = 32;
const HEARTBEAT: std::time::Duration = std::time::Duration::from_secs(30 * 60);
const HEARTBEAT_RETRY: std::time::Duration = std::time::Duration::from_secs(15);
const TOKEN_ENV: &str = "CODEXER_STATUS_RELAY_TOKEN";
const NO_SELECTION: &str = "Select a saved account in the codexer panel";

#[derive(Debug, PartialEq, Eq)]
enum AccountGate<'a> {
    Wait,
    Reject(&'a str),
    Ready,
}

fn account_gate<'a>(
    snapshot_known: bool,
    desired: Option<(Uuid, u64)>,
    applied: Option<(Uuid, u64)>,
    failure: Option<&'a str>,
) -> AccountGate<'a> {
    if !snapshot_known {
        return AccountGate::Wait;
    }
    if desired.is_none() {
        return AccountGate::Reject(NO_SELECTION);
    }
    if let Some(error) = failure {
        return AccountGate::Reject(error);
    }
    if desired == applied {
        AccountGate::Ready
    } else {
        AccountGate::Wait
    }
}

#[derive(Clone)]
struct Relay {
    root: PathBuf,
    home: PathBuf,
    model_base: String,
    model_key: String,
    local_key: String,
    connection: Arc<tokio::sync::Semaphore>,
}

pub async fn run(
    root: &Path,
    home: &Path,
    model_base: String,
    model_key: String,
    args: &[&str],
) -> Result<ExitStatus> {
    let local_key = format!("{}{}", Uuid::new_v4().simple(), Uuid::new_v4().simple());
    let listener = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).await?;
    let address = listener.local_addr()?;
    let state = Relay {
        root: root.to_owned(),
        home: home.to_owned(),
        model_base,
        model_key,
        local_key: local_key.clone(),
        connection: Arc::new(tokio::sync::Semaphore::new(1)),
    };
    let app = Router::new().route("/", get(upgrade)).with_state(state);
    let mut server = tokio::spawn(async move { axum::serve(listener, app).await });
    let mut tui = tokio::process::Command::from(codex::command(home));
    tui.env(TOKEN_ENV, local_key)
        .args([
            "--remote",
            &format!("ws://{address}"),
            "--remote-auth-token-env",
            TOKEN_ENV,
        ])
        .args(args)
        .kill_on_drop(true);
    let status = tokio::select! {
        result = tui.status() => result.map_err(Into::into),
        result = &mut server => {
            result??;
            Err("Local Codex connection closed".into())
        }
    };
    server.abort();
    status
}

async fn upgrade(State(relay): State<Relay>, headers: HeaderMap, ws: WebSocketUpgrade) -> Response {
    let authorized = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .is_some_and(|key| bool::from(key.as_bytes().ct_eq(relay.local_key.as_bytes())));
    if !authorized {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let Ok(permit) = relay.connection.clone().try_acquire_owned() else {
        return StatusCode::CONFLICT.into_response();
    };
    ws.max_message_size(MAX_RPC_BYTES)
        .max_frame_size(MAX_RPC_BYTES)
        .on_upgrade(move |socket| async move {
            let _permit = permit;
            let _ = bridge(relay, socket).await;
        })
}

async fn bridge(relay: Relay, socket: WebSocket) -> Result<()> {
    let session = Uuid::new_v4();
    let gateway_base = relay
        .model_base
        .strip_suffix("/v1")
        .ok_or("Invalid local backend address")?;
    let pin_base = format!("{gateway_base}/relay/{session}/pin");
    let model_base = format!("{gateway_base}/relay/{session}/v1");
    let pin_client = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(10))
        .build()?;
    let mut command = tokio::process::Command::from(codex::command(&relay.home));
    command
        .env_remove(TOKEN_ENV)
        .env("OPENAI_API_KEY", &relay.model_key)
        .env("CODEX_API_KEY", &relay.model_key)
        .args([
            "-c",
            &format!("openai_base_url={model_base:?}"),
            "app-server",
            "--listen",
            "stdio://",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let mut child = command.spawn()?;
    let mut stdin = child.stdin.take().ok_or("Write channel closed")?;
    let mut stdout = tokio::io::BufReader::new(child.stdout.take().ok_or("Read channel closed")?);
    let (mut output, mut input) = socket.split();
    let (line_tx, mut lines) = tokio::sync::mpsc::channel::<std::io::Result<Vec<u8>>>(8);
    let reader = tokio::spawn(async move {
        loop {
            let mut line = Vec::new();
            let result = (&mut stdout)
                .take(MAX_RPC_BYTES as u64 + 1)
                .read_until(b'\n', &mut line)
                .await;
            let item = match result {
                Ok(0) => break,
                Ok(_) if line.len() <= MAX_RPC_BYTES && line.ends_with(b"\n") => Ok(line),
                Ok(_) => Err(std::io::Error::other("Invalid App Server response size")),
                Err(error) => Err(error),
            };
            let failed = item.is_err();
            if line_tx.send(item).await.is_err() || failed {
                break;
            }
        }
    });
    let mut guard = crate::turn_guard::TurnGuard::new();
    let mut starts = HashMap::<String, String>::new();
    let mut compactions = HashMap::<String, String>::new();
    let mut pending = HashMap::<String, (String, u64)>::new();
    let (selection_tx, mut selections) = tokio::sync::mpsc::channel::<Option<(Uuid, u64)>>(1);
    let selection_root = relay.root.clone();
    let watcher = tokio::task::spawn_blocking(move || {
        let Ok(mut source) = daemon::subscribe(&selection_root) else {
            return;
        };
        while let Ok(snapshot) = daemon::read_snapshot(&mut source) {
            let selected = snapshot
                .active
                .map(|id| (id, snapshot.selection_generation));
            if selection_tx.blocking_send(selected).is_err() {
                break;
            }
        }
    });
    let mut desired: Option<(Uuid, u64)> = None;
    let mut applied: Option<(Uuid, u64, String, PathBuf)> = None;
    let mut inflight: Option<(String, gateway::RelayLogin)> = None;
    let mut login_deadline: Option<tokio::time::Instant> = None;
    let mut initialized = false;
    let mut snapshot_known = false;
    let mut deferred = VecDeque::<Value>::new();
    let mut failure: Option<String> = None;
    // Keep the request alive across select iterations without blocking either
    // side of the bridge. A failed keepalive must never kill the app server.
    let mut pin_heartbeat = Box::pin(tokio::time::sleep(HEARTBEAT));
    let mut heartbeat_request = None;
    loop {
        if guard.is_uncertain()
            && desired.is_some()
            && desired
                != applied
                    .as_ref()
                    .map(|(id, generation, _, _)| (*id, *generation))
        {
            failure = Some(
                "Could not switch accounts because the state of active turns is unknown"
                    .to_string(),
            );
        }
        if initialized
            && guard.is_idle()
            && inflight.is_none()
            && pending.is_empty()
            && let Some((id, generation)) = desired
            && applied
                .as_ref()
                .is_none_or(|(current, epoch, _, _)| *current != id || *epoch != generation)
            && failure.is_none()
        {
            match gateway::prepare_relay_login(&relay.root, id, generation).await {
                Ok(login) => {
                    let request_id = format!("codexer-auth-{}", Uuid::new_v4());
                    let request = serde_json::json!({"id":request_id, "method":"account/login/start",
                        "params":{"type":"chatgptAuthTokens", "accessToken":login.access_token,
                                  "chatgptAccountId":login.account, "chatgptPlanType":null}});
                    stdin.write_all(&serde_json::to_vec(&request)?).await?;
                    stdin.write_all(b"\n").await?;
                    inflight = Some((request_id, login));
                    login_deadline =
                        Some(tokio::time::Instant::now() + std::time::Duration::from_secs(30));
                }
                Err(error) => failure = Some(format!("Could not select an account: {error}")),
            }
        }
        let gate = account_gate(
            snapshot_known,
            desired,
            applied
                .as_ref()
                .map(|(id, generation, _, _)| (*id, *generation)),
            failure.as_deref(),
        );
        if inflight.is_none() {
            match gate {
                AccountGate::Reject(error) => {
                    while let Some(request) = deferred.pop_front() {
                        if let Some(id) = request.get("id") {
                            let response = serde_json::json!({"id":id,"error":{"code":-32000,"message":error}});
                            output
                                .send(Message::Text(response.to_string().into()))
                                .await?;
                        }
                    }
                }
                AccountGate::Ready => {
                    while let Some(request) = deferred.pop_front() {
                        if request["method"] == "turn/start"
                            && let (Some(id), Some(thread)) =
                                (request.get("id"), request["params"]["threadId"].as_str())
                        {
                            let id = id.to_string();
                            guard.start_sent(&id, thread);
                            starts.insert(id, thread.to_owned());
                        }
                        if request["method"] == "thread/compact/start"
                            && let (Some(id), Some(thread)) =
                                (request.get("id"), request["params"]["threadId"].as_str())
                        {
                            guard.compact_sent(thread);
                            compactions.insert(id.to_string(), thread.to_owned());
                        }
                        if request["method"] == "account/rateLimits/read"
                            && let Some(id) = request.get("id")
                            && let Some((_, _, identity, _)) = &applied
                        {
                            pending.insert(id.to_string(), (identity.clone(), crate::core::now()));
                        }
                        stdin.write_all(&serde_json::to_vec(&request)?).await?;
                        stdin.write_all(b"\n").await?;
                    }
                }
                AccountGate::Wait => {}
            }
        }
        tokio::select! {
            _ = &mut pin_heartbeat, if applied.is_some() && heartbeat_request.is_none() => {
                heartbeat_request = Some(Box::pin(pin_client.get(&pin_base)
                    .bearer_auth(&relay.model_key).send()));
            }
            result = async { heartbeat_request.as_mut().expect("heartbeat is pending").await },
                if heartbeat_request.is_some() => {
                heartbeat_request = None;
                let delay = match result {
                    Ok(response) if response.status() == StatusCode::OK => HEARTBEAT,
                    // The gateway still enforces the pin and its expiry for
                    // every model request. Do not select or replay an account.
                    _ => HEARTBEAT_RETRY,
                };
                pin_heartbeat.as_mut().reset(tokio::time::Instant::now() + delay);
            }
            _ = async { tokio::time::sleep_until(login_deadline.expect("deadline guarded")).await }, if login_deadline.is_some() => {
                return Err("Codex did not confirm the account switch in time".into());
            }
            selection = selections.recv() => {
                match selection {
                    Some(_) => {
                        // The subscriber can lag behind a completed model request.
                        // Read the committed state instead of applying an older snapshot.
                        let state: crate::core::State = crate::core::read_json(&relay.root.join("state.json"))?;
                        let value = state.active.map(|id| (id, state.selection_generation));
                        if !snapshot_known || desired != value { failure = None; }
                        snapshot_known = true;
                        desired = value;
                    }
                    None => {
                        guard.disconnected();
                        break;
                    }
                }
            }
            frame = input.next() => {
                let Some(frame) = frame else { break };
                let frame = frame?;
                let Message::Text(frame) = frame else { continue };
                let mut request: Value = serde_json::from_str(frame.as_str())?;
                if matches!(request["method"].as_str(), Some("turn/start" | "thread/compact/start" | "account/rateLimits/read")) {
                    // Reconcile after routing has committed, before the next RPC;
                    // subscription notifications alone can arrive later.
                    let root = relay.root.clone();
                    let select = request["method"] == "turn/start" && guard.is_idle();
                    let value = tokio::task::spawn_blocking(move || {
                        daemon::send(&root, if select { daemon::CommandRequest::SelectForTurn } else { daemon::CommandRequest::Snapshot })
                    }).await.map_err(|e| e.to_string())??;
                    let state: crate::core::Snapshot = serde_json::from_value(value)?;
                    let value = state.active.map(|id| (id, state.selection_generation));
                    if !snapshot_known || desired != value { failure = None; }
                    snapshot_known = true;
                    desired = value;
                }
                if request["method"] == "initialize"
                    && let Some(params) = request["params"].as_object_mut()
                {
                        let caps = params.entry("capabilities").or_insert_with(|| serde_json::json!({}));
                        if let Some(caps) = caps.as_object_mut() {
                            caps.insert("experimentalApi".into(), Value::Bool(true));
                        }
                }
                if request["method"] == "initialized" { initialized = true; }
                if matches!(request["method"].as_str(), Some("turn/start" | "thread/compact/start" | "account/rateLimits/read")) {
                    let gate = account_gate(
                        snapshot_known,
                        desired,
                        applied.as_ref().map(|(id, generation, _, _)| (*id, *generation)),
                        failure.as_deref(),
                    );
                    match gate {
                        AccountGate::Reject(error) => {
                            if let Some(id) = request.get("id") {
                                let response = serde_json::json!({"id":id,"error":{"code":-32000,"message":error}});
                                output.send(Message::Text(response.to_string().into())).await?;
                            }
                            continue;
                        }
                        AccountGate::Wait => {
                            if deferred.len() < MAX_PENDING {
                                deferred.push_back(request);
                            } else {
                                return Err("Too many pending requests".into());
                            }
                            continue;
                        }
                        AccountGate::Ready => {}
                    }
                }
                if request["method"] == "turn/start" {
                    let id = request.get("id").filter(|id| id.is_string() || id.is_i64()).map(Value::to_string);
                    let thread = request["params"]["threadId"].as_str();
                    if let (Some(id), Some(thread)) = (id, thread) {
                        guard.start_sent(&id, thread);
                        if starts.len() < 4096 && id.len() <= 1024 && thread.len() <= 1024 {
                            starts.insert(id, thread.to_owned());
                        } else {
                            guard.disconnected();
                        }
                    } else { guard.disconnected(); }
                }
                if request["method"] == "thread/compact/start" {
                    if let (Some(id), Some(thread)) = (request.get("id"), request["params"]["threadId"].as_str()) {
                        guard.compact_sent(thread);
                        compactions.insert(id.to_string(), thread.to_owned());
                    } else { guard.disconnected(); }
                }
                if request["method"] == "account/rateLimits/read"
                    && let Some(id) = request.get("id").filter(|id| id.is_string() || id.is_i64())
                    && let Some(identity) = applied.as_ref().map(|(_, _, identity, _)| identity.clone())
                    && pending.len() < MAX_PENDING
                {
                    pending.insert(id.to_string(), (identity, crate::core::now()));
                }
                stdin.write_all(&serde_json::to_vec(&request)?).await?;
                stdin.write_all(b"\n").await?;
            }
            line = lines.recv() => {
                let Some(line) = line else { guard.disconnected(); break };
                let line = line?;
                let message = std::str::from_utf8(&line)?.trim_end_matches(['\r', '\n']);
                let response: Value = serde_json::from_str(message)?;
                if response["method"] == "account/chatgptAuthTokens/refresh" {
                    if let Some(request_id) = response.get("id") {
                        let refreshed = if let Some((id, generation, identity, _)) = &applied {
                            gateway::refresh_relay_login(&relay.root, *id, *generation).await
                                .and_then(|login| {
                                    if login.identity != *identity {
                                        return Err("Account owner changed".into());
                                    }
                                    Ok(login)
                                })
                        } else {
                            Err("Could not identify the account to refresh".into())
                        };
                        let answer = match refreshed {
                            Ok(login) => serde_json::json!({"id":request_id, "result":{
                                "accessToken":login.access_token,
                                "chatgptAccountId":login.account,
                                "chatgptPlanType":null
                            }}),
                            Err(_) => serde_json::json!({"id":request_id, "error":{
                                "code":-32000, "message":"Could not refresh the Codex login"
                            }}),
                        };
                        stdin.write_all(&serde_json::to_vec(&answer)?).await?;
                        stdin.write_all(b"\n").await?;
                    }
                    continue;
                }
                if let Some((internal_id, _)) = &inflight
                    && response.get("method").is_none() && response["id"].as_str() == Some(internal_id)
                {
                    let (_, login) = inflight.take().unwrap();
                    login_deadline = None;
                    if response.get("error").is_some() {
                        failure = Some("Codex rejected the account switch".to_string());
                    } else {
                        set_session_pin(&pin_client, &pin_base, &relay.model_key, login.id, login.generation).await?;
                        applied = Some((login.id, login.generation, login.identity.clone(), login.home.clone()));
                    }
                    continue;
                }
                if let Some(method) = response["method"].as_str()
                    && matches!(method, "turn/started" | "turn/completed")
                {
                    if let (Some(thread), Some(turn)) = (response["params"]["threadId"].as_str(), response["params"]["turn"]["id"].as_str()) {
                        if method == "turn/started" { guard.started(thread, turn); }
                        else { guard.completed(thread, turn); }
                    } else { guard.disconnected(); }
                }
                if response.get("method").is_none() && let Some(id) = response.get("id") {
                    let id = id.to_string();
                    if let Some(thread) = starts.remove(&id) {
                        if response.get("error").is_some() { guard.start_error(&id); }
                        else if let Some(turn) = response["result"]["turn"]["id"].as_str() {
                            guard.start_ok(&id, &thread, turn);
                        } else { guard.disconnected(); }
                    }
                    if let Some(thread) = compactions.remove(&id)
                        && response.get("error").is_some()
                    { guard.compact_error(&thread); }
                    if let Some((identity, at)) = pending.remove(&id)
                        && let Some(result) = response.get("result").cloned()
                    {
                        let root = relay.root.clone();
                        let home = applied.as_ref().filter(|(_, _, current, _)| current == &identity)
                            .map(|(_, _, _, home)| home.clone()).unwrap_or_else(|| relay.home.clone());
                        let _ = tokio::task::spawn_blocking(move || {
                            gateway::observe_account_quota(&root, &home, &identity, at, &result);
                        }).await;
                    }
                }
                let _ready_to_switch = guard.is_idle() && desired.is_some();
                output.send(Message::Text(message.into())).await?;
            }
        }
    }
    reader.abort();
    watcher.abort();
    let _ = pin_client
        .delete(&pin_base)
        .bearer_auth(&relay.model_key)
        .send()
        .await;
    let _ = child.kill().await;
    Ok(())
}

async fn set_session_pin(
    client: &reqwest::Client,
    url: &str,
    key: &str,
    profile: Uuid,
    generation: u64,
) -> Result<()> {
    let response = client
        .post(url)
        .bearer_auth(key)
        .json(&serde_json::json!({
            "profile": profile, "generation": generation
        }))
        .send()
        .await?;
    if !response.status().is_success() {
        return Err("Could not pin an account to the turn".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn account_gate_never_falls_back_to_unselected_login() {
        let a = (Uuid::new_v4(), 1);
        assert_eq!(account_gate(false, None, None, None), AccountGate::Wait);
        assert_eq!(
            account_gate(true, None, None, None),
            AccountGate::Reject(NO_SELECTION)
        );
        assert_eq!(
            account_gate(true, None, Some(a), None),
            AccountGate::Reject(NO_SELECTION)
        );
        assert_eq!(account_gate(true, Some(a), None, None), AccountGate::Wait);
        assert_eq!(
            account_gate(true, Some(a), Some(a), None),
            AccountGate::Ready
        );
        assert_eq!(
            account_gate(true, Some(a), Some(a), Some("failed")),
            AccountGate::Reject("failed")
        );
    }
}
