mod config;
mod hooks;
mod ops;
mod tui;
mod udisks;

use zbus::blocking::Connection;

type Err = Box<dyn std::error::Error>;

fn main() {
    if let Err(e) = real_main() {
        eprintln!("rsmount: {e}");
        std::process::exit(1);
    }
}

fn usage() -> &'static str {
    "usage: rsmount [tui]\n\
     \x20 (none) | tui          full-screen interface (press ? for keys)\n\
     \x20 help | -h | --help    show this message"
}

fn real_main() -> Result<(), Err> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        [] | ["tui"] => tui::run(&Connection::system()?, &config::load()?)?,
        ["help" | "-h" | "--help"] => println!("{}", usage()),
        _ => {
            eprintln!("{}", usage());
            std::process::exit(2);
        }
    }
    Ok(())
}
