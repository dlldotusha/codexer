use crate::{
    codex,
    core::{self, Result},
    daemon::{self, CommandRequest as Req},
    gateway, local,
};
use std::{
    fs,
    io::{IsTerminal, Write},
    path::Path,
};
use uuid::Uuid;

const HELP: &str = "\
codexer                                 Open the account panel
codexer login | auth [--device-auth]    Add an account via Codex CLI
codexer run [args]                      Run Codex through the local backend
codexer run --observe-status [args]     Track /status in interactive Codex
codexer profile add [--device-auth]     Add a ChatGPT account
codexer profile list                    List saved accounts and their IDs
codexer profile refresh [UUID]          Refresh local usage data
codexer profile warm <UUID>             Send a warm-up request
codexer profile archive <UUID>          Archive an account
codexer profile restore <UUID>          Restore an archived account
codexer daemon start|run|stop           Control the background monitor
codexer --demo                          Open the demo panel
codexer --license                       Show the license
codexer --version                       Show the build version
";

pub fn run(args: &[String]) -> Result<()> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    if matches!(args.as_slice(), ["--help" | "-h" | "help"]) {
        print!("{HELP}");
        return Ok(());
    }
    if args == ["--license"] {
        print!("{}", include_str!("../LICENSE"));
        return Ok(());
    }
    if matches!(args.as_slice(), ["--version" | "-V"]) {
        println!(
            "codexer {}",
            option_env!("CODEXER_BUILD_ID").unwrap_or(env!("CARGO_PKG_VERSION"))
        );
        return Ok(());
    }
    if args == ["--demo"] {
        return crate::run_ui(None);
    }
    let root = core::state_root()?;
    if args.first() == Some(&"run") {
        daemon::ensure(&root)?;
        let (port, secret) = daemon::backend_endpoint(&root)?;
        let home = core::ordinary_codex_home()?;
        let model_base = format!("http://127.0.0.1:{port}/v1");
        let args = &args[1..];
        let observe = args.is_empty() || args.first() == Some(&"--observe-status");
        let args = if args.first() == Some(&"--observe-status") {
            &args[1..]
        } else {
            args
        };
        let status = if observe && std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
        {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(crate::status_relay::run(
                    &root,
                    &home,
                    model_base,
                    secret.to_string(),
                    args,
                ))?
        } else {
            let mut command = codex::command(&home);
            command.env("OPENAI_API_KEY", secret.to_string());
            command.env("CODEX_API_KEY", secret.to_string());
            command.args([
                "-c",
                &format!("openai_base_url={model_base:?}"),
                "--no-daemon",
            ]);
            command.args(args);
            command.status()?
        };
        if let Some(code) = status.code() {
            std::process::exit(code);
        }
        #[cfg(unix)]
        {
            use std::os::unix::process::ExitStatusExt;
            std::process::exit(128 + status.signal().unwrap_or(1));
        }
        #[cfg(not(unix))]
        std::process::exit(1);
    }
    let request = match args.as_slice() {
        ["backend", "serve", port] => {
            let port = port.parse::<u16>()?;
            if port == 0 {
                return Err("Specify a nonzero local port".into());
            }
            let bearer = std::env::var("CODEXER_LOCAL_BEARER")?;
            if bearer.len() < 32 {
                return Err("The local key must contain at least 32 characters".into());
            }
            return tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?
                .block_on(gateway::serve(root, port, bearer));
        }
        ["daemon", "run"] => return daemon::run(root),
        ["daemon", "background"] => {
            let log = root.join("daemon.log");
            let result = daemon::run(root);
            if let Err(error) = &result
                && let Ok(mut log) = fs::OpenOptions::new().create(true).append(true).open(log)
            {
                let _ = writeln!(log, "{error}");
            }
            return result;
        }
        ["daemon", "stop"] => return print_result(daemon::send(&root, Req::Shutdown)?),
        [] => {
            daemon::ensure(&root)?;
            return crate::run_ui(Some(root));
        }
        ["daemon", "start"] => {
            daemon::ensure(&root)?;
            println!("Background monitor started");
            return Ok(());
        }
        ["auth" | "login"]
        | ["auth" | "login", "--device-auth"]
        | ["profile", "add"]
        | ["profile", "add", "--device-auth"] => {
            return print_result(add_profile(
                &root,
                args.last() == Some(&"--device-auth"),
                false,
            )?);
        }
        ["profile", "list"] => {
            daemon::ensure(&root)?;
            let response = daemon::send(&root, Req::Snapshot)?;
            return print_result(response["profiles"].clone());
        }
        ["profile", "warm", id] => {
            daemon::ensure(&root)?;
            let id = Uuid::parse_str(id)?;
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()?;
            runtime.block_on(warm_profile(&root, id))?;
            println!("Warm-up completed and quota refreshed. Check the reset time.");
            return Ok(());
        }
        ["profile", "archive", id] => Req::Archive(Uuid::parse_str(id)?),
        ["profile", "restore", id] => Req::Restore(Uuid::parse_str(id)?),
        ["profile", "refresh"] => Req::Refresh(None),
        ["profile", "refresh", id] => Req::Refresh(Some(Uuid::parse_str(id)?)),
        _ => return Err("Unknown command. Run codexer --help for usage.".into()),
    };
    daemon::ensure(&root)?;
    print_result(daemon::send(&root, request)?)
}

