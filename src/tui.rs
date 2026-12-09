//! ratatui frontend. External commands suspend the UI (leave the alternate
//! screen, disable raw mode) and restore it afterwards.
use crate::{
    config::Config,
    ops::{Err, Ops, RunKind},
    udisks::{self, Device, Kind, human},
};
use ratatui::{
    DefaultTerminal, Frame,
    crossterm::event::{self, Event, KeyCode, KeyEvent, KeyEventKind, KeyModifiers},
    layout::{Constraint, Flex, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, Clear, List, ListItem, ListState, Paragraph, Wrap},
};
use std::{
    io,
    process::{Command, ExitStatus, Stdio},
    time::{Duration, Instant},
};
use zbus::blocking::Connection;

const TICK: Duration = Duration::from_secs(2);

enum Mode {
    Normal,
    Info(Vec<String>),
    Help,
    Passphrase { dev: String, buf: String },
}

#[derive(Clone, Copy)]
enum Action {
    Mount,
    Unmount,
    Eject,
    Open,
    UnmountAll,
    Custom(usize),
}

struct App<'a> {
    ops: Ops<'a>,
    devs: Vec<Device>,
    state: ListState,
    status: String,
    mode: Mode,
    refreshed: Instant,
    quit: bool,
}

pub fn run(conn: &Connection, cfg: &Config) -> Result<(), Err> {
    let mut app = App {
        ops: Ops { conn, cfg },
        devs: vec![],
        state: ListState::default(),
        status: "Ready".into(),
        mode: Mode::Normal,
        refreshed: Instant::now(),
        quit: false,
    };
    app.refresh()?;
    let mut terminal = ratatui::init();
    let res = app.main_loop(&mut terminal);
    ratatui::restore();
    res
}

