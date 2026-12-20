//! Offline installer. Build after codexer with CODEXER_PAYLOAD set to its absolute path.
mod backend;
mod path;

use ratatui::{
    DefaultTerminal,
    crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style, Stylize},
    text::Line,
    widgets::{Block, BorderType, Padding, Paragraph, Wrap},
};
use std::{
    env,
    io::{self, IsTerminal},
    path::PathBuf,
    process::ExitCode,
};

#[cfg(not(test))]
const PAYLOAD: &[u8] = include_bytes!(env!("CODEXER_PAYLOAD"));
#[cfg(test)]
const PAYLOAD: &[u8] = b"fixture";
const ACCENT: Color = Color::Rgb(170, 186, 255);
const SOFT: Color = Color::Rgb(156, 162, 181);
const GOOD: Color = Color::Rgb(115, 224, 185);
const HELP: &str = "\
codexer-setup                        Open the interactive installer
codexer-setup --dir DIRECTORY        Choose a destination before opening setup
codexer-setup --install-dir DIR      Install without prompts into a new location
                                     (absolute path, no PATH changes or overwrites)
codexer-setup --version              Show the build
codexer-setup --license              Print the license";

fn version() -> &'static str {
    option_env!("CODEXER_BUILD_ID").unwrap_or(env!("CARGO_PKG_VERSION"))
}

fn interactive(terminal: &mut DefaultTerminal, dir: PathBuf) -> io::Result<()> {
    let dest = backend::installed_path(&dir);
    let known = backend::on_path(&dir);
    let mut add_path = !known;
    let mut replace = false;
    let mut status: Option<(bool, String)> = None;
    loop {
        let exists = dest.try_exists()?;
        terminal.draw(|frame| {
            let area = frame.area();
            let width = area.width.min(76);
            let height = area.height.min(17);
            let card = Rect::new(
                (area.width - width) / 2,
                (area.height - height) / 2,
                width,
                height,
            );
            if width < 38 || height < 14 {
                frame.render_widget(
                    Paragraph::new("Enlarge terminal to 38 x 14 or press Esc")
                        .wrap(Wrap { trim: false }),
                    area,
                );
                return;
            }
            let mut rows = vec![
                Line::from(vec![
                    "codexer".bold().fg(ACCENT),
                    "   ".into(),
                    version().fg(SOFT),
                ]),
                Line::raw(""),
                Line::from("Install location".fg(SOFT)),
                Line::from(dest.to_string_lossy().to_string()),
                Line::raw(""),
            ];
            if let Some((ok, message)) = &status {
                rows.push(Line::from(if *ok {
                    "Installed".bold().fg(GOOD)
                } else {
                    "Installation failed".bold().red()
                }));
                rows.push(Line::from(message.as_str()));
                if *ok {
                    rows.push(Line::raw(""));
                    rows.push(Line::from(
                        "Add an account with codexer login or codexer auth".fg(ACCENT),
                    ));
                }
            } else if replace {
                rows.push(Line::from(
                    "Replace the existing executable?".bold().yellow(),
                ));
                rows.push(Line::raw("Saved profiles and settings will be kept."));
            } else {
                rows.push(Line::from(if known {
                    "Already on PATH".fg(GOOD)
                } else if add_path {
                    "[x] Add this folder to your user PATH".fg(ACCENT)
                } else {
                    "[ ] Add this folder to your user PATH".fg(SOFT)
                }));
                rows.push(Line::raw(""));
                rows.push(Line::from("Codex CLI is installed separately.".fg(SOFT)));
                rows.push(Line::from("License AGPLv3, --license".fg(SOFT)));
            }
            let footer = if status.is_some() {
                " Enter  Close "
            } else if replace {
                " Y  Replace   Esc  Back "
            } else if known {
                " Enter  Install   Esc  Cancel "
            } else {
                " Enter  Install   Space  PATH   Esc  Cancel "
            };
            let block = Block::bordered()
                .title(" Setup ".fg(ACCENT).bold())
                .title_bottom(
                    Line::from(footer)
                        .alignment(Alignment::Center)
                        .style(Style::default().fg(ACCENT).add_modifier(Modifier::BOLD)),
                )
                .border_type(BorderType::Rounded)
                .border_style(Style::default().fg(Color::Rgb(86, 95, 135)))
                .padding(Padding::new(2, 2, 1, 0));
            let content = Paragraph::new(rows).block(block).wrap(Wrap { trim: false });
            frame.render_widget(content, card);
        })?;
        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind != KeyEventKind::Press {
            continue;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            break;
        }
        if status.is_some() {
            if matches!(key.code, KeyCode::Enter | KeyCode::Esc) {
                break;
            }
            continue;
        }
        if key.code == KeyCode::Esc {
            if !replace {
                break;
            }
            replace = false;
            continue;
        }
        let size = terminal.size()?;
        if size.width < 38 || size.height < 14 {
            continue;
        }
        match key.code {
            KeyCode::Char(' ') if !known && !replace => {
                add_path = !add_path;
                continue;
            }
            KeyCode::Enter if exists && !replace => {
                replace = true;
                continue;
            }
            KeyCode::Enter if !replace => {}
            KeyCode::Char('y' | 'Y') if replace => {}
            _ => continue,
        }
        status = Some(match backend::install(&dir, PAYLOAD, replace) {
            Err(err) => (false, err.to_string()),
            Ok(_) if add_path => (
                true,
                path::enable(&dir).unwrap_or_else(|e| {
                    format!("PATH setup incomplete: {e}\n{}", backend::path_hint(&dir))
                }),
            ),
            Ok(_) if !known => (true, backend::path_hint(&dir)),
            Ok(_) => (true, "Run codexer from any directory.".into()),
        });
    }
    if let Some((false, message)) = status {
        return Err(io::Error::other(message));
    }
    Ok(())
}

fn run() -> io::Result<()> {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let dir = match args.as_slice() {
        [cmd] if cmd == "--help" || cmd == "-h" => {
            println!("{HELP}");
            return Ok(());
        }
        [cmd] if cmd == "--license" => {
            print!("{}", include_str!("../LICENSE"));
            return Ok(());
        }
        [cmd] if cmd == "--version" || cmd == "-V" => {
            println!("codexer-setup {}", version());
            return Ok(());
        }
        [cmd, dir] if cmd == "--install-dir" => {
            let exe = backend::install(&PathBuf::from(dir), PAYLOAD, false)?;
            println!("Installed {}", exe.display());
            return Ok(());
        }
        [cmd, dir] if cmd == "--dir" => PathBuf::from(dir),
        [] => backend::default_dir()?,
        _ => return Err(io::Error::new(io::ErrorKind::InvalidInput, HELP)),
    };
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err(io::Error::other(
            "Open setup in a terminal or use --install-dir DIR.",
        ));
    }
    let mut terminal = ratatui::try_init()?;
    let result = interactive(&mut terminal, dir);
    ratatui::restore();
    result
}

fn main() -> ExitCode {
    if let Err(error) = run() {
        eprintln!("codexer-setup: {error}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}
