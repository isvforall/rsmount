use std::{io, process::Command};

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

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(cmd: &Command) -> Vec<String> {
        std::iter::once(cmd.get_program())
            .chain(cmd.get_args())
            .map(|a| a.to_string_lossy().into_owned())
            .collect()
    }

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    const CTX: Ctx = Ctx {
        dev: "/dev/sdb1",
        mountpoint: Some("/run/media/me/STICK"),
    };

    #[test]
    fn expands_both_placeholders() {
        let cmd = command(&strings(&["cp", "{dev}", "{mountpoint}"]), &CTX).unwrap();
        assert_eq!(argv(&cmd), ["cp", "/dev/sdb1", "/run/media/me/STICK"]);
    }

    #[test]
    fn expands_inside_a_larger_element_and_repeats() {
        let cmd = command(
            &strings(&["notify-send", "{dev} at {mountpoint} ({dev})"]),
            &CTX,
        )
        .unwrap();
        assert_eq!(
            argv(&cmd),
            [
                "notify-send",
                "/dev/sdb1 at /run/media/me/STICK (/dev/sdb1)"
            ]
        );
    }

    #[test]
    fn missing_mountpoint_expands_to_nothing() {
        let ctx = Ctx {
            dev: "/dev/sdb1",
            mountpoint: None,
        };
        let cmd = command(&strings(&["echo", "[{mountpoint}]"]), &ctx).unwrap();
        assert_eq!(argv(&cmd), ["echo", "[]"]);
    }

    #[test]
    fn elements_are_never_split_or_interpreted() {
        // No shell is involved: spaces and metacharacters stay inside one argument.
        let ctx = Ctx {
            dev: "/dev/sdb1",
            mountpoint: Some("/mnt/my disk; rm -rf ~ && $(reboot)"),
        };
        let cmd = command(&strings(&["ls", "{mountpoint}", "-l"]), &ctx).unwrap();
        assert_eq!(
            argv(&cmd),
            ["ls", "/mnt/my disk; rm -rf ~ && $(reboot)", "-l"]
        );
        assert_eq!(cmd.get_args().count(), 2);
    }

    #[test]
    fn text_without_placeholders_is_untouched() {
        let cmd = command(&strings(&["true", "{unknown}", "{DEV}", "{}"]), &CTX).unwrap();
        assert_eq!(argv(&cmd), ["true", "{unknown}", "{DEV}", "{}"]);
    }

    #[test]
    fn empty_command_is_an_error() {
        let err = command(&[], &CTX).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(err.to_string(), "empty command");
    }
}