pub(crate) async fn warm_profile(root: &Path, id: Uuid) -> Result<()> {
    use std::{process::Stdio, time::Duration};
    let lock = core::lock_profile(root, id, Duration::from_secs(10)).await?;
    let state: core::State = core::read_json(&root.join("state.json"))?;
    if !state
        .profiles
        .iter()
        .any(|profile| profile.id == id && profile.signed_in && !profile.archived)
    {
        return Err("Account unavailable".into());
    }
    let profile_home = core::profile_home(root, id);
    let identity = local::login_fingerprint(&profile_home).ok_or("Sign-in data unavailable")?;
    let working = tempfile::tempdir()?;
    let mut command = tokio::process::Command::from(codex::command(&profile_home));
    command
        .current_dir(working.path())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .args([
            "--ask-for-approval",
            "never",
            "--sandbox",
            "read-only",
            "exec",
            "--ephemeral",
            "--skip-git-repo-check",
            "-m",
            "gpt-6-luna",
            "-c",
            "model_reasoning_effort=\"low\"",
            "say .",
        ])
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let status = tokio::time::timeout(Duration::from_secs(90), command.status())
        .await
        .map_err(|_| "Warm-up timed out after 90 seconds")??;
    if !status.success() {
        return Err(format!("Warm-up exited with code {}", status.code().unwrap_or(-1)).into());
    }
    if local::login_fingerprint(&profile_home).as_deref() != Some(identity.as_str()) {
        return Err("The account changed during warm-up".into());
    }
    drop(lock);
    gateway::read_profile_quota(root, id)
        .await
        .map_err(|error| format!("Warm-up succeeded but the quota refresh failed: {error}").into())
}

pub(crate) fn add_profile(
    root: &Path,
    device: bool,
    from_panel: bool,
) -> Result<serde_json::Value> {
    daemon::ensure(root)?;
    let id = Uuid::new_v4();
    let home = core::profile_home(root, id);
    core::private_dir(&home)?;
    let mut command = codex::command(&home);
    command.arg("login");
    if device {
        command.arg("--device-auth");
    }
    let status = if from_panel {
        use std::{
            process::Stdio,
            thread,
            time::{Duration, Instant},
        };
        command
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000);
        }
        let mut child = command.spawn()?;
        let deadline = Instant::now() + Duration::from_secs(300);
        loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                if !home.join("auth.json").exists() {
                    let _ = fs::remove_dir_all(&home);
                }
                return Err("Sign-in timed out".into());
            }
            thread::sleep(Duration::from_millis(250));
        }
    } else {
        println!("Signing in for profile {id}");
        command.status()?
    };
    if !status.success() {
        if !home.join("auth.json").exists() {
            let _ = fs::remove_dir_all(&home);
        }
        return Err("Sign-in was canceled or failed".into());
    }
    let profile = local::inspect(&home, id, root)?;
    if !profile.signed_in {
        return Err(profile
            .error
            .unwrap_or_else(|| "Sign-in was not confirmed".into())
            .into());
    }
    match daemon::send(root, Req::Register(profile)) {
        Err(error) if error.to_string() == daemon::DUPLICATE_ACCOUNT => {
            fs::remove_dir_all(&home).map_err(|cleanup| {
                format!(
                    "{}. Could not remove temporary sign-in data: {cleanup}",
                    daemon::DUPLICATE_ACCOUNT
                )
            })?;
            Err(error)
        }
        result => result,
    }
}

fn print_result(value: serde_json::Value) -> Result<()> {
    if let Some(string) = value.as_str() {
        println!("{string}");
    } else {
        println!("{}", serde_json::to_string_pretty(&value)?);
    }
    Ok(())
}
