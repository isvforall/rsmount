//! Frontend-independent actions. Every external command goes through a
//! `Runner`, so a TUI can suspend itself and a plain menu can just spawn.
use crate::{
    config::{Config, Custom},
    hooks::{self, Ctx},
    udisks::{self, Device, Kind},
};
use std::{
    io,
    process::{Command, ExitStatus},
};
use zbus::blocking::Connection;

pub type Err = Box<dyn std::error::Error>;
pub type Out = Result<String, Err>;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RunKind {
    /// Non-interactive hook: output is discarded, UI stays up.
    Background,
    /// Interactive: takes over the terminal (shell, file manager).
    Foreground,
    /// Like Foreground, then waits for Enter so output can be read.
    ForegroundPause,
}

pub type Runner<'a> = &'a mut dyn FnMut(Command, RunKind) -> io::Result<ExitStatus>;

pub struct Ops<'a> {
    pub conn: &'a Connection,
    pub cfg: &'a Config,
}

impl Ops<'_> {
    pub fn customs(&self) -> Vec<&Custom> {
        self.cfg.custom.iter().filter(|c| c.show).collect()
    }

    /// Hook failures are reported but never undo the operation.
    fn hook(
        &self,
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

    pub fn mount(&self, d: &Device, passphrase: Option<&str>, run: Runner) -> Out {
        let mp = udisks::mount_device(self.conn, d, passphrase)?;
        let mp = mp.to_string_lossy().into_owned();
        let warn = self.hook(&self.cfg.hooks.post_mount, "post_mount", d, Some(&mp), run);
        Ok(format!("{} mounted at {mp}{warn}", d.dev))
    }

    pub fn unmount(&self, d: &Device, run: Runner) -> Out {
        let mp = udisks::unmount_device(self.conn, d)?;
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
        udisks::power_off(self.conn, &d.dev)?;
        Ok(format!("{} ejected / powered off", d.dev))
    }

    /// Configured file manager, or (like bashmount) a shell in the mountpoint.
    pub fn open(&self, d: &Device, run: Runner) -> Out {
        let mp = d.mountpoints.first().ok_or("not mounted")?;
        let mps = mp.to_string_lossy();
        let cmd = match &self.cfg.hooks.filemanager {
            Some(fm) => hooks::command(
                fm,
                &Ctx {
                    dev: &d.dev,
                    mountpoint: Some(&mps),
                },
            )?,
            None => {
                let mut c =
                    Command::new(std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into()));
                c.current_dir(mp);
                c
            }
        };
        run(cmd, RunKind::Foreground)?;
        Ok(format!("closed {}", mps))
    }

    /// `n` is 0-based among the enabled custom commands.
    pub fn custom(&self, d: &Device, n: usize, run: Runner) -> Out {
        let customs = self.customs();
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

    /// Removable and optical media only: never internal disks (/, /home, ...).
    pub fn unmount_all(&self, devs: &[Device], run: Runner) -> Out {
        let mut msgs = vec![];
        for d in devs
            .iter()
            .filter(|d| d.is_mounted() && d.kind != Kind::Internal)
        {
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
