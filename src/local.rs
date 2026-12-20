use crate::core::{self, Profile, Result, Usage, Window};
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::{HashMap, HashSet},
    fs,
    io::{BufRead, BufReader, Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    time::SystemTime,
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

const MAX_FILE_TAIL: u64 = 512 * 1024;
const MAX_FILES: usize = 32;

#[derive(Default)]
pub struct Scan {
    owner: Option<(String, Option<String>)>,
    files: HashMap<PathBuf, CachedRollout>,
    proxied: HashSet<Uuid>,
}

struct CachedRollout {
    length: u64,
    modified: SystemTime,
    usage: Option<(u64, Usage)>,
    matches_owner: bool,
}

#[derive(Deserialize)]
struct AuthFile {
    auth_mode: Option<String>,
    tokens: Option<TokenMetadata>,
}

#[derive(Deserialize)]
struct TokenMetadata {
    id_token: String,
    account_id: Option<String>,
}

pub fn token_fingerprint(id_token: &str, account_id: Option<&str>) -> Option<String> {
    let payload = id_token.split('.').nth(1)?;
    let claims: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?)
            .ok()?;
    let auth = &claims["https://api.openai.com/auth"];
    let owner = auth["chatgpt_user_id"]
        .as_str()
        .or_else(|| auth["user_id"].as_str())
        .filter(|s| !s.is_empty())?;
    let workspace = account_id.or_else(|| auth["chatgpt_account_id"].as_str());
    let identity = serde_json::to_vec(&(owner, workspace)).ok()?;
    let digest = ring::digest::digest(&ring::digest::SHA256, &identity);
    Some(digest.as_ref().iter().map(|b| format!("{b:02x}")).collect())
}

// Match the OpenAI user across independent logins and workspaces, without
// relying on a display name, email or the session-specific access token.
fn token_owner(id_token: &str) -> Option<String> {
    let payload = id_token.split('.').nth(1)?;
    let claims: Value =
        serde_json::from_slice(&URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok()?)
            .ok()?;
    let auth = &claims["https://api.openai.com/auth"];
    auth["chatgpt_user_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .or_else(|| auth["user_id"].as_str().filter(|s| !s.is_empty()))
        .map(str::to_owned)
}

pub fn login_owner(home: &Path) -> Option<String> {
    let auth: AuthFile = core::read_json(&home.join("auth.json")).ok()?;
    if auth
        .auth_mode
        .as_deref()
        .is_some_and(|mode| mode != "chatgpt")
    {
        return None;
    }
    token_owner(&auth.tokens?.id_token)
}

pub fn login_fingerprint(home: &Path) -> Option<String> {
    let auth: AuthFile = core::read_json(&home.join("auth.json")).ok()?;
    if auth
        .auth_mode
        .as_deref()
        .is_some_and(|mode| mode != "chatgpt")
    {
        return None;
    }
    let token = auth.tokens?;
    token_fingerprint(&token.id_token, token.account_id.as_deref())
}

pub fn mark_proxied_thread(root: &Path, headers: &http::HeaderMap) -> std::io::Result<()> {
    use std::io::{Error, ErrorKind};
    let id = headers
        .get("thread-id")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| Uuid::parse_str(v).ok())
        .ok_or_else(|| Error::new(ErrorKind::InvalidData, "missing or invalid thread-id"))?;
    let dir = root.join("proxied-threads");
    core::private_dir(&dir)?;
    match fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(dir.join(id.to_string()))
    {
        Ok(file) => file.sync_all(),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error),
    }
}

