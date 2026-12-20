use std::{
    env, fs,
    io::{self, ErrorKind, Write},
    path::{Path, PathBuf},
};

pub fn default_dir() -> io::Result<PathBuf> {
    #[cfg(windows)]
    let dir = env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|root| root.is_absolute())
        .or_else(|| env::home_dir().map(|home| home.join("AppData").join("Local")))
        .map(|root| root.join("Programs").join("codexer"));
    #[cfg(not(windows))]
    let dir = env::home_dir().map(|home| home.join(".local/bin"));
    dir.filter(|path| path.is_absolute())
        .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "Cannot find your home directory"))
}

pub fn installed_path(dir: &Path) -> PathBuf {
    dir.join(format!("codexer{}", env::consts::EXE_SUFFIX))
}

fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // Include directory junctions and other reparse points.
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    meta.is_symlink()
}

/// Publish from a temporary file on the same filesystem. Never open an
/// existing executable for writing, even if it is a link to another file.
pub fn install(dir: &Path, payload: &[u8], replace: bool) -> io::Result<PathBuf> {
    if !dir.is_absolute() || payload.is_empty() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Expected an absolute install directory and a nonempty executable",
        ));
    }
    fs::create_dir_all(dir)?;
    let parent = dir.symlink_metadata()?;
    if !parent.is_dir() || is_link(&parent) {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "Choose a directory that is not a link or junction",
        ));
    }
    let path = installed_path(dir);
    let mut staged = tempfile::NamedTempFile::new_in(dir)?;
    staged.write_all(payload)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        staged
            .as_file()
            .set_permissions(fs::Permissions::from_mode(0o755))?;
    }
    staged.as_file().sync_all()?;
    match path.symlink_metadata() {
        Ok(meta) if is_link(&meta) || !meta.is_file() => {
            return Err(io::Error::new(
                ErrorKind::InvalidInput,
                "Refusing to replace a link or a non-regular file",
            ));
        }
        Ok(_) if replace => staged.persist(&path),
        Ok(_) => {
            return Err(io::Error::new(
                ErrorKind::AlreadyExists,
                "codexer already exists",
            ));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => staged.persist_noclobber(&path),
        Err(e) => return Err(e),
    }
    .map_err(|e| e.error)?;
    Ok(path)
}

pub fn on_path(dir: &Path) -> bool {
    let Some(path) = env::var_os("PATH") else {
        return false;
    };
    let resolved = dir.canonicalize().ok();
    env::split_paths(&path)
        .filter(|entry| !entry.as_os_str().is_empty())
        .any(|entry| {
            entry == dir
                || resolved
                    .as_ref()
                    .is_some_and(|target| entry.canonicalize().is_ok_and(|p| p == *target))
        })
}

pub fn path_hint(dir: &Path) -> String {
    let Some(path) = dir
        .to_str()
        .filter(|s| !s.is_empty() && !s.contains(char::is_control))
    else {
        return "Add the installation directory to PATH manually.".into();
    };
    #[cfg(windows)]
    {
        // PowerShell treats typographic quotes as delimiters too.
        if path.contains([';', '"', '‘', '’', '‚', '‛', '“', '”', '„', '‟']) {
            return "Choose a directory without semicolons or special quotes for PATH.".into();
        }
        format!("$env:Path = '{};' + $env:Path", path.replace('\'', "''"))
    }
    #[cfg(not(windows))]
    {
        if path.contains(':') {
            return "Choose a directory without colons for PATH.".into();
        }
        format!(
            "export PATH='{}'\"${{PATH:+:$PATH}}\"",
            path.replace('\'', "'\\''")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn install_and_replace_only_with_consent() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let dir = temp.path().join("new directory").join("bin");
        let path = install(&dir, b"old", false)?;
        assert_eq!(path, installed_path(&dir));
        assert_eq!(
            install(&dir, b"new", false).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        assert!(install(&dir, b"", true).is_err());
        assert_eq!(fs::read(&path)?, b"old");
        let previous = temp.path().join("backup");
        fs::hard_link(&path, &previous)?;
        install(&dir, b"new", true)?;
        assert_eq!(fs::read(&path)?, b"new");
        assert_eq!(fs::read(previous)?, b"old");
        assert_eq!(fs::read_dir(&dir)?.count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(path.metadata()?.permissions().mode() & 0o777, 0o755);
        }
        Ok(())
    }

    #[test]
    fn refuses_non_files() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        fs::create_dir(installed_path(temp.path()))?;
        assert!(install(temp.path(), b"payload", true).is_err());
        assert_eq!(fs::read_dir(temp.path())?.count(), 1);
        assert!(install(Path::new("relative"), b"payload", false).is_err());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn refuses_dangling_links_and_linked_directories() -> io::Result<()> {
        use std::os::unix::fs::symlink;
        let temp = tempfile::tempdir()?;
        let path = installed_path(temp.path());
        let target = temp.path().join("missing");
        symlink(&target, &path)?;
        assert!(install(temp.path(), b"payload", true).is_err());
        assert_eq!(fs::read_link(path)?, target);
        assert!(!target.exists());
        let alias = temp.path().join("link");
        symlink(temp.path(), &alias)?;
        assert!(install(&alias, b"payload", true).is_err());
        Ok(())
    }

    #[test]
    fn path_hint_quotes_shell_input() {
        let hint = path_hint(Path::new("O'Neil $(echo danger)"));
        #[cfg(windows)]
        assert_eq!(hint, "$env:Path = 'O''Neil $(echo danger);' + $env:Path");
        #[cfg(not(windows))]
        assert_eq!(
            hint,
            r#"export PATH='O'\''Neil $(echo danger)'"${PATH:+:$PATH}""#
        );
        assert!(!path_hint(Path::new("x\nbad")).contains("bad"));
    }
}
