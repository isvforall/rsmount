//! UDisks2 actions behind the TUI. Every external command goes through a
//! `Runner`, so the TUI can suspend itself while the command owns the terminal.
use crate::{
    config::{Config, Custom},
    hooks::{self, Ctx},
    udisks::{Bus, Device, Kind},
};
use std::{
    io,
    process::{Command, ExitStatus, Stdio},
};

pub type Err = Box<dyn std::error::Error>;
pub type Out = Result<String, Err>;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum RunKind {
    /// Non-interactive hook: output is discarded, UI stays up.
    Background,
    /// Interactive: takes over the terminal (shell, file manager).
    Foreground,
    /// Like Foreground, then waits for Enter so output can be read.
    ForegroundPause,
}

/// Runs a non-interactive command with all stdio detached. This never touches
/// the terminal, so it is safe from any thread.
pub fn run_background(mut cmd: Command) -> io::Result<ExitStatus> {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
}

/// The `Runner` for worker threads: only `Background` commands are possible
/// there, because anything else needs the terminal, which the UI thread owns.
pub fn background_only(cmd: Command, kind: RunKind) -> io::Result<ExitStatus> {
    match kind {
        RunKind::Background => run_background(cmd),
        _ => Err(io::Error::other(
            "interactive command cannot run in the background",
        )),
    }
}

pub type Runner<'a> = &'a mut dyn FnMut(Command, RunKind) -> io::Result<ExitStatus>;

pub struct Ops<'a> {
    pub conn: &'a Bus,
    pub cfg: &'a Config,
}

impl Ops<'_> {
    pub fn customs(&self) -> Vec<&Custom> {
        self.cfg.customs()
    }

    fn hook(
        &self,
        h: &Option<Vec<String>>,
        name: &str,
        d: &Device,
        mp: Option<&str>,
        run: Runner,
    ) -> String {
        run_hook(h, name, d, mp, run)
    }

    pub fn mount(&self, d: &Device, passphrase: Option<&str>, run: Runner) -> Out {
        let mp = self.conn.mount_device(d, passphrase)?;
        let mp = mp.to_string_lossy().into_owned();
        let warn = self.hook(&self.cfg.hooks.post_mount, "post_mount", d, Some(&mp), run);
        Ok(format!("{} mounted at {mp}{warn}", d.dev))
    }

    pub fn unmount(&self, d: &Device, run: Runner) -> Out {
        let mp = self.conn.unmount_device(d)?;
        let mp = mp.map(|p| p.to_string_lossy().into_owned());
        let warn = self.hook(
            &self.cfg.hooks.post_unmount,
            "post_unmount",
            d,
            mp.as_deref(),
            run,
        );
        Ok(format!("{} unmounted{warn}", d.dev))
    }

    pub fn eject(&self, d: &Device) -> Out {
        self.conn.power_off(&d.dev)?;
        Ok(format!("{} ejected / powered off", d.dev))
    }

    /// Configured file manager, or else a shell in the mountpoint.
    pub fn open(&self, d: &Device, run: Runner) -> Out {
        open_with(self.cfg, d, run)
    }

    /// `n` is 0-based among the enabled custom commands.
    pub fn custom(&self, d: &Device, n: usize, run: Runner) -> Out {
        custom_with(self.cfg, d, n, run)
    }

    /// Removable and optical media only: never internal disks (/, /home, ...).
    pub fn unmount_all(&self, devs: &[Device], run: Runner) -> Out {
        let mut msgs = vec![];
        for d in unmount_all_targets(devs) {
            msgs.push(match self.unmount(d, run) {
                Ok(m) => m,
                Err(e) => format!("{}: {e}", d.dev),
            });
        }
        Ok(if msgs.is_empty() {
            "no removable media is mounted".into()
        } else {
            msgs.join("; ")
        })
    }
}

// The logic below needs no D-Bus connection, so it lives in free functions
// that the unit tests can call directly.

