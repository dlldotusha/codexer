use serde::{Deserialize, Serialize};
use std::{
    env, fs,
    io::{self, Write},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};
use uuid::Uuid;

pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub const NO_QUOTA_SNAPSHOT: &str = "No local quota snapshot for this login";

#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub remaining: Option<u8>,
    pub reset: Option<u64>,
}

impl Window {
    pub fn current_remaining(self, at: u64) -> Option<u8> {
        self.remaining
            .filter(|_| self.reset.is_none_or(|reset| reset > at))
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub session: Window,
    pub weekly: Window,
    pub ordinary_allowed: Option<bool>,
    #[serde(default)]
    pub limit_reset_at: Option<u64>,
}

impl Usage {
    pub fn limited(&self, at: u64) -> bool {
        (self.ordinary_allowed == Some(false) && self.limit_reset_at.is_none_or(|reset| reset > at))
            || [self.session, self.weekly]
                .iter()
                .any(|window| window.current_remaining(at) == Some(0))
    }
}

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub id: Uuid,
    #[serde(default)]
    pub watched_home: Option<PathBuf>,
    pub name: Option<String>,
    pub email: Option<String>,
    pub signed_in: bool,
    pub usage: Usage,
    pub checked_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub routed_checked_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub login_fingerprint: Option<String>,
    pub error: Option<String>,
    pub archived: bool,
}

impl Profile {
    /// Ordering for the visible list and automatic fallback. The weekly window
    /// comes first, with the five-hour window as a fallback and tie breaker.
    pub fn reset_order(&self, at: u64) -> (u64, u64) {
        let future = |window: Window| window.reset.filter(|reset| *reset > at).unwrap_or(u64::MAX);
        let weekly = future(self.usage.weekly);
        let session = future(self.usage.session);
        (if weekly == u64::MAX { session } else { weekly }, session)
    }

    pub fn status(&self, active: Option<Uuid>, at: u64) -> &'static str {
        if self.signed_in && self.usage.limited(at) {
            "limited"
        } else if self.signed_in && active == Some(self.id) {
            "active"
        } else if self.signed_in
            && (self.error.is_none() || self.error.as_deref() == Some(NO_QUOTA_SNAPSHOT))
        {
            "ready"
        } else {
            "—"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_lock_child() {
        let Some(root) = std::env::var_os("CODEXER_LOCK_TEST_ROOT") else {
            return;
        };
        let root = PathBuf::from(root);
        let id = Uuid::nil();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let _lock = runtime
            .block_on(lock_profile(&root, id, std::time::Duration::from_secs(2)))
            .unwrap();
        fs::write(root.join("locked"), b"").unwrap();
        loop {
            std::thread::park();
        }
    }

    #[test]
    fn profile_lock_times_out_and_is_released_on_process_exit() {
        use std::{
            process::{Command, Stdio},
            time::{Duration, Instant},
        };
        let dir = tempfile::tempdir().unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "core::tests::profile_lock_child", "--nocapture"])
            .env("CODEXER_LOCK_TEST_ROOT", dir.path())
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !dir.path().join("locked").exists() {
            if Instant::now() > deadline || child.try_wait().unwrap().is_some() {
                let _ = child.kill();
                let _ = child.wait();
                panic!("lock fixture did not start");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let busy = runtime.block_on(lock_profile(
            dir.path(),
            Uuid::nil(),
            Duration::from_millis(200),
        ));
        let _ = child.kill();
        let _ = child.wait();
        assert!(busy.is_err());
        assert!(
            runtime
                .block_on(lock_profile(
                    dir.path(),
                    Uuid::nil(),
                    Duration::from_secs(2)
                ))
                .is_ok()
        );
    }

    #[test]
    fn snapshot_preserves_selection_generation_and_reads_older_snapshots() {
        let state = State {
            selection_generation: 42,
            ..Default::default()
        };
        let encoded = serde_json::to_value(state.snapshot()).unwrap();
        assert_eq!(encoded["selection_generation"], 42);
        let old: Snapshot =
            serde_json::from_value(serde_json::json!({"profiles": [], "active": null})).unwrap();
        assert_eq!(old.selection_generation, 0);
    }

    #[test]
    fn active_profile_can_also_be_limited() {
        let mut profile = Profile {
            id: Uuid::new_v4(),
            signed_in: true,
            ..Default::default()
        };
        assert_eq!(profile.status(Some(profile.id), 0), "active");
        profile.usage.ordinary_allowed = Some(false);
        assert_eq!(profile.status(Some(profile.id), 0), "limited");
        assert_eq!(profile.status(None, 0), "limited");
    }

    #[test]
    fn signed_in_profile_without_quota_is_ready() {
        let profile = Profile {
            signed_in: true,
            error: Some(NO_QUOTA_SNAPSHOT.into()),
            ..Default::default()
        };
        assert_eq!(profile.status(None, 0), "ready");
        assert_eq!(profile.usage.session.remaining, None);
        assert_eq!(profile.usage.weekly.remaining, None);
    }

    #[test]
    fn limit_expires_only_at_the_known_reset() {
        let mut usage = Usage {
            ordinary_allowed: Some(false),
            ..Default::default()
        };
        assert!(usage.limited(0));
        usage.limit_reset_at = Some(60);
        assert!(usage.limited(59));
        assert!(!usage.limited(60));
    }

    #[test]
    fn zero_window_is_limited_even_when_ordinary_usage_is_allowed() {
        let usage = Usage {
            ordinary_allowed: Some(true),
            session: Window {
                remaining: Some(0),
                reset: Some(60),
            },
            ..Default::default()
        };
        assert!(usage.limited(59));
        assert!(!usage.limited(60));
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct State {
    pub profiles: Vec<Profile>,
    pub active: Option<Uuid>,
    #[serde(default)]
    pub manual_selection: bool,
    #[serde(default)]
    pub selection_generation: u64,
}

#[derive(Serialize, Deserialize)]
pub struct Snapshot {
    pub profiles: Vec<Profile>,
    pub active: Option<Uuid>,
    #[serde(default)]
    pub selection_generation: u64,
}

impl State {
    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            selection_generation: self.selection_generation,
            profiles: self
                .profiles
                .iter()
                .filter(|p| !p.archived)
                .cloned()
                .collect(),
            active: self.active.filter(|id| {
                self.profiles
                    .iter()
                    .any(|p| p.id == *id && p.signed_in && !p.archived)
            }),
        }
    }
}

pub fn state_root() -> Result<PathBuf> {
    let root = if let Some(path) = env::var_os("CODEXER_HOME") {
        env::current_dir()?.join(path)
    } else if cfg!(windows) {
        PathBuf::from(env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?).join("codexer")
    } else {
        let home = PathBuf::from(env::var_os("HOME").ok_or("HOME is not set")?);
        if cfg!(target_os = "macos") {
            home.join("Library/Application Support/codexer")
        } else {
            env::var_os("XDG_STATE_HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| home.join(".local/state"))
                .join("codexer")
        }
    };
    private_dir(&root)?;
    Ok(root.canonicalize()?)
}

pub fn private_dir(path: &Path) -> io::Result<()> {
    let mut builder = fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(path)
}

pub fn profile_home(root: &Path, id: Uuid) -> PathBuf {
    root.join("profiles").join(id.to_string())
}

pub fn try_lock_profile(root: &Path, id: Uuid) -> Result<Option<fs::File>> {
    let locks = root.join("profile-locks");
    private_dir(&locks)?;
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(locks.join(id.to_string()))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(error)) => Err(error.into()),
    }
}

