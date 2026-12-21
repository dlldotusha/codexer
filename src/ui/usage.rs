use super::*;
use crate::{
    core::Profile,
    history::{self, Sample, Tokens},
};

#[derive(Default)]
pub(super) struct Chart {
    pub local: bool,
    week: bool,
    exclude_cache: bool,
    selected: Option<usize>,
    account_id: Option<(uuid::Uuid, Option<String>)>,
    refreshed: u64,
    account: Vec<Sample>,
    sessions: Option<Vec<Sample>>,
    loading: bool,
    skipped: usize,
    failed: bool,
}

#[derive(Default, Clone, Copy)]
struct Bin {
    tokens: Tokens,
    agents: u64,
    calls: usize,
    short: Option<u8>,
    week: Option<u8>,
}

impl Bin {
    fn include(&mut self, s: &Sample) {
        if let Some(t) = s.tokens {
            self.tokens.add(t);
            self.calls += 1;
            if s.agent {
                self.agents = self.agents.saturating_add(t.total());
            }
        }
        self.short = s.short.or(self.short);
        self.week = s.week.or(self.week);
    }
}

fn bins(rows: &[Sample], now: u64, count: usize, step: u64) -> (Vec<Bin>, Bin) {
    let mut bins = vec![Bin::default(); count];
    let mut sum = Bin::default();
    for s in rows {
        if let Some(age) = now.checked_sub(s.at)
            && age < step * count as u64
        {
            bins[count - 1 - (age / step) as usize].include(s);
            sum.include(s);
        }
    }
    (bins, sum)
}

fn number(n: u64) -> String {
    match n {
        0..=9999 => n.to_string(),
        10000..=999999 => format!("{:.1}k", n as f64 / 1000.),
        _ => format!("{:.2}M", n as f64 / 1000000.),
    }
}
fn percent(n: Option<u8>) -> String {
    n.map_or_else(|| "—".into(), |v| format!("{v}%"))
}

fn time_label(at: u64) -> String {
    let date = core::reset_absolute(Some(at));
    format!(
        "{} {}",
        date.get(..5).unwrap_or(""),
        date.get(11..).unwrap_or("")
    )
}

