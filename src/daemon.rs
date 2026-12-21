use crate::{
    core::{self, Profile, Result, Snapshot, State, Usage},
    local,
};
use notify::{RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet},
    env, fs,
    io::{BufRead, BufReader, Read, Write},
    net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;

const IO_TIMEOUT: Duration = Duration::from_secs(3);
const MAX_PACKET: u64 = 512 * 1024;
const PROTOCOL: u8 = 21;
pub(crate) const DUPLICATE_ACCOUNT: &str = "This account has already been added";

fn ensure_unique_owner(root: &Path, state: &State, id: Uuid, include_archived: bool) -> Result<()> {
    let owner = local::login_owner(&core::profile_home(root, id))
        .ok_or("Could not identify the new account")?;
    for existing in state
        .profiles
        .iter()
        .filter(|p| p.id != id && (include_archived || !p.archived))
    {
        let home = existing
            .watched_home
            .clone()
            .unwrap_or_else(|| core::profile_home(root, existing.id));
        let other =
            local::login_owner(&home).ok_or("Could not check a saved account for duplicates")?;
        if other == owner {
            return Err(DUPLICATE_ACCOUNT.into());
        }
    }
    Ok(())
}

fn check_protocol(version: u8) -> Result<()> {
    if version != PROTOCOL {
        return Err("Restart the codexer background process after updating".into());
    }
    Ok(())
}
const MAX_PROFILES: usize = 256;

fn choose_for_turn(
    state: &State,
    at: u64,
    mut usable_login: impl FnMut(&Profile) -> bool,
) -> Option<Uuid> {
    let mut eligible = state
        .profiles
        .iter()
        .filter(|profile| {
            profile.signed_in
                && !profile.archived
                && !profile.usage.limited(at)
                && ![profile.usage.session, profile.usage.weekly]
                    .iter()
                    .any(|window| window.current_remaining(at) == Some(0))
                && usable_login(profile)
        })
        .collect::<Vec<_>>();
    if state.manual_selection
        && eligible
            .iter()
            .any(|profile| Some(profile.id) == state.active)
    {
        return state.active;
    }
    eligible.sort_by_key(|profile| profile.reset_order(at));
    eligible.first().map(|profile| profile.id)
}

fn apply_quota(
    state: &mut State,
    id: Uuid,
    usage: Usage,
    observed_at: u64,
    fingerprint: &str,
) -> bool {
    let Some(profile) = state
        .profiles
        .iter_mut()
        .find(|profile| profile.id == id && profile.signed_in && !profile.archived)
    else {
        return false;
    };
    if profile.login_fingerprint.as_deref() != Some(fingerprint)
        || profile
            .checked_at
            .is_some_and(|checked| checked > observed_at)
        || (usage.session.remaining.is_none() && usage.weekly.remaining.is_none())
    {
        return false;
    }
    let previous = profile.clone();
    if usage.session.remaining.is_some() {
        profile.usage.session = usage.session;
    }
    if usage.weekly.remaining.is_some() {
        profile.usage.weekly = usage.weekly;
    }
    profile.usage.ordinary_allowed = None;
    profile.usage.limit_reset_at = None;
    profile.checked_at = Some(observed_at);
    profile.routed_checked_at = Some(observed_at);
    profile.error = None;
    *profile != previous
}

fn profile_matches_login(state: &State, root: &std::path::Path, id: Uuid, identity: &str) -> bool {
    state
        .profiles
        .iter()
        .find(|p| p.id == id && p.signed_in && !p.archived)
        .is_some_and(|p| {
            let home = p
                .watched_home
                .clone()
                .unwrap_or_else(|| core::profile_home(root, id));
            p.login_fingerprint.as_deref() == Some(identity)
                && local::login_fingerprint(&home).as_deref() == Some(identity)
        })
}

fn merge_scan(profile: &Profile, update: &mut Profile) {
    update.watched_home = profile.watched_home.clone();
    if update.signed_in
        && update.login_fingerprint.is_some()
        && update.login_fingerprint == profile.login_fingerprint
        && profile.routed_checked_at.is_some()
        && update.checked_at <= profile.routed_checked_at
    {
        update.usage = profile.usage.clone();
        update.checked_at = profile.checked_at;
        update.routed_checked_at = profile.routed_checked_at;
    }
    if update.login_fingerprint.is_some()
        && update.login_fingerprint == profile.login_fingerprint
        && profile.usage.ordinary_allowed == Some(false)
        && update.checked_at <= profile.checked_at
        && update.signed_in
    {
        update.usage.ordinary_allowed = Some(false);
        update.usage.limit_reset_at = profile.usage.limit_reset_at;
    }
}

