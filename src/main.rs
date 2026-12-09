mod config;
mod hooks;
mod menu;
mod ops;
mod tui;
mod udisks;

use hooks::{Ctx, run};
use zbus::blocking::Connection;

type Err = Box<dyn std::error::Error>;

fn main() {
    if let Err(e) = real_main() {
        eprintln!("rsmount: {e}");
        std::process::exit(1);
    }
}

fn usage() -> &'static str {
    "usage: rsmount [command] ...\n\
     \x20 (none) | tui          full-screen ratatui interface\n\
     \x20 menu                  classic bashmount-style prompt menu\n\
     \x20 mount    <dev>        mount, then run hooks.post_mount\n\
     \x20 unmount  <dev>        unmount, then run hooks.post_unmount\n\
     \x20 unlock   <dev>        unlock LUKS (prompts for passphrase) and mount\n\
     \x20 poweroff <dev>        unmount all, lock LUKS, power off / eject\n\
     \x20 open     <dev>        run hooks.filemanager at the mountpoint\n\
     \x20 customs               list enabled custom commands\n\
     \x20 custom   <n> <dev>    run the n-th enabled custom command on <dev>"
}

fn real_main() -> Result<(), Err> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let cfg = config::load()?;
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] | ["tui"] => tui::run(&Connection::system()?, &cfg)?,
        ["menu"] => menu::run(&Connection::system()?, &cfg)?,
        ["help" | "-h" | "--help"] => println!("{}", usage()),
        ["customs"] => {
            for (i, c) in cfg.custom.iter().filter(|c| c.show).enumerate() {
                println!("{}: {}", i + 1, c.desc);
            }
        }
        ["mount", dev] => {
            let conn = Connection::system()?;
            let mp = udisks::mount(&conn, dev)?;
            println!("{dev} mounted at {}", mp.display());
            post(&cfg.hooks.post_mount, dev, Some(&mp.to_string_lossy()));
        }
        ["unmount", dev] => {
            let conn = Connection::system()?;
            // read the mountpoint first: it is gone afterwards
            let mp = udisks::mount_points(&conn, dev)?.into_iter().next();
            udisks::unmount(&conn, dev)?;
            println!("{dev} unmounted");
            post(
                &cfg.hooks.post_unmount,
                dev,
                mp.as_deref().map(|p| p.to_str().unwrap_or("")),
            );
        }
        ["unlock", dev] => {
            let conn = Connection::system()?;
            let pass = rpassword::prompt_password(format!("Passphrase for {dev}: "))?;
            let clear = udisks::unlock(&conn, dev, &pass)?;
            let mp = udisks::mount_obj(&conn, &clear)?;
            println!("{dev} unlocked ({clear}) and mounted at {}", mp.display());
            post(&cfg.hooks.post_mount, dev, Some(&mp.to_string_lossy()));
        }
        ["poweroff", dev] => {
            let conn = Connection::system()?;
            udisks::power_off(&conn, dev)?;
            println!("{dev}: powered off");
        }
        ["open", dev] => {
            let conn = Connection::system()?;
            let mp = udisks::mount_points(&conn, dev)?
                .into_iter()
                .next()
                .ok_or("not mounted")?;
            let fm = cfg
                .hooks
                .filemanager
                .as_ref()
                .ok_or("hooks.filemanager is not configured")?;
            run(
                fm,
                &Ctx {
                    dev,
                    mountpoint: Some(&mp.to_string_lossy()),
                },
            )?;
        }
        ["custom", n, dev] => {
            let n: usize = n.parse()?;
            let c = cfg
                .custom
                .iter()
                .filter(|c| c.show)
                .nth(n.checked_sub(1).ok_or("n starts at 1")?)
                .ok_or("no such custom command")?;
            let conn = Connection::system()?;
            let mp = udisks::mount_points(&conn, dev)?.into_iter().next();
            let mp = mp.as_deref().and_then(|p| p.to_str());
            let st = run(
                &c.command,
                &Ctx {
                    dev,
                    mountpoint: mp,
                },
            )?;
            if !st.success() {
                eprintln!("rsmount: custom command exited with {st}");
            }
        }
        _ => {
            eprintln!("{}", usage());
            std::process::exit(2);
        }
    }
    Ok(())
}

/// Hook failures are reported but never undo the operation.
fn post(hook: &Option<Vec<String>>, dev: &str, mountpoint: Option<&str>) {
    if let Some(h) = hook {
        match run(h, &Ctx { dev, mountpoint }) {
            Ok(st) if !st.success() => eprintln!("rsmount: hook exited with {st}"),
            Err(e) => eprintln!("rsmount: hook failed to start: {e}"),
            _ => {}
        }
    }
}
