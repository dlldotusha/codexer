use crate::{
    core::{self, Result, Snapshot},
    daemon,
};
use std::{
    io::{self, IsTerminal},
    path::{Path, PathBuf},
    sync::mpsc,
    thread,
    time::Duration,
};

use crate::language::choose as tr;
use ratatui::{
    DefaultTerminal, Frame,
    crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Paragraph, Wrap},
};
use unicode_truncate::UnicodeTruncateStr;

const MINT: Color = Color::Rgb(115, 224, 185);
const GOLD: Color = Color::Rgb(241, 190, 112);
const CORAL: Color = Color::Rgb(255, 126, 128);
const TEXT: Color = Color::Rgb(222, 222, 222);
const MUTED: Color = Color::Rgb(152, 152, 152);

#[derive(Clone, Copy)]
struct Account<'a> {
    openai_display_name: &'a str,
    email: &'a str,
    session_percent: Option<u8>,
    session_estimated: bool,
    session_reset_in: &'a str,
    session_reset_at: &'a str,
    weekly_percent: Option<u8>,
    weekly_estimated: bool,
    weekly_reset_in: &'a str,
    weekly_reset_at: &'a str,
    status: &'static str,
    age: &'a str,
}

const ACCOUNTS: [Account<'static>; 4] = [
    Account {
        openai_display_name: "Алекс Смирнов",
        email: "alex.smirnov@example.com",
        session_percent: Some(33),
        session_estimated: false,
        session_reset_in: "1h32m",
        session_reset_at: "17 дек. 22:32",
        weekly_percent: Some(89),
        weekly_estimated: false,
        weekly_reset_in: "6d4h",
        weekly_reset_at: "24 дек. 01:00",
        status: "ready",
        age: "37s",
    },
    Account {
        openai_display_name: "Мария Волкова",
        email: "maria.volkova@example.com",
        session_percent: Some(62),
        session_estimated: false,
        session_reset_in: "2h18m",
        session_reset_at: "17 дек. 23:18",
        weekly_percent: Some(48),
        weekly_estimated: false,
        weekly_reset_in: "4d7h",
        weekly_reset_at: "22 дек. 04:00",
        status: "active",
        age: "2s",
    },
    Account {
        openai_display_name: "Иван Орлов",
        email: "ivan.orlov@example.com",
        session_percent: Some(0),
        session_estimated: false,
        session_reset_in: "12m",
        session_reset_at: "17 дек. 21:12",
        weekly_percent: Some(34),
        weekly_estimated: false,
        weekly_reset_in: "3d2h",
        weekly_reset_at: "20 дек. 23:00",
        status: "limited",
        age: "81s",
    },
    Account {
        openai_display_name: "Елена Ким",
        email: "elena.kim@example.com",
        session_percent: Some(100),
        session_estimated: false,
        session_reset_in: "—",
        session_reset_at: "—",
        weekly_percent: Some(100),
        weekly_estimated: false,
        weekly_reset_in: "—",
        weekly_reset_at: "—",
        status: "ready",
        age: "—",
    },
];

const DEMO_PROFILES: [(&str, &str); 32] = [
    ("Анна Белова", "anna.belova@example.com"),
    ("Артём Соколов", "artem.sokolov@example.com"),
    ("Вера Лебедева", "vera.lebedeva@example.com"),
    ("Глеб Савельев", "gleb.saveliev@example.com"),
    ("Дарья Куликова", "daria.kulikova@example.com"),
    ("Денис Козлов", "denis.kozlov@example.com"),
    ("Жанна Фролова", "zhanna.frolova@example.com"),
    ("Илья Макаров", "ilya.makarov@example.com"),
    ("Ирина Лукина", "irina.lukina@example.com"),
    ("Кирилл Жуков", "kirill.zhukov@example.com"),
    ("Ксения Власова", "ksenia.vlasova@example.com"),
    ("Лев Сидоров", "lev.sidorov@example.com"),
    ("Лидия Комарова", "lidia.komarova@example.com"),
    ("Максим Морозов", "maksim.morozov@example.com"),
    ("Милана Сергеева", "milana.sergeeva@example.com"),
    ("Михаил Громов", "mikhail.gromov@example.com"),
    ("Надежда Казакова", "nadezhda.kazakova@example.com"),
    ("Никита Павлов", "nikita.pavlov@example.com"),
    ("Оксана Зайцева", "oksana.zaitseva@example.com"),
    ("Олег Воронов", "oleg.voronov@example.com"),
    ("Павел Осипов", "pavel.osipov@example.com"),
    ("Полина Романова", "polina.romanova@example.com"),
    ("Роман Белов", "roman.belov@example.com"),
    ("Светлана Фомина", "svetlana.fomina@example.com"),
    ("Семён Антонов", "semyon.antonov@example.com"),
    ("София Гусева", "sofia.guseva@example.com"),
    ("Татьяна Сорокина", "tatiana.sorokina@example.com"),
    ("Тимур Данилов", "timur.danilov@example.com"),
    ("Фёдор Миронов", "fedor.mironov@example.com"),
    ("Юлия Захарова", "yulia.zakharova@example.com"),
    ("Юрий Гаврилов", "yuri.gavrilov@example.com"),
    ("Яна Калинина", "yana.kalinina@example.com"),
];

