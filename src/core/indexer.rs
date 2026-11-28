use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::core::command::{Command, Source};
use crate::core::danger::Danger;
use crate::core::entry::{Entry, EntryKind};
use crate::core::index::Index;
use crate::core::man_parser::ManParser;
use crate::system::man_reader::ManReader;
use crate::system::path_scan::{Executable, PathScan};

pub struct Report {
    pub commands: usize,
    pub with_man: usize,
    pub changed: usize,
    pub removed: usize,
}

struct Parsed {
    command: Command,
    entries: Vec<(EntryKind, String, String, bool)>,
}

pub struct Indexer {
    reader: ManReader,
    language: String,
    executables: Vec<Executable>,
    kept: HashMap<String, Parsed>,
    changed: Vec<usize>,
    removed: usize,
}

impl Indexer {
    /// Scans `$PATH` and compares the executables with the previous index (see `with`). German
    /// reads the German man pages where installed and stores the index as `de`, otherwise `en`.
    pub fn new(previous: Option<Index>, full: bool, german: bool) -> Self {
        let language = if german { "de" } else { "en" };
        Self::with(
            ManReader::new(german),
            language,
            PathScan::executables(),
            previous,
            full,
        )
    }

    /// Compares the executables with the previous index. An executable is changed when it is
    /// new or its path or mtime differ; with `full`, without previous index or when the previous
    /// index has another language every executable is changed. Unchanged commands keep their parsed entries, commands of the previous index
    /// that are no longer present are counted as removed.
    pub fn with(
        reader: ManReader,
        language: &str,
        executables: Vec<Executable>,
        previous: Option<Index>,
        full: bool,
    ) -> Self {
        let mut kept = HashMap::new();
        if let Some(index) = previous.filter(|index| !full && index.language == language) {
            let mut grouped: Vec<Vec<(EntryKind, String, String, bool)>> =
                vec![Vec::new(); index.commands.len()];
            for entry in index.entries {
                grouped[entry.command_id as usize].push((
                    entry.kind,
                    entry.text,
                    entry.description,
                    entry.dangerous,
                ));
            }
            for (command, entries) in index.commands.into_iter().zip(grouped) {
                kept.insert(command.name.clone(), Parsed { command, entries });
            }
        }
        let mut changed = Vec::new();
        for (position, executable) in executables.iter().enumerate() {
            let unchanged = kept.get(&executable.name).is_some_and(|old| {
                old.command.path == executable.path && old.command.mtime == executable.mtime
            });
            if !unchanged {
                kept.remove(&executable.name);
                changed.push(position);
            }
        }
        let present: HashSet<&str> = executables.iter().map(|e| e.name.as_str()).collect();
        let before = kept.len();
        kept.retain(|name, _| present.contains(name.as_str()));
        let removed = before - kept.len();
        Indexer {
            reader,
            language: language.to_string(),
            executables,
            kept,
            changed,
            removed,
        }
    }

    /// Number of commands whose man page has to be read.
    pub fn pending(&self) -> usize {
        self.changed.len()
    }

