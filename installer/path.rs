//! Persistent PATH opt-in. The caller must ask before invoking enable.
use std::{io, path::Path};

pub fn enable(dir: &Path) -> io::Result<String> {
    let path = dir
        .to_str()
        .filter(|s| dir.is_absolute() && !s.contains(char::is_control))
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "Invalid PATH directory"))?;
    #[cfg(windows)]
    return windows(path);
    #[cfg(unix)]
    return unix::setup(path);
}

#[cfg(windows)]
fn windows(path: &str) -> io::Result<String> {
    use std::{env, process::Command};
    if path.contains([';', '%', '"']) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Cannot safely add this folder to PATH",
        ));
    }
    let system = env::var_os("SystemRoot")
        .map(std::path::PathBuf::from)
        .filter(|root| root.is_absolute())
        .ok_or_else(|| {
            io::Error::new(io::ErrorKind::NotFound, "Missing Windows system directory")
        })?;
    let ps = system.join(r"System32\WindowsPowerShell\v1.0\powershell.exe");
    // Never pass directory text as PowerShell code. Reading the raw user value
    // preserves %variable% references and avoids copying in the machine PATH.
    let output = Command::new(ps)
        .env("CODEXER_INSTALL_DIRECTORY", path)
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            UPDATE_PATH,
        ])
        .output()?;
    if !output.status.success() {
        return Err(io::Error::other(
            "Could not update your user PATH. Add the directory manually.",
        ));
    }
    Ok("Restart your terminal. If needed, sign out and back in.".into())
}

