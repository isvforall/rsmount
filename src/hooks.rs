use std::{
    io,
    process::{Command, ExitStatus},
};

pub struct Ctx<'a> {
    pub dev: &'a str,
    pub mountpoint: Option<&'a str>,
}

fn expand(arg: &str, c: &Ctx) -> String {
    arg.replace("{dev}", c.dev)
        .replace("{mountpoint}", c.mountpoint.unwrap_or(""))
}

/// Builds the command (argv run directly, no shell) with placeholders expanded.
pub fn command(argv: &[String], c: &Ctx) -> io::Result<Command> {
    let (prog, rest) = argv
        .split_first()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty command"))?;
    let mut cmd = Command::new(prog);
    cmd.args(rest.iter().map(|a| expand(a, c)));
    Ok(cmd)
}

/// Runs argv directly with inherited stdio (sudo, mc, ... work).
/// In a TUI, go through `ops::Runner` instead so the UI is suspended.
pub fn run(argv: &[String], c: &Ctx) -> io::Result<ExitStatus> {
    command(argv, c)?.status()
}