/// Hook failures are reported but never undo the operation.
fn run_hook(
    h: &Option<Vec<String>>,
    name: &str,
    d: &Device,
    mp: Option<&str>,
    run: Runner,
) -> String {
    let Some(argv) = h else { return String::new() };
    let ctx = Ctx {
        dev: &d.dev,
        mountpoint: mp,
    };
    match hooks::command(argv, &ctx).and_then(|c| run(c, RunKind::Background)) {
        Ok(st) if !st.success() => format!(" ({name} hook exited with {st})"),
        Err(e) => format!(" ({name} hook failed: {e})"),
        _ => String::new(),
    }
}

fn open_with(cfg: &Config, d: &Device, run: Runner) -> Out {
    let mp = d.mountpoints.first().ok_or("not mounted")?;
    let mps = mp.to_string_lossy();
    let cmd = match &cfg.hooks.filemanager {
        Some(fm) => hooks::command(
            fm,
            &Ctx {
                dev: &d.dev,
                mountpoint: Some(&mps),
            },
        )?,
        None => {
            let mut c = Command::new(std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into()));
            c.current_dir(mp);
            c
        }
    };
    run(cmd, RunKind::Foreground)?;
    Ok(format!("closed {}", mps))
}

fn custom_with(cfg: &Config, d: &Device, n: usize, run: Runner) -> Out {
    let customs = cfg.customs();
    let c = customs.get(n).ok_or("no such custom command")?;
    let mp = d.mountpoint();
    let cmd = hooks::command(
        &c.command,
        &Ctx {
            dev: &d.dev,
            mountpoint: mp.as_deref(),
        },
    )?;
    let st = run(cmd, RunKind::ForegroundPause)?;
    Ok(if st.success() {
        format!("{}: done", c.desc)
    } else {
        format!("{}: exited with {st}", c.desc)
    })
}