#[cfg(windows)]
const UPDATE_PATH: &str = r#"
$ErrorActionPreference = 'Stop'
$dir = $env:CODEXER_INSTALL_DIRECTORY
$key = [Microsoft.Win32.Registry]::CurrentUser.CreateSubKey('Environment')
try {
    $old = $key.GetValue('Path', $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
    $kind = [Microsoft.Win32.RegistryValueKind]::ExpandString
    if ($null -ne $old) {
        $kind = $key.GetValueKind('Path')
        if ($kind -ne 'ExpandString' -and $kind -ne 'String') { throw 'Unexpected PATH type' }
        foreach ($part in $old.Split(';')) {
            $entry = $part.Trim('"').TrimEnd('\')
            if ($kind -eq 'ExpandString') { $entry = [Environment]::ExpandEnvironmentVariables($entry) }
            if ($entry -eq $dir.TrimEnd('\')) { return }
        }
        if ($old.Length -gt 0) { $dir += ';' + $old }
    }
    if ($dir.Length -ge 32767) { throw 'PATH is too long' }
    $key.SetValue('Path', $dir, $kind)
} finally { $key.Close() }
try {
    Add-Type -Namespace Codexer -Name Settings -MemberDefinition '
    [System.Runtime.InteropServices.DllImport("user32.dll", CharSet=System.Runtime.InteropServices.CharSet.Unicode)]
    public static extern IntPtr SendMessageTimeout(IntPtr hwnd, uint msg, UIntPtr param, string value,
        uint flags, uint timeout, out UIntPtr result);'
    $result = [UIntPtr]::Zero
    [void][Codexer.Settings]::SendMessageTimeout([IntPtr]65535,26,[UIntPtr]::Zero,'Environment',2,1000,[ref]$result)
} catch { }
"#;

#[cfg(any(unix, test))]
mod unix {
    use std::{
        fs,
        io::{self, Read, Write},
        path::Path,
    };

    #[cfg(unix)]
    pub(super) fn setup(path: &str) -> io::Result<String> {
        use std::{env, path::PathBuf};
        let home = env::home_dir()
            .filter(|home| home.is_absolute())
            .ok_or_else(|| io::Error::other("Missing home directory"))?;
        let shell = env::var_os("SHELL").map(PathBuf::from).unwrap_or_default();
        let config = |var: &str, fallback: PathBuf| {
            env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or(fallback)
        };
        let name = shell.file_name().and_then(|s| s.to_str()).unwrap_or("sh");
        let line = snippet(path, name == "fish")?;
        match name {
            "fish" => {
                let fish = config("XDG_CONFIG_HOME", home.join(".config")).join("fish");
                fs::create_dir_all(&fish)?;
                append(&fish.join("config.fish"), &line)?;
            }
            "zsh" => append(&config("ZDOTDIR", home).join(".zshrc"), &line)?,
            "bash" => {
                // Login bash reads only the first matching profile. Creating
                // .bash_profile unconditionally would shadow the user's .profile.
                let mut profile = home.join(".profile");
                for rc in [".bash_profile", ".bash_login"] {
                    if home.join(rc).try_exists()? {
                        profile = home.join(rc);
                        break;
                    }
                }
                append(&profile, &line)?;
                append(&home.join(".bashrc"), &line)?;
            }
            "sh" | "dash" | "ash" | "ksh" | "ksh93" | "mksh" | "yash" => {
                append(&home.join(".profile"), &line)?;
            }
            _ => {
                return Err(io::Error::other(
                    "Add this directory to your shell's PATH manually.",
                ));
            }
        };
        Ok("Open a new login shell to use codexer.".into())
    }

    fn snippet(path: &str, fish: bool) -> io::Result<String> {
        if path.contains(':') || path.contains(char::is_control) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Invalid PATH directory",
            ));
        }
        if fish {
            let quoted = path.replace('\\', "\\\\").replace('\'', "\\'");
            Ok(format!(
                "contains -- '{quoted}' $PATH; or set -gx PATH '{quoted}' $PATH"
            ))
        } else {
            let quoted = path.replace('\'', "'\\''");
            Ok(format!(
                r#"case ":${{PATH-}}:" in *:'{quoted}':*) ;; *) export PATH='{quoted}'"${{PATH:+:$PATH}}" ;; esac"#
            ))
        }
    }

    fn append(file: &Path, line: &str) -> io::Result<()> {
        let invalid = || io::Error::other(format!("Cannot safely edit {}", file.display()));
        let mut options = fs::OpenOptions::new();
        options.read(true).append(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut fd = match file.symlink_metadata() {
            Ok(meta) if meta.is_file() => {
                let fd = options.open(file)?;
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    let current = fd.metadata()?;
                    if current.nlink() != 1
                        || meta.dev() != current.dev()
                        || meta.ino() != current.ino()
                    {
                        return Err(invalid());
                    }
                }
                fd
            }
            Ok(_) => return Err(invalid()),
            Err(e) if e.kind() == io::ErrorKind::NotFound => options.create_new(true).open(file)?,
            Err(e) => return Err(e),
        };
        fd.lock()?;
        let mut contents = Vec::new();
        fd.read_to_end(&mut contents)?;
        if !contents
            .split(|&b| b == b'\n')
            .any(|s| s == line.as_bytes())
        {
            fd.write_all(format!("\n# codexer\n{line}\n").as_bytes())?;
            fd.sync_all()?;
        }
        Ok(())
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn preserves_user_config_and_adds_once() -> io::Result<()> {
            let temp = tempfile::tempdir()?;
            let file = temp.path().join(".profile");
            fs::write(&file, b"# existing config")?;
            let line = snippet("/my path/O'Neil/$VAR", false)?;
            append(&file, &line)?;
            append(&file, &line)?;
            assert_eq!(
                fs::read_to_string(&file)?,
                format!("# existing config\n# codexer\n{line}\n")
            );
            assert!(snippet("/tmp/bad:dir", false).is_err());
            assert!(snippet("/tmp/bad\nline", true).is_err());
            assert!(snippet("/my 'path\\", true)?.contains(r"'/my \'path\\'"));
            Ok(())
        }

        #[cfg(unix)]
        #[test]
        fn refuses_symlinked_profile_and_quotes_paths() -> io::Result<()> {
            let temp = tempfile::tempdir()?;
            let rc = temp.path().join("rc");
            let link = temp.path().join("link");
            let dir = "/my path/O'Neil/$(echo unsafe)/$HOME/*";
            append(&rc, &snippet(dir, false)?)?;
            std::os::unix::fs::symlink(&rc, &link)?;
            assert!(append(&link, "changed").is_err());
            let output = std::process::Command::new("/bin/sh")
                .arg("-c")
                .arg(r#". "$1"; . "$1"; printf '%s' "$PATH""#)
                .arg("sh")
                .arg(rc)
                .env("PATH", "/bin")
                .output()?;
            assert_eq!(output.stdout, format!("{dir}:/bin").as_bytes());
            Ok(())
        }
    }
}