impl App<'_> {
    fn selected(&self) -> Option<&Device> {
        self.state.selected().and_then(|i| self.devs.get(i))
    }

    fn refresh(&mut self) -> Result<(), Err> {
        let keep = self.selected().map(|d| d.dev.clone());
        let old = self.state.selected().unwrap_or(0);
        self.devs = udisks::list_devices(self.ops.conn)?;
        let idx = keep
            .and_then(|k| self.devs.iter().position(|d| d.dev == k))
            .or_else(|| (!self.devs.is_empty()).then(|| old.min(self.devs.len() - 1)));
        self.state.select(idx);
        self.refreshed = Instant::now();
        Ok(())
    }

    fn main_loop(&mut self, term: &mut DefaultTerminal) -> Result<(), Err> {
        while !self.quit {
            term.draw(|f| self.draw(f))?;
            if event::poll(Duration::from_millis(250))? {
                if let Event::Key(k) = event::read()?
                    && k.kind == KeyEventKind::Press
                {
                    self.on_key(term, k);
                }
            } else if matches!(self.mode, Mode::Normal)
                && self.refreshed.elapsed() >= TICK
                && let Err(e) = self.refresh()
            {
                self.status = format!("refresh failed: {e}");
            }
        }
        Ok(())
    }

    fn on_key(&mut self, term: &mut DefaultTerminal, key: KeyEvent) {
        let mode = std::mem::replace(&mut self.mode, Mode::Normal);
        match mode {
            Mode::Info(_) | Mode::Help => {} // any key closes
            Mode::Passphrase { dev, mut buf } => match key.code {
                KeyCode::Esc => self.status = "Cancelled".into(),
                KeyCode::Enter => {
                    if let Some(d) = self.devs.iter().find(|d| d.dev == dev).cloned() {
                        self.act(term, d, Action::Mount, Some(buf));
                    }
                }
                code => {
                    match code {
                        KeyCode::Backspace => {
                            buf.pop();
                        }
                        KeyCode::Char(c) => buf.push(c),
                        _ => {}
                    }
                    self.mode = Mode::Passphrase { dev, buf };
                }
            },
            Mode::Normal => self.on_key_normal(term, key),
        }
    }

    fn on_key_normal(&mut self, term: &mut DefaultTerminal, key: KeyEvent) {
        let n = self.devs.len();
        let cur = self.state.selected().unwrap_or(0);
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.quit = true,
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => self.quit = true,
            KeyCode::Down | KeyCode::Char('j') if n > 0 => self.state.select(Some((cur + 1) % n)),
            KeyCode::Up | KeyCode::Char('k') if n > 0 => self.state.select(Some((cur + n - 1) % n)),
            KeyCode::Home | KeyCode::Char('g') if n > 0 => self.state.select(Some(0)),
            KeyCode::End | KeyCode::Char('G') if n > 0 => self.state.select(Some(n - 1)),
            KeyCode::Char('r') => {
                self.status = match self.refresh() {
                    Ok(()) => "Refreshed".into(),
                    Err(e) => format!("refresh failed: {e}"),
                }
            }
            KeyCode::Char('?') => self.mode = Mode::Help,
            KeyCode::Char('a') => {
                if let Some(d) = self.selected().cloned() {
                    self.act(term, d, Action::UnmountAll, None);
                }
            }
            KeyCode::Char(c) => {
                let Some(d) = self.selected().cloned() else {
                    return;
                };
                match c {
                    'i' => self.mode = Mode::Info(d.info_lines()),
                    'm' => self.start_mount(term, d),
                    'u' => self.act(term, d, Action::Unmount, None),
                    'e' => self.act(term, d, Action::Eject, None),
                    'o' => self.act(term, d, Action::Open, None),
                    '1'..='9' => self.act(term, d, Action::Custom(c as usize - '1' as usize), None),
                    _ => {}
                }
            }
            KeyCode::Enter => {
                if let Some(d) = self.selected().cloned() {
                    if d.is_mounted() {
                        self.act(term, d, Action::Unmount, None);
                    } else {
                        self.start_mount(term, d);
                    }
                }
            }
            _ => {}
        }
    }

    fn start_mount(&mut self, term: &mut DefaultTerminal, d: Device) {
        if d.needs_unlock() {
            self.mode = Mode::Passphrase {
                dev: d.dev,
                buf: String::new(),
            };
        } else {
            self.act(term, d, Action::Mount, None);
        }
    }

    fn act(&mut self, term: &mut DefaultTerminal, d: Device, action: Action, pass: Option<String>) {
        let mut run = |mut cmd: Command, kind: RunKind| -> io::Result<ExitStatus> {
            if kind == RunKind::Background {
                return cmd
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status();
            }
            ratatui::restore();
            let st = cmd.status();
            if kind == RunKind::ForegroundPause {
                eprint!("\n[press Enter to return] ");
                let _ = io::stdin().read_line(&mut String::new());
            }
            *term = ratatui::init();
            let _ = term.clear(); // force a full repaint of the fresh alternate screen
            st
        };
        let res = match action {
            Action::Mount => self.ops.mount(&d, pass.as_deref(), &mut run),
            Action::Unmount => self.ops.unmount(&d, &mut run),
            Action::Eject => self.ops.eject(&d),
            Action::Open => self.ops.open(&d, &mut run),
            Action::UnmountAll => self.ops.unmount_all(&self.devs, &mut run),
            Action::Custom(n) => self.ops.custom(&d, n, &mut run),
        };
        self.status = res.unwrap_or_else(|e| format!("error: {e}"));
        if let Err(e) = self.refresh() {
            self.status = format!("{} (refresh failed: {e})", self.status);
        }
    }

    fn draw(&mut self, f: &mut Frame) {
        let [list_area, status_area, keys_area] = Layout::vertical([
            Constraint::Min(3),
            Constraint::Length(1),
            Constraint::Length(2),
        ])
        .areas(f.area());

        let items: Vec<ListItem> = self
            .devs
            .iter()
            .enumerate()
            .map(|(i, d)| ListItem::new(device_line(i, d)))
            .collect();
        let list = List::new(items)
            .block(Block::bordered().title(format!(" rsmount {} ", env!("CARGO_PKG_VERSION"))))
            .highlight_style(Style::new().add_modifier(Modifier::REVERSED));
        f.render_stateful_widget(list, list_area, &mut self.state);
        if self.devs.is_empty() {
            let r = Rect {
                x: list_area.x + 2,
                y: list_area.y + 1,
                width: list_area.width.saturating_sub(4),
                height: 1,
            };
            f.render_widget(Paragraph::new("No devices found."), r);
        }

        f.render_widget(
            Paragraph::new(self.status.as_str()).style(Style::new().fg(Color::Green)),
            status_area,
        );

        let mu = match self.selected() {
            Some(d) if d.is_mounted() => "u unmount",
            _ => "m mount",
        };
        let mut keys = format!(
            "↑↓/jk move  Enter toggle  {mu}  e eject  i info  o open  a unmount all  r refresh  ? help  q quit"
        );
        let customs: Vec<String> = self
            .ops
            .customs()
            .iter()
            .take(9)
            .enumerate()
            .map(|(i, c)| format!("{} {}", i + 1, c.desc))
            .collect();
        if !customs.is_empty() {
            keys.push_str(&format!("\n{}", customs.join("  ")));
        }
        f.render_widget(
            Paragraph::new(keys)
                .wrap(Wrap { trim: true })
                .style(Style::new().fg(Color::DarkGray)),
            keys_area,
        );

        match &self.mode {
            Mode::Normal => {}
            Mode::Info(lines) => popup(f, " Info (any key) ", lines.join("\n"), 60, lines.len() as u16 + 2),
            Mode::Help => popup(
                f,
                " Help (any key) ",
                "Enter     mount / unmount selection\nm / u     mount (unlock LUKS) / unmount (lock)\ne         eject / power off\ni         info\no         open file manager (or shell)\n1-9       custom commands from config\na         unmount all\nr         refresh (auto every 2s)\nq / Esc   quit"
                    .into(),
                64,
                12,
            ),
            Mode::Passphrase { dev, buf } => popup(f, &format!(" Passphrase for {dev} "), format!("{}\n\nEnter = unlock & mount   Esc = cancel", "*".repeat(buf.chars().count())), 56, 5),
        }
    }
}

