use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;
use std::process::Command;

use clap::Parser;
use lingua_i18n_rs::prelude::*;

use crate::cli::args::Args;
use crate::cli::help::Help;
use crate::cli::interactive::Interactive;
use crate::cli::tr::Tr;
use crate::cli::view::View;
use crate::core::config::Config;
use crate::core::examples::Examples;
use crate::core::index::Index;
use crate::core::indexer::Indexer;
use crate::core::search::Search;
use crate::core::synonyms::Synonyms;
use crate::kd_cli::bar::BarStyle;
use crate::kd_cli::confirm::Confirm;
use crate::kd_cli::input::Input;
use crate::kd_cli::output::Output;
use crate::kd_cli::progress::{Progress, ProgressUnit};
use crate::kd_cli::prompt::PromptError;
use crate::kd_cli::terminal::Terminal;
use crate::kd_cli::texts::Texts;
use crate::system::dirs::Dirs;
use crate::system::path_scan::PathScan;

const LANGUAGES: &[(&str, &str)] = &[
    ("en", include_str!("../../languages/en.json")),
    ("de", include_str!("../../languages/de.json")),
];

const EXIT_OK: i32 = 0;
const EXIT_ERROR: i32 = 1;
const EXIT_ARGS: i32 = 2;

pub struct App {
    args: Args,
    config: Config,
}

impl App {
    /// Loads config and translations, applies language and color from the config, parses the
    /// arguments (a parse error prints the translated error and the usage and returns 2), applies
    /// `--lang` and `--color` and runs the requested action. Returns the exit code.
    pub fn run() -> i32 {
        let config = Config::path()
            .and_then(|path| Config::load(&path))
            .unwrap_or_else(|_| Config::default_values());
        Self::load_translations();
        Self::apply_language(&config.lang);
        Terminal::parse_color_mode(&config.color);

        let args = match Args::try_parse() {
            Ok(args) => args,
            Err(error) => {
                Help::error(&error);
                return EXIT_ARGS;
            }
        };
        if let Some(lang) = &args.lang {
            Self::apply_language(lang);
        }
        if let Some(color) = &args.color {
            Terminal::parse_color_mode(color);
        }
        View::config_issues(&config.invalid);
        App { args, config }.dispatch()
    }

    /// Runs help, version, update, add, remove, list, edit, a search or the interactive mode.
    fn dispatch(&self) -> i32 {
        if self.args.help {
            Help::print();
            return EXIT_OK;
        }
        if self.args.version {
            Help::version();
            return EXIT_OK;
        }
        if self.args.update {
            let previous = Index::path().ok().and_then(|path| Index::load(&path).ok());
            return match self.update(previous, self.args.full) {
                Some(_) => EXIT_OK,
                None => EXIT_ERROR,
            };
        }
        let Ok(examples_path) = Examples::path() else {
            Output::error(&Tr::get("error.data_dir"), "");
            return EXIT_ERROR;
        };
        if self.args.add {
            return self.add(&examples_path);
        }
        if let Some(id) = self.args.remove {
            return self.remove(&examples_path, id);
        }
        if self.args.list {
            return match Examples::load(&examples_path) {
                Ok(examples) => {
                    View::issues(&examples.issues);
                    View::examples(&examples.items);
                    EXIT_OK
                }
                Err(_) => {
                    Output::error(&Tr::get("error.examples"), "");
                    EXIT_ERROR
                }
            };
        }
        if self.args.edit {
            return Self::edit(&examples_path);
        }
        self.search(&examples_path)
    }

    /// Loads the index (building it first when missing or unreadable), the synonyms and the own
    /// examples, then answers the query words or starts the interactive mode without words. A
    /// prompt error is already printed by kd-ui and only sets the exit code.
    /// Ends with the stale hint when a `$PATH` directory changed after the index was built.
    fn search(&self, examples_path: &Path) -> i32 {
        let Some(index) = self.index() else {
            return EXIT_ERROR;
        };
        let synonyms = Synonyms::load();
        let examples = match Examples::load(examples_path) {
            Ok(examples) => examples,
            Err(_) => {
                Output::error(&Tr::get("error.examples"), "");
                return EXIT_ERROR;
            }
        };
        View::issues(&examples.issues);
        let search = Search::new(&index, &synonyms, &examples.items);
        let limit = self.args.limit.map_or(self.config.limit, usize::from);
        let only = self.args.command.as_deref();

        let code = if self.args.words.is_empty() {
            match Interactive::new(search, limit, only, examples_path).run() {
                Ok(()) => EXIT_OK,
                Err(_) => EXIT_ERROR,
            }
        } else {
            View::results(&search.run(&self.args.words.join(" "), limit, only));
            EXIT_OK
        };
        if PathScan::newest_dir_mtime() > index.built_at {
            Output::info(&Tr::get("hint.stale"), "");
        }
        code
    }

    /// Returns the stored index, or builds a new one with an info line when it is missing or
    /// unreadable.
    fn index(&self) -> Option<Index> {
        let path = Index::path().ok()?;
        match Index::load(&path) {
            Ok(index) => Some(index),
            Err(error) => {
                let key = if error.kind() == ErrorKind::NotFound {
                    "index.first"
                } else {
                    "index.invalid"
                };
                Output::info(&Tr::get(key), "");
                self.update(None, true)
            }
        }
    }

