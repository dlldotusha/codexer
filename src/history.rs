//! Private per-login measurements and a separate, read-only view of local CLI sessions.
use crate::core::{self, Profile, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
};
use time::{OffsetDateTime, format_description::well_known::Rfc3339};
use uuid::Uuid;

const DAY: u64 = 86400;

#[derive(Clone, Copy, Default, Debug, Serialize, Deserialize)]
pub struct Tokens {
    pub input: u64,
    pub cached: u64,
    pub output: u64,
    pub reasoning: u64,
}

impl Tokens {
    pub fn parse(value: &Value) -> Option<Self> {
        let input = value["input_tokens"].as_u64()?;
        let output = value["output_tokens"].as_u64()?;
        Some(Self {
            input,
            output,
            cached: value["cached_input_tokens"]
                .as_u64()
                .or_else(|| value["input_tokens_details"]["cached_tokens"].as_u64())
                .unwrap_or(0)
                .min(input),
            reasoning: value["reasoning_output_tokens"]
                .as_u64()
                .or_else(|| value["output_tokens_details"]["reasoning_tokens"].as_u64())
                .unwrap_or(0)
                .min(output),
        })
    }
    pub fn total(self) -> u64 {
        self.input.saturating_add(self.output)
    }
    pub fn add(&mut self, other: Self) {
        self.input = self.input.saturating_add(other.input);
        self.output = self.output.saturating_add(other.output);
        self.cached = self.cached.saturating_add(other.cached);
        self.reasoning = self.reasoning.saturating_add(other.reasoning);
    }
}

#[derive(Default, Debug, Serialize, Deserialize)]
pub struct Sample {
    pub at: u64,
    pub tokens: Option<Tokens>,
    pub short: Option<u8>,
    pub week: Option<u8>,
    #[serde(skip)]
    pub agent: bool,
}

impl Sample {
    fn quota(p: &Profile) -> Option<Self> {
        let at = p.checked_at?;
        let used = |w: core::Window| w.current_remaining(at).map(|v| 100u8.saturating_sub(v));
        let short = used(p.usage.session);
        let week = used(p.usage.weekly);
        (short.is_some() || week.is_some()).then_some(Self {
            at,
            short,
            week,
            ..Default::default()
        })
    }
}

fn directory(root: &Path, id: Uuid) -> PathBuf {
    root.join("usage").join(id.to_string())
}

pub fn forget(root: &Path, id: Uuid) {
    let _ = fs::remove_dir_all(directory(root, id));
}

