use serde::Deserialize;
use std::path::PathBuf;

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
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("rsmount/config.toml"))
}

/// A missing file is fine (defaults); a malformed file is an error.
pub fn load() -> Result<Config, Box<dyn std::error::Error>> {
    let Some(path) = config_path() else {
        return Ok(Config::default());
    };
    match std::fs::read_to_string(&path) {
        Ok(s) => Ok(toml::from_str(&s).map_err(|e| format!("{}: {e}", path.display()))?),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
        Err(e) => Err(format!("{}: {e}", path.display()).into()),
    }
}