    /// Runs the indexer with a progress line, saves the index and prints the report. Returns the
    /// index, `None` when the data directory is unknown; a failed save is printed but the index
    /// is still returned.
    fn update(&self, previous: Option<Index>, full: bool) -> Option<Index> {
        let Ok(path) = Index::path() else {
            Output::error(&Tr::get("error.data_dir"), "");
            return None;
        };
        let indexer = Indexer::new(previous, full, Texts::get().german);
        let mut progress = Progress::new(
            &Tr::get("index.progress"),
            indexer.pending() as u64,
            ProgressUnit::Count,
            BarStyle::Block,
        );
        let (index, report) = indexer.run(|| progress.advance(1));
        progress.finish(&Tr::get("index.progress"));
        if index.save(&path).is_err() {
            Output::error(&Tr::get("error.index_save"), &path.display().to_string());
        }
        View::report(&report);
        Some(index)
    }

    /// Asks command, line, description and tags (prefilled with the command), confirms a command
    /// that is not in the index and appends the example.
    fn add(&self, examples_path: &Path) -> i32 {
        let installed = Index::path().ok().and_then(|path| Index::load(&path).ok());
        let asked = (|| -> Result<Option<(String, String, String, String)>, PromptError> {
            let command = Input::new(&Tr::get("add.command")).text()?;
            if let Some(index) = &installed
                && index.command(&command).is_none()
                && !Confirm::new(&Tr::with("add.not_installed", &[("name", &command)]), false)
                    .ask()?
            {
                return Ok(None);
            }
            let line = Input::new(&Tr::get("add.line")).text()?;
            let description = Input::new(&Tr::get("add.description")).text()?;
            let tags = Input::new(&Tr::get("add.tags"))
                .default_value(&command)
                .text()?;
            Ok(Some((command, line, description, tags)))
        })();
        let (command, line, description, tags) = match asked {
            Ok(Some(values)) => values,
            Ok(None) | Err(PromptError::Aborted) => return EXIT_OK,
            Err(PromptError::NotInteractive) => return EXIT_ERROR,
        };
        let tags: Vec<String> = tags.split_whitespace().map(str::to_string).collect();
        match Examples::load(examples_path)
            .and_then(|mut examples| examples.add(&command, &line, &description, &tags))
        {
            Ok(id) => {
                Output::success(
                    &Tr::get("add.saved"),
                    &Tr::with("number", &[("id", &id.to_string())]),
                );
                EXIT_OK
            }
            Err(_) => {
                Output::error(&Tr::get("error.examples"), "");
                EXIT_ERROR
            }
        }
    }

    /// Removes the own example with the id.
    fn remove(&self, examples_path: &Path, id: u32) -> i32 {
        let number = Tr::with("number", &[("id", &id.to_string())]);
        match Examples::load(examples_path).and_then(|mut examples| examples.remove(id)) {
            Ok(true) => {
                Output::success(&Tr::get("remove.done"), &number);
                EXIT_OK
            }
            Ok(false) => {
                Output::error(&Tr::get("remove.unknown"), &number);
                EXIT_ERROR
            }
            Err(_) => {
                Output::error(&Tr::get("error.examples"), "");
                EXIT_ERROR
            }
        }
    }

    /// Creates `examples.txt` with mode `0600` when missing and opens it in `$VISUAL`, `$EDITOR`
    /// or `vi`. The editor value is split at whitespace into program and arguments.
    fn edit(examples_path: &Path) -> i32 {
        let created = examples_path
            .parent()
            .map_or(Ok(()), Dirs::ensure)
            .and_then(|_| {
                OpenOptions::new()
                    .append(true)
                    .create(true)
                    .mode(0o600)
                    .open(examples_path)
            });
        if created.is_err() {
            Output::error(&Tr::get("error.examples"), "");
            return EXIT_ERROR;
        }
        let editor = ["VISUAL", "EDITOR"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "vi".into());
        let mut parts = editor.split_whitespace();
        let program = parts.next().unwrap_or("vi");
        match Command::new(program)
            .args(parts)
            .arg(examples_path)
            .status()
        {
            Ok(status) if status.success() => EXIT_OK,
            _ => {
                Output::error(&Tr::with("error.editor", &[("editor", &editor)]), "");
                EXIT_ERROR
            }
        }
    }

    /// Loads `<data>/languages/` with lingua when the directory exists, otherwise or on failure
    /// the embedded `en.json` and `de.json`.
    fn load_translations() {
        if let Ok(dir) = Dirs::data().map(|data| data.join("languages"))
            && dir.is_dir()
            && Lingua::new(&dir.to_string_lossy()).init().is_ok()
        {
            return;
        }
        for (code, json) in LANGUAGES {
            let _ = Lingua::load_translations_from_str(code, json);
        }
    }

    /// Sets the kd-ui language for `en` or `de` (keeps the detected one for `auto`) and switches
    /// lingua to the same language.
    fn apply_language(lang: &str) {
        match lang {
            "de" => Texts::set_german(true),
            "en" => Texts::set_german(false),
            _ => {}
        }
        let _ = Lingua::set_language(if Texts::get().german { "de" } else { "en" });
    }
}