impl Chart {
    pub(super) fn refresh(&mut self, root: &Path, p: &Profile, now: u64) {
        let id = (p.id, p.login_fingerprint.clone());
        let changed = self.account_id.as_ref() != Some(&id);
        if changed || now.abs_diff(self.refreshed) >= 5 {
            if changed {
                self.selected = None;
            }
            self.account_id = Some(id);
            self.refreshed = now;
            let data = history::account(root, p, now);
            self.failed = data.is_err();
            self.account = data.unwrap_or_default();
        }
    }
    pub(super) fn loaded(&mut self, rows: Vec<Sample>, skipped: usize) {
        self.sessions = Some(rows);
        self.skipped = skipped;
        self.loading = false;
    }
    fn period(&self) -> (usize, u64) {
        if self.week { (28, 21600) } else { (30, 600) }
    }
    pub(super) fn key(
        &mut self,
        code: KeyCode,
        scan_id: &mut u64,
        updates: &mpsc::SyncSender<Update>,
    ) {
        let last = self.period().0 - 1;
        match code {
            KeyCode::Left => self.selected = Some(self.selected.unwrap_or(last).saturating_sub(1)),
            KeyCode::Right => self.selected = Some((self.selected.unwrap_or(last) + 1).min(last)),
            KeyCode::Home => self.selected = Some(0),
            KeyCode::End => self.selected = None,
            KeyCode::Char('c' | 'C') => self.exclude_cache = !self.exclude_cache,
            KeyCode::Char('5' | '7') => {
                self.week = code == KeyCode::Char('7');
                self.selected = None;
            }
            KeyCode::Tab => {
                self.local = !self.local;
                self.selected = None;
            }
            KeyCode::Char('r' | 'R') => {
                if self.local {
                    self.sessions = None;
                } else {
                    self.refreshed = 0;
                }
            }
            _ => return,
        }
        if self.local && self.sessions.is_none() && !self.loading {
            *scan_id += 1;
            let id = *scan_id;
            let sender = updates.clone();
            self.loading = true;
            thread::spawn(move || {
                let (rows, skipped) = core::ordinary_codex_home()
                    .map(|home| history::local_sessions(&home, core::now()))
                    .unwrap_or((Vec::new(), 1));
                let _ = sender.send(Update::Sessions(id, rows, skipped));
            });
        }
    }
    pub(super) fn draw(&self, frame: &mut Frame, name: &str, now: u64) {
        let area = frame.area();
        let width = area.width as usize;
        let (count, step) = self.period();
        let label = if self.week {
            "7 days  /  6 h"
        } else {
            "5 hours  /  10 min"
        };
        let rows = if self.local {
            self.sessions.as_deref().unwrap_or_default()
        } else {
            &self.account
        };
        let (bins, total) = bins(rows, now, count, step);
        let selected = self.selected.unwrap_or(count - 1);
        let b = bins[selected];
        let value = |t: Tokens| {
            if self.exclude_cache {
                t.input.saturating_sub(t.cached).saturating_add(t.output)
            } else {
                t.total()
            }
        };
        let (peak, top) = bins
            .iter()
            .enumerate()
            .max_by_key(|(_, b)| value(b.tokens))
            .unwrap();
        let max = value(top.tokens);
        let start = |i: usize| now.saturating_sub((count - i) as u64 * step);
        let mut lines = Vec::<Line>::new();
        let style = |c| Style::new().fg(c);
        let title = if self.local {
            "Local Codex sessions"
        } else {
            name
        };
        lines.push(Line::styled(
            format!("Usage   {title}   /   {label}"),
            style(TEXT).bold(),
        ));
        let t = total.tokens;
        lines.push(Line::styled(
            format!(
                "{} tokens{}   {} responses",
                number(value(t)),
                if self.exclude_cache {
                    " excl. cache"
                } else {
                    ""
                },
                total.calls
            ),
            style(MINT).bold(),
        ));
        lines.push(Line::raw(format!(
            "Input {}   cached {}   new {}",
            number(t.input),
            number(t.cached),
            number(t.input - t.cached)
        )));
        lines.push(Line::raw(format!(
            "Output {}   reasoning {}",
            number(t.output),
            number(t.reasoning)
        )));
        if self.local {
            let share = 100. * total.agents as f64 / t.total().max(1) as f64;
            lines.push(Line::styled(
                format!(
                    "Subagents {} tokens  ({share:.1}% of all)",
                    number(total.agents)
                ),
                style(GOLD),
            ));
        } else {
            lines.push(Line::styled(
                format!(
                    "Last observed usage   5 h {}   7 d {}",
                    percent(total.short),
                    percent(total.week)
                ),
                style(GOLD),
            ));
        }
        if width < count + 8 || area.height < 15 {
            lines.push(Line::styled("Enlarge terminal for chart", style(MUTED)));
        } else if self.local && self.loading {
            lines.push(Line::styled("Reading local token counts…", style(MUTED)));
        } else if !self.local && self.failed {
            lines.push(Line::styled("Account history unavailable", style(CORAL)));
        } else {
            let size = ((width - 8) / count).clamp(1, 4);
            let height = usize::from(area.height.saturating_sub(15)).clamp(2, 9);
            let highlight = |i: usize, color| {
                if i == selected {
                    style(color).bg(Color::Rgb(45, 55, 66)).bold()
                } else {
                    style(color)
                }
            };
            if total.calls > 0 {
                lines.push(Line::styled(
                    format!("Peak {}   {}", number(max), time_label(start(peak))),
                    style(MUTED),
                ));
            } else {
                lines.push(Line::styled(
                    if self.local {
                        "No token counts found in this period"
                    } else {
                        "No recorded responses yet. Use codexer run to track tokens."
                    },
                    style(MUTED),
                ));
            }
            for level in (0..height).rev() {
                let mut row = vec![Span::styled(
                    if level == height - 1 {
                        "Tokens  "
                    } else {
                        "        "
                    },
                    style(MUTED),
                )];
                for (i, b) in bins.iter().enumerate() {
                    let units = (value(b.tokens) as u128 * height as u128 * 8)
                        .div_ceil(max.max(1) as u128) as usize;
                    let mark = [' ', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█']
                        [units.saturating_sub(level * 8).min(8)];
                    let color = if i == peak { GOLD } else { MINT };
                    row.push(Span::styled(format!("{mark:<size$}"), highlight(i, color)));
                }
                lines.push(Line::from(row));
            }
            if !self.local {
                for (short, label) in [(true, "5 h %   "), (false, "7 d %   ")] {
                    let mut row = vec![Span::styled(label, style(MUTED))];
                    for (i, b) in bins.iter().enumerate() {
                        let value = if short { b.short } else { b.week };
                        let mark = value
                            .map(|v| {
                                ['⎯', '▁', '▂', '▃', '▄', '▅', '▆', '▇', '█']
                                    [(v.min(100) as usize * 8).div_ceil(100)]
                            })
                            .unwrap_or('·');
                        let color = match value {
                            None => MUTED,
                            Some(90..) => CORAL,
                            Some(70..) => GOLD,
                            _ => MINT,
                        };
                        row.push(Span::styled(format!("{mark:<size$}"), highlight(i, color)));
                    }
                    lines.push(Line::from(row));
                }
            }
            let end = if self.week { "7d ago" } else { "5h ago" };
            lines.push(Line::styled(
                format!("        {end}{:>w$}", "now", w = size * count - 6),
                style(MUTED),
            ));
            lines.push(Line::styled(
                format!(
                    "{} – {}   {} tokens",
                    time_label(start(selected) + 1),
                    time_label(start(selected + 1)),
                    number(value(b.tokens))
                ),
                style(TEXT).bold(),
            ));
            lines.push(Line::raw(format!(
                "New {}   cached {}   output {}",
                number(b.tokens.input - b.tokens.cached),
                number(b.tokens.cached),
                number(b.tokens.output)
            )));
            if self.local {
                lines.push(Line::styled(
                    format!(
                        "{} subagent tokens   {} files skipped",
                        number(b.agents),
                        self.skipped
                    ),
                    style(GOLD),
                ));
                lines.push(Line::styled(
                    "All local sessions across accounts, including subagents.",
                    style(MUTED),
                ));
            } else {
                lines.push(Line::styled(
                    format!("Used   5 h {}   7 d {}", percent(b.short), percent(b.week)),
                    style(GOLD),
                ));
                lines.push(Line::styled(
                    "· no quota reading   Tokens cover routed responses only.",
                    style(MUTED),
                ));
            }
        }
        let keys = if self.local {
            "Tab account   5/7 period   ←→ inspect   C cache   R reload   Esc back"
        } else {
            "Tab local   ↑↓ account   5/7 period   ←→ inspect   C cache   R reload   Esc back"
        };
        let footer = Paragraph::new(keys)
            .wrap(Wrap { trim: true })
            .style(style(MUTED));
        let offset = area
            .height
            .saturating_sub(footer.line_count(area.width) as u16);
        frame.render_widget(Paragraph::new(lines), section(area, 0, offset));
        frame.render_widget(footer, section(area, offset, area.height));
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn sample(at: u64) -> Sample {
        Sample {
            at,
            tokens: Some(Tokens {
                input: 100,
                cached: 65,
                output: 8,
                reasoning: 3,
            }),
            short: Some(82),
            week: Some(19),
            agent: true,
        }
    }
    #[test]
    fn time_windows_keep_gaps_and_exclude_future_samples() {
        let rows = [sample(0), sample(600), sample(17999), sample(18001)];
        let (data, sum) = bins(&rows, 18000, 30, 600);
        assert_eq!(sum.tokens.total(), 216);
        assert_eq!(sum.agents, 216);
        assert_eq!(data[0].short, Some(82));
        assert_eq!(data[1].short, None);
        assert_eq!(data[29].tokens.output, 8);
    }
    #[test]
    fn chart_renders_usage_and_navigation() {
        let mut view = Chart {
            account: vec![sample(20000)],
            ..Default::default()
        };
        let mut terminal =
            ratatui::Terminal::new(ratatui::backend::TestBackend::new(95, 24)).unwrap();
        let mut scan = 0;
        let (tx, _) = mpsc::sync_channel(2);
        for (key, expected) in [
            (KeyCode::End, "Used   5 h 82%   7 d 19%"),
            (KeyCode::Left, "Used   5 h —   7 d —"),
            (KeyCode::Char('7'), "7 days"),
            (KeyCode::Char('5'), "5 hours"),
        ] {
            view.key(key, &mut scan, &tx);
            terminal.draw(|f| view.draw(f, "Fixture", 20001)).unwrap();
            let rendered = format!("{:?}", terminal.backend().buffer());
            assert!(rendered.contains(expected), "{rendered}");
            assert!(rendered.contains("108 tokens"));
        }
    }
}