/// What "unmount all" acts on: mounted removable and optical media, never
/// internal disks (/, /home, ...).
fn unmount_all_targets(devs: &[Device]) -> impl Iterator<Item = &Device> {
    devs.iter()
        .filter(|d| d.is_mounted() && d.kind != Kind::Internal)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::process::ExitStatusExt, path::PathBuf};

    /// What a `Runner` was asked to run.
    #[derive(Debug, PartialEq)]
    struct Call {
        argv: Vec<String>,
        dir: Option<PathBuf>,
        kind: RunKind,
    }

    fn call(cmd: &Command, kind: RunKind) -> Call {
        Call {
            argv: std::iter::once(cmd.get_program())
                .chain(cmd.get_args())
                .map(|a| a.to_string_lossy().into_owned())
                .collect(),
            dir: cmd.get_current_dir().map(PathBuf::from),
            kind,
        }
    }

    /// Exit status of a process that exited with `code`.
    fn exited(code: i32) -> ExitStatus {
        ExitStatus::from_raw(code << 8)
    }

    fn argv(v: &[&str]) -> Option<Vec<String>> {
        Some(v.iter().map(|s| s.to_string()).collect())
    }

    fn cfg(toml: &str) -> Config {
        toml::from_str(toml).unwrap()
    }

    // ---- hooks ----------------------------------------------------------

    #[test]
    fn no_hook_configured_is_silent_and_runs_nothing() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &[]);
        let mut ran = false;
        let mut run = |_: Command, _: RunKind| {
            ran = true;
            Ok(exited(0))
        };
        assert_eq!(run_hook(&None, "post_mount", &d, None, &mut run), "");
        assert!(!ran);
    }

    #[test]
    fn hook_runs_in_the_background_with_placeholders_expanded() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &[]);
        let mut calls = vec![];
        let mut run = |c: Command, k: RunKind| {
            calls.push(call(&c, k));
            Ok(exited(0))
        };
        let hook = argv(&["notify-send", "Mounted", "{dev} at {mountpoint}"]);
        let msg = run_hook(
            &hook,
            "post_mount",
            &d,
            Some("/run/media/me/STICK"),
            &mut run,
        );
        assert_eq!(msg, "");
        assert_eq!(
            calls,
            [Call {
                argv: vec![
                    "notify-send".into(),
                    "Mounted".into(),
                    "/dev/sdb1 at /run/media/me/STICK".into()
                ],
                dir: None,
                kind: RunKind::Background,
            }]
        );
    }

    #[test]
    fn failing_hook_is_reported_not_fatal() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &[]);
        let mut run = |_: Command, _: RunKind| Ok(exited(3));
        let msg = run_hook(&argv(&["false"]), "post_mount", &d, None, &mut run);
        assert_eq!(msg, " (post_mount hook exited with exit status: 3)");
    }

    #[test]
    fn hook_that_cannot_start_is_reported() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &[]);
        let mut run = |_: Command, _: RunKind| Err(io::Error::other("no such program"));
        let msg = run_hook(&argv(&["nope"]), "post_unmount", &d, None, &mut run);
        assert_eq!(msg, " (post_unmount hook failed: no such program)");
    }

    #[test]
    fn empty_hook_is_reported_without_running_anything() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &[]);
        let mut run = |_: Command, _: RunKind| panic!("must not run");
        let msg = run_hook(&Some(vec![]), "post_mount", &d, None, &mut run);
        assert_eq!(msg, " (post_mount hook failed: empty command)");
    }

    // ---- open -----------------------------------------------------------

    #[test]
    fn open_needs_a_mounted_device() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &[]);
        let mut run = |_: Command, _: RunKind| panic!("must not run");
        let err = open_with(&Config::default(), &d, &mut run).unwrap_err();
        assert_eq!(err.to_string(), "not mounted");
    }

    #[test]
    fn open_uses_the_configured_file_manager() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &["/run/media/me/STICK"]);
        let c = cfg("[hooks]\nfilemanager = [\"xdg-open\", \"{mountpoint}\"]\n");
        let mut calls = vec![];
        let mut run = |cmd: Command, k: RunKind| {
            calls.push(call(&cmd, k));
            Ok(exited(0))
        };
        let msg = open_with(&c, &d, &mut run).unwrap();
        assert_eq!(msg, "closed /run/media/me/STICK");
        assert_eq!(
            calls,
            [Call {
                argv: vec!["xdg-open".into(), "/run/media/me/STICK".into()],
                dir: None,
                kind: RunKind::Foreground,
            }]
        );
    }

    #[test]
    fn open_without_a_file_manager_starts_a_shell_in_the_mountpoint() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &["/run/media/me/STICK"]);
        let mut calls = vec![];
        let mut run = |cmd: Command, k: RunKind| {
            calls.push(call(&cmd, k));
            Ok(exited(0))
        };
        open_with(&Config::default(), &d, &mut run).unwrap();
        let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into());
        assert_eq!(
            calls,
            [Call {
                argv: vec![shell],
                dir: Some(PathBuf::from("/run/media/me/STICK")),
                kind: RunKind::Foreground,
            }]
        );
    }

    #[test]
    fn open_reports_a_file_manager_that_cannot_start() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &["/mnt/x"]);
        let c = cfg("[hooks]\nfilemanager = [\"nope\"]\n");
        let mut run = |_: Command, _: RunKind| Err(io::Error::other("not found"));
        let err = open_with(&c, &d, &mut run).unwrap_err();
        assert_eq!(err.to_string(), "not found");
    }

    // ---- custom commands ------------------------------------------------

    const CUSTOMS: &str = r#"
        [[custom]]
        desc = "hidden"
        command = ["h"]
        show = false
        [[custom]]
        desc = "Remount read-only"
        command = ["mount", "-o", "remount,ro", "{dev}"]
        [[custom]]
        desc = "Scan"
        command = ["scan", "{mountpoint}"]
    "#;

    #[test]
    fn custom_keys_count_only_the_commands_that_are_shown() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &["/mnt/x"]);
        let c = cfg(CUSTOMS);
        let mut ran = vec![];
        let mut run = |cmd: Command, k: RunKind| {
            ran.push(call(&cmd, k).argv[0].clone());
            Ok(exited(0))
        };
        // Key 1 is the first *shown* command, even though a hidden one is listed before it.
        assert_eq!(
            custom_with(&c, &d, 0, &mut run).unwrap(),
            "Remount read-only: done"
        );
        assert_eq!(custom_with(&c, &d, 1, &mut run).unwrap(), "Scan: done");
        assert_eq!(ran, ["mount", "scan"]);
    }

    #[test]
    fn custom_out_of_range_is_an_error() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &["/mnt/x"]);
        let mut run = |_: Command, _: RunKind| panic!("must not run");
        let err = custom_with(&cfg(CUSTOMS), &d, 2, &mut run).unwrap_err();
        assert_eq!(err.to_string(), "no such custom command");
        let err = custom_with(&Config::default(), &d, 0, &mut run).unwrap_err();
        assert_eq!(err.to_string(), "no such custom command");
    }

    #[test]
    fn custom_waits_for_enter_and_expands_placeholders() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &["/mnt/x"]);
        let mut calls = vec![];
        let mut run = |cmd: Command, k: RunKind| {
            calls.push(call(&cmd, k));
            Ok(exited(0))
        };
        custom_with(&cfg(CUSTOMS), &d, 1, &mut run).unwrap();
        assert_eq!(calls[0].argv, ["scan", "/mnt/x"]);
        assert_eq!(calls[0].kind, RunKind::ForegroundPause);
    }

    #[test]
    fn custom_on_an_unmounted_device_expands_mountpoint_to_nothing() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &[]);
        let mut seen = vec![];
        let mut run = |cmd: Command, k: RunKind| {
            seen.push(call(&cmd, k).argv);
            Ok(exited(0))
        };
        custom_with(&cfg(CUSTOMS), &d, 1, &mut run).unwrap();
        assert_eq!(seen[0], ["scan", ""]);
    }

    #[test]
    fn custom_reports_a_nonzero_exit() {
        let d = Device::fake("/dev/sdb1", Kind::Removable, &["/mnt/x"]);
        let mut run = |_: Command, _: RunKind| Ok(exited(2));
        let msg = custom_with(&cfg(CUSTOMS), &d, 0, &mut run).unwrap();
        assert_eq!(msg, "Remount read-only: exited with exit status: 2");
    }

    // ---- unmount all ----------------------------------------------------

    #[test]
    fn unmount_all_never_touches_internal_disks_or_unmounted_ones() {
        let devs = [
            Device::fake("/dev/sda2", Kind::Internal, &["/"]),
            Device::fake("/dev/sda3", Kind::Internal, &["/home"]),
            Device::fake("/dev/sdb1", Kind::Removable, &["/run/media/me/STICK"]),
            Device::fake("/dev/sdb2", Kind::Removable, &[]),
            Device::fake("/dev/sr0", Kind::Optical, &["/run/media/me/DISC"]),
        ];
        let got: Vec<_> = unmount_all_targets(&devs).map(|d| d.dev.as_str()).collect();
        assert_eq!(got, ["/dev/sdb1", "/dev/sr0"]);
    }

    #[test]
    fn unmount_all_with_nothing_mounted_has_no_targets() {
        let devs = [Device::fake("/dev/sdb1", Kind::Removable, &[])];
        assert_eq!(unmount_all_targets(&devs).count(), 0);
        assert_eq!(unmount_all_targets(&[]).count(), 0);
    }

    // ---- background runners --------------------------------------------

    #[test]
    fn background_only_runs_background_commands() {
        assert!(
            background_only(Command::new("true"), RunKind::Background)
                .unwrap()
                .success()
        );
        let st = background_only(Command::new("false"), RunKind::Background).unwrap();
        assert!(!st.success());
    }

    #[test]
    fn background_only_refuses_anything_that_needs_the_terminal() {
        for kind in [RunKind::Foreground, RunKind::ForegroundPause] {
            let err = background_only(Command::new("true"), kind).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::Other);
        }
    }

    #[test]
    fn run_background_reports_a_missing_program() {
        let err = run_background(Command::new("/nonexistent/rsmount-test")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::NotFound);
    }
}
