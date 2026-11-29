use std::env;
use std::fs::{self, DirBuilder, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const APP: &str = "kd-how";
const DEFAULT_CONFIG: &str = "limit = 5\ncolor = auto\nlang = auto\n";

#[derive(Debug, PartialEq)]
pub struct Config {
    pub limit: usize,
    pub color: String,
    pub lang: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Learned {
    pub picked: bool,
    pub command: String,
    pub line: String,
    pub tokens: Vec<String>,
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
            limit: 5,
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

    /// Reads `history.txt`; a missing file gives an empty history. Each line is
    /// `time<TAB>+ or -<TAB>command<TAB>entry line<TAB>tokens`, other lines are skipped.
    pub fn history(&self) -> io::Result<Vec<Learned>> {
        let Some(text) = self.read("history.txt")? else {
            return Ok(Vec::new());
        };
        Ok(text
            .lines()
            .filter_map(|line| {
                let fields: Vec<&str> = line.split('\t').collect();
                let [_, sign, command, entry, tokens] = fields.as_slice() else {
                    return None;
                };
                let tokens: Vec<String> = tokens.split_whitespace().map(str::to_string).collect();
                let picked = match *sign {
                    "+" => true,
                    "-" => false,
                    _ => return None,
                };
                (!command.is_empty() && !tokens.is_empty()).then(|| Learned {
                    picked,
                    command: command.to_string(),
                    line: entry.to_string(),
                    tokens,
                })
            })
            .collect())
    }

    /// Appends a picked (`+`) or rejected (`-`) entry with the question tokens and the current
    /// time to `history.txt`.
    pub fn remember(&self, learned: &Learned) -> io::Result<()> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        let clean = |value: &str| value.replace(['\t', '\r', '\n'], " ");
        let line = format!(
            "{time}\t{}\t{}\t{}\t{}\n",
            if learned.picked { "+" } else { "-" },
            clean(&learned.command),
            clean(&learned.line),
            clean(&learned.tokens.join(" "))
        );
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

    /// Reads a file of the data directory; `None` when it does not exist.
    pub fn read(&self, name: &str) -> io::Result<Option<String>> {
        match fs::read_to_string(self.data.join(name)) {
            Ok(text) => Ok(Some(text)),
            Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error),
        }
    }

    /// Replaces a file of the data directory.
    pub fn store(&self, name: &str, text: &str) -> io::Result<()> {
        Self::write(&self.data.join(name), text, false)
    }

    /// Creates a file of the data directory when it is missing and returns its path.
    pub fn create(&self, name: &str) -> io::Result<PathBuf> {
        let path = self.data.join(name);
        Self::write(&path, "", true)?;
        Ok(path)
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
                limit: 5,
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
            (5, "never", "auto")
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
        let picked = Learned {
            picked: true,
            command: "sort".into(),
            line: "-n, --numeric-sort".into(),
            tokens: vec!["zahl".into(), "sortier".into()],
        };
        let rejected = Learned {
            picked: false,
            command: "uniq".into(),
            line: "uniq\t-c".into(),
            tokens: vec!["zahl".into()],
        };
        storage.remember(&picked).unwrap();
        storage.remember(&rejected).unwrap();
        let history = storage.history().unwrap();
        assert_eq!(history[0], picked);
        assert!(!history[1].picked);
        assert_eq!(history[1].line, "uniq -c");
        assert!(storage.forget().unwrap());
        assert!(!storage.forget().unwrap());
    }

    #[test]
    fn stores_and_reads_data_files() {
        let storage = storage("data");
        assert_eq!(storage.read("manual.en.json").unwrap(), None);
        storage.store("manual.en.json", "{}").unwrap();
        let path = storage.create("examples.txt").unwrap();
        assert!(path.ends_with("examples.txt") && path.exists());
        storage.create("manual.en.json").unwrap();
        assert_eq!(
            storage.read("manual.en.json").unwrap().as_deref(),
            Some("{}")
        );
    }
}
