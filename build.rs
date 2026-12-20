use std::{env, fs, path::PathBuf, process::Command};

fn build_id() -> String {
    println!("cargo:rerun-if-env-changed=CODEXER_BUILD_ID");
    if let Ok(id) = env::var("CODEXER_BUILD_ID") {
        let hash = id.strip_prefix("v0#").expect("Expected v0#<commit>");
        assert!(hash.len() == 7 && hash.bytes().all(|c| c.is_ascii_hexdigit()));
        return id;
    }
    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    // Archives include the source revision. Ignore unrelated parent repositories.
    let rev = if root.join(".git").exists() {
        let git = |args: &[&str]| {
            let result = Command::new("git").args(args).output().ok()?;
            result
                .status
                .success()
                .then(|| String::from_utf8_lossy(&result.stdout).trim().to_owned())
        };
        for name in ["HEAD", "packed-refs"] {
            if let Some(path) = git(&["rev-parse", "--git-path", name]) {
                if root.join(&path).exists() {
                    println!("cargo:rerun-if-changed={path}");
                }
            }
        }
        if let Some(reference) = git(&["symbolic-ref", "-q", "HEAD"]) {
            if let Some(path) = git(&["rev-parse", "--git-path", &reference]) {
                println!("cargo:rerun-if-changed={path}");
            }
        }
        git(&["rev-parse", "HEAD"])
    } else {
        println!("cargo:rerun-if-changed=REVISION");
        fs::read_to_string("REVISION").ok()
    };
    if let Some(value) = rev {
        let sha = value.trim();
        if sha.len() >= 7 && sha.bytes().all(|c| c.is_ascii_hexdigit()) {
            return format!("v0#{}", &sha[..7]);
        }
    }
    // A plain source copy with no Git metadata has no trustworthy commit hash.
    "v0".to_owned()
}

fn main() {
    println!("cargo:rustc-env=CODEXER_BUILD_ID={}", build_id());
    // The Windows 32-bit installer heuristic elevates files named *setup*
    // without an execution level. Installation only writes to the user profile.
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc")
        && std::env::var_os("CARGO_FEATURE_INSTALLER").is_some()
    {
        println!("cargo:rustc-link-arg-bin=codexer-setup=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg-bin=codexer-setup=/MANIFESTUAC:level='asInvoker' uiAccess='false'"
        );
    }
}