fn demo_accounts() -> Vec<Account<'static>> {
    let mut accounts = Vec::with_capacity(ACCOUNTS.len() + DEMO_PROFILES.len());
    accounts.extend(ACCOUNTS);
    accounts.extend(
        DEMO_PROFILES
            .into_iter()
            .enumerate()
            .map(|(index, (name, email))| {
                let quota = if index % 4 == 0 {
                    ACCOUNTS[3]
                } else {
                    ACCOUNTS[0]
                };
                Account {
                    openai_display_name: name,
                    email,
                    ..quota
                }
            }),
    );
    accounts.sort_by_key(|account| status_order(account.status));
    accounts
}

fn displayed_quota(window: core::Window, now: u64) -> (Option<u8>, bool) {
    if window.reset.is_some_and(|reset| reset <= now) {
        (Some(100), true)
    } else {
        (window.current_remaining(now), false)
    }
}

fn reset_label(reset: Option<u64>, now: u64) -> String {
    if reset.is_some_and(|time| time <= now) {
        core::reset_absolute(reset)
    } else {
        core::reset_relative(reset)
    }
}

struct QuotaColumn {
    digits: usize,
    timer: usize,
}

impl QuotaColumn {
    fn new<'a>(quotas: impl Iterator<Item = (Option<u8>, &'a str)>, reset_heading: &str) -> Self {
        let mut column = Self {
            digits: 2,
            timer: Span::raw(reset_heading).width(),
        };
        for (percent, timer) in quotas {
            if let Some(percent) = percent {
                column.digits = column.digits.max(percent.to_string().len());
            }
            column.timer = column.timer.max(Span::raw(timer).width());
        }
        column
    }

    fn width(&self) -> usize {
        self.digits + 1 + self.timer
    }

    fn spans(
        &self,
        percent: Option<u8>,
        timer: &str,
        gap: &'static str,
        estimated: bool,
    ) -> [Span<'static>; 3] {
        let color = match (percent, estimated) {
            (Some(_), true) => MUTED,
            (Some(0..=15), false) => CORAL,
            (Some(16..=39), false) => GOLD,
            (Some(_), false) => MINT,
            (None, _) => MUTED,
        };
        let label = percent
            .map(|p| format!("{p}%"))
            .unwrap_or_else(|| "—".into());
        [
            Span::styled(
                format!("{label:>width$}", width = self.digits + 1),
                Style::new().fg(color),
            ),
            Span::raw(gap),
            Span::styled(
                format!("{timer:<width$}", width = self.timer),
                Style::new().fg(MUTED),
            ),
        ]
    }
}

fn fit_label(name: &str, width: usize) -> String {
    if width == 0 {
        return String::new();
    }
    let (visible, used) = name.unicode_truncate(width);
    if visible == name {
        return format!("{visible}{}", " ".repeat(width - used));
    }
    let (prefix, used) = name.unicode_truncate(width - 1);
    format!("{prefix}…{}", " ".repeat(width - used - 1))
}

fn account_lines<'a>(
    accounts: &'a [Account<'a>],
    width: usize,
    first: usize,
    count: usize,
    selected: usize,
) -> impl Iterator<Item = Line<'static>> + 'a {
    let compact = width < 50;
    let reset_heading = if compact {
        tr("Сб.", "Rst")
    } else {
        tr("Сброс", "Reset")
    };
    let age_heading = if compact {
        tr("Обн.", "Upd.")
    } else {
        tr("Обновлено", "Updated")
    };
    let (marker, indent) = if width >= 32 {
        ("> ", "  ")
    } else {
        (">", " ")
    };
    let width = width.saturating_sub(indent.len());
    let session = QuotaColumn::new(
        accounts
            .iter()
            .map(|a| (a.session_percent, a.session_reset_in)),
        reset_heading,
    );
    let weekly = QuotaColumn::new(
        accounts
            .iter()
            .map(|a| (a.weekly_percent, a.weekly_reset_in)),
        reset_heading,
    );
    let longest_name = accounts
        .iter()
        .map(|a| Span::raw(a.openai_display_name).width())
        .max()
        .unwrap_or(0)
        .max(Span::raw(tr("Имя", "Name")).width());
    let status_heading = tr("Статус", "Status");
    let status_width = accounts
        .iter()
        .map(|a| a.status.len())
        .max()
        .unwrap_or(0)
        .max(Span::raw(status_heading).width());
    let age_width = accounts
        .iter()
        .map(|account| Span::raw(account.age).width())
        .max()
        .unwrap_or(0)
        .max(Span::raw(age_heading).width());
    let metrics_width = session.width() + weekly.width() + status_width + age_width;
    const COLUMN_GAPS: usize = 6;
    let gap = if width >= longest_name + metrics_width + 2 * COLUMN_GAPS {
        "  "
    } else {
        " "
    };
    let name_width =
        longest_name.min(width.saturating_sub(metrics_width + COLUMN_GAPS * gap.len()));
    let name_heading = fit_label(tr("Имя", "Name"), name_width);
    let session_percent_width = session.digits + 1;
    let weekly_percent_width = weekly.digits + 1;
    let heading = Line::styled(
        format!(
            "{indent}{name_heading}{gap}{:>session_percent_width$}{gap}{reset_heading:<session_timer_width$}{gap}{:>weekly_percent_width$}{gap}{reset_heading:<weekly_timer_width$}{gap}{status_heading:<status_width$}{gap}{age_heading:>age_width$}",
            tr("5 ч", "5 h"),
            tr("7 д", "7 d"),
            session_timer_width = session.timer,
            weekly_timer_width = weekly.timer,
        ),
        Style::new().fg(MUTED),
    );

    let rows = accounts[first..first + count]
        .iter()
        .enumerate()
        .map(move |(index, account)| {
            let (intensity, status_color, status_background) = match account.status {
                "active" => (Modifier::BOLD, GOLD, Color::Rgb(62, 47, 31)),
                "ready" => (Modifier::empty(), MINT, Color::Rgb(22, 57, 48)),
                "limited" => (Modifier::DIM, CORAL, Color::Rgb(70, 38, 42)),
                _ => (Modifier::empty(), MUTED, Color::Rgb(49, 49, 49)),
            };
            let [session_percent, session_gap, session_timer] = session.spans(
                account.session_percent,
                account.session_reset_in,
                gap,
                account.session_estimated,
            );
            let [weekly_percent, weekly_gap, weekly_timer] = weekly.spans(
                account.weekly_percent,
                account.weekly_reset_in,
                gap,
                account.weekly_estimated,
            );

            Line::from(vec![
                Span::styled(
                    if first + index == selected {
                        marker
                    } else {
                        indent
                    },
                    Style::new().fg(TEXT).remove_modifier(Modifier::DIM),
                ),
                Span::raw(fit_label(account.openai_display_name, name_width)),
                Span::raw(gap),
                session_percent,
                session_gap,
                session_timer,
                Span::raw(gap),
                weekly_percent,
                weekly_gap,
                weekly_timer,
                Span::raw(gap),
                Span::styled(
                    format!("{:<status_width$}", account.status),
                    Style::new().fg(status_color),
                ),
                Span::raw(gap),
                Span::styled(
                    format!("{:>age_width$}", account.age),
                    Style::new().fg(MUTED),
                ),
            ])
            .style(
                Style::new()
                    .fg(TEXT)
                    .bg(status_background)
                    .add_modifier(intensity),
            )
        });

    std::iter::once(heading).chain(rows)
}

