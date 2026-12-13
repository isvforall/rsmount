use serde::Deserialize;
use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

fn yes() -> bool {
    true
}

#[derive(Deserialize, Default, Clone)]
pub struct Config {
    #[serde(default)]
    pub custom: Vec<Custom>,
    #[serde(default)]
    pub hooks: Hooks,
}

impl Config {
    /// The custom commands that are listed and bound to keys, in key order
    /// (the first is key 1). Entries with `show = false` are skipped.
    pub fn customs(&self) -> Vec<&Custom> {
        self.custom.iter().filter(|c| c.show).collect()
    }
}

/// A custom command, run on the selected device with the keys 1-9.
#[derive(Deserialize, Clone)]
pub struct Custom {
    pub desc: String,
    pub command: Vec<String>,
    #[serde(default = "yes")]
    pub show: bool,
}

#[derive(Deserialize, Default, Clone)]
pub struct Hooks {
    pub post_mount: Option<Vec<String>>,
    pub post_unmount: Option<Vec<String>>,
    pub filemanager: Option<Vec<String>>,
}

pub fn config_path() -> Option<PathBuf> {
    config_path_from(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )
}

/// `$XDG_CONFIG_HOME/rsmount/config.toml`, else `~/.config/rsmount/config.toml`.
/// An empty `XDG_CONFIG_HOME` counts as unset, as the XDG spec says.
fn config_path_from(xdg: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let base = xdg
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| home.map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("rsmount/config.toml"))
}

/// A missing file is fine (defaults); a malformed file is an error.
pub fn load() -> Result<Config, Box<dyn std::error::Error>> {
    match config_path() {
        Some(path) => load_path(&path),
        None => Ok(Config::default()),
    }
}

fn load_path(path: &Path) -> Result<Config, Box<dyn std::error::Error>> {
    match std::fs::read_to_string(path) {
        Ok(s) => Ok(toml::from_str(&s).map_err(|e| format!("{}: {e}", path.display()))?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(format!("{}: {e}", path.display()).into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn parse(s: &str) -> Result<Config, toml::de::Error> {
        toml::from_str(s)
    }

    /// A fresh empty directory under the system temp dir.
    fn tmpdir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("rsmount-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn example_config_parses_and_says_what_the_readme_says() {
        let cfg = parse(include_str!("../config.example.toml")).unwrap();
        assert_eq!(cfg.custom.len(), 2);
        assert_eq!(cfg.custom[0].desc, "Remount read-only");
        assert_eq!(
            cfg.custom[0].command,
            ["sudo", "mount", "-o", "remount,ro", "{dev}"]
        );
        assert!(cfg.hooks.post_mount.is_some());
        assert!(cfg.hooks.post_unmount.is_some());
        assert_eq!(
            cfg.hooks.filemanager.as_deref(),
            Some(&["xdg-open".to_string(), "{mountpoint}".to_string()][..])
        );
        // `show = false` hides the ClamAV entry: not listed, not bound to a key.
        let shown: Vec<_> = cfg.customs().iter().map(|c| c.desc.as_str()).collect();
        assert_eq!(shown, ["Remount read-only"]);
    }

    #[test]
    fn empty_file_gives_defaults() {
        let cfg = parse("").unwrap();
        assert!(cfg.custom.is_empty());
        assert!(cfg.customs().is_empty());
        assert!(cfg.hooks.post_mount.is_none());
        assert!(cfg.hooks.post_unmount.is_none());
        assert!(cfg.hooks.filemanager.is_none());
    }

    #[test]
    fn show_defaults_to_true() {
        let cfg = parse("[[custom]]\ndesc = \"x\"\ncommand = [\"true\"]\n").unwrap();
        assert!(cfg.custom[0].show);
    }

    #[test]
    fn customs_keep_order_and_skip_hidden_ones() {
        let cfg = parse(
            r#"
            [[custom]]
            desc = "a"
            command = ["a"]
            [[custom]]
            desc = "hidden"
            command = ["h"]
            show = false
            [[custom]]
            desc = "c"
            command = ["c"]
            "#,
        )
        .unwrap();
        // Key 1 is "a", key 2 is "c": hidden entries do not take a key.
        let shown: Vec<_> = cfg.customs().iter().map(|c| c.desc.as_str()).collect();
        assert_eq!(shown, ["a", "c"]);
    }

    #[test]
    fn a_custom_command_needs_desc_and_command() {
        assert!(parse("[[custom]]\ncommand = [\"true\"]\n").is_err());
        assert!(parse("[[custom]]\ndesc = \"x\"\n").is_err());
    }

    #[test]
    fn commands_must_be_argv_arrays_not_strings() {
        // "Run directly, no shell": a single string like "a && b" is rejected.
        assert!(parse("[[custom]]\ndesc = \"x\"\ncommand = \"a && b\"\n").is_err());
        assert!(parse("[hooks]\npost_mount = \"notify-send hi\"\n").is_err());
    }

    #[test]
    fn config_path_prefers_xdg_config_home() {
        let p = config_path_from(Some("/xdg".into()), Some("/home/me".into()));
        assert_eq!(p, Some(PathBuf::from("/xdg/rsmount/config.toml")));
    }

    #[test]
    fn config_path_falls_back_to_home_dot_config() {
        let p = config_path_from(None, Some("/home/me".into()));
        assert_eq!(
            p,
            Some(PathBuf::from("/home/me/.config/rsmount/config.toml"))
        );
    }

    #[test]
    fn empty_xdg_config_home_counts_as_unset() {
        let p = config_path_from(Some("".into()), Some("/home/me".into()));
        assert_eq!(
            p,
            Some(PathBuf::from("/home/me/.config/rsmount/config.toml"))
        );
    }

    #[test]
    fn config_path_is_none_without_xdg_or_home() {
        assert_eq!(config_path_from(None, None), None);
        assert_eq!(config_path_from(Some("".into()), None), None);
    }

    #[test]
    fn missing_file_is_fine() {
        let dir = tmpdir("missing");
        let cfg = load_path(&dir.join("nope.toml")).unwrap();
        assert!(cfg.custom.is_empty());
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn valid_file_is_loaded() {
        let dir = tmpdir("valid");
        let path = dir.join("config.toml");
        fs::write(
            &path,
            "[hooks]\nfilemanager = [\"thunar\", \"{mountpoint}\"]\n",
        )
        .unwrap();
        let cfg = load_path(&path).unwrap();
        assert_eq!(
            cfg.hooks.filemanager,
            Some(vec!["thunar".to_string(), "{mountpoint}".to_string()])
        );
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn malformed_file_is_an_error_that_names_the_file() {
        let dir = tmpdir("malformed");
        let path = dir.join("config.toml");
        fs::write(&path, "this is [not toml").unwrap();
        let err = load_path(&path).err().unwrap().to_string();
        assert!(err.starts_with(&path.display().to_string()), "got: {err}");
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn unreadable_path_is_an_error_not_silently_defaults() {
        // A directory where the file should be: exists, but cannot be read as a file.
        let dir = tmpdir("unreadable");
        let err = load_path(&dir).err().unwrap().to_string();
        assert!(err.starts_with(&dir.display().to_string()), "got: {err}");
        let _ = fs::remove_dir_all(dir);
    }
}