#[cfg(test)]
mod quota_tests {
    use super::*;
    use crate::core::Window;

    #[test]
    fn turn_selection_follows_reset_order_and_honours_manual_selection() {
        let make = |reset, remaining| Profile {
            id: Uuid::new_v4(),
            signed_in: true,
            usage: Usage {
                weekly: Window {
                    remaining: Some(remaining),
                    reset: Some(reset),
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let exhausted = make(150, 0);
        let first = make(200, 30);
        let later = make(300, 60);
        let ids = (exhausted.id, first.id, later.id);
        let mut state = State {
            profiles: vec![later, exhausted, first],
            active: Some(ids.2),
            ..Default::default()
        };
        assert_eq!(choose_for_turn(&state, 100, |_| true), Some(ids.1));
        state.manual_selection = true;
        assert_eq!(choose_for_turn(&state, 100, |_| true), Some(ids.2));
        state.active = Some(ids.0);
        assert_eq!(choose_for_turn(&state, 100, |_| true), Some(ids.1));
        assert_eq!(choose_for_turn(&state, 100, |p| p.id != ids.1), Some(ids.2));
    }

    #[test]
    fn scan_respects_routed_source_at_equal_second() {
        let profile = Profile {
            signed_in: true,
            login_fingerprint: Some("same".into()),
            checked_at: Some(20),
            routed_checked_at: Some(20),
            usage: Usage {
                session: Window {
                    remaining: Some(12),
                    reset: None,
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let mut scan = Profile {
            signed_in: true,
            login_fingerprint: Some("same".into()),
            checked_at: Some(20),
            usage: Usage {
                session: Window {
                    remaining: Some(90),
                    reset: None,
                },
                ..Default::default()
            },
            ..Default::default()
        };
        merge_scan(&profile, &mut scan);
        assert_eq!(scan.usage.session.remaining, Some(12));
        scan.checked_at = Some(21);
        scan.routed_checked_at = None;
        scan.usage.session.remaining = Some(90);
        merge_scan(&profile, &mut scan);
        assert_eq!(scan.usage.session.remaining, Some(90));
        scan.login_fingerprint = Some("different".into());
        scan.checked_at = Some(10);
        scan.routed_checked_at = None;
        merge_scan(&profile, &mut scan);
        assert_eq!(scan.usage.session.remaining, Some(90));
        assert_eq!(scan.routed_checked_at, None);
    }

    #[test]
    fn protocol_rejects_old_and_future_daemons() {
        assert!(check_protocol(5).is_err());
        assert!(check_protocol(PROTOCOL).is_ok());
        assert!(check_protocol(PROTOCOL + 1).is_err());
    }

    #[test]
    fn quota_updates_only_selected_profile_and_rejects_stale_observations() {
        let id = Uuid::new_v4();
        let other = Uuid::new_v4();
        let mut state = State {
            profiles: vec![
                Profile {
                    id,
                    signed_in: true,
                    login_fingerprint: Some("alice".into()),
                    ..Default::default()
                },
                Profile {
                    id: other,
                    signed_in: true,
                    ..Default::default()
                },
            ],
            ..Default::default()
        };
        let usage = Usage {
            session: Window {
                remaining: Some(23),
                reset: Some(1234),
            },
            ..Default::default()
        };
        assert!(apply_quota(&mut state, id, usage.clone(), 20, "alice"));
        assert_eq!(state.profiles[0].usage.session.remaining, Some(23));
        assert_eq!(state.profiles[1].usage.session.remaining, None);
        assert!(!apply_quota(&mut state, id, usage.clone(), 19, "alice"));
        assert!(!apply_quota(&mut state, id, usage, 21, "bob"));
    }
}

#[derive(Clone, Serialize, Deserialize)]
pub enum CommandRequest {
    Snapshot,
    Subscribe,
    Register(Profile),
    Archive(Uuid),
    Delete(Uuid),
    Restore(Uuid),
    Refresh(Option<Uuid>),
    Select(Uuid),
    SelectForTurn,
    Routed(Uuid, String, u64),
    Limited(Uuid, String, Option<u64>),
    Quota(Uuid, Usage, u64, String),
    AccountQuota(Uuid, Usage, u64, String),
    Tokens(Uuid, crate::history::Tokens, u64, String),
    Shutdown,
}

#[derive(Serialize, Deserialize)]
struct Envelope {
    token: Uuid,
    request: CommandRequest,
}

#[derive(Serialize, Deserialize)]
pub(crate) struct Endpoint {
    #[serde(default)]
    version: u8,
    pub(crate) port: u16,
    pub(crate) token: Uuid,
    #[serde(default)]
    pub(crate) backend_port: u16,
}

pub(crate) fn backend_endpoint(root: &Path) -> Result<(u16, Uuid)> {
    let endpoint: Endpoint = core::read_json(&root.join("endpoint.json"))?;
    check_protocol(endpoint.version)?;
    if endpoint.backend_port == 0 {
        return Err("The local backend is unavailable".into());
    }
    Ok((endpoint.backend_port, endpoint.token))
}

type Channel = mpsc::Sender<Message>;
type Receiver = mpsc::Receiver<Message>;
type WorkerResult<T> = std::result::Result<T, String>;

enum Message {
    Client(CommandRequest, TcpStream),
    Subscribed(Uuid, TcpStream),
    Disconnected(Uuid),
    Refreshed(Uuid, WorkerResult<Profile>, local::Scan),
    FilesChanged(Vec<PathBuf>),
}

pub fn send(root: &Path, request: CommandRequest) -> Result<Value> {
    reply(connect(root, request)?)
}

fn reply(mut socket: TcpStream) -> Result<Value> {
    let reply: Value = frame(&mut BufReader::new(&mut socket))?;
    if let Some(error) = reply.get("error").and_then(Value::as_str) {
        return Err(error.to_owned().into());
    }
    Ok(reply
        .get("result")
        .cloned()
        .ok_or("Incomplete response from the background process")?)
}

pub fn subscribe(root: &Path) -> Result<BufReader<TcpStream>> {
    let socket = connect(root, CommandRequest::Subscribe)?;
    socket.set_read_timeout(None)?;
    Ok(BufReader::new(socket))
}

pub fn read_snapshot(stream: &mut BufReader<TcpStream>) -> Result<Snapshot> {
    frame(stream)
}

fn connect(root: &Path, request: CommandRequest) -> Result<TcpStream> {
    let endpoint: Endpoint = core::read_json(&root.join("endpoint.json"))?;
    check_protocol(endpoint.version)?;
    connect_endpoint(&endpoint, request)
}

fn connect_endpoint(endpoint: &Endpoint, request: CommandRequest) -> Result<TcpStream> {
    let addr = SocketAddrV4::new(Ipv4Addr::LOCALHOST, endpoint.port);
    let mut socket = TcpStream::connect_timeout(&addr.into(), IO_TIMEOUT)?;
    socket.set_write_timeout(Some(IO_TIMEOUT))?;
    socket.set_read_timeout(Some(IO_TIMEOUT))?;
    write_frame(
        &mut socket,
        &Envelope {
            token: endpoint.token,
            request,
        },
    )?;
    Ok(socket)
}

fn frame<T: serde::de::DeserializeOwned>(reader: &mut impl BufRead) -> Result<T> {
    let mut bytes = Vec::new();
    reader.take(MAX_PACKET + 1).read_until(b'\n', &mut bytes)?;
    if bytes.is_empty() || bytes.len() as u64 > MAX_PACKET || bytes.last() != Some(&b'\n') {
        return Err("Invalid message size".into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}

fn write_frame(destination: &mut TcpStream, data: &impl Serialize) -> Result<()> {
    let mut bytes = serde_json::to_vec(data)?;
    if bytes.len() as u64 >= MAX_PACKET {
        return Err("The background process response is too large".into());
    }
    bytes.push(b'\n');
    destination.write_all(&bytes)?;
    Ok(())
}

pub fn ensure(root: &Path) -> Result<()> {
    if send(root, CommandRequest::Snapshot).is_ok() {
        return Ok(());
    }
    let endpoint_path = root.join("endpoint.json");
    if let Ok(endpoint) = core::read_json::<Endpoint>(&endpoint_path)
        && endpoint.version < PROTOCOL
        && let Ok(socket) = connect_endpoint(&endpoint, CommandRequest::Shutdown)
    {
        reply(socket).map_err(|error| {
            format!("The previous background process is still running: {error}")
        })?;
        let deadline = Instant::now() + IO_TIMEOUT;
        while endpoint_path.exists() && Instant::now() < deadline {
            thread::sleep(Duration::from_millis(25));
        }
    }
    spawn_background()?;
    let deadline = Instant::now() + IO_TIMEOUT;
    loop {
        if send(root, CommandRequest::Snapshot).is_ok() {
            return Ok(());
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "The background process did not respond. See the log at {}",
                root.join("daemon.log").display()
            )
            .into());
        }
        thread::sleep(Duration::from_millis(50));
    }
}

#[cfg(unix)]
fn spawn_background() -> Result<()> {
    use std::{
        os::unix::process::CommandExt,
        process::{Command, Stdio},
    };
    Command::new(env::current_exe()?)
        .args(["daemon", "background"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .process_group(0)
        .spawn()?;
    Ok(())
}

#[cfg(windows)]
fn spawn_background() -> Result<()> {
    use std::{os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        System::Threading::{CREATE_NO_WINDOW, CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW},
    };
    let exe: Vec<u16> = env::current_exe()?
        .as_os_str()
        .encode_wide()
        .chain([0])
        .collect();
    let mut args: Vec<u16> = "codexer daemon background"
        .encode_utf16()
        .chain([0])
        .collect();
    let startup = STARTUPINFOW {
        cb: size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut process = PROCESS_INFORMATION::default();
    // Both strings are NUL-terminated UTF-16. The child needs no inherited handles.
    // In particular, it must not keep the launching CLI's redirected pipes open.
    unsafe {
        if CreateProcessW(
            exe.as_ptr(),
            args.as_mut_ptr(),
            ptr::null(),
            ptr::null(),
            0,
            CREATE_NO_WINDOW,
            ptr::null(),
            ptr::null(),
            &startup,
            &mut process,
        ) == 0
        {
            return Err(std::io::Error::last_os_error().into());
        }
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
    }
    Ok(())
}

pub fn run(root: PathBuf) -> Result<()> {
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(root.join("daemon.lock"))?;
    lock.try_lock().map_err(|error| {
        format!(
            "The background process is already running or the directory is inaccessible: {error}"
        )
    })?;

    let state_path = root.join("state.json");
    let mut state: State = if state_path.exists() {
        let saved: Value = core::read_json(&state_path)?;
        if let Some(jobs) = saved
            .get("jobs")
            .and_then(Value::as_array)
            .filter(|jobs| !jobs.is_empty())
        {
            let mut archive = root.join("legacy-jobs.json");
            if archive.exists() {
                let existing: Value = core::read_json(&archive)?;
                if existing.as_array() != Some(jobs) {
                    archive = root.join(format!("legacy-jobs-{}.json", Uuid::new_v4()));
                    core::write_json(&archive, jobs)?;
                }
            } else {
                core::write_json(&archive, jobs)?;
            }
        }
        serde_json::from_value(saved)?
    } else {
        State::default()
    };
    state
        .profiles
        .retain(|profile| profile.watched_home.is_none());
    state.active = state
        .active
        .filter(|id| state.profiles.iter().any(|p| p.id == *id && !p.archived));
    core::write_json(&state_path, &state)?;
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    let backend = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))?;
    backend.set_nonblocking(true)?;
    let token = Uuid::new_v4();
    let endpoint = Endpoint {
        version: PROTOCOL,
        port: listener.local_addr()?.port(),
        backend_port: backend.local_addr()?.port(),
        token,
    };
    let backend_root = root.clone();
    thread::spawn(move || {
        let result = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .map_err(|error| error.to_string())
            .and_then(|runtime| {
                runtime
                    .block_on(crate::gateway::serve_listener(
                        backend_root,
                        backend,
                        token.to_string(),
                    ))
                    .map_err(|error| error.to_string())
            });
        if let Err(error) = result {
            eprintln!("Local backend: {error}");
        }
    });
    let (sender, receiver) = mpsc::channel();
    let accept = sender.clone();
    thread::spawn(move || {
        let connections = Arc::new(AtomicUsize::new(0));
        for socket in listener.incoming().flatten() {
            if connections.fetch_add(1, Ordering::AcqRel) >= 48 {
                connections.fetch_sub(1, Ordering::AcqRel);
                continue;
            }
            let count = Arc::clone(&connections);
            let sender = accept.clone();
            thread::spawn(move || {
                handle_connection(socket, token, sender);
                count.fetch_sub(1, Ordering::AcqRel);
            });
        }
    });
    core::write_json(&root.join("endpoint.json"), &endpoint)?;

    let files_sender = sender.clone();
    let watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event
            && !matches!(event.kind, notify::EventKind::Access(_))
        {
            let _ = files_sender.send(Message::FilesChanged(event.paths));
        }
    })
    .ok();
    let mut daemon = Daemon {
        root,
        state_path,
        state,
        sender,
        receiver,
        subscribers: HashMap::new(),
        due: HashMap::new(),
        watcher,
        watches: HashSet::new(),
        scans: HashMap::new(),
        fallback: HashSet::new(),
        working_refresh: None,
    };
    daemon.sync_watches();
    for profile in daemon
        .state
        .profiles
        .iter()
        .filter(|p| !p.archived)
        .map(|p| p.id)
        .collect::<Vec<_>>()
    {
        daemon.refresh(profile);
    }
    let result = daemon.event_loop();
    let _ = fs::remove_file(daemon.root.join("endpoint.json"));
    drop(lock);
    result
}

fn handle_connection(mut socket: TcpStream, token: Uuid, sender: Channel) {
    let _ = socket.set_read_timeout(Some(IO_TIMEOUT));
    let _ = socket.set_write_timeout(Some(Duration::from_millis(250)));
    let Ok(envelope) = frame::<Envelope>(&mut BufReader::new(&mut socket)) else {
        return;
    };
    if envelope.token != token {
        return;
    }
    let is_subscription = matches!(envelope.request, CommandRequest::Subscribe);
    if is_subscription {
        let id = Uuid::new_v4();
        let Ok(write_side) = socket.try_clone() else {
            return;
        };
        if sender.send(Message::Subscribed(id, write_side)).is_err() {
            return;
        }
        // The socket stays open while the panel is subscribed. The registry also drops
        // broken sockets on the next broadcast, so no client polling is required.
        let _ = socket.set_read_timeout(None);
        let _ = socket.read(&mut [0u8; 1]);
        let _ = sender.send(Message::Disconnected(id));
    } else {
        let _ = sender.send(Message::Client(envelope.request, socket));
    }
}

struct Daemon {
    root: PathBuf,
    state_path: PathBuf,
    state: State,
    sender: Channel,
    receiver: Receiver,
    subscribers: HashMap<Uuid, TcpStream>,
    due: HashMap<Uuid, Instant>,
    watcher: Option<RecommendedWatcher>,
    watches: HashSet<PathBuf>,
    scans: HashMap<Uuid, local::Scan>,
    fallback: HashSet<Uuid>,
    working_refresh: Option<Uuid>,
}

impl Daemon {
    fn sync_watches(&mut self) {
        let mut wanted = HashMap::new();
        let proxied = self.root.join("proxied-threads");
        if core::private_dir(&proxied).is_ok() {
            wanted.insert(proxied, RecursiveMode::NonRecursive);
        }
        self.fallback.clear();
        for profile in self
            .state
            .profiles
            .iter()
            .filter(|profile| !profile.archived)
        {
            let home = profile
                .watched_home
                .clone()
                .unwrap_or_else(|| core::profile_home(&self.root, profile.id));
            if home.is_dir() {
                wanted.insert(home.clone(), RecursiveMode::NonRecursive);
                let sessions = home.join("sessions");
                if sessions.is_dir() {
                    wanted.insert(sessions, RecursiveMode::Recursive);
                }
            } else {
                self.fallback.insert(profile.id);
            }
        }
        if let Some(watcher) = &mut self.watcher {
            self.watches.retain(|path| {
                if wanted.contains_key(path) && path.is_dir() {
                    true
                } else {
                    let _ = watcher.unwatch(path);
                    false
                }
            });
            for (path, mode) in wanted {
                if !self.watches.contains(&path) && watcher.watch(&path, mode).is_ok() {
                    self.watches.insert(path);
                }
            }
        }
        for profile in self.state.profiles.iter().filter(|p| !p.archived) {
            let home = profile
                .watched_home
                .clone()
                .unwrap_or_else(|| core::profile_home(&self.root, profile.id));
            if !self.watches.contains(&home)
                || (home.join("sessions").is_dir()
                    && !self.watches.contains(&home.join("sessions")))
            {
                self.fallback.insert(profile.id);
            }
        }
        for &id in &self.fallback {
            if self.working_refresh != Some(id) {
                self.due
                    .entry(id)
                    .or_insert(Instant::now() + Duration::from_secs(60));
            }
        }
    }

    fn files_changed(&mut self, paths: &[PathBuf]) {
        let affected: Vec<_> = self
            .state
            .profiles
            .iter()
            .filter(|p| !p.archived)
            .filter_map(|profile| {
                if paths
                    .iter()
                    .any(|path| path.starts_with(self.root.join("proxied-threads")))
                {
                    return Some(profile.id);
                }
                let home = profile
                    .watched_home
                    .clone()
                    .unwrap_or_else(|| core::profile_home(&self.root, profile.id));
                if paths.iter().any(|path| {
                    path == &home
                        || path == &home.join("auth.json")
                        || path.starts_with(home.join("sessions"))
                }) {
                    Some(profile.id)
                } else {
                    None
                }
            })
            .collect();
        if !affected.is_empty() {
            self.sync_watches();
        }
        let now = Instant::now() + Duration::from_millis(300);
        for id in affected {
            self.due
                .entry(id)
                .and_modify(|at| *at = (*at).min(now))
                .or_insert(now);
        }
    }

    fn commit(&mut self, state: State) -> Result<()> {
        core::write_json(&self.state_path, &state)?;
        crate::history::record_changes(&self.root, &self.state, &state);
        self.state = state;
        let snapshot = self.state.snapshot();
        self.subscribers
            .retain(|_, socket| write_frame(socket, &snapshot).is_ok());
        Ok(())
    }

    fn event_loop(&mut self) -> Result<()> {
        loop {
            self.start_refresh();
            let next_refresh = if self.working_refresh.is_none() {
                self.due.values().min().copied()
            } else {
                None
            };
            let message = if let Some(at) = next_refresh {
                match self
                    .receiver
                    .recv_timeout(at.saturating_duration_since(Instant::now()))
                {
                    Ok(message) => message,
                    Err(mpsc::RecvTimeoutError::Timeout) => continue,
                    Err(error) => return Err(error.into()),
                }
            } else {
                self.receiver.recv()?
            };
            match message {
                Message::Subscribed(id, mut socket) => {
                    if write_frame(&mut socket, &self.state.snapshot()).is_ok() {
                        self.subscribers.insert(id, socket);
                    }
                }
                Message::Client(request, mut socket) => {
                    let shutdown = matches!(request, CommandRequest::Shutdown);
                    let response = match self.request(request) {
                        Ok(data) => json!({"result": data}),
                        Err(error) => json!({"error": error.to_string()}),
                    };
                    let _ = write_frame(&mut socket, &response);
                    if shutdown {
                        return Ok(());
                    }
                }
                Message::Disconnected(id) => {
                    self.subscribers.remove(&id);
                }
                Message::Refreshed(id, update, scan) => {
                    if self
                        .state
                        .profiles
                        .iter()
                        .any(|p| p.id == id && !p.archived)
                    {
                        self.scans.insert(id, scan);
                    }
                    if let Err(error) = self.refreshed(id, update) {
                        eprintln!("Could not save changes to profile {id}: {error}");
                        // The committed state remains unchanged. Rescan before retrying.
                        self.scans.remove(&id);
                        self.due
                            .insert(id, Instant::now() + Duration::from_secs(60));
                    }
                }
                Message::FilesChanged(paths) => self.files_changed(&paths),
            }
        }
    }

    fn request(&mut self, request: CommandRequest) -> Result<Value> {
        let mut state = self.state.clone();
        let response = match request {
            CommandRequest::Snapshot => return Ok(serde_json::to_value(self.state.snapshot())?),
            CommandRequest::Subscribe => return Err("Use the subscription endpoint".into()),
            CommandRequest::Register(profile) => {
                if state.profiles.len() >= MAX_PROFILES
                    || state.profiles.iter().any(|entry| entry.id == profile.id)
                {
                    return Err(
                        "The account already exists or the profile limit has been reached".into(),
                    );
                }
                if !profile.signed_in || profile.archived || profile.watched_home.is_some() {
                    return Err("Sign in to ChatGPT separately first".into());
                }
                let id = profile.id;
                ensure_unique_owner(&self.root, &state, id, true)?;
                state.profiles.push(profile);
                self.commit(state)?;
                self.sync_watches();
                self.refresh(id);
                return Ok(json!(id));
            }
            CommandRequest::Archive(id) => {
                let profile = state
                    .profiles
                    .iter_mut()
                    .find(|p| p.id == id && !p.archived)
                    .ok_or("Profile not found")?;
                profile.archived = true;
                if state.active == Some(id) {
                    state.active = None;
                }
                self.commit(state)?;
                self.due.remove(&id);
                self.scans.remove(&id);
                self.sync_watches();
                return Ok(json!(id));
            }
            CommandRequest::Restore(id) => {
                if !state.profiles.iter().any(|p| p.id == id && p.archived) {
                    return Err("Archived profile not found".into());
                }
                ensure_unique_owner(&self.root, &state, id, false)?;
                let profile = state
                    .profiles
                    .iter_mut()
                    .find(|p| p.id == id && p.archived)
                    .ok_or("Archived profile not found")?;
                profile.archived = false;
                self.commit(state)?;
                self.sync_watches();
                self.refresh(id);
                return Ok(json!(id));
            }
            CommandRequest::Delete(id) => {
                let _profile_lock = core::try_lock_profile(&self.root, id)?
                    .ok_or("Another Codex process is using this account. Try deleting it later.")?;
                let index = state
                    .profiles
                    .iter()
                    .position(|profile| profile.id == id && profile.watched_home.is_none())
                    .ok_or("No separate login found")?;
                let home = core::profile_home(&self.root, id);
                let staged = home.with_file_name(format!(".delete-{}", Uuid::new_v4()));
                let moved = match fs::rename(&home, &staged) {
                    Ok(()) => true,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
                    Err(error) => return Err(error.into()),
                };
                state.profiles.remove(index);
                if state.active == Some(id) {
                    state.active = None;
                }
                if let Err(error) = self.commit(state) {
                    if moved {
                        fs::rename(&staged, &home)
                            .map_err(|restore| format!("Could not save the list ({error}) or restore files from {} ({restore})", staged.display()))?;
                    }
                    return Err(error);
                }
                self.due.remove(&id);
                self.scans.remove(&id);
                self.sync_watches();
                crate::history::forget(&self.root, id);
                if moved {
                    fs::remove_dir_all(&staged).map_err(|error| {
                        format!(
                            "Account removed, but cleanup failed for {}: {error}",
                            staged.display()
                        )
                    })?;
                }
                return Ok(json!(id));
            }
            CommandRequest::Refresh(id) => {
                if let Some(id) = id {
                    if !state
                        .profiles
                        .iter()
                        .any(|profile| profile.id == id && !profile.archived)
                    {
                        return Err("Profile not found".into());
                    }
                    self.refresh(id);
                } else {
                    for profile in state.profiles.iter().filter(|p| !p.archived) {
                        self.refresh(profile.id);
                    }
                }
                json!("refreshing")
            }
            CommandRequest::Select(id) => {
                if !state
                    .profiles
                    .iter()
                    .any(|p| p.id == id && p.signed_in && !p.archived)
                {
                    return Err("Account unavailable".into());
                }
                state.active = Some(id);
                state.manual_selection = true;
                state.selection_generation = state.selection_generation.wrapping_add(1);
                self.commit(state)?;
                return Ok(json!("ok"));
            }
            CommandRequest::SelectForTurn => {
                let at = core::now();
                let next = choose_for_turn(&state, at, |profile| {
                    let identity =
                        local::login_fingerprint(&core::profile_home(&self.root, profile.id));
                    identity.is_some()
                        && (profile.login_fingerprint.is_none()
                            || identity == profile.login_fingerprint)
                });
                if next != state.active {
                    state.active = next;
                    state.manual_selection = false;
                    state.selection_generation = state.selection_generation.wrapping_add(1);
                    self.commit(state)?;
                }
                return Ok(serde_json::to_value(self.state.snapshot())?);
            }
            CommandRequest::Routed(id, identity, generation) => {
                if state.selection_generation != generation {
                    return Ok(json!("stale"));
                }
                if !profile_matches_login(&state, &self.root, id, &identity) {
                    return Ok(json!("stale"));
                }
                if state.active != Some(id)
                    && state
                        .profiles
                        .iter()
                        .any(|profile| profile.id == id && !profile.archived)
                {
                    state.active = Some(id);
                    state.manual_selection = false;
                    self.commit(state)?;
                }
                return Ok(json!("ok"));
            }
            CommandRequest::Limited(id, identity, reset) => {
                if !profile_matches_login(&state, &self.root, id, &identity) {
                    return Ok(json!("stale"));
                }
                if let Some(profile) = state
                    .profiles
                    .iter_mut()
                    .find(|profile| profile.id == id && !profile.archived)
                    && (profile.usage.ordinary_allowed != Some(false)
                        || profile.usage.limit_reset_at != reset)
                {
                    profile.usage.ordinary_allowed = Some(false);
                    profile.usage.limit_reset_at = reset;
                    self.commit(state)?;
                }
                return Ok(json!("ok"));
            }
            CommandRequest::Quota(id, usage, observed_at, fingerprint) => {
                let home = state.profiles.iter().find(|p| p.id == id).map(|p| {
                    p.watched_home
                        .clone()
                        .unwrap_or_else(|| core::profile_home(&self.root, id))
                });
                if home
                    .as_deref()
                    .and_then(local::login_fingerprint)
                    .as_deref()
                    == Some(fingerprint.as_str())
                    && apply_quota(&mut state, id, usage, observed_at, &fingerprint)
                {
                    self.commit(state)?;
                }
                return Ok(json!("ok"));
            }
            CommandRequest::Tokens(id, tokens, at, identity) => {
                if !profile_matches_login(&state, &self.root, id, &identity) {
                    return Ok(json!("stale"));
                }
                crate::history::record_tokens(&self.root, id, &identity, tokens, at)?;
                return Ok(json!("ok"));
            }
            CommandRequest::AccountQuota(id, mut usage, at, identity) => {
                if !profile_matches_login(&state, &self.root, id, &identity) {
                    return Ok(json!("stale"));
                }
                let Some(profile) = state.profiles.iter_mut().find(|p| p.id == id) else {
                    return Ok(json!("stale"));
                };
                if profile.checked_at.is_some_and(|checked| checked > at) {
                    return Ok(json!("stale"));
                }
                if usage.ordinary_allowed.is_none() {
                    usage.ordinary_allowed = profile.usage.ordinary_allowed;
                }
                if usage.ordinary_allowed == Some(false) {
                    usage.limit_reset_at = profile.usage.limit_reset_at;
                }
                profile.usage = usage;
                profile.checked_at = Some(at);
                profile.routed_checked_at = Some(at);
                profile.error = None;
                self.commit(state)?;
                return Ok(json!("ok"));
            }
            CommandRequest::Shutdown => json!("stopped"),
        };
        Ok(response)
    }

    fn refresh(&mut self, id: Uuid) {
        self.due.insert(id, Instant::now());
    }

    fn start_refresh(&mut self) {
        if self.working_refresh.is_some() {
            return;
        }
        let now = Instant::now();
        let Some((&id, _)) = self
            .due
            .iter()
            .filter(|(_, at)| **at <= now)
            .min_by_key(|(_, at)| **at)
        else {
            return;
        };
        self.due.remove(&id);
        let Some(profile) = self
            .state
            .profiles
            .iter()
            .find(|p| p.id == id && !p.archived)
        else {
            return;
        };
        let home = profile
            .watched_home
            .clone()
            .unwrap_or_else(|| core::profile_home(&self.root, id));
        self.working_refresh = Some(id);
        let sender = self.sender.clone();
        let root = self.root.clone();
        let mut scan = self.scans.remove(&id).unwrap_or_default();
        thread::spawn(move || {
            let result = scan
                .inspect(&home, id, &root)
                .map_err(|error| error.to_string());
            let _ = sender.send(Message::Refreshed(id, result, scan));
        });
    }

    fn refreshed(&mut self, id: Uuid, update: WorkerResult<Profile>) -> Result<()> {
        self.working_refresh = None;
        let mut state = self.state.clone();
        let Some(profile) = state
            .profiles
            .iter_mut()
            .find(|p| p.id == id && !p.archived)
        else {
            return Ok(());
        };
        let previous = profile.clone();
        match update {
            Ok(mut update) => {
                merge_scan(profile, &mut update);
                *profile = update;
            }
            Err(error) => {
                profile.error = Some(error);
                profile.usage = Default::default();
                profile.checked_at = None;
            }
        }
        if *profile != previous {
            self.commit(state)?;
        }
        self.sync_watches();
        Ok(())
    }
}