fn status_order(status: &str) -> u8 {
    match status {
        "limited" => 0,
        "active" => 1,
        "ready" => 2,
        _ => 3,
    }
}

enum Update {
    Input(Event),
    InputError(io::Error),
    Snapshot(Snapshot),
    Disconnected(String),
    AccountAction(Result<String>),
}

fn listen(root: &Path, updates: mpsc::SyncSender<Update>) {
    let root = root.to_owned();
    thread::spawn(move || {
        let result = (|| -> Result<()> {
            let mut socket = daemon::subscribe(&root)?;
            loop {
                let snapshot = daemon::read_snapshot(&mut socket)?;
                if updates.send(Update::Snapshot(snapshot)).is_err() {
                    return Ok(());
                }
            }
        })();
        if let Err(error) = result {
            let _ = updates.send(Update::Disconnected(error.to_string()));
        }
    });
}

fn select_after_update(previous: Option<uuid::Uuid>, snapshot: &Snapshot) -> usize {
    [previous, snapshot.active]
        .into_iter()
        .flatten()
        .find_map(|id| {
            snapshot
                .profiles
                .iter()
                .position(|profile| profile.id == id)
        })
        .unwrap_or(0)
}

fn sort_and_select(snapshot: &mut Snapshot, previous: Option<uuid::Uuid>, now: u64) -> usize {
    snapshot
        .profiles
        .sort_by_key(|profile| profile.reset_order(now));
    select_after_update(previous, snapshot)
}

fn ordinary_login_notice(snapshot: &Snapshot, identity: Option<&str>) -> String {
    let Some(identity) = identity else {
        return tr(
            "Локальный вход Codex: не определён",
            "Local Codex login: unknown",
        )
        .into();
    };
    let matching = snapshot.profiles.iter().find(|profile| {
        profile.signed_in && profile.login_fingerprint.as_deref() == Some(identity)
    });
    let Some(profile) = matching else {
        return tr(
            "Локальный вход Codex: вне списка. /status может отличаться",
            "Local Codex login: not in list. /status may differ",
        )
        .into();
    };
    let active_matches = snapshot.profiles.iter().any(|entry| {
        Some(entry.id) == snapshot.active && entry.login_fingerprint.as_deref() == Some(identity)
    });
    let name = clean(
        profile
            .name
            .as_deref()
            .unwrap_or(tr("вход без имени", "unnamed account")),
        64,
    );
    if active_matches {
        format!(
            "{}: {name}",
            tr("Локальный вход Codex", "Local Codex login")
        )
    } else {
        format!(
            "{}: {name}. {}",
            tr("Локальный вход Codex", "Local Codex login"),
            tr("Выбран другой вход", "Another account selected")
        )
    }
}

pub fn run(root: Option<PathBuf>) -> Result<()> {
    if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
        return Err("Открой codexer в интерактивном терминале.".into());
    }
    let mut terminal = ratatui::init();
    let result = run_panel(&mut terminal, root);
    ratatui::restore();
    result
}

