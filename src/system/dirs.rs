use std::env;
use std::fs::{self, DirBuilder, Permissions};
use std::io::{self, ErrorKind};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::path::{Path, PathBuf};

const APP: &str = "kd-how";

pub struct Dirs;

impl Dirs {
    /// Returns `$XDG_DATA_HOME/kd-how`, or `~/.local/share/kd-how` when the variable is unset,
    /// empty or relative.
    pub fn data() -> io::Result<PathBuf> {
        Self::resolve("XDG_DATA_HOME", ".local/share")
    }

    /// Returns `$XDG_CONFIG_HOME/kd-how`, or `~/.config/kd-how` when the variable is unset, empty
    /// or relative.
    pub fn config() -> io::Result<PathBuf> {
        Self::resolve("XDG_CONFIG_HOME", ".config")
    }

    /// Creates the directory with all missing parents and sets its mode to `0700`.
    pub fn ensure(path: &Path) -> io::Result<()> {
        DirBuilder::new().recursive(true).mode(0o700).create(path)?;
        fs::set_permissions(path, Permissions::from_mode(0o700))
    }

    /// Takes the base directory from the variable when it is an absolute path, otherwise
    /// `$HOME/<fallback>`, and appends the app name. Fails when `HOME` is needed but unset.
    fn resolve(variable: &str, fallback: &str) -> io::Result<PathBuf> {
        if let Some(base) = Self::absolute(variable) {
            return Ok(base.join(APP));
        }
        let home = Self::absolute("HOME")
            .ok_or_else(|| io::Error::new(ErrorKind::NotFound, "HOME is not set"))?;
        Ok(home.join(fallback).join(APP))
    }

    /// Returns the variable as a path when it is set and absolute.
    fn absolute(variable: &str) -> Option<PathBuf> {
        env::var_os(variable)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ensure_creates_private_directories() {
        let base = env::temp_dir().join(format!("kd-how-dirs-{}", std::process::id()));
        let target = base.join("a/b");
        Dirs::ensure(&target).unwrap();
        let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o700);
        fs::remove_dir_all(&base).unwrap();
    }
}
