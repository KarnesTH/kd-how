use std::collections::HashSet;
use std::env;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::time::UNIX_EPOCH;

pub struct Executable {
    pub name: String,
    pub path: PathBuf,
    pub mtime: u64,
}

pub struct PathScan;

impl PathScan {
    /// Returns the directories of `$PATH` in order. Empty and relative entries are skipped,
    /// duplicates keep their first position.
    pub fn dirs() -> Vec<PathBuf> {
        let Some(path) = env::var_os("PATH") else {
            return Vec::new();
        };
        let mut seen = HashSet::new();
        env::split_paths(&path)
            .filter(|dir| dir.is_absolute())
            .filter(|dir| seen.insert(dir.clone()))
            .collect()
    }

    /// Reads every `$PATH` directory in order and returns its executables sorted by name. The
    /// first occurrence of a name wins. Entries are followed through symlinks and kept when they
    /// are regular files with an execute bit. Names that are not UTF-8 or contain whitespace or
    /// control characters are skipped. Unreadable directories are skipped.
    pub fn executables() -> Vec<Executable> {
        let mut seen = HashSet::new();
        let mut found = Vec::new();
        for dir in Self::dirs() {
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let Ok(name) = entry.file_name().into_string() else {
                    continue;
                };
                if !Self::valid_name(&name) || seen.contains(&name) {
                    continue;
                }
                let path = entry.path();
                let Ok(meta) = fs::metadata(&path) else {
                    continue;
                };
                if !meta.is_file() || meta.permissions().mode() & 0o111 == 0 {
                    continue;
                }
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |duration| duration.as_secs());
                seen.insert(name.clone());
                found.push(Executable { name, path, mtime });
            }
        }
        found.sort_by(|a, b| a.name.cmp(&b.name));
        found
    }

    /// Returns the newest modification time of all `$PATH` directories in seconds, 0 when none
    /// can be read.
    pub fn newest_dir_mtime() -> u64 {
        Self::dirs()
            .iter()
            .filter_map(|dir| fs::metadata(dir).ok()?.modified().ok())
            .filter_map(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs())
            .max()
            .unwrap_or(0)
    }

    /// True when the name is not empty, does not start with `-` and has no whitespace or control
    /// characters.
    fn valid_name(name: &str) -> bool {
        !name.is_empty()
            && !name.starts_with('-')
            && !name.chars().any(|c| c.is_whitespace() || c.is_control())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_unusable_names() {
        assert!(PathScan::valid_name("unzip"));
        assert!(PathScan::valid_name("g++"));
        assert!(!PathScan::valid_name(""));
        assert!(!PathScan::valid_name("-rf"));
        assert!(!PathScan::valid_name("two words"));
        assert!(!PathScan::valid_name("bell\x07"));
    }

    #[test]
    fn finds_the_shell() {
        let names: Vec<String> = PathScan::executables()
            .into_iter()
            .map(|e| e.name)
            .collect();
        assert!(names.iter().any(|name| name == "sh"));
        let mut sorted = names.clone();
        sorted.sort();
        assert_eq!(names, sorted);
    }
}