fn device_line(i: usize, d: &Device) -> Line<'static> {
    let kind = match d.kind {
        Kind::Removable => ("R", Color::Cyan),
        Kind::Optical => ("O", Color::Magenta),
        Kind::Internal => ("I", Color::Blue),
    };
    let (dot, dot_color) = if d.is_mounted() {
        ("●", Color::Green)
    } else {
        ("○", Color::DarkGray)
    };
    let label = if d.label.is_empty() {
        "-".to_string()
    } else {
        d.label.clone()
    };
    let tail = if d.is_mounted() {
        d.mountpoint().unwrap_or_default()
    } else if d.needs_unlock() {
        "[locked]".into()
    } else {
        String::new()
    };
    Line::from(vec![
        Span::raw(format!("{:>2} ", i + 1)),
        Span::styled(kind.0, Style::new().fg(kind.1)),
        Span::raw(" "),
        Span::styled(dot, Style::new().fg(dot_color)),
        Span::raw(format!(
            " {:<10} {:<16} {:>7}  {:<10} {tail}",
            d.short(),
            label,
            human(d.size),
            d.fstype
        )),
    ])
}

fn popup(f: &mut Frame, title: &str, body: String, w: u16, h: u16) {
    let area = f.area();
    let [v] = Layout::vertical([Constraint::Length(h.min(area.height))])
        .flex(Flex::Center)
        .areas(area);
    let [r] = Layout::horizontal([Constraint::Length(w.min(area.width))])
        .flex(Flex::Center)
        .areas(v);
    f.render_widget(Clear, r);
    f.render_widget(
        Paragraph::new(body)
            .block(Block::bordered().title(title.to_string()))
            .wrap(Wrap { trim: false }),
        r,
    );
}
