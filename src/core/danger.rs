const COMMANDS: &[&str] = &[
    "rm",
    "rmdir",
    "shred",
    "dd",
    "wipefs",
    "fdisk",
    "sfdisk",
    "cfdisk",
    "gdisk",
    "parted",
    "truncate",
    "unlink",
    "srm",
    "blkdiscard",
];
const PREFIXES: &[&str] = &[
    "sudo", "doas", "env", "nice", "nohup", "time", "xargs", "exec",
];
const FLAGS: &[&str] = &[
    "-delete",
    "--delete",
    "--remove-files",
    "--force",
    "--no-preserve-root",
];
const RECURSIVE: &[&str] = &["chmod", "chown", "chgrp"];
const EXEC: &[&str] = &["-exec", "-execdir", "-ok", "-okdir"];

pub struct Danger;

impl Danger {
    /// True when the command line deletes, overwrites or wipes data. The line is split into
    /// segments at `|`, `;`, `&` and `(`/`)`; per segment leading prefixes like `sudo` or `xargs`
    /// and their options are skipped. A segment is dangerous when its command is in `COMMANDS`,
    /// starts with `mkfs`, is `chmod`/`chown`/`chgrp` with `-R`, or when any word of the line is
    /// in `FLAGS`, a single `>` redirection, or follows `-exec`, `-execdir`, `-ok`, `-okdir` and
    /// is in `COMMANDS`.
    pub fn check(line: &str) -> bool {
        let words: Vec<&str> = line.split_whitespace().collect();
        if words
            .iter()
            .any(|word| FLAGS.contains(word) || Self::overwrites(word))
        {
            return true;
        }
        if words.windows(2).any(|pair| {
            EXEC.contains(&pair[0])
                && COMMANDS.contains(&pair[1].rsplit('/').next().unwrap_or(pair[1]))
        }) {
            return true;
        }
        line.split(['|', ';', '&', '(', ')']).any(|segment| {
            let mut words = segment
                .split_whitespace()
                .skip_while(|word| PREFIXES.contains(word) || word.starts_with('-'));
            let Some(command) = words.next() else {
                return false;
            };
            let command = command.rsplit('/').next().unwrap_or(command);
            COMMANDS.contains(&command)
                || command.starts_with("mkfs")
                || (RECURSIVE.contains(&command)
                    && words.any(|word| word == "-R" || word == "--recursive"))
        })
    }

    /// True for a redirection with a single `>` (`>`, `>file`, `1>file`), false for `>>`, `>&`
    /// and `2>`.
    fn overwrites(word: &str) -> bool {
        let rest = word.strip_prefix('1').unwrap_or(word);
        rest.starts_with('>') && !rest.starts_with(">>") && !rest.starts_with(">&")
    }

    /// True when the option flags are one of `FLAGS`.
    pub fn check_flags(flags: &str) -> bool {
        flags
            .split([',', ' '])
            .any(|flag| FLAGS.contains(&flag.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flags_destructive_lines() {
        for line in [
            "find /tmp -name core -type f -print | xargs /bin/rm -f",
            "find /tmp -name core -type f -print0 | xargs -0 /bin/rm -f",
            "find . -type f -mtime +30 -delete",
            "sudo dd if=/dev/zero of=/dev/sdb bs=1M",
            "mkfs.ext4 /dev/sdb1",
            "chmod -R 777 /srv",
            "echo hi > notes.txt",
            "tar -cf a.tar dir --remove-files",
            "find . -name '*.tmp' -exec rm {} \\;",
        ] {
            assert!(Danger::check(line), "{line}");
        }
    }

    #[test]
    fn leaves_safe_lines() {
        for line in [
            "unzip -j letters",
            "unzip source.zip \"*.[fch]\" Makefile -d /tmp",
            "find $HOME -mtime 0",
            "find . -type f -exec file '{}' \\;",
            "echo hi >> notes.txt",
            "make 2>&1 | tee build.log",
            "chmod 644 notes.txt",
            "unzip -p articles paper1.dvi | dvips",
        ] {
            assert!(!Danger::check(line), "{line}");
        }
    }

    #[test]
    fn flags_destructive_options() {
        assert!(Danger::check_flags("-delete"));
        assert!(Danger::check_flags("-f, --force"));
        assert!(!Danger::check_flags("-d exdir"));
    }
}