// Only the daemon writes these files. A login change starts an independent series.
fn append(root: &Path, id: Uuid, login: &str, sample: Sample) -> Result<()> {
    let day = core::now() / DAY;
    if sample.at / DAY < day.saturating_sub(7) || sample.at / DAY > day {
        return Ok(());
    }
    let dir = directory(root, id);
    core::private_dir(&dir)?;
    let path = dir.join(format!("{}.jsonl", sample.at / DAY));
    if !path.exists() {
        for entry in fs::read_dir(&dir)?.flatten() {
            if let Some(n) = entry
                .path()
                .file_stem()
                .and_then(|v| v.to_str())
                .and_then(|v| v.parse::<u64>().ok())
                && n < day.saturating_sub(7)
            {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
    let mut row = serde_json::to_vec(&(login, sample))?;
    row.push(b'\n');
    OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)?
        .write_all(&row)?;
    Ok(())
}

pub fn record_tokens(root: &Path, id: Uuid, login: &str, tokens: Tokens, at: u64) -> Result<()> {
    append(
        root,
        id,
        login,
        Sample {
            at,
            tokens: Some(tokens),
            ..Default::default()
        },
    )
}

pub fn record_changes(root: &Path, old: &core::State, new: &core::State) {
    for p in &new.profiles {
        if let Some(login) = &p.login_fingerprint
            && p.signed_in
            && !p.archived
            && !old.profiles.iter().any(|o| {
                o.id == p.id
                    && o.login_fingerprint == p.login_fingerprint
                    && o.checked_at == p.checked_at
                    && o.usage == p.usage
            })
            && let Some(s) = Sample::quota(p)
        {
            let _ = append(root, p.id, login, s);
        }
    }
}

pub fn account(root: &Path, profile: &Profile, now: u64) -> Result<Vec<Sample>> {
    let mut rows = Vec::new();
    let login = profile
        .login_fingerprint
        .as_deref()
        .ok_or("No login data")?;
    let dir = directory(root, profile.id);
    for day in (now / DAY).saturating_sub(7)..=now / DAY {
        let file = match File::open(dir.join(format!("{day}.jsonl"))) {
            Ok(f) => f,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
        };
        for row in BufReader::new(file).split(b'\n') {
            if let Ok((key, s)) = serde_json::from_slice::<(String, Sample)>(&row?)
                && key == login
                && s.at <= now
                && now - s.at < 7 * DAY
            {
                rows.push(s);
            }
        }
    }
    if let Some(s) = Sample::quota(profile) {
        rows.push(s);
    }
    rows.sort_by_key(|s| s.at);
    Ok(rows)
}

fn timestamp(value: &Value) -> Option<u64> {
    let dt = OffsetDateTime::parse(value.as_str()?, &Rfc3339).ok()?;
    u64::try_from(dt.unix_timestamp()).ok()
}

// Do not attribute a whole thread to one login. A routed turn may change accounts.
// Quota-only updates often repeat the previous token counters.
fn read_session(file: File, since: u64, rows: &mut Vec<Sample>) -> Result<()> {
    let mut input = BufReader::with_capacity(65536, file);
    let mut bytes = Vec::new();
    (&mut input)
        .take(2 * 1024 * 1024)
        .read_until(b'\n', &mut bytes)?;
    let meta: Value = serde_json::from_slice(&bytes)?;
    let p = &meta["payload"];
    if meta["type"] != "session_meta" || p["model_provider"] != "openai" {
        return Ok(());
    }
    let start = timestamp(&p["timestamp"]).unwrap_or(0);
    let agent = p["parent_thread_id"].is_string() || p["source"]["subagent"].is_object();
    let mut previous = None;
    loop {
        bytes.clear();
        // Keep only the prefix of large prompt and tool records.
        if (&mut input).take(65536).read_until(b'\n', &mut bytes)? == 0 {
            break;
        }
        if !bytes.ends_with(b"\n") {
            input.skip_until(b'\n')?;
            continue;
        }
        if !bytes.windows(13).take(512).any(|s| s == b"\"token_count\"") {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else {
            continue;
        };
        if value["type"] != "event_msg" || value["payload"]["type"] != "token_count" {
            continue;
        }
        let info = &value["payload"]["info"];
        let Some(at) = timestamp(&value["timestamp"]) else {
            continue;
        };
        let Some(total) = info["total_token_usage"]["total_tokens"].as_u64() else {
            continue;
        };
        if previous.replace(total).is_some_and(|prev| prev >= total) || at < since || at < start {
            continue;
        }
        if let Some(tokens) = Tokens::parse(&info["last_token_usage"]) {
            rows.push(Sample {
                at,
                tokens: Some(tokens),
                agent,
                ..Default::default()
            });
        }
    }
    Ok(())
}

pub fn local_sessions(home: &Path, now: u64) -> (Vec<Sample>, usize) {
    let mut rows = Vec::new();
    let mut skipped = 0;
    let since = now.saturating_sub(7 * DAY);
    for path in crate::local::recent_rollouts(home) {
        if path
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|m| m.duration_since(std::time::UNIX_EPOCH).ok())
            .is_some_and(|d| d.as_secs() < since)
        {
            continue;
        }
        if File::open(path)
            .map_err(Into::into)
            .and_then(|f| read_session(f, since, &mut rows))
            .is_err()
        {
            skipped += 1;
        }
    }
    rows.sort_by_key(|s| s.at);
    (rows, skipped)
}
#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn login_isolation_and_removal() {
        let dir = tempfile::tempdir().unwrap();
        let now = core::now();
        let profile = Profile {
            login_fingerprint: Some("active".into()),
            ..Default::default()
        };
        for login in ["former", "active"] {
            record_tokens(
                dir.path(),
                profile.id,
                login,
                Tokens {
                    input: 13,
                    cached: 9,
                    output: 2,
                    reasoning: 1,
                },
                now,
            )
            .unwrap();
        }
        let rows = account(dir.path(), &profile, now).unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].tokens.unwrap().total(), 15);
        forget(dir.path(), profile.id);
        assert!(account(dir.path(), &profile, now).unwrap().is_empty());
    }

    #[test]
    fn local_counts_exclude_inherited_turns_duplicates_and_truncated_lines() {
        let mut file = tempfile::NamedTempFile::new().unwrap();
        let meta = json!({"type":"session_meta","payload":{"model_provider":"openai","parent_thread_id":"fixture","timestamp":"2026-01-01T00:00:02Z"}});
        writeln!(file, "{meta}").unwrap();
        for (sec, total) in [(1, 100), (3, 200), (4, 200), (5, 300)] {
            let item = json!({"timestamp":format!("2026-01-01T00:00:0{sec}Z"), "type":"event_msg","payload":{"type":"token_count","info":{"total_token_usage":{"total_tokens":total},"last_token_usage":{"input_tokens":95,"cached_input_tokens":80,"output_tokens":5,"reasoning_output_tokens":3}}}});
            if sec == 5 {
                write!(file, "{item}").unwrap();
            } else {
                writeln!(file, "{item}").unwrap();
            }
        }
        let mut rows = Vec::new();
        read_session(file.reopen().unwrap(), 0, &mut rows).unwrap();
        assert_eq!(rows.len(), 1);
        assert!(rows[0].agent);
        assert_eq!(rows[0].tokens.unwrap().total(), 100);
    }
}
