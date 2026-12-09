//! Classic bashmount-style menu: numbered devices, type e.g. `2m` to mount
//! device 2, or `2` to open its sub-menu.
use crate::{
    config::Config,
    ops::{Err, Ops, RunKind},
    udisks::{self, Device, Kind, human},
};
use std::{
    io::{self, IsTerminal, Write},
    process::{Command, ExitStatus},
};
use zbus::blocking::Connection;

struct Style {
    blue: &'static str,
    green: &'static str,
    red: &'static str,
    bold: &'static str,
    off: &'static str,
}

fn style() -> Style {
    if io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none() {
        Style {
            blue: "\x1b[1;34m",
            green: "\x1b[1;32m",
            red: "\x1b[1;31m",
            bold: "\x1b[1m",
            off: "\x1b[0m",
        }
    } else {
        Style {
            blue: "",
            green: "",
            red: "",
            bold: "",
            off: "",
        }
    }
}

fn runner(mut cmd: Command, kind: RunKind) -> io::Result<ExitStatus> {
    let st = cmd.status();
    if kind == RunKind::ForegroundPause {
        pause();
    }
    st
}

fn pause() {
    print!("\n[press Enter to continue] ");
    let _ = io::stdout().flush();
    let _ = io::stdin().read_line(&mut String::new());
}

/// None on EOF.
fn prompt(text: &str) -> Result<Option<String>, Err> {
    print!("{text}");
    io::stdout().flush()?;
    let mut s = String::new();
    Ok((io::stdin().read_line(&mut s)? > 0).then(|| s.trim().to_string()))
}

fn clear() {
    if io::stdout().is_terminal() {
        print!("\x1b[2J\x1b[H");
    }
    println!("rsmount {}\n", env!("CARGO_PKG_VERSION"));
}

fn line(s: &Style, i: usize, d: &Device) -> String {
    let state = match (d.is_mounted(), d.needs_unlock()) {
        (true, _) => format!(
            "{}[{}]{}",
            s.green,
            d.mountpoint().unwrap_or_default(),
            s.off
        ),
        (_, true) => format!("{}[locked]{}", s.red, s.off),
        _ => String::new(),
    };
    let label = if d.label.is_empty() {
        "-".into()
    } else {
        d.label.clone()
    };
    format!(
        "{}{i:>2}{}) {:<10} {:<16} {:>7}  {:<10} {state}",
        s.blue,
        s.off,
        d.short(),
        label,
        human(d.size),
        d.fstype
    )
}

fn main_screen(devs: &[Device], note: &str) {
    let s = style();
    clear();
    let mut idx = 0;
    for kind in [Kind::Removable, Kind::Optical, Kind::Internal] {
        let group: Vec<&Device> = devs.iter().filter(|d| d.kind == kind).collect();
        if group.is_empty() {
            continue;
        }
        println!("{:=^53}\n", format!(" {} ", kind.title()));
        for d in group {
            idx += 1;
            println!("{}", line(&s, idx, d));
        }
        println!();
    }
    if devs.is_empty() {
        println!("No devices found.\n");
    }
    println!("{:=^53}\n", " COMMANDS ");
    println!(
        " {b}e{o}: eject  {b}i{o}: info  {b}m{o}: mount  {b}o{o}: open  {b}u{o}: unmount",
        b = s.blue,
        o = s.off
    );
    println!(
        " {b}a{o}: unmount all  {b}r{o}: refresh  {b}q{o}: quit  {b}?{o}: help\n",
        b = s.blue,
        o = s.off
    );
    if !note.is_empty() {
        println!("{}==>{} {note}\n", s.green, s.off);
    }
}

fn help() {
    let s = style();
    clear();
    println!(
        "{}Select a device by number to open its menu, or type the number plus a",
        s.bold
    );
    println!(
        "command letter to act directly, e.g. {}2m{}{} mounts device 2.{}",
        s.blue, s.off, s.bold, s.off
    );
    println!("\n  m mount (unlocks LUKS first)   u unmount (locks LUKS again)");
    println!("  e eject / power off            i info      o open");
    println!("  a unmount all                  r refresh   q quit");
    println!("\nIn a device menu, digits 1-9 run your custom commands.");
    pause();
}

