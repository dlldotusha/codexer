use std::{
    env,
    process::{Command, exit},
};
fn main() {
    let status = Command::new(env::var_os("CODEXER_TEST_PYTHON").unwrap())
        .arg(env::var_os("CODEXER_TEST_FAKE").unwrap())
        .args(env::args_os().skip(1))
        .status()
        .unwrap();
    exit(status.code().unwrap_or(1));
}