fn run_panel(terminal: &mut DefaultTerminal, root: Option<PathBuf>) -> Result<()> {
    let (updates, receiver) = mpsc::sync_channel(16);
    let input = updates.clone();
    thread::spawn(move || {
        loop {
            let event = match event::read() {
                Ok(event) => Update::Input(event),
                Err(error) => {
                    let _ = input.send(Update::InputError(error));
                    break;
                }
            };
            if input.send(event).is_err() {
                break;
            }
        }
    });

    let demo = root.is_none().then(demo_accounts);
    if let Some(root) = &root {
        listen(root, updates.clone());
    }
    let mut snapshot: Option<Snapshot> = None;
    let mut selected = demo
        .as_ref()
        .and_then(|accounts| {
            accounts
                .iter()
                .position(|account| account.status == "active")
        })
        .unwrap_or(0);
    let mut connection_error = None;
    let mut action_note: Option<String> = None;
    let mut action_running = false;
    let mut delete_target = None;
    let mut ordinary_identity = None;
    loop {
        let now = core::now();
        if let Some(state) = &mut snapshot {
            let previous = state.profiles.get(selected).map(|profile| profile.id);
            selected = sort_and_select(state, previous, now);
        }
        let labels: Vec<_> = snapshot
            .iter()
            .flat_map(|state| state.profiles.iter())
            .map(|profile| {
                [
                    reset_label(profile.usage.session.reset, now),
                    core::reset_absolute(profile.usage.session.reset),
                    reset_label(profile.usage.weekly.reset, now),
                    core::reset_absolute(profile.usage.weekly.reset),
                    profile
                        .checked_at
                        .map(|timestamp| format!("{}s", now.saturating_sub(timestamp)))
                        .unwrap_or_else(|| "—".into()),
                ]
            })
            .collect();

        let live_accounts: Vec<_> = snapshot
            .iter()
            .flat_map(|state| state.profiles.iter().map(|p| (p, state.active)))
            .zip(&labels)
            .map(|((profile, active), label)| Account {
                openai_display_name: profile.name.as_deref().unwrap_or("—"),
                email: profile.email.as_deref().unwrap_or("—"),
                session_percent: displayed_quota(profile.usage.session, now).0,
                session_estimated: displayed_quota(profile.usage.session, now).1,
                session_reset_in: &label[0],
                session_reset_at: &label[1],
                weekly_percent: displayed_quota(profile.usage.weekly, now).0,
                weekly_estimated: displayed_quota(profile.usage.weekly, now).1,
                weekly_reset_in: &label[2],
                weekly_reset_at: &label[3],
                status: profile.status(active, now),
                age: &label[4],
            })
            .collect();
        let accounts = demo.as_deref().unwrap_or(&live_accounts);
        let login_notice = snapshot
            .as_ref()
            .map(|state| ordinary_login_notice(state, ordinary_identity.as_deref()));
        let details = snapshot.as_ref().and_then(|state| {
            let profile = state.profiles.get(selected)?;
            if let Some(error) = &profile.error {
                return Some(format!(
                    "{}: {}",
                    tr("Данные профиля", "Account details"),
                    clean(&crate::language::display_error(error), 150)
                ));
            }
            if [profile.usage.session, profile.usage.weekly]
                .iter()
                .any(|window| window.reset.is_some_and(|reset| reset <= now))
            {
                return Some(
                    tr(
                        "Сброс прошёл, ожидается новый снимок квоты",
                        "Reset passed; waiting for updated quota",
                    )
                    .to_string(),
                );
            }
            None
        });
        let mut page_size = 1;
        terminal.draw(|frame| {
            if accounts.is_empty() {
                let mut lines = vec![Line::raw(match (&connection_error, &snapshot) {
                    (Some(_), _) => tr(
                        "Фоновый процесс недоступен",
                        "Background process unavailable",
                    ),
                    (_, Some(_)) => tr("Нет сохранённых входов", "No saved accounts"),
                    _ => tr(
                        "Подключение к фоновому процессу",
                        "Connecting to background process",
                    ),
                })];
                if snapshot.is_some() {
                    lines.push(Line::raw(tr("F2 добавить вход", "F2 add account")));
                    lines.push(Line::raw(tr("F8 язык", "F8 language")));
                }
                if let Some(note) = &action_note {
                    lines.push(Line::raw(note.as_str()));
                }
                lines.push(Line::styled(
                    tr("Esc/Ctrl+C выход", "Esc/Ctrl+C exit"),
                    Style::new().fg(MUTED),
                ));
                frame.render_widget(Paragraph::new(lines), frame.area());
            } else {
                let note = if connection_error.is_some() {
                    Some(tr(
                        "Связь потеряна. Откройте панель снова.",
                        "Connection lost. Reopen the panel.",
                    ))
                } else {
                    action_note.as_deref().or(details.as_deref())
                };
                page_size = draw_accounts(
                    frame,
                    accounts,
                    selected,
                    root.is_some(),
                    note,
                    login_notice.as_deref(),
                );
            }
        })?;

        let first = selected / page_size * page_size;
        let last = (first + page_size).min(accounts.len()).saturating_sub(1);
        let ticking = snapshot.as_ref().is_some_and(|state| {
            state.profiles.iter().any(|p| {
                p.checked_at.is_some()
                    || p.usage.limit_reset_at.is_some()
                    || p.usage.session.reset.is_some()
                    || p.usage.weekly.reset.is_some()
            })
        });
        loop {
            let update = if ticking {
                match receiver.recv_timeout(Duration::from_secs(1)) {
                    Ok(update) => update,
                    Err(mpsc::RecvTimeoutError::Timeout) => break,
                    Err(error) => return Err(error.into()),
                }
            } else {
                receiver.recv()?
            };
            match update {
                Update::Snapshot(mut new) => {
                    ordinary_identity = core::ordinary_codex_home()
                        .ok()
                        .and_then(|path| crate::local::login_fingerprint(&path));
                    let previous = snapshot
                        .as_ref()
                        .and_then(|state| state.profiles.get(selected))
                        .map(|profile| profile.id);
                    selected = sort_and_select(&mut new, previous, core::now());
                    snapshot = Some(new);
                    connection_error = None;
                    break;
                }
                Update::Disconnected(error) => {
                    connection_error = Some(error);
                    break;
                }
                Update::InputError(error) => return Err(error.into()),
                Update::AccountAction(result) => {
                    action_running = false;
                    action_note = Some(match result {
                        Ok(note) => note,
                        Err(error) => {
                            clean(&crate::language::display_error(&error.to_string()), 240)
                        }
                    });
                    break;
                }
                Update::Input(Event::Resize(..)) => break,
                Update::Input(Event::Key(key)) if key.kind != KeyEventKind::Release => {
                    if let Some(ids) = delete_target.take() {
                        match key.code {
                            KeyCode::Enter => {
                                if let Some(root) = root.clone() {
                                    action_running = true;
                                    action_note = Some(
                                        tr("Удаление входов…", "Deleting accounts…").to_string(),
                                    );
                                    let updates = updates.clone();
                                    thread::spawn(move || {
                                        let mut deleted = 0;
                                        let mut failed = 0;
                                        for id in ids {
                                            if daemon::send(
                                                &root,
                                                daemon::CommandRequest::Delete(id),
                                            )
                                            .is_ok()
                                            {
                                                deleted += 1;
                                            } else {
                                                failed += 1;
                                            }
                                        }
                                        let result = Ok(if failed == 0 && deleted == 1 {
                                            tr("Вход удалён", "Account deleted").to_string()
                                        } else {
                                            format!(
                                                "{}: {deleted}, {}: {failed}",
                                                tr("Удалено", "Deleted"),
                                                tr("ошибок", "failed")
                                            )
                                        });
                                        let _ = updates.send(Update::AccountAction(result));
                                    });
                                }
                            }
                            KeyCode::Esc => action_note = None,
                            _ => delete_target = Some(ids),
                        }
                        break;
                    }
                    let next = match key.code {
                        KeyCode::Esc => return Ok(()),
                        KeyCode::Char('c' | 'C' | 'с' | 'С')
                            if key.modifiers.contains(KeyModifiers::CONTROL) =>
                        {
                            return Ok(());
                        }
                        KeyCode::Up => selected.saturating_sub(1),
                        KeyCode::Down => (selected + 1).min(accounts.len().saturating_sub(1)),
                        KeyCode::Left if first > 0 => first - page_size,
                        KeyCode::Right if last + 1 < accounts.len() => last + 1,
                        KeyCode::F(8) if key.kind == KeyEventKind::Press => {
                            let next = match crate::language::current() {
                                crate::language::Language::Russian => {
                                    crate::language::Language::English
                                }
                                crate::language::Language::English => {
                                    crate::language::Language::Russian
                                }
                            };
                            if let Some(root) = root.as_ref() {
                                action_note = Some(match crate::language::save(root, Some(next)) {
                                    Ok(()) => tr("Язык: русский", "Language: English").to_owned(),
                                    Err(error) => format!(
                                        "{}: {error}",
                                        tr("Ошибка сохранения языка", "Cannot save language")
                                    ),
                                });
                            }
                            break;
                        }
                        KeyCode::F(2)
                            if !action_running
                                && key.kind == KeyEventKind::Press
                                && !key.modifiers.contains(KeyModifiers::SHIFT) =>
                        {
                            if let Some(root) = root.clone() {
                                action_running = true;
                                action_note = Some(
                                    tr(
                                        "Заверши вход в открывшемся браузере…",
                                        "Complete sign-in in your browser…",
                                    )
                                    .to_string(),
                                );
                                let updates = updates.clone();
                                thread::spawn(move || {
                                    let result = crate::cli::add_profile(&root, false, true)
                                        .map(|_| tr("Вход добавлен", "Account added").to_string());
                                    let _ = updates.send(Update::AccountAction(result));
                                });
                            }
                            break;
                        }
                        KeyCode::F(5)
                            if !action_running
                                && key.kind == KeyEventKind::Press
                                && !key.modifiers.contains(KeyModifiers::SHIFT) =>
                        {
                            if let Some((root, profile)) = root.clone().zip(
                                snapshot
                                    .as_ref()
                                    .and_then(|state| state.profiles.get(selected)),
                            ) {
                                let id = profile.id;
                                action_running = true;
                                action_note = Some(
                                    tr(
                                        "Читаю квоту выбранного входа…",
                                        "Reading selected account quota…",
                                    )
                                    .to_string(),
                                );
                                let updates = updates.clone();
                                thread::spawn(move || {
                                    let result = tokio::runtime::Builder::new_current_thread()
                                        .enable_all()
                                        .build()
                                        .map_err(Into::into)
                                        .and_then(|runtime| {
                                            runtime.block_on(crate::gateway::read_profile_quota(
                                                &root, id,
                                            ))
                                        })
                                        .map(|()| {
                                            tr("Квота обновлена", "Quota updated").to_string()
                                        });
                                    let _ = updates.send(Update::AccountAction(result));
                                });
                            }
                            break;
                        }
                        KeyCode::F(7)
                            if !action_running
                                && key.kind == KeyEventKind::Press
                                && !key.modifiers.contains(KeyModifiers::SHIFT) =>
                        {
                            if let Some((root, profile)) = root.clone().zip(
                                snapshot
                                    .as_ref()
                                    .and_then(|state| state.profiles.get(selected)),
                            ) {
                                let id = profile.id;
                                action_running = true;
                                action_note = Some(
                                    tr("Прогреваю выбранный вход…", "Warming selected account…")
                                        .to_string(),
                                );
                                let updates = updates.clone();
                                thread::spawn(move || {
                                    let result = tokio::runtime::Builder::new_current_thread()
                                        .enable_all()
                                        .build()
                                        .map_err(Into::into)
                                        .and_then(|runtime| {
                                            runtime.block_on(crate::cli::warm_profile(&root, id))
                                        })
                                        .map(|()| {
                                            tr(
                                                "Запрос выполнен, квота обновлена",
                                                "Request completed, quota updated",
                                            )
                                            .to_string()
                                        });
                                    let _ = updates.send(Update::AccountAction(result));
                                });
                            }
                            break;
                        }
                        KeyCode::F(4) | KeyCode::Enter
                            if !action_running
                                && key.kind == KeyEventKind::Press
                                && !key.modifiers.contains(KeyModifiers::SHIFT) =>
                        {
                            if let Some((root, profile)) = root.clone().zip(
                                snapshot
                                    .as_ref()
                                    .and_then(|state| state.profiles.get(selected)),
                            ) {
                                let id = profile.id;
                                action_running = true;
                                let updates = updates.clone();
                                thread::spawn(move || {
                                    let result =
                                        daemon::send(&root, daemon::CommandRequest::Select(id))
                                            .map(|_| {
                                                tr("Вход выбран", "Account selected").to_string()
                                            });
                                    let _ = updates.send(Update::AccountAction(result));
                                });
                            }
                            break;
                        }
                        KeyCode::F(7)
                            if !action_running
                                && key.kind == KeyEventKind::Press
                                && key.modifiers.contains(KeyModifiers::SHIFT) =>
                        {
                            if let Some((root, state)) = root.clone().zip(snapshot.as_ref()) {
                                let ids: Vec<_> = state
                                    .profiles
                                    .iter()
                                    .filter(|p| p.signed_in && !p.archived)
                                    .map(|p| p.id)
                                    .collect();
                                action_running = true;
                                action_note = Some(
                                    tr("Прогреваю все входы…", "Warming all accounts…").to_string(),
                                );
                                let updates = updates.clone();
                                thread::spawn(move || {
                                    let result = tokio::runtime::Builder::new_current_thread()
                                        .enable_all()
                                        .build()
                                        .map_err(Into::into)
                                        .map(|runtime| {
                                            let mut success = 0;
                                            for id in &ids {
                                                if runtime
                                                    .block_on(crate::cli::warm_profile(&root, *id))
                                                    .is_ok()
                                                {
                                                    success += 1;
                                                }
                                            }
                                            format!(
                                                "{}: {success}/{}",
                                                tr(
                                                    "Запрос и квота обновлены",
                                                    "Requests and quotas updated"
                                                ),
                                                ids.len()
                                            )
                                        });
                                    let _ = updates.send(Update::AccountAction(result));
                                });
                            }
                            break;
                        }
                        KeyCode::F(5) | KeyCode::F(6)
                            if !action_running
                                && key.kind == KeyEventKind::Press
                                && (key.code == KeyCode::F(6)
                                    || key.modifiers.contains(KeyModifiers::SHIFT)) =>
                        {
                            if let Some((root, state)) = root.clone().zip(snapshot.as_ref()) {
                                let ids: Vec<_> = state
                                    .profiles
                                    .iter()
                                    .filter(|p| p.signed_in && !p.archived)
                                    .map(|p| p.id)
                                    .collect();
                                action_running = true;
                                action_note = Some(
                                    tr(
                                        "Проверяю квоты всех входов…",
                                        "Checking all account quotas…",
                                    )
                                    .to_string(),
                                );
                                let updates = updates.clone();
                                thread::spawn(move || {
                                    let result = tokio::runtime::Builder::new_current_thread()
                                        .enable_all()
                                        .build()
                                        .map_err(Into::into)
                                        .map(|runtime| {
                                            let mut success = 0;
                                            for id in &ids {
                                                if runtime
                                                    .block_on(crate::gateway::read_profile_quota(
                                                        &root, *id,
                                                    ))
                                                    .is_ok()
                                                {
                                                    success += 1;
                                                }
                                            }
                                            format!(
                                                "{}: {success}/{}",
                                                tr("Квоты обновлены", "Quotas updated"),
                                                ids.len()
                                            )
                                        });
                                    let _ = updates.send(Update::AccountAction(result));
                                });
                            }
                            break;
                        }
                        KeyCode::F(3) | KeyCode::Delete
                            if !action_running && key.kind == KeyEventKind::Press =>
                        {
                            if key.modifiers.contains(KeyModifiers::SHIFT) {
                                if let Some(state) = snapshot.as_ref() {
                                    let ids: Vec<_> =
                                        state.profiles.iter().map(|profile| profile.id).collect();
                                    if !ids.is_empty() {
                                        action_note = Some(format!(
                                            "{} ({}) {}",
                                            tr("Удалить все входы", "Delete all accounts"),
                                            ids.len(),
                                            tr(
                                                "и их локальные файлы? Enter удалить / Esc отмена",
                                                "and their local files? Enter delete / Esc cancel"
                                            )
                                        ));
                                        delete_target = Some(ids);
                                    }
                                }
                                break;
                            }
                            if let Some(profile) = snapshot
                                .as_ref()
                                .and_then(|state| state.profiles.get(selected))
                            {
                                let name = clean(
                                    profile
                                        .name
                                        .as_deref()
                                        .unwrap_or(tr("выбранный вход", "selected account")),
                                    80,
                                );
                                delete_target = Some(vec![profile.id]);
                                action_note = Some(format!(
                                    "{} {name} {}",
                                    tr("Удалить", "Delete"),
                                    tr(
                                        "и локальные файлы входа? Enter удалить / Esc отмена",
                                        "and its local files? Enter delete / Esc cancel"
                                    )
                                ));
                            }
                            break;
                        }
                        _ => continue,
                    };
                    if next != selected {
                        selected = next;
                        if !action_running {
                            action_note = None;
                        }
                        break;
                    }
                }
                _ => {}
            }
        }
    }
}