fn apply(ops: &Ops, d: &Device, cmd: &str) -> Result<String, Err> {
    let mut run = runner;
    match cmd {
        "m" => {
            let pass = if d.needs_unlock() {
                Some(rpassword::prompt_password(format!(
                    "Passphrase for {}: ",
                    d.dev
                ))?)
            } else {
                None
            };
            ops.mount(d, pass.as_deref(), &mut run)
        }
        "u" => ops.unmount(d, &mut run),
        "e" => ops.eject(d),
        "o" => ops.open(d, &mut run),
        "i" => {
            clear();
            d.info_lines().iter().for_each(|l| println!("{l}"));
            pause();
            Ok(String::new())
        }
        n if n.len() == 1 && n.chars().all(|c| ('1'..='9').contains(&c)) => {
            ops.custom(d, n.parse::<usize>()? - 1, &mut run)
        }
        _ => Err("Invalid command. Type ? for help.".into()),
    }
}

fn note_of(r: Result<String, Err>) -> String {
    r.unwrap_or_else(|e| format!("ERROR: {e}"))
}

fn submenu(ops: &Ops, dev: &str) -> Result<(), Err> {
    let s = style();
    let mut note = String::new();
    loop {
        let devs = udisks::list_devices(ops.conn)?;
        let Some(d) = devs.iter().find(|d| d.dev == dev) else {
            return Ok(());
        };
        clear();
        println!("{:=^53}\n", " DEVICE MENU ");
        d.info_lines().iter().for_each(|l| println!(" {l}"));
        println!("\n{:=^53}\n", " COMMANDS ");
        let mu = if d.is_mounted() {
            ("u", "unmount")
        } else {
            ("m", "mount")
        };
        println!(
            " {b}e{o}: eject  {b}i{o}: info  {b}{}{o}: {}  {b}o{o}: open",
            mu.0,
            mu.1,
            b = s.blue,
            o = s.off
        );
        let customs = ops.customs();
        if !customs.is_empty() {
            let items: Vec<String> = customs
                .iter()
                .take(9)
                .enumerate()
                .map(|(i, c)| format!("{}{}{}: {}", s.blue, i + 1, s.off, c.desc))
                .collect();
            println!(" {}", items.join("  "));
        }
        println!(
            " {b}b{o}: back  {b}r{o}: refresh  {b}q{o}: quit\n",
            b = s.blue,
            o = s.off
        );
        if !note.is_empty() {
            println!("{}==>{} {note}\n", s.green, s.off);
            note.clear();
        }
        let Some(cmd) = prompt("Command: ")? else {
            return Ok(());
        };
        match cmd.as_str() {
            "" | "r" => {}
            "b" => return Ok(()),
            "q" => std::process::exit(0),
            c => note = note_of(apply(ops, d, c)),
        }
    }
}

pub fn run(conn: &Connection, cfg: &Config) -> Result<(), Err> {
    let ops = Ops { conn, cfg };
    let mut note = String::new();
    loop {
        let devs = udisks::list_devices(conn)?;
        main_screen(&devs, &note);
        note.clear();
        let Some(input) = prompt("Command: ")? else {
            return Ok(());
        };
        match input.as_str() {
            "" | "r" => continue,
            "q" => return Ok(()),
            "?" => help(),
            "a" => note = note_of(ops.unmount_all(&devs, &mut runner)),
            _ => {
                // devices are numbered in display order (grouped by kind)
                let ordered: Vec<&Device> = [Kind::Removable, Kind::Optical, Kind::Internal]
                    .iter()
                    .flat_map(|k| devs.iter().filter(move |d| d.kind == *k))
                    .collect();
                let digits: String = input.chars().take_while(|c| c.is_ascii_digit()).collect();
                let rest = &input[digits.len()..];
                let Some(d) = digits
                    .parse::<usize>()
                    .ok()
                    .and_then(|n| n.checked_sub(1))
                    .and_then(|i| ordered.get(i))
                else {
                    note = "Invalid command. Type ? for help.".into();
                    continue;
                };
                if rest.is_empty() {
                    submenu(&ops, &d.dev)?;
                } else {
                    note = note_of(apply(&ops, d, rest));
                }
            }
        }
    }
}
