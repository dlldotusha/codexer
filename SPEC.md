# codexer

[dlldotusha/codexer](https://github.com/dlldotusha/codexer) is a local terminal panel for managing Codex CLI accounts. The product, command and package name are all lowercase, `codexer`.

You enter prompts and continue conversations in Codex CLI. The panel shows saved accounts, remaining quotas and account status. You can close the panel and reopen it while the background process keeps monitoring local files.

## Running codexer

- Run `codexer` to open the panel. Run `codexer run` to start the installed Codex CLI through the local backend. Running `codex` directly keeps the usual Codex CLI configuration.
- The panel and backend use only accounts you add explicitly. Add one with `codexer login`, `codexer auth`, `codexer profile add` or **F2**. All three commands accept `--device-auth`.
- At startup and when local files change, the monitor reads account metadata and quota snapshots. Passive monitoring never launches Codex. The backend can invoke Codex to refresh a login while handling a request. If file notifications are unavailable, the monitor checks the affected profiles about once a minute.

## Accounts and data

- Each saved login receives a local UUID. Refreshing its token keeps the same UUID. The panel tracks selection by UUID through updates and changes in sort order. Codex manages conversation history.
- codexer checks the account owner's identity to prevent duplicate logins, including duplicates of archived accounts. Archiving hides a profile and preserves its files. Deleting a profile removes its local files after confirmation.
- The panel uses the OpenAI display name. It has no custom aliases. The details area shows the selected account's name and email address. A dash (`—`) indicates missing data.
- Each quota window has a remaining percentage and a reset time. `0%` means the quota is exhausted. After a reset, a gray `100%` is an estimate until the next snapshot arrives.
- The current statuses are `limited`, `active` and `ready`. An unavailable status appears as `—`. A separate `banned` status remains a proposal.

## Terminal panel

Each saved account occupies one row. The two **Reset** columns show the time left in the five-hour and seven-day windows. **Updated** shows the age of the last quota snapshot in seconds. The open panel updates the counters locally.

```text
  Name        5 h  Reset  7 d  Reset  Status  Updated
> Alex Smith  33%  1h32m  89%  6d4h   ready       37s
```

- Spaces align the columns. Narrow windows shorten long names and headings. Moving the cursor updates the details area immediately, including the full name, email and both reset dates and times.
- The live list sorts by the next weekly reset. The five-hour reset breaks ties and supplies the sort key when the weekly reset is unknown. Rows with neither reset come last. Status does not affect the order.
- On opening, the cursor points to the active account if available, otherwise to the first row. The `>` marker tracks the cursor. Moving it leaves the active account unchanged until you confirm a selection.
- Background colors span the entire row. Active rows use bold gold, ready rows use green at normal intensity and limited rows use dim red. Percentages change color with the amount remaining. Names, timers, headings and hints use neutral grays.
- A single list expands into pages when it exceeds the terminal height. The panel then shows the current page, total pages and account count. Blank rows on the last page keep the details and footer in place. Resizing preserves the selected account.
- Blank lines separate the shortcut hints and the footer. The footer reads `dlldotusha/codexer by B2B AI SaaS LLC, AGPLv3.` in regular, muted gray text.

### Keyboard controls

| Key | Action |
| --- | --- |
| Up / Down | Move across rows, including page boundaries |
| Left / Right | Move to the previous or next page |
| F2 | Sign in to another account |
| F3 / Delete | Ask before deleting the selected account and its local files |
| F4 / Enter | Activate the selected account |
| F5 | Refresh the selected account's quota |
| Shift+F5 / F6 | Refresh quotas for all signed-in accounts in the panel |
| F7 | Send a short warm-up request and refresh the quota. This consumes quota. |
| Shift+F7 | Warm up all signed-in accounts in the panel |
| Shift+F3 / Shift+Delete | Ask before deleting all accounts in the panel |
| Esc | Cancel a pending deletion or close the panel |
| Ctrl+C | Close the panel |

Search by name or email using `/`, plan details, remaining resets, reasons for a limit and stale-data indicators are proposals for future versions.

## Architecture and resource use

The core, daemon and terminal interface are separate Rust modules compiled into one executable. The daemon owns the state and sends snapshots to the panel over a loopback connection. A random access token lives in the current user's state directory. The interface uses Ratatui and Crossterm.

Between updates, the daemon waits for a message or the next scheduled check. It processes profile inspections sequentially. On upgrade, it archives legacy jobs separately from the monitoring state.

Starting the daemon at sign-in is optional. On Windows, configure Task Scheduler to run the executable with the arguments `daemon run`. Use `codexer daemon stop` to stop the background process.

## Codex CLI integration

codexer reads the name and email from the local `auth.json`. For direct Codex sessions, it reads quota data from `token_count` events in saved JSONL files. For requests routed through the backend, it associates response headers and stream events with the account that served the request. It excludes proxied thread IDs from local quota calculations and checks snapshots against the current owner and workspace.

The backend honors a manual account selection while that account remains eligible. If the server explicitly reports an exhausted quota, the backend may retry with another account. This can happen after partial text output but before a tool call is forwarded. The backend does not automatically replay a request after a network failure with an unknown outcome.

Only a subset of Codex routes is supported. The backend rejects WebSocket upgrades with HTTP 426. Codex CLI 0.179.0 fell back to HTTP in testing. Other versions may behave differently.

## Build and release

Build from the project root and run either the live panel or the demo. These examples use PowerShell on Windows.

```powershell
cargo build --locked --release
& '.\target\release\codexer.exe'
& '.\target\release\codexer.exe' --demo
```

The full release workflow covers 25 targets across Windows, macOS, Linux, FreeBSD and OpenBSD. See [the build guide](ci/README.md) for architectures, installer builds and package formats. A working installation requires a compatible Codex CLI. Run `codexer --license` to view the [GNU AGPLv3 license](LICENSE).

## Verification

- The demo uses 36 fictional profiles with `example.com` addresses. The live panel subscribes to daemon snapshots.
- The end-to-end test uses isolated Codex directories. It covers sign-in, file notifications, snapshot timestamps, account ownership changes, resumed history files, independent UUIDs, archiving and restoration. Unexpected background invocations of Codex fail the test.
- The end-to-end test has passed on Windows and on x86-64 Linux under WSL. A Windows pseudoterminal test checked the age counter and updates after a new snapshot was written. A separate local check read an existing account's name, email and both saved quota windows without launching Codex in the background.