fn clean(text: &str, max_chars: usize) -> String {
    text.chars()
        .filter(|ch| !ch.is_control())
        .take(max_chars)
        .collect()
}

fn account_details(account: &Account<'_>) -> Paragraph<'static> {
    Paragraph::new(vec![
        Line::styled(
            clean(account.openai_display_name, 200),
            Style::new().fg(TEXT),
        ),
        Line::raw(clean(account.email, 256)),
        Line::raw(format!(
            "{}: {}",
            tr("Сброс 5 ч", "5 h reset"),
            account.session_reset_at
        )),
        Line::raw(format!(
            "{}: {}",
            tr("Сброс 7 д", "7 d reset"),
            account.weekly_reset_at
        )),
    ])
    .style(Style::new().fg(MUTED))
    .wrap(Wrap { trim: true })
}

fn draw_accounts(
    frame: &mut Frame,
    accounts: &[Account<'_>],
    selected: usize,
    live: bool,
    note: Option<&str>,
    login_notice: Option<&str>,
) -> usize {
    const SIGNATURE: &str = "dlldotusha/codexer by B2B AI SaaS LLC, AGPLv3.";
    let area = frame.area();
    let width = usize::from(area.width);
    let basic = Paragraph::new(if live {
        tr("↑↓ выбор    F2 добавить    F3/Del удалить    F4/Enter выбрать    F5 квота    F7 прогрев    F8 язык    Shift+клавиша: все    Esc выход", "↑↓ select    F2 add    F3/Del delete    F4/Enter activate    F5 quota    F7 warm    F8 language    Shift+key: all    Esc exit")
    } else {
        tr("↑↓ выбор    Esc/Ctrl+C выход", "↑↓ select    Esc/Ctrl+C exit")
    })
    .style(Style::new().fg(MUTED))
    .wrap(Wrap { trim: true });
    let paged = Paragraph::new(if live {
        tr("↑↓ выбор    ←→ страницы    F2 добавить    F3/Del удалить    F4/Enter выбрать    F5 квота    F7 прогрев    F8 язык    Shift+клавиша: все    Esc выход", "↑↓ select    ←→ pages    F2 add    F3/Del delete    F4/Enter activate    F5 quota    F7 warm    F8 language    Shift+key: all    Esc exit")
    } else {
        tr("↑↓ выбор    ←→ страницы    Esc/Ctrl+C выход", "↑↓ select    ←→ pages    Esc/Ctrl+C exit")
    })
    .style(Style::new().fg(MUTED))
    .wrap(Wrap { trim: true });
    let footer = Paragraph::new(SIGNATURE)
        .style(Style::new().fg(Color::Rgb(106, 106, 106)))
        .wrap(Wrap { trim: true });
    let footer_height = footer.line_count(area.width) as u16;
    let basic_height = basic.line_count(area.width) as u16;
    let details_height = accounts
        .iter()
        .map(|account| account_details(account).line_count(area.width))
        .max()
        .unwrap_or(4)
        .max(4)
        .min(usize::from(area.height.saturating_sub(3))) as u16;
    let notice_height = u16::from(login_notice.is_some());
    let fixed_height = details_height + 4 + u16::from(live) + notice_height;
    let available_rows = area
        .height
        .saturating_sub(fixed_height + basic_height + footer_height);
    let paginated = accounts.len() > usize::from(available_rows);
    let keys = if paginated { paged } else { basic };
    let shortcuts_height = keys.line_count(area.width) as u16;
    let status_height = u16::from(paginated);
    let reserved = fixed_height + status_height + shortcuts_height + footer_height;
    let page_size = usize::from(area.height.saturating_sub(reserved).max(1));
    let page = selected / page_size;
    let first = page * page_size;
    let visible_rows = page_size.min(accounts.len() - first);
    let list_height = page_size.min(accounts.len()) as u16 + 1;
    for (row, line) in account_lines(accounts, width, first, visible_rows, selected).enumerate() {
        frame.render_widget(line, section(area, row as u16, 1));
    }
    if paginated {
        let text = format!(
            "{} {}/{}  {}: {}",
            tr("Страница", "Page"),
            page + 1,
            accounts.len().div_ceil(page_size),
            tr("Всего", "Total"),
            accounts.len()
        );
        frame.render_widget(
            Line::styled(text, Style::new().fg(MUTED)),
            section(area, list_height, 1),
        );
    }

    let details_offset = list_height + status_height + 1;
    frame.render_widget(
        account_details(&accounts[selected]),
        section(area, details_offset, details_height),
    );
    if let Some(note) = note {
        frame.render_widget(
            Line::styled(note, Style::new().fg(MUTED)),
            section(area, details_offset + details_height, 1),
        );
    }

    if let Some(notice) = login_notice {
        frame.render_widget(
            Line::styled(notice, Style::new().fg(MUTED)),
            section(area, details_offset + details_height + u16::from(live), 1),
        );
    }
    let shortcuts_offset = details_offset + details_height + u16::from(live) + notice_height + 1;
    frame.render_widget(keys, section(area, shortcuts_offset, shortcuts_height));
    let footer_offset = shortcuts_offset + shortcuts_height + 1;
    frame.render_widget(footer, section(area, footer_offset, area.height));
    page_size
}

fn section(area: Rect, offset: u16, height: u16) -> Rect {
    let offset = offset.min(area.height);
    Rect {
        y: area.y + offset,
        height: height.min(area.height - offset),
        ..area
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expired_quota_is_estimated_in_gray() {
        let window = core::Window {
            remaining: Some(0),
            reset: Some(10),
        };
        assert_eq!(displayed_quota(window, 9), (Some(0), false));
        assert_eq!(displayed_quota(window, 10), (Some(100), true));
        assert_eq!(
            displayed_quota(
                core::Window {
                    remaining: None,
                    reset: Some(10)
                },
                10
            ),
            (Some(100), true)
        );
        let column = QuotaColumn::new([(Some(100), "")].into_iter(), "Сброс");
        assert_eq!(
            column.spans(Some(100), "", " ", true)[0].style.fg,
            Some(MUTED)
        );
        assert_eq!(reset_label(Some(10), 10), core::reset_absolute(Some(10)));
    }

    #[test]
    fn notice_distinguishes_local_login_from_selected_profile() {
        let first = uuid::Uuid::new_v4();
        let second = uuid::Uuid::new_v4();
        let mut snapshot = Snapshot {
            selection_generation: 0,
            active: Some(second),
            profiles: vec![
                core::Profile {
                    id: first,
                    signed_in: true,
                    name: Some("Fixture A".into()),
                    login_fingerprint: Some("owner-a".into()),
                    ..Default::default()
                },
                core::Profile {
                    id: second,
                    signed_in: true,
                    name: Some("Fixture B".into()),
                    login_fingerprint: Some("owner-b".into()),
                    ..Default::default()
                },
            ],
        };
        assert_eq!(
            ordinary_login_notice(&snapshot, Some("owner-a")),
            tr(
                "Локальный вход Codex: Fixture A. Выбран другой вход",
                "Local Codex login: Fixture A. Another account selected"
            )
        );
        snapshot.active = Some(first);
        assert_eq!(
            ordinary_login_notice(&snapshot, Some("owner-a")),
            tr(
                "Локальный вход Codex: Fixture A",
                "Local Codex login: Fixture A"
            )
        );
        assert!(
            ordinary_login_notice(&snapshot, Some("owner-c"))
                .contains(tr("вне списка", "not in list"))
        );
        assert!(ordinary_login_notice(&snapshot, None).contains(tr("не определён", "unknown")));
    }

    #[test]
    fn account_panel_renders_login_notice_with_action_message() {
        let backend = ratatui::backend::TestBackend::new(120, 26);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        let mut accounts = demo_accounts();
        accounts.truncate(2);
        terminal
            .draw(|frame| {
                draw_accounts(
                    frame,
                    &accounts,
                    0,
                    true,
                    Some("Квота обновлена"),
                    Some("Локальный вход Codex: Fixture A. Выбран другой вход"),
                );
            })
            .unwrap();
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = (0..buffer.area.height)
            .map(|row| {
                (0..buffer.area.width)
                    .map(|column| buffer[(column, row)].symbol())
                    .collect::<String>()
            })
            .collect();
        assert!(rows.iter().any(|row| row.contains("Квота обновлена")));
        assert!(
            rows.iter()
                .any(|row| row.contains("Локальный вход Codex: Fixture A. Выбран другой вход"))
        );
        assert!(
            rows.iter()
                .any(|row| row.contains(tr("F5 квота", "F5 quota")))
        );
    }

    #[test]
    fn rows_follow_weekly_reset_without_status_grouping() {
        let make = |reset, remaining| core::Profile {
            id: uuid::Uuid::new_v4(),
            signed_in: true,
            usage: core::Usage {
                weekly: core::Window {
                    remaining: Some(remaining),
                    reset: Some(reset),
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let late = make(500, 60);
        let early = make(200, 30);
        let limited = make(400, 0);
        let ids = (early.id, limited.id, late.id);
        let mut snapshot = Snapshot {
            profiles: vec![late, limited, early],
            active: None,
            selection_generation: 0,
        };
        sort_and_select(&mut snapshot, None, 100);
        assert_eq!(
            snapshot.profiles.iter().map(|p| p.id).collect::<Vec<_>>(),
            vec![ids.0, ids.1, ids.2]
        );
    }

    #[test]
    fn quota_reset_resorts_rows_without_moving_selection_to_another_login() {
        let limited = core::Profile {
            id: uuid::Uuid::new_v4(),
            signed_in: true,
            usage: core::Usage {
                session: core::Window {
                    remaining: Some(0),
                    reset: Some(10),
                },
                ..Default::default()
            },
            ..Default::default()
        };
        let selected_id = limited.id;
        let active_id = uuid::Uuid::new_v4();
        let mut snapshot = Snapshot {
            selection_generation: 0,
            profiles: vec![
                limited,
                core::Profile {
                    id: active_id,
                    signed_in: true,
                    ..Default::default()
                },
            ],
            active: Some(active_id),
        };
        assert_eq!(sort_and_select(&mut snapshot, Some(selected_id), 9), 0);
        assert_eq!(sort_and_select(&mut snapshot, Some(selected_id), 10), 0);
        assert_eq!(snapshot.profiles[0].id, selected_id);
        assert_eq!(snapshot.profiles[1].id, active_id);
    }
}