    /// Reads the man pages of all changed commands on one worker thread per CPU and calls `tick`
    /// after each command. A command without page, or whose man call fails, becomes `NameOnly`.
    /// Then merges them with the kept commands sorted by name, creates one summary entry per
    /// command plus its option and example entries (with the danger flag) and builds the index.
    pub fn run(self, tick: impl Fn() + Sync) -> (Index, Report) {
        let Indexer {
            reader,
            language,
            executables,
            mut kept,
            changed,
            removed,
        } = self;
        let next = AtomicUsize::new(0);
        let workers = thread::available_parallelism()
            .map_or(4, |count| count.get())
            .min(changed.len().max(1));
        let parsed: Vec<(usize, Parsed)> = thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    scope.spawn(|| {
                        let mut done = Vec::new();
                        loop {
                            let slot = next.fetch_add(1, Ordering::Relaxed);
                            let Some(&position) = changed.get(slot) else {
                                break;
                            };
                            done.push((position, Self::parse(&reader, &executables[position])));
                            tick();
                        }
                        done
                    })
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|handle| handle.join().expect("indexer worker panicked"))
                .collect()
        });

        let changed_count = parsed.len();
        for (_, item) in parsed {
            kept.insert(item.command.name.clone(), item);
        }
        let mut items: Vec<Parsed> = kept.into_values().collect();
        items.sort_by(|a, b| a.command.name.cmp(&b.command.name));

        let mut commands = Vec::with_capacity(items.len());
        let mut entries = Vec::new();
        for (id, item) in items.into_iter().enumerate() {
            for (kind, text, description, dangerous) in item.entries {
                entries.push(Entry::new(id as u32, kind, &text, &description, dangerous));
            }
            commands.push(item.command);
        }
        let report = Report {
            commands: commands.len(),
            with_man: commands
                .iter()
                .filter(|command| command.source == Source::Man)
                .count(),
            changed: changed_count,
            removed,
        };
        let built_at = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |duration| duration.as_secs());
        (Index::new(built_at, &language, commands, entries), report)
    }

    /// Reads and parses the man page of one executable into a command with its entries.
    fn parse(reader: &ManReader, executable: &Executable) -> Parsed {
        let page = reader
            .read(&executable.name)
            .ok()
            .flatten()
            .map(|text| ManParser::parse(&executable.name, &text));
        let mut command = Command {
            name: executable.name.clone(),
            path: executable.path.clone(),
            mtime: executable.mtime,
            source: Source::NameOnly,
            summary: String::new(),
            synopsis: Vec::new(),
        };
        let mut entries = Vec::new();
        if let Some(page) = page {
            command.source = Source::Man;
            command.summary = page.summary;
            command.synopsis = page.synopsis;
            for option in page.options {
                let dangerous = Danger::check_flags(&option.flags);
                entries.push((
                    EntryKind::Option,
                    option.flags,
                    option.description,
                    dangerous,
                ));
            }
            for example in page.examples {
                let dangerous = Danger::check(&example.line);
                entries.push((
                    EntryKind::Example,
                    example.line,
                    example.description,
                    dangerous,
                ));
            }
        }
        entries.insert(
            0,
            (
                EntryKind::Summary,
                command.name.clone(),
                command.summary.clone(),
                false,
            ),
        );
        Parsed { command, entries }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::man_reader::tests::{reader, script, serial};
    use std::env;
    use std::fs;
    use std::path::PathBuf;
    use std::time::Duration;

    const PAGE: &str = "UNZIP(1L)                                  UNZIP(1L)

NAME
     unzip - list, test and extract compressed files in a ZIP archive

SYNOPSIS
     unzip [-Z] file[.zip] [file(s) ...]  [-x xfile(s) ...] [-d exdir]

ARGUMENTS
     [-d exdir]
            An  optional  directory to which to extract files.

EXAMPLES
     To extract all members of letters.zip into the current directory only:

     unzip -j letters
";

    fn fake_man(tag: &str) -> ManReader {
        let page =
            env::temp_dir().join(format!("kd-how-indexer-page-{tag}-{}", std::process::id()));
        fs::write(&page, PAGE).unwrap();
        let man = script(
            &format!("indexer-{tag}"),
            &format!(
                "[ \"$6\" = unzip ] && cat '{}' && exit 0\nexit 16",
                page.display()
            ),
        );
        reader(man, Duration::from_secs(5), 1024 * 1024)
    }

    fn executable(name: &str, mtime: u64) -> Executable {
        Executable {
            name: name.into(),
            path: PathBuf::from(format!("/usr/bin/{name}")),
            mtime,
        }
    }

    #[test]
    fn builds_from_man_pages_and_name_only_commands() {
        let _guard = serial();
        let ticks = AtomicUsize::new(0);
        let indexer = Indexer::with(
            fake_man("build"),
            "en",
            vec![executable("unzip", 1), executable("zipnote", 1)],
            None,
            false,
        );
        assert_eq!(indexer.pending(), 2);
        let (index, report) = indexer.run(|| {
            ticks.fetch_add(1, Ordering::Relaxed);
        });
        assert_eq!(ticks.load(Ordering::Relaxed), 2);
        assert_eq!(
            (
                report.commands,
                report.with_man,
                report.changed,
                report.removed
            ),
            (2, 1, 2, 0)
        );
        let unzip = index.command("unzip").unwrap();
        assert_eq!(
            unzip.summary,
            "list, test and extract compressed files in a ZIP archive"
        );
        assert_eq!(index.command("zipnote").unwrap().source, Source::NameOnly);
        let kinds: Vec<(EntryKind, &str)> = index
            .entries
            .iter()
            .filter(|entry| entry.command_id == 0)
            .map(|entry| (entry.kind, entry.text.as_str()))
            .collect();
        assert_eq!(
            kinds,
            [
                (EntryKind::Summary, "unzip"),
                (EntryKind::Option, "-d exdir"),
                (EntryKind::Example, "unzip -j letters")
            ]
        );
        assert!(!index.postings("zipnot").is_empty());
    }

    #[test]
    fn update_reads_only_changed_and_drops_removed() {
        let _guard = serial();
        let (first, _) = Indexer::with(
            fake_man("update"),
            "en",
            vec![executable("unzip", 1), executable("zipnote", 1)],
            None,
            false,
        )
        .run(|| {});
        let entry_count = first.entries.len();

        let unchanged = Indexer::with(
            fake_man("update"),
            "en",
            vec![executable("unzip", 1)],
            Some(first),
            false,
        );
        assert_eq!(unchanged.pending(), 0);
        let (second, report) = unchanged.run(|| {});
        assert_eq!((report.changed, report.removed), (0, 1));
        assert_eq!(second.entries.len(), entry_count - 1);
        assert_eq!(second.command("unzip").unwrap().source, Source::Man);

        let touched = Indexer::with(
            fake_man("update"),
            "en",
            vec![executable("unzip", 2)],
            Some(second),
            false,
        );
        assert_eq!(touched.pending(), 1);
        let full = Indexer::with(
            fake_man("update"),
            "en",
            vec![executable("unzip", 2)],
            None,
            true,
        );
        assert_eq!(full.pending(), 1);
        let (english, _) = Indexer::with(
            fake_man("update"),
            "en",
            vec![executable("unzip", 2)],
            None,
            false,
        )
        .run(|| {});
        let german = Indexer::with(
            fake_man("update"),
            "de",
            vec![executable("unzip", 2)],
            Some(english),
            false,
        );
        assert_eq!(german.pending(), 1);
    }
}
