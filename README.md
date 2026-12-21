<div align="center">
  <img src="assets/readme-hero.svg" alt="codexer, your Codex CLI accounts in one terminal" width="100%">
  <br><br>
  <strong>See your quotas and switch Codex accounts from the terminal.</strong>
  <p>codexer shows how much usage each account has left and when its limits reset.<br>Choose the account for your next turn without leaving your current conversation.</p>
  <p><a href="#quick-start"><strong>Quick start</strong></a> &nbsp;&nbsp; <a href="#account-panel">Account panel</a> &nbsp;&nbsp; <a href="#keyboard-shortcuts">Keyboard shortcuts</a> &nbsp;&nbsp; <a href="ci/README.md">Build guide</a></p>
  <p><a href="https://github.com/dlldotusha/codexer/releases"><img src="https://img.shields.io/badge/GitHub-Releases-3941FF?style=flat-square" alt="GitHub Releases"></a> <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-2024-7A9DFF?style=flat-square" alt="Rust 2024"></a> <a href="LICENSE"><img src="https://img.shields.io/badge/License-AGPLv3-B1A7FF?style=flat-square" alt="AGPLv3"></a></p>
</div>

## Quick start

You need a compatible installation of Codex CLI and access to a ChatGPT account.

1. Choose a **codexer-setup** file for your system and processor from [Releases](https://github.com/dlldotusha/codexer/releases). The installer contains codexer. On macOS, Linux and BSD, make the file executable with `chmod +x` before running it. If you add the installation directory to your PATH, open a new terminal.
2. Run `codexer login` or `codexer auth` to sign in. Repeat for each account you want to manage. For device authorization, use `codexer login --device-auth`.
3. Run `codexer` to open the panel. In another terminal, run `codexer run` to start Codex CLI through the local backend.

You can also install from source with Rust 1.95 or later.

```sh
cargo install --locked --git https://github.com/dlldotusha/codexer --bin codexer
```

If codexer cannot find Codex CLI, set `CODEXER_CODEX` to the full path of the Codex executable before starting the background monitor.

## Account panel

<div align="center">
  <img src="assets/panel-demo.png" width="900" alt="codexer account panel with remaining five-hour and weekly quotas, reset times and account status">
  <p><sub>Run <code>codexer --demo</code> to explore the panel with fictional accounts.</sub></p>
</div>

The panel shows the remaining five-hour and weekly quotas, the time until each reset and the age of the latest usage snapshot. A gray `100%` after a reset is an estimate until fresh data arrives. Closing the panel leaves the monitor running.

## Keyboard shortcuts

| Key | Action |
| --- | --- |
| ↑ / ↓ | Select a row |
| ← / → | Change pages |
| F2 | Sign in to another account |
| F3 / Delete | Confirm removal of the selected account and its local files |
| F4 / Enter | Use the selected account for upcoming turns |
| F5 | Refresh the selected account's quota |
| Shift+F5 / F6 | Refresh all accounts |
| F7 / Shift+F7 | Warm up the selected account or all accounts |
| F8 | Inspect token usage and quota history |
| Esc | Cancel a pending deletion or close the panel |

Warm-up sends a short request and consumes quota. Check the reset time to confirm when the next window begins.

## Usage history

Press **F8** on an account. Press **5** for five hours in ten-minute intervals or **7** for seven days in six-hour intervals. Use **← / →** to inspect a time slot, **↑ / ↓** to switch accounts and **Esc** to return. The highest token bar is gold. The percentage tracks show the last observed quota **used** in each interval. A dot means there was no reading. Quota readings and token counts are separate measurements.

The account view records response usage reported through the local backend from this version onward. Cached tokens are part of input, and reasoning tokens are part of output. Other clients can affect the quota without contributing tokens to this view. The monitor stores counts, quota samples, timestamps and a login fingerprint under `CODEXER_HOME/usage`. It rotates daily files on new observations and deletes the account history on removal.

Press **Tab** to inspect existing Codex CLI session logs in the current `CODEX_HOME` across all accounts. This view includes subagent activity and can show earlier usage. It reads local token events without sending a request. Missing logs and incomplete records can make totals partial. Press **R** to reload.

Press **C** to exclude or include cached input in the token bars. This changes the chart scale and totals. The quota tracks still use service measurements.

## How account selection works

`codexer run` routes requests through a local backend. Running `codex` directly keeps your usual configuration. Only accounts you have added to codexer participate in selection.

The backend prefers the earliest weekly reset and falls back to the five-hour reset when needed. A manual selection takes priority. A turn stays with its account unless the service explicitly reports an exhausted quota. In that case the backend may retry on another account. A retry can replace partial text before a tool call is delivered. A connection failure with an unknown outcome does not trigger an automatic retry.

Resume a conversation with `codexer run resume <UUID>` or `codexer run exec resume <UUID> "<message>"`. The session must be available in the active `CODEX_HOME`. Use `codexer run --observe-status [args]` to pass interactive options and follow `/status`. The HTTP backend rejects WebSocket upgrades with status 426. Fallback to HTTP depends on the Codex CLI version.

## Profiles and local data

```sh
codexer profile list
codexer profile refresh
codexer profile archive <UUID>
codexer profile restore <UUID>
```

Each login uses a separate directory. Archiving hides a profile but preserves its files and UUID. Duplicate accounts are rejected, including archived ones.

| System | Default state directory |
| --- | --- |
| Windows | `%LOCALAPPDATA%\codexer` |
| macOS | `~/Library/Application Support/codexer` |
| Linux and BSD | `$XDG_STATE_HOME/codexer` or `~/.local/state/codexer` |

Set `CODEXER_HOME` to override this location. The directory contains credentials and quota snapshots. Keep it private. Windows uses inherited directory permissions.

## Building and testing

```sh
cargo build --locked --release
cargo test --locked
python ci/check.py target/release/codexer
```

On Windows, append `.exe` to the binary path. Integration tests use temporary directories and synthetic credentials. See the [build guide](ci/README.md) for installers, target architectures and packages, and the [specification](SPEC.md) for implementation details.

To start the monitor at sign-in on Windows, configure Task Scheduler to run the full executable path with `daemon run`. Use `codexer daemon stop` to stop it.

---

<div align="center">
  <img src="assets/codexer-logo.svg" width="72" alt="codexer">
  <p>Copyright © 2026 B2B AI SaaS LLC</p>
  <p><a href="LICENSE">GNU AGPLv3</a>, <a href="#quick-start">Back to quick start</a></p>
</div>
