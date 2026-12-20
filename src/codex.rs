use std::{env, path::Path, process::Command};

pub async fn app_server_call(
    home: &Path,
    method: &str,
    params: serde_json::Value,
    timeout: std::time::Duration,
) -> crate::core::Result<serde_json::Value> {
    use std::process::Stdio;
    use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};

    const MAX_LINE: u64 = 256 * 1024;
    let mut command = tokio::process::Command::from(command(home));
    command
        .args(["app-server", "--listen", "stdio://"])
        .current_dir(home)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    #[cfg(windows)]
    command.creation_flags(0x0800_0000);
    let mut child = command.spawn()?;
    let mut input = child.stdin.take().ok_or("Codex channel closed")?;
    let mut output = tokio::io::BufReader::new(child.stdout.take().ok_or("Codex channel closed")?);
    let result = tokio::time::timeout(timeout, async {
        let init = serde_json::json!({"id":1,"method":"initialize","params":{
            "clientInfo":{"name":"codexer","version":env!("CARGO_PKG_VERSION")},
            "capabilities":{"experimentalApi":true}
        }});
        input.write_all(format!("{init}\n").as_bytes()).await?;
        let mut line = Vec::new();
        for id in [1, 2] {
            loop {
                line.clear();
                (&mut output)
                    .take(MAX_LINE + 1)
                    .read_until(b'\n', &mut line)
                    .await?;
                if line.len() as u64 > MAX_LINE || !line.ends_with(b"\n") {
                    return Err("Invalid response from Codex".into());
                }
                let mut value: serde_json::Value = serde_json::from_slice(&line)?;
                if value["id"] != id {
                    continue;
                }
                if value.get("error").is_some() {
                    return Err(format!("Codex request {method} failed").into());
                }
                if id == 2 {
                    return value
                        .get_mut("result")
                        .map(serde_json::Value::take)
                        .ok_or_else(|| "Codex returned no result".into());
                }
                break;
            }
            input.write_all(b"{\"method\":\"initialized\"}\n").await?;
            let request = serde_json::json!({"id": 2, "method": method, "params": params});
            input.write_all(format!("{request}\n").as_bytes()).await?;
        }
        Err("Codex returned no result".into())
    })
    .await;
    drop(input);
    let _ = child.kill().await;
    result.map_err(|_| "Codex did not respond in time")?
}

pub fn command(home: &Path) -> Command {
    let exe = env::var_os("CODEXER_CODEX")
        .filter(|exe| !exe.is_empty())
        .unwrap_or_else(|| {
            #[cfg(windows)]
            if let Some(path) = env::var_os("PATH") {
                for entry in env::split_paths(&path).filter(|entry| entry.is_absolute()) {
                    for file in ["codex.exe", "codex.cmd"] {
                        let candidate = entry.join(file);
                        if candidate.is_file() {
                            return candidate.into_os_string();
                        }
                    }
                }
            }
            // The AppX APIs are absent on Windows 7. Use PATH or CODEXER_CODEX there.
            #[cfg(all(windows, not(target_vendor = "win7")))]
            if let Some(exe) = packaged_codex() {
                return exe.into_os_string();
            }
            "codex".into()
        });
    let mut command = Command::new(exe);
    command.env("CODEX_HOME", home);
    for var in [
        "OPENAI_API_KEY",
        "CODEX_API_KEY",
        "CODEX_ACCESS_TOKEN",
        "CODEX_SQLITE_HOME",
        "OPENAI_BASE_URL",
    ] {
        command.env_remove(var);
    }
    command
}

#[cfg(all(windows, not(target_vendor = "win7")))]
fn packaged_codex() -> Option<std::path::PathBuf> {
    use std::{ffi::OsString, os::windows::ffi::OsStringExt, path::PathBuf, ptr};
    use windows_sys::Win32::{
        Foundation::{ERROR_INSUFFICIENT_BUFFER, ERROR_SUCCESS},
        Storage::Packaging::Appx::{
            FindPackagesByPackageFamily, GetPackagePathByFullName, PACKAGE_FILTER_HEAD,
        },
    };

    let family: Vec<u16> = "OpenAI.Codex_2p2nqsd0c76g0"
        .encode_utf16()
        .chain([0])
        .collect();
    let mut count = 0;
    let mut length = 0;
    // Both calls use the NUL-terminated family name. Windows returns the sizes
    // first, then fills buffers that remain alive while the names are in use.
    unsafe {
        if FindPackagesByPackageFamily(
            family.as_ptr(),
            PACKAGE_FILTER_HEAD,
            &mut count,
            ptr::null_mut(),
            &mut length,
            ptr::null_mut(),
            ptr::null_mut(),
        ) != ERROR_INSUFFICIENT_BUFFER
            || count == 0
            || length == 0
        {
            return None;
        }
        let mut names = vec![ptr::null_mut(); count as usize];
        let mut buffer = vec![0u16; length as usize];
        if FindPackagesByPackageFamily(
            family.as_ptr(),
            PACKAGE_FILTER_HEAD,
            &mut count,
            names.as_mut_ptr(),
            &mut length,
            buffer.as_mut_ptr(),
            ptr::null_mut(),
        ) != ERROR_SUCCESS
        {
            return None;
        }
        for name in names
            .into_iter()
            .take(count as usize)
            .filter(|name| !name.is_null())
        {
            let mut size = 0;
            if GetPackagePathByFullName(name, &mut size, ptr::null_mut())
                != ERROR_INSUFFICIENT_BUFFER
                || size == 0
            {
                continue;
            }
            let mut folder = vec![0u16; size as usize];
            if GetPackagePathByFullName(name, &mut size, folder.as_mut_ptr()) == ERROR_SUCCESS {
                let end = folder
                    .iter()
                    .position(|&code| code == 0)
                    .unwrap_or(folder.len());
                let exe = PathBuf::from(OsString::from_wide(&folder[..end]))
                    .join("app")
                    .join("resources")
                    .join("codex.exe");
                if exe.is_file() {
                    return Some(exe);
                }
            }
        }
    }
    None
}