fn proxied_threads(root: &Path) -> std::io::Result<HashSet<Uuid>> {
    match fs::read_dir(root.join("proxied-threads")) {
        Ok(entries) => entries
            .map(|entry| {
                let entry = entry?;
                Ok(entry
                    .file_name()
                    .to_str()
                    .and_then(|name| Uuid::parse_str(name).ok()))
            })
            .collect::<std::io::Result<Vec<_>>>()
            .map(|ids| ids.into_iter().flatten().collect()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(HashSet::new()),
        Err(error) => Err(error),
    }
}

pub fn inspect(home: &Path, id: Uuid, root: &Path) -> Result<Profile> {
    Scan::default().inspect(home, id, root)
}

impl Scan {
    pub fn inspect(&mut self, home: &Path, id: Uuid, root: &Path) -> Result<Profile> {
        let proxied = proxied_threads(root)?;
        if self.proxied != proxied {
            self.files.clear();
            self.proxied = proxied;
        }
        let mut profile = Profile {
            id,
            ..Default::default()
        };
        let auth: AuthFile = match core::read_json(&home.join("auth.json")) {
            Ok(auth) => auth,
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                profile.error = Some("Локальные данные входа отсутствуют".into());
                return Ok(profile);
            }
            Err(_) => {
                profile.error = Some("Локальные данные входа недоступны".into());
                return Ok(profile);
            }
        };
        if auth
            .auth_mode
            .as_deref()
            .is_some_and(|mode| mode != "chatgpt")
            || auth.tokens.is_none()
        {
            profile.error = Some("Локальный вход ChatGPT отсутствует".into());
            return Ok(profile);
        }

        let token = auth.tokens.unwrap();
        profile.login_fingerprint = token_fingerprint(&token.id_token, token.account_id.as_deref());
        let Some(payload) = token.id_token.split('.').nth(1) else {
            profile.error = Some("Метаданные входа недоступны".into());
            return Ok(profile);
        };
        // This is display-only metadata from the user's existing local login.
        // No access or refresh token is retained, used for a request, or logged.
        let claims: Value = match URL_SAFE_NO_PAD
            .decode(payload.trim_end_matches('='))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        {
            Some(claims) => claims,
            None => {
                profile.error = Some("Метаданные входа недоступны".into());
                return Ok(profile);
            }
        };
        let auth = &claims["https://api.openai.com/auth"];
        let owner = auth["chatgpt_user_id"]
            .as_str()
            .or_else(|| auth["user_id"].as_str());
        let workspace = token
            .account_id
            .as_deref()
            .or_else(|| auth["chatgpt_account_id"].as_str());
        profile.signed_in = true;
        profile.name = claims["name"]
            .as_str()
            .or_else(|| claims["https://api.openai.com/profile"]["name"].as_str())
            .map(display_text);
        profile.email = claims["email"]
            .as_str()
            .or_else(|| claims["https://api.openai.com/profile"]["email"].as_str())
            .map(display_text);

        if let Some(owner) = owner.filter(|owner| !owner.is_empty())
            && let Some((timestamp, usage)) = self.latest_usage(home, owner, workspace)
        {
            profile.usage = usage;
            profile.checked_at = Some(timestamp);
        } else {
            profile.error = Some("Нет локального снимка квоты для текущего входа".into());
        }
        Ok(profile)
    }
}

fn display_text(s: &str) -> String {
    s.chars().filter(|ch| !ch.is_control()).take(256).collect()
}

fn dated_dirs(path: &Path) -> Vec<PathBuf> {
    let mut paths: Vec<_> = fs::read_dir(path)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.bytes().all(|c| c.is_ascii_digit()))
        })
        .map(|entry| entry.path())
        .collect();
    paths.sort_unstable_by(|a, b| b.cmp(a));
    paths
}

fn recent_rollouts(home: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for year in dated_dirs(&home.join("sessions")) {
        for month in dated_dirs(&year) {
            for day in dated_dirs(&month) {
                let daily = fs::read_dir(day)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter(|entry| {
                        entry.file_name().to_str().is_some_and(|name| {
                            name.starts_with("rollout-") && name.ends_with(".jsonl")
                        })
                    })
                    .filter_map(|entry| {
                        let metadata = entry.metadata().ok()?;
                        metadata.is_file().then(|| {
                            (
                                metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                                entry.path(),
                            )
                        })
                    });
                files.extend(daily);
            }
        }
    }
    files.sort_unstable_by_key(|item| std::cmp::Reverse(item.0));
    files.into_iter().map(|(_, path)| path).collect()
}

