//! ratatui frontend. External commands suspend the UI (leave the alternate
//! screen, disable raw mode) and restore it afterwards.
//!
//! D-Bus calls can be slow (a polkit prompt, a spun-down disk, a big flush on
//! unmount), so nothing that talks to UDisks2 runs on the UI thread: mount,
//! unmount, eject, unmount-all and the device refresh run on short-lived worker
//! threads and report back over a channel. Commands that need the terminal
//! (file manager, shell, custom commands) stay on the UI thread, since they
//! take the screen over anyway.
use crate::{
    config::Config,
    ops::{Err, Ops, RunKind, background_only, run_background},
    udisks::{Bus, Device, Kind, human},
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
    panic::{AssertUnwindSafe, catch_unwind},
    process::{Command, ExitStatus},
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};

const TICK: Duration = Duration::from_secs(2);
/// Event-poll timeout while idle, and while something is in flight (so the
/// spinner animates and results show up promptly).
const IDLE_POLL: Duration = Duration::from_millis(250);
const ACTIVE_POLL: Duration = Duration::from_millis(80);
const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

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

/// Why a device refresh was started; decides how its result is reported.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Why {
    /// Periodic: silent unless it fails.
    Tick,
    /// The `r` key: reports "Refreshed".
    Manual,
    /// Follows an operation: a failure is appended to the operation's result.
    AfterOp,
}

/// Results sent from worker threads to the UI thread. Errors are already
/// strings, since `Box<dyn Error>` is not `Send`.
enum Msg {
    /// An operation finished. The worker re-lists the devices right after it,
    /// so the status line and the list change together, never one before the other.
    Done {
        res: Result<String, String>,
        devs: Result<Vec<Device>, String>,
    },
    Devices {
        seq: u64,
        why: Why,
        res: Result<Vec<Device>, String>,
    },
}

struct App<'a> {
    ops: Ops<'a>,
    devs: Vec<Device>,
    state: ListState,
    status: String,
    mode: Mode,
    refreshed: Instant,
    quit: bool,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    /// The operation currently running on a worker thread, and since when.
    busy: Option<(String, Instant)>,
    /// `q` was pressed during an operation: quit as soon as it finishes.
    quit_when_idle: bool,
    /// Refreshes are numbered so a slow, older one never overwrites a newer list.
    refresh_seq: u64,
    applied_seq: u64,
    refreshes_in_flight: u32,
}

pub fn run(conn: &Bus, cfg: &Config) -> Result<(), Err> {
    let (tx, rx) = mpsc::channel();
    let mut app = App {
        ops: Ops { conn, cfg },
        devs: vec![],
        state: ListState::default(),
        status: "Ready".into(),
        mode: Mode::Normal,
        refreshed: Instant::now(),
        quit: false,
        tx,
        rx,
        busy: None,
        quit_when_idle: false,
        refresh_seq: 0,
        applied_seq: 0,
        refreshes_in_flight: 0,
    };
    // Synchronous on purpose: a failure here should end the program with an
    // error message before the UI takes over the terminal.
    app.apply_devices(conn.list_devices()?);
    let mut terminal = ratatui::init();
    let res = app.main_loop(&mut terminal);
    ratatui::restore();
    res
}

