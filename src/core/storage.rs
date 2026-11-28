use std::env;
use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const APP: &str = "kd-how";
const DEFAULT_CONFIG: &str = "limit = 3\ncolor = auto\nlang = auto\n";

#[derive(Debug, PartialEq)]
pub struct Config {
    pub limit: usize,
    pub color: String,
    pub lang: String,
}

pub struct Storage {
    data: PathBuf,
    config: PathBuf,
}

impl Storage {
    /// Resolves `$XDG_DATA_HOME/kd-how` and `$XDG_CONFIG_HOME/kd-how`, falling back to
    /// `~/.local/share/kd-how` and `~/.config/kd-how` when a variable is unset or relative.
    pub fn new() -> io::Result<Self> {
        Ok(Storage {
            data: Self::base("XDG_DATA_HOME", ".local/share")?.join(APP),
            config: Self::base("XDG_CONFIG_HOME", ".config")?.join(APP),
        })
    }

    /// Reads `config`, writing it with the defaults when missing. Invalid values keep the
    /// default (`limit` at least 1, `color` auto/always/never, `lang` auto/en/de).
    pub fn config(&self) -> io::Result<Config> {
        let path = self.config.join("config");
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => {
                Self::write(&path, DEFAULT_CONFIG, false)?;
                DEFAULT_CONFIG.to_string()
            }
            Err(error) => return Err(error),
        };
        let mut config = Config {
            limit: 3,
            color: "auto".into(),
            lang: "auto".into(),
        };
        for line in text
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
        {
            match line
                .split_once('=')
                .map(|(key, value)| (key.trim(), value.trim()))
            {
                Some(("limit", value)) => {
                    config.limit = value
                        .parse()
                        .ok()
                        .filter(|limit| *limit > 0)
                        .unwrap_or(config.limit)
                }
                Some(("color", value)) if ["auto", "always", "never"].contains(&value) => {
                    config.color = value.into()
                }
                Some(("lang", value)) if ["auto", "en", "de"].contains(&value) => {
                    config.lang = value.into()
                }
                _ => {}
            }
        }
        Ok(config)
    }

    /// Reads `history.txt` as `(task id, tokens)`; a missing file gives an empty history. Each
    /// line is `time<TAB>task<TAB>tokens`, lines without three fields are skipped.
    pub fn history(&self) -> io::Result<Vec<(String, Vec<String>)>> {
        let text = match fs::read_to_string(self.data.join("history.txt")) {
            Ok(text) => text,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        Ok(text
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let (_, task, tokens) = (fields.next()?, fields.next()?, fields.next()?);
                Some((
                    task.to_string(),
                    tokens.split_whitespace().map(str::to_string).collect(),
                ))
            })
            .filter(|(task, tokens): &(String, Vec<String>)| !task.is_empty() && !tokens.is_empty())
            .collect())
    }

    /// Appends a confirmed choice to `history.txt` with the current time.
    pub fn remember(&self, task: &str, tokens: &[String]) -> io::Result<()> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        let clean = |value: &str| value.replace(['\t', '\r', '\n'], " ");
        let line = format!("{time}\t{}\t{}\n", clean(task), clean(&tokens.join(" ")));
        Self::write(&self.data.join("history.txt"), &line, true)
    }

    /// Deletes `history.txt`. Returns false when there was none.
    pub fn forget(&self) -> io::Result<bool> {
        match fs::remove_file(self.data.join("history.txt")) {
            Ok(()) => Ok(true),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(false),
            Err(error) => Err(error),
        }
    }

    /// Writes or appends text with mode `0600`, creating the directory with mode `0700`.
    fn write(path: &Path, text: &str, append: bool) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(parent)?;
            fs::set_permissions(parent, Permissions::from_mode(0o700))?;
        }
        let mut file = OpenOptions::new()
            .create(true)
            .append(append)
            .write(true)
            .truncate(!append)
            .mode(0o600)
            .open(path)?;
        file.write_all(text.as_bytes())
    }

    /// Returns the variable as base directory when it is absolute, otherwise `$HOME/<fallback>`.
    fn base(variable: &str, fallback: &str) -> io::Result<PathBuf> {
        let absolute = |name: &str| {
            env::var_os(name)
                .map(PathBuf::from)
                .filter(|path| path.is_absolute())
        };
        if let Some(base) = absolute(variable) {
            return Ok(base);
        }
        let home = absolute("HOME")
            .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "HOME is not set"))?;
        Ok(home.join(fallback))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn storage(tag: &str) -> Storage {
        let base = env::temp_dir().join(format!("kd-how-storage-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        Storage {
            data: base.join("data"),
            config: base.join("config"),
        }
    }

    #[test]
    fn writes_and_reads_the_default_config() {
        let storage = storage("config");
        let config = storage.config().unwrap();
        assert_eq!(
            config,
            Config {
                limit: 3,
                color: "auto".into(),
                lang: "auto".into()
            }
        );
        fs::write(
            storage.config.join("config"),
            "limit = 0\ncolor = never\nlang = pink\n",
        )
        .unwrap();
        let config = storage.config().unwrap();
        assert_eq!(
            (config.limit, config.color.as_str(), config.lang.as_str()),
            (3, "never", "auto")
        );
        let mode = fs::metadata(storage.config.join("config"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(mode, 0o600);
    }

    #[test]
    fn remembers_and_forgets() {
        let storage = storage("history");
        assert!(storage.history().unwrap().is_empty());
        storage
            .remember(
                "zip.extract.select",
                &["verzeichni".into(), "fmt:zip".into()],
            )
            .unwrap();
        storage.remember("zip\tlist", &["inhalt".into()]).unwrap();
        let history = storage.history().unwrap();
        assert_eq!(
            history[0],
            (
                "zip.extract.select".to_string(),
                vec!["verzeichni".to_string(), "fmt:zip".to_string()]
            )
        );
        assert_eq!(history[1].0, "zip list");
        assert!(storage.forget().unwrap());
        assert!(!storage.forget().unwrap());
    }
}