impl Scan {
    fn latest_usage(
        &mut self,
        home: &Path,
        owner: &str,
        workspace: Option<&str>,
    ) -> Option<(u64, Usage)> {
        let identity = (owner.to_owned(), workspace.map(str::to_owned));
        if self.owner.as_ref() != Some(&identity) {
            self.files.clear();
            self.owner = Some(identity);
        }
        let paths = recent_rollouts(home);
        let existing: HashSet<_> = paths.iter().collect();
        self.files.retain(|path, _| existing.contains(path));
        let mut matched = 0;
        let mut latest = None;
        for path in paths {
            let Ok(metadata) = fs::metadata(&path) else {
                continue;
            };
            let modified = metadata.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let length = metadata.len();
            let cached = self.files.get(&path);
            if cached.is_some_and(|file| file.modified == modified && file.length == length) {
                let cached = cached.unwrap();
                if cached.matches_owner {
                    matched += 1;
                    if let Some((timestamp, usage)) = &cached.usage
                        && latest.as_ref().is_none_or(|(last, _)| timestamp > last)
                    {
                        latest = Some((*timestamp, usage.clone()));
                    }
                }
                if matched >= MAX_FILES {
                    break;
                }
                continue;
            }
            let result = rollout_usage(&path, owner, workspace, &self.proxied);
            let matches_owner = result.is_some();
            let usage = match result {
                Some(Some(usage)) => Some(usage),
                Some(None) => cached
                    .filter(|file| file.length <= length)
                    .and_then(|file| file.usage.clone()),
                None => None,
            };
            if matches_owner {
                matched += 1;
                if let Some((timestamp, usage)) = &usage
                    && latest.as_ref().is_none_or(|(last, _)| timestamp > last)
                {
                    latest = Some((*timestamp, usage.clone()));
                }
            }
            self.files.insert(
                path,
                CachedRollout {
                    length,
                    modified,
                    usage,
                    matches_owner,
                },
            );
            if matched >= MAX_FILES {
                break;
            }
        }
        latest
    }
}

