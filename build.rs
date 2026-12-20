fn main() {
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
