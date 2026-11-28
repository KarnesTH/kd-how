use std::fs::{self, OpenOptions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::system::dirs::Dirs;

const FILE_NAME: &str = "config";
const DEFAULT_LIMIT: usize = 5;
const DEFAULT_TEXT: &str = "limit = 5\ncolor = auto\nlang = auto\n";

#[derive(Debug, PartialEq)]
pub struct Config {
    pub limit: usize,
    pub color: String,
    pub lang: String,
    pub invalid: Vec<(usize, String)>,
}

impl Config {
    /// Returns `<config>/config`.
    pub fn path() -> io::Result<PathBuf> {
        Ok(Dirs::config()?.join(FILE_NAME))
    }

    /// Reads the config file and writes it with the defaults (mode `0600`) when it is missing.
    /// Lines are `key = value`; `#` comments and empty lines are skipped. `limit` must be a
    /// number of at least 1, `color` one of `auto`, `always`, `never`, `lang` one of `auto`,
    /// `en`, `de`. Invalid lines and unknown keys keep the default and are collected with their
    /// 1-based line number in `invalid`.
    pub fn load(path: &Path) -> io::Result<Self> {
        let text = match fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Self::write_default(path)?;
                DEFAULT_TEXT.to_string()
            }
            Err(error) => return Err(error),
        };
        Ok(Self::parse(&text))
    }

    /// Returns the defaults.
    pub fn default_values() -> Self {
        Self::parse(DEFAULT_TEXT)
    }

    /// Parses the config text, see `load`.
    fn parse(text: &str) -> Self {
        let mut config = Config {
            limit: DEFAULT_LIMIT,
            color: "auto".into(),
            lang: "auto".into(),
            invalid: Vec::new(),
        };
        for (number, line) in text.lines().enumerate() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let valid = match line
                .split_once('=')
                .map(|(key, value)| (key.trim(), value.trim()))
            {
                Some(("limit", value)) => match value.parse::<usize>() {
                    Ok(limit) if limit > 0 => {
                        config.limit = limit;
                        true
                    }
                    _ => false,
                },
                Some(("color", value)) if ["auto", "always", "never"].contains(&value) => {
                    config.color = value.into();
                    true
                }
                Some(("lang", value)) if ["auto", "en", "de"].contains(&value) => {
                    config.lang = value.into();
                    true
                }
                _ => false,
            };
            if !valid {
                config.invalid.push((number + 1, line.to_string()));
            }
        }
        config
    }

    /// Creates the parent directory with mode `0700` and writes the defaults with mode `0600`.
    fn write_default(path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            Dirs::ensure(parent)?;
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(path)?;
        file.write_all(DEFAULT_TEXT.as_bytes())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::env;

    #[test]
    fn creates_defaults_when_missing() {
        let dir = env::temp_dir().join(format!("kd-how-config-{}", std::process::id()));
        let path = dir.join(FILE_NAME);
        let config = Config::load(&path).unwrap();
        assert_eq!(config, Config::default_values());
        assert_eq!(fs::read_to_string(&path).unwrap(), DEFAULT_TEXT);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn keeps_defaults_for_invalid_lines() {
        let config =
            Config::parse("# mine\nlimit = 8\ncolor = pink\nlang = de\nlimit = 0\nfoo = 1\n");
        assert_eq!(
            (config.limit, config.color.as_str(), config.lang.as_str()),
            (8, "auto", "de")
        );
        let lines: Vec<usize> = config.invalid.iter().map(|(line, _)| *line).collect();
        assert_eq!(lines, [3, 5, 6]);
    }
}