fn rollout_usage(
    path: &Path,
    owner: &str,
    workspace: Option<&str>,
    proxied: &HashSet<Uuid>,
) -> Option<Option<(u64, Usage)>> {
    let mut reader = BufReader::new(fs::File::open(path).ok()?);
    let mut line = Vec::new();
    (&mut reader)
        .take(128 * 1024)
        .read_until(b'\n', &mut line)
        .ok()?;
    let metadata: Value = serde_json::from_slice(&line).ok()?;
    let payload = &metadata["payload"];
    if payload["id"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        .is_some_and(|id| proxied.contains(&id))
    {
        return None;
    }
    if metadata["type"] != "session_meta"
        || payload["model_provider"] != "openai"
        || payload["creator_user_id"].as_str() != Some(owner)
        || payload["creator_account_id"].as_str() != workspace
    {
        return None;
    }
    let end = reader.seek(SeekFrom::End(0)).ok()?;
    let start = end.saturating_sub(MAX_FILE_TAIL);
    reader.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = Vec::with_capacity((end - start) as usize);
    reader.take(MAX_FILE_TAIL).read_to_end(&mut bytes).ok()?;
    // A rollout can be open for append. Consume only complete JSONL records.
    let Some(end) = bytes.iter().rposition(|&b| b == b'\n') else {
        return Some(None);
    };
    let start = if start == 0 {
        0
    } else {
        let Some(beginning) = bytes.iter().position(|&b| b == b'\n') else {
            return Some(None);
        };
        beginning + 1
    };
    if start >= end {
        return Some(None);
    }
    Some(bytes[start..end].rsplit(|&b| b == b'\n').find_map(|line| {
        if !line
            .windows(b"\"rate_limits\"".len())
            .any(|part| part == b"\"rate_limits\"")
        {
            return None;
        }
        let event: Value = serde_json::from_slice(line).ok()?;
        if event["type"] != "event_msg" || event["payload"]["type"] != "token_count" {
            return None;
        }
        let limits = &event["payload"]["rate_limits"];
        if !limits.is_object() || limits["limit_id"].as_str().is_some_and(|id| id != "codex") {
            return None;
        }
        let window = |minutes| {
            [&limits["primary"], &limits["secondary"]]
                .into_iter()
                .find(|window| window["window_minutes"].as_u64() == Some(minutes))
                .map(|window| Window {
                    remaining: window["used_percent"]
                        .as_f64()
                        .filter(|used| used.is_finite())
                        .map(|used| (100.0 - used.clamp(0.0, 100.0)).ceil() as u8),
                    reset: window["resets_at"].as_u64(),
                })
                .unwrap_or_default()
        };
        let usage = Usage {
            session: window(300),
            weekly: window(10080),
            ordinary_allowed: None,
            limit_reset_at: None,
        };
        if usage.session.remaining.is_none() && usage.weekly.remaining.is_none() {
            return None;
        }
        let timestamp = OffsetDateTime::parse(event["timestamp"].as_str()?, &Rfc3339)
            .ok()?
            .unix_timestamp();
        Some((u64::try_from(timestamp).ok()?, usage))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn write_auth(home: &Path, owner: &str) {
        fs::create_dir_all(home).unwrap();
        let claims = json!({"https://api.openai.com/auth":{"chatgpt_user_id":owner}});
        let token = format!("x.{}.x", URL_SAFE_NO_PAD.encode(claims.to_string()));
        fs::write(
            home.join("auth.json"),
            json!({"tokens":{"id_token":token}}).to_string(),
        )
        .unwrap();
    }

    fn write_rollout(home: &Path, thread: Uuid, owner: &str, used: u64, day: u32) {
        let dir = home.join("sessions/2026/12/18");
        fs::create_dir_all(&dir).unwrap();
        let meta = json!({"type":"session_meta","payload":{"id":thread,"model_provider":"openai","creator_user_id":owner}});
        let event = json!({"timestamp":format!("2026-12-18T12:00:{day:02}Z"),"type":"event_msg",
            "payload":{"type":"token_count","rate_limits":{"limit_id":"codex","primary":{"window_minutes":300,"used_percent":used}}}});
        fs::write(
            dir.join(format!("rollout-{thread}.jsonl")),
            format!("{meta}\n{event}\n"),
        )
        .unwrap();
    }

    #[test]
    fn proxied_rollout_never_updates_creator_even_when_cached() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let a = root.join("a");
        let b = root.join("b");
        write_auth(&a, "alice");
        write_auth(&b, "bob");
        let direct = Uuid::new_v4();
        let routed = Uuid::new_v4();
        write_rollout(&a, direct, "alice", 30, 1);
        write_rollout(&a, routed, "alice", 90, 2);
        let mut scan = Scan::default();
        let alice = Uuid::new_v4();
        let bob = Uuid::new_v4();
        assert_eq!(
            scan.inspect(&a, alice, root)
                .unwrap()
                .usage
                .session
                .remaining,
            Some(10)
        );
        let mut headers = http::HeaderMap::new();
        headers.insert("thread-id", routed.to_string().parse().unwrap());
        mark_proxied_thread(root, &headers).unwrap();
        mark_proxied_thread(root, &headers).unwrap();
        assert_eq!(
            scan.inspect(&a, alice, root)
                .unwrap()
                .usage
                .session
                .remaining,
            Some(70)
        );
        assert_eq!(
            scan.inspect(&b, bob, root).unwrap().usage.session.remaining,
            None
        );
        write_rollout(&a, routed, "alice", 99, 3);
        assert_eq!(
            scan.inspect(&a, alice, root)
                .unwrap()
                .usage
                .session
                .remaining,
            Some(70)
        );
        assert!(mark_proxied_thread(root, &http::HeaderMap::new()).is_err());
    }
}