/// Held for the lifetime of a Codex operation that may refresh one login.
/// The OS releases the file lock if the owning process exits.
pub async fn lock_profile(root: &Path, id: Uuid, timeout: std::time::Duration) -> Result<fs::File> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        if let Some(file) = try_lock_profile(root, id)? {
            return Ok(file);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err("Another Codex process is using this account".into());
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

pub fn ordinary_codex_home() -> Result<PathBuf> {
    if let Some(home) = env::var_os("CODEX_HOME").filter(|path| !path.is_empty()) {
        return Ok(env::current_dir()?.join(home));
    }
    let variable = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    Ok(
        PathBuf::from(env::var_os(variable).ok_or("Cannot find the home directory")?)
            .join(".codex"),
    )
}

pub fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    Ok(serde_json::from_reader(io::BufReader::new(
        fs::File::open(path)?,
    ))?)
}

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut file =
        tempfile::NamedTempFile::new_in(path.parent().ok_or("Missing state directory")?)?;
    serde_json::to_writer(&mut file, value)?;
    file.flush()?;
    file.as_file().sync_all()?;
    file.persist(path)?;
    Ok(())
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn reset_relative(reset: Option<u64>) -> String {
    let Some(seconds) = reset.map(|reset| reset.saturating_sub(now())) else {
        return "—".into();
    };
    let minutes = seconds.div_ceil(60);
    match minutes {
        0..=59 => format!("{minutes}m"),
        60..=1439 => format!("{}h{}m", minutes / 60, minutes % 60),
        _ => format!("{}d{}h", minutes / 1440, minutes % 1440 / 60),
    }
}

pub fn reset_absolute(reset: Option<u64>) -> String {
    reset
        .and_then(|ts| i64::try_from(ts).ok())
        .and_then(|ts| time::OffsetDateTime::from_unix_timestamp(ts).ok())
        .map(|utc| {
            let local = time::UtcOffset::local_offset_at(utc)
                .ok()
                .map(|offset| utc.to_offset(offset));
            let date = local.unwrap_or(utc);
            format!(
                "{:02}.{:02}.{} {:02}:{:02}{}",
                date.day(),
                u8::from(date.month()),
                date.year(),
                date.hour(),
                date.minute(),
                if local.is_some() { "" } else { " UTC" }
            )
        })
        .unwrap_or_else(|| "—".into())
}
