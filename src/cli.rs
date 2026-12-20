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
codexer                         терминальная панель
codexer --demo                  демонстрационная панель
codexer --license               условия лицензии
codexer login | auth            добавить аккаунт через Codex CLI
codexer language <auto|en|ru>    язык интерфейса
codexer daemon start|run|stop   фоновый мониторинг
codexer run [аргументы Codex]   запустить Codex через локальный бэкенд
codexer run --observe-status [аргументы]  передать параметры интерактивному Codex и читать /status
codexer profile add [--device-auth]  добавить аккаунт через Codex CLI
codexer profile list             сохранённые входы и UUID
codexer profile refresh [UUID]   перечитать локальные данные
codexer profile warm <UUID>     отправить короткий запрос выбранным входом
codexer profile archive <UUID>   убрать вход из панели, сохранить файлы
codexer profile restore <UUID>   вернуть архивный вход
";

pub fn run(args: &[String]) -> Result<()> {
    let args: Vec<_> = args.iter().map(String::as_str).collect();
    if let Ok(root) = core::state_root() {
        crate::language::load(&root);
    }
    if matches!(args.as_slice(), ["--help" | "-h" | "help"]) {
        print!(
            "{}",
            crate::language::choose(
                HELP,
                "\
codexer                         account panel\n\
codexer --demo                  demo panel\n\
codexer --license               show license terms\n\
codexer login | auth            add an account via Codex CLI\n\
codexer language <auto|en|ru>   set interface language\n\
codexer daemon start|run|stop   background monitor\n\
codexer run [Codex arguments]   launch Codex through the local backend\n\
codexer run --observe-status [arguments]  observe /status in interactive Codex\n\
codexer profile add [--device-auth]  add a ChatGPT login\n\
codexer profile list            list saved logins\n\
codexer profile refresh [UUID]  reread local data\n\
codexer profile warm <UUID>     warm a login\n\
codexer profile archive <UUID>  archive a login\n\
codexer profile restore <UUID>  restore a login\n"
            )
        );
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
    crate::language::load(&root);
    if let ["language", value] = args.as_slice() {
        let selection = match *value {
            "ru" => Some(crate::language::Language::Russian),
            "en" => Some(crate::language::Language::English),
            "auto" => None,
            _ => return Err("language: expected auto, en or ru".into()),
        };
        crate::language::save(&root, selection)?;
        println!(
            "{}",
            crate::language::choose("Язык сохранён", "Language saved")
        );
        return Ok(());
    }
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
                return Err("нужен конкретный локальный порт".into());
            }
            let bearer = std::env::var("CODEXER_LOCAL_BEARER")?;
            if bearer.len() < 32 {
                return Err("локальный ключ должен содержать не менее 32 символов".into());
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
            println!(
                "{}",
                crate::language::choose("Фоновый мониторинг запущен", "Background monitor started")
            );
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
            println!(
                "{}",
                crate::language::choose(
                    "Прогрев выполнен, квота обновлена. Проверьте время сброса.",
                    "Warm-up completed and quota refreshed. Check the reset time."
                )
            );
            return Ok(());
        }
        ["profile", "archive", id] => Req::Archive(Uuid::parse_str(id)?),
        ["profile", "restore", id] => Req::Restore(Uuid::parse_str(id)?),
        ["profile", "refresh"] => Req::Refresh(None),
        ["profile", "refresh", id] => Req::Refresh(Some(Uuid::parse_str(id)?)),
        _ => return Err("неизвестная команда; codexer --help".into()),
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
        return Err("вход недоступен".into());
    }
    let profile_home = core::profile_home(root, id);
    let identity = local::login_fingerprint(&profile_home).ok_or("данные входа недоступны")?;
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
        .map_err(|_| "прогрев не завершился за 90 секунд")??;
    if !status.success() {
        return Err(format!(
            "запрос прогрева завершился с кодом {}",
            status.code().unwrap_or(-1)
        )
        .into());
    }
    if local::login_fingerprint(&profile_home).as_deref() != Some(identity.as_str()) {
        return Err("аккаунт изменился во время прогрева".into());
    }
    drop(lock);
    gateway::read_profile_quota(root, id)
        .await
        .map_err(|error| format!("запрос прогрева выполнен, но квота не обновлена: {error}").into())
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
                return Err("время ожидания входа истекло".into());
            }
            thread::sleep(Duration::from_millis(250));
        }
    } else {
        println!(
            "{} {id}",
            crate::language::choose("Вход для профиля", "Signing in for profile")
        );
        command.status()?
    };
    if !status.success() {
        if !home.join("auth.json").exists() {
            let _ = fs::remove_dir_all(&home);
        }
        return Err("вход был отменён или завершился с ошибкой".into());
    }
    let profile = local::inspect(&home, id, root)?;
    if !profile.signed_in {
        return Err(profile
            .error
            .unwrap_or_else(|| "вход не подтверждён".into())
            .into());
    }
    match daemon::send(root, Req::Register(profile)) {
        Err(error) if error.to_string() == daemon::DUPLICATE_ACCOUNT => {
            fs::remove_dir_all(&home).map_err(|cleanup| {
                format!(
                    "{}; не удалось удалить временный вход: {cleanup}",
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