impl App<'_> {
    fn selected(&self) -> Option<&Device> {
        self.state.selected().and_then(|i| self.devs.get(i))
    }

    fn apply_devices(&mut self, devs: Vec<Device>) {
        let keep = self.selected().map(|d| d.dev.clone());
        let old = self.state.selected().unwrap_or(0);
        self.devs = devs;
        let idx = keep
            .and_then(|k| self.devs.iter().position(|d| d.dev == k))
            .or_else(|| (!self.devs.is_empty()).then(|| old.min(self.devs.len() - 1)));
        self.state.select(idx);
    }

    /// Runs `work` on a worker thread and sends its message back. If the work
    /// panics, `fallback` is sent instead, so the UI never waits forever.
    fn spawn(&self, fallback: Msg, work: impl FnOnce() -> Msg + Send + 'static) {
        let tx = self.tx.clone();
        thread::spawn(move || {
            let msg = catch_unwind(AssertUnwindSafe(work)).unwrap_or(fallback);
            let _ = tx.send(msg); // the receiver is gone only when we are quitting
        });
    }

    fn start_refresh(&mut self, why: Why) {
        self.refresh_seq += 1;
        self.refreshes_in_flight += 1;
        self.refreshed = Instant::now();
        let seq = self.refresh_seq;
        let bus = self.ops.conn.clone();
        self.spawn(
            Msg::Devices {
                seq,
                why,
                res: Err("device listing panicked".to_string()),
            },
            move || Msg::Devices {
                seq,
                why,
                res: bus.list_devices().map_err(|e| e.to_string()),
            },
        );
    }

    fn on_msg(&mut self, msg: Msg) {
        match msg {
            Msg::Done { res, devs } => {
                self.busy = None;
                self.status = res.unwrap_or_else(|e| format!("error: {e}"));
                match devs {
                    Ok(devs) => {
                        // Newer than any refresh already in flight, which would
                        // show a state from before this operation finished.
                        self.applied_seq = self.refresh_seq;
                        self.apply_devices(devs);
                    }
                    Err(e) => self.status = format!("{} (refresh failed: {e})", self.status),
                }
                self.refreshed = Instant::now();
                if self.quit_when_idle {
                    self.quit = true;
                }
            }
            Msg::Devices { seq, why, res } => {
                self.refreshes_in_flight = self.refreshes_in_flight.saturating_sub(1);
                match res {
                    Ok(devs) => {
                        if seq > self.applied_seq {
                            self.applied_seq = seq;
                            self.apply_devices(devs);
                        }
                        if why == Why::Manual {
                            self.status = "Refreshed".into();
                        }
                    }
                    Err(e) if why == Why::AfterOp => {
                        self.status = format!("{} (refresh failed: {e})", self.status);
                    }
                    Err(e) => self.status = format!("refresh failed: {e}"),
                }
            }
        }
    }

    fn main_loop(&mut self, term: &mut DefaultTerminal) -> Result<(), Err> {
        while !self.quit {
            term.draw(|f| self.draw(f))?;
            let active = self.busy.is_some() || self.refreshes_in_flight > 0;
            let wait = if active { ACTIVE_POLL } else { IDLE_POLL };
            if event::poll(wait)?
                && let Event::Key(k) = event::read()?
                && k.kind == KeyEventKind::Press
            {
                self.on_key(term, k);
            }
            while let Ok(msg) = self.rx.try_recv() {
                self.on_msg(msg);
            }
            // Not during an operation: its own refresh follows it, and a
            // listing taken halfway through would only show a half-done state.
            if matches!(self.mode, Mode::Normal)
                && self.busy.is_none()
                && self.refreshes_in_flight == 0
                && self.refreshed.elapsed() >= TICK
            {
                self.start_refresh(Why::Tick);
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

    /// `q` / Esc. During an operation, quitting would abandon it halfway (and
    /// skip its hooks), so wait for it; Ctrl-C quits at once.
    fn request_quit(&mut self) {
        if self.busy.is_some() {
            self.quit_when_idle = true; // the status line says so while busy
        } else {
            self.quit = true;
        }
    }

    fn on_key_normal(&mut self, term: &mut DefaultTerminal, key: KeyEvent) {
        let n = self.devs.len();
        let cur = self.state.selected().unwrap_or(0);
        match key.code {
            KeyCode::Char('q') | KeyCode::Esc => self.request_quit(),
            KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => self.quit = true,
            KeyCode::Down | KeyCode::Char('j') if n > 0 => self.state.select(Some((cur + 1) % n)),
            KeyCode::Up | KeyCode::Char('k') if n > 0 => self.state.select(Some((cur + n - 1) % n)),
            KeyCode::Home | KeyCode::Char('g') if n > 0 => self.state.select(Some(0)),
            KeyCode::End | KeyCode::Char('G') if n > 0 => self.state.select(Some(n - 1)),
            KeyCode::Char('r') => self.start_refresh(Why::Manual),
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
        if self.is_busy() {
            return;
        }
        if d.needs_unlock() {
            self.mode = Mode::Passphrase {
                dev: d.dev,
                buf: String::new(),
            };
        } else {
            self.act(term, d, Action::Mount, None);
        }
    }

    /// One operation at a time; the spinner on the status line shows which.
    fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    fn act(&mut self, term: &mut DefaultTerminal, d: Device, action: Action, pass: Option<String>) {
        if self.is_busy() {
            return;
        }
        match action {
            Action::Open | Action::Custom(_) => self.act_on_terminal(term, d, action),
            _ => self.act_in_background(d, action, pass),
        }
    }

    /// Mount / unmount / eject / unmount-all, on a worker thread.
    fn act_in_background(&mut self, d: Device, action: Action, pass: Option<String>) {
        let what = match action {
            Action::Mount if d.needs_unlock() => format!("unlocking and mounting {}", d.short()),
            Action::Mount => format!("mounting {}", d.short()),
            Action::Unmount => format!("unmounting {}", d.short()),
            Action::Eject => format!("ejecting {}", d.short()),
            Action::UnmountAll => "unmounting all removable media".to_string(),
            Action::Open | Action::Custom(_) => return, // not a background action
        };
        self.busy = Some((what, Instant::now()));
        let bus = self.ops.conn.clone();
        let cfg = self.ops.cfg.clone();
        let devs = if matches!(action, Action::UnmountAll) {
            self.devs.clone()
        } else {
            vec![]
        };
        self.spawn(
            Msg::Done {
                res: Err("operation panicked".to_string()),
                devs: Err("skipped".to_string()),
            },
            move || {
                let ops = Ops {
                    conn: &bus,
                    cfg: &cfg,
                };
                let mut run = background_only;
                let res = match action {
                    Action::Mount => ops.mount(&d, pass.as_deref(), &mut run),
                    Action::Unmount => ops.unmount(&d, &mut run),
                    Action::Eject => ops.eject(&d),
                    Action::UnmountAll => ops.unmount_all(&devs, &mut run),
                    Action::Open | Action::Custom(_) => Err("not a background action".into()),
                };
                Msg::Done {
                    res: res.map_err(|e| e.to_string()),
                    devs: bus.list_devices().map_err(|e| e.to_string()),
                }
            },
        );
    }

    /// File manager, shell and custom commands: they take over the terminal,
    /// so there is no UI left to keep responsive. Runs on this thread.
    fn act_on_terminal(&mut self, term: &mut DefaultTerminal, d: Device, action: Action) {
        let mut run = |cmd: Command, kind: RunKind| -> io::Result<ExitStatus> {
            if kind == RunKind::Background {
                return run_background(cmd);
            }
            let mut cmd = cmd;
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
            Action::Open => self.ops.open(&d, &mut run),
            Action::Custom(n) => self.ops.custom(&d, n, &mut run),
            _ => return, // handled in the background
        };
        self.status = res.unwrap_or_else(|e| format!("error: {e}"));
        self.start_refresh(Why::AfterOp);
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

        let status = match &self.busy {
            Some((what, since)) => {
                let frame = (since.elapsed().as_millis() / 80) as usize % SPINNER.len();
                let hint = if self.quit_when_idle {
                    "  (quitting when done, Ctrl-C quits now)"
                } else {
                    ""
                };
                Paragraph::new(format!("{} {what}…{hint}", SPINNER[frame]))
                    .style(Style::new().fg(Color::Yellow))
            }
            None => Paragraph::new(self.status.as_str()).style(Style::new().fg(Color::Green)),
        };
        f.render_widget(status, status_area);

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

#[cfg(test)]
mod tests {
    use super::*;

    fn text(line: &Line) -> String {
        line.spans.iter().map(|s| s.content.as_ref()).collect()
    }

    fn span<'a>(line: &'a Line, content: &str) -> &'a Span<'a> {
        line.spans
            .iter()
            .find(|s| s.content == content)
            .unwrap_or_else(|| panic!("no span {content:?} in {:?}", text(line)))
    }

    #[test]
    fn rows_are_numbered_from_one() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &[]);
        assert!(text(&device_line(0, &d)).starts_with(" 1 "));
        assert!(text(&device_line(11, &d)).starts_with("12 "));
    }

    #[test]
    fn kind_letter_and_colour() {
        for (kind, letter, colour) in [
            (Kind::Removable, "R", Color::Cyan),
            (Kind::Optical, "O", Color::Magenta),
            (Kind::Internal, "I", Color::Blue),
        ] {
            let line = device_line(0, &Device::fake("/dev/x1", kind, &[]));
            assert_eq!(span(&line, letter).style.fg, Some(colour));
        }
    }

    #[test]
    fn a_mounted_device_shows_a_green_dot_and_its_mountpoint() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &["/run/media/me/STICK"]);
        let line = device_line(0, &d);
        assert_eq!(span(&line, "●").style.fg, Some(Color::Green));
        assert!(text(&line).ends_with("/run/media/me/STICK"));
    }

    #[test]
    fn an_unmounted_device_shows_a_grey_dot_and_no_mountpoint() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &[]);
        let line = device_line(0, &d);
        assert_eq!(span(&line, "○").style.fg, Some(Color::DarkGray));
        assert!(!text(&line).contains("/run/media"));
        assert!(!text(&line).contains("[locked]"));
    }

    #[test]
    fn a_locked_container_is_marked_locked() {
        let mut d = Device::fake("/dev/sdc1", Kind::Removable, &[]);
        d.encrypted = true;
        assert!(text(&device_line(0, &d)).ends_with("[locked]"));
    }

    #[test]
    fn an_unlocked_unmounted_container_is_not_marked_locked() {
        let mut d = Device::fake("/dev/sdc1", Kind::Removable, &[]);
        d.encrypted = true;
        d.cleartext = Some(d.obj.clone());
        assert!(!text(&device_line(0, &d)).contains("[locked]"));
    }

    #[test]
    fn label_size_and_filesystem_are_shown_and_an_empty_label_is_a_dash() {
        let mut d = Device::fake("/dev/sdb1", Kind::Removable, &[]);
        d.size = 15 << 30;
        let t = text(&device_line(0, &d));
        assert!(t.contains("sdb1"));
        assert!(t.contains(" - "), "empty label shows as '-': {t:?}");
        assert!(t.contains("15.0G"));
        assert!(t.contains("ext4"));
        d.label = "STICK".into();
        assert!(text(&device_line(0, &d)).contains("STICK"));
    }
}
