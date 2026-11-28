use std::env;
use std::io::{self, Read};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);
const LIMIT: usize = 2 * 1024 * 1024;
const SIGKILL: i32 = 9;

unsafe extern "C" {
    fn kill(pid: i32, signal: i32) -> i32;
}

pub struct ManReader {
    program: String,
    locale: String,
    timeout: Duration,
    limit: usize,
}

impl ManReader {
    /// Creates a reader with 5 seconds timeout and 2 MiB output limit. German reads the German
    /// page when one is installed: the locale is the first of `LC_ALL`, `LC_MESSAGES`, `LANG`
    /// that starts with `de`, otherwise `de_DE.UTF-8`. English uses `C.UTF-8`.
    pub fn new(german: bool) -> Self {
        let locale = if german {
            ["LC_ALL", "LC_MESSAGES", "LANG"]
                .iter()
                .filter_map(|name| env::var(name).ok())
                .find(|value| value.starts_with("de"))
                .unwrap_or_else(|| "de_DE.UTF-8".into())
        } else {
            "C.UTF-8".into()
        };
        ManReader {
            program: "man".into(),
            locale,
            timeout: TIMEOUT,
            limit: LIMIT,
        }
    }

    /// Runs `man --nh --nj -P cat -- <name>` in its own process group with a cleared environment
    /// (`PATH`, `MANPATH` when set, `LC_ALL` with the reader locale, `MANWIDTH=200`), stdin and stderr closed.
    /// stdout is read on a separate thread up to the limit plus one byte. Returns the page text,
    /// or `None` when man exits non zero, prints nothing, exceeds the limit or the timeout; in the
    /// last two cases the whole process group is killed. Fails only when man cannot be started.
    pub fn read(&self, name: &str) -> io::Result<Option<String>> {
        let mut command = Command::new(&self.program);
        command
            .args(["--nh", "--nj", "-P", "cat", "--", name])
            .env_clear()
            .env("LC_ALL", &self.locale)
            .env("MANWIDTH", "200")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .process_group(0);
        for variable in ["PATH", "MANPATH"] {
            if let Some(value) = env::var_os(variable) {
                command.env(variable, value);
            }
        }
        let mut child = command.spawn()?;
        let mut stdout = child.stdout.take().expect("stdout is piped");
        let limit = self.limit;
        let (sender, receiver) = mpsc::channel();
        thread::spawn(move || {
            let mut buffer = Vec::new();
            let result = (&mut stdout)
                .take(limit as u64 + 1)
                .read_to_end(&mut buffer);
            let _ = sender.send(result.map(|_| buffer));
        });

        let buffer = match receiver.recv_timeout(self.timeout) {
            Ok(Ok(buffer)) if buffer.len() <= limit => buffer,
            _ => {
                Self::kill_group(&mut child);
                return Ok(None);
            }
        };
        let status = child.wait()?;
        if !status.success() || buffer.is_empty() {
            return Ok(None);
        }
        Ok(Some(String::from_utf8_lossy(&buffer).into_owned()))
    }

    /// Sends SIGKILL to the process group led by the child and reaps the child.
    fn kill_group(child: &mut Child) {
        if let Ok(pid) = i32::try_from(child.id()) {
            unsafe { kill(-pid, SIGKILL) };
        }
        let _ = child.wait();
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;
    use std::sync::{Mutex, MutexGuard};
    use std::time::Instant;

    static SPAWN: Mutex<()> = Mutex::new(());

    /// Serializes the tests, so no other test forks while a script file is still open for
    /// writing (ETXTBSY).
    pub(crate) fn serial() -> MutexGuard<'static, ()> {
        SPAWN
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Writes an executable shell script into a fresh temp directory and returns its path.
    pub(crate) fn script(tag: &str, body: &str) -> PathBuf {
        let dir = env::temp_dir().join(format!("kd-how-man-{tag}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("man");
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    pub(crate) fn reader(path: PathBuf, timeout: Duration, limit: usize) -> ManReader {
        ManReader {
            program: path.to_string_lossy().into_owned(),
            locale: "C.UTF-8".into(),
            timeout,
            limit,
        }
    }

    #[test]
    fn missing_page_is_none() {
        let _guard = serial();
        let man = script("missing", "echo 'No manual entry' >&2; exit 16");
        let page = reader(man, TIMEOUT, LIMIT).read("nothing").unwrap();
        assert!(page.is_none());
    }

    #[test]
    fn empty_output_is_none() {
        let _guard = serial();
        let man = script("empty", "exit 0");
        assert!(reader(man, TIMEOUT, LIMIT).read("x").unwrap().is_none());
    }

    #[test]
    fn passes_name_after_double_dash_with_fixed_options() {
        let _guard = serial();
        let man = script("args", "echo \"$@\"");
        let page = reader(man, TIMEOUT, LIMIT)
            .read("--version")
            .unwrap()
            .unwrap();
        assert_eq!(page.trim(), "--nh --nj -P cat -- --version");
    }

    #[test]
    fn environment_is_rebuilt() {
        let _guard = serial();
        let man = script("env", "/usr/bin/env");
        unsafe { env::set_var("MANOPT", "--html") };
        let page = reader(man, TIMEOUT, LIMIT).read("x").unwrap().unwrap();
        assert!(page.contains("LC_ALL=C.UTF-8"));
        assert_eq!(ManReader::new(false).locale, "C.UTF-8");
        assert!(ManReader::new(true).locale.starts_with("de"));
        assert!(page.contains("MANWIDTH=200"));
        assert!(!page.contains("MANOPT"));
    }

    #[test]
    fn timeout_kills_the_whole_group() {
        let _guard = serial();
        let man = script("hang", "sleep 30 &\nsleep 30");
        let start = Instant::now();
        let page = reader(man, Duration::from_millis(300), LIMIT)
            .read("x")
            .unwrap();
        assert!(page.is_none());
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn oversized_output_is_none() {
        let _guard = serial();
        let man = script(
            "huge",
            "while :; do echo xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx; done",
        );
        let start = Instant::now();
        let page = reader(man, TIMEOUT, 1024).read("x").unwrap();
        assert!(page.is_none());
        assert!(start.elapsed() < Duration::from_secs(5));
    }
}
