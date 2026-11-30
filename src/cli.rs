use std::process::Command;
use std::thread::{self, JoinHandle};

use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{ArgAction, CommandFactory, Parser};
use lingua_i18n_rs::prelude::*;

use crate::core::examples::{Examples, Issue};
use crate::core::manual::Manual;
use crate::core::storage::{Config, Learned, Storage};
use crate::core::{Answer, Finder, Outcome};
use crate::kd_cli::bar::BarStyle;
use crate::kd_cli::choice_prompt::Choice;
use crate::kd_cli::confirm::Confirm;
use crate::kd_cli::help_formatter::HelpFormatter;
use crate::kd_cli::input::Input;
use crate::kd_cli::logo::Logo;
use crate::kd_cli::output::Output;
use crate::kd_cli::progress::{Progress, ProgressUnit};
use crate::kd_cli::prompt::PromptError;
use crate::kd_cli::select::Select;
use crate::kd_cli::spinner::Spinner;
use crate::kd_cli::terminal::Terminal;
use crate::kd_cli::text::Text;
use crate::kd_cli::texts::Texts;

const LANGUAGES: &[(&str, &str)] = &[
    ("en", include_str!("../languages/en.json")),
    ("de", include_str!("../languages/de.json")),
];
const EXAMPLES: &str = "examples.txt";
const EXIT_OK: i32 = 0;
const EXIT_ERROR: i32 = 1;
const EXIT_ARGS: i32 = 2;
const HINT_MARGIN: usize = 8;
const MIN_HINT: usize = 20;
const PARAGRAPH_WIDTH: usize = 72;

#[derive(Parser)]
#[command(name = "how", disable_help_flag = true, disable_version_flag = true)]
struct Args {
    #[arg(value_name = "question")]
    words: Vec<String>,

    #[arg(short = 'n', long, value_name = "n", value_parser = clap::value_parser!(u16).range(1..))]
    limit: Option<u16>,

    #[arg(short = 'c', long, value_name = "name")]
    command: Option<String>,

    #[arg(short = 'u', long, conflicts_with_all = ["add", "remove", "list", "edit", "forget", "words", "command"])]
    update: bool,

    #[arg(short = 'a', long, conflicts_with_all = ["remove", "list", "edit", "forget", "words", "command"])]
    add: bool,

    #[arg(short = 'r', long, value_name = "id", conflicts_with_all = ["list", "edit", "forget", "words", "command"])]
    remove: Option<u32>,

    #[arg(short = 'l', long, conflicts_with_all = ["edit", "forget", "words", "command"])]
    list: bool,

    #[arg(short = 'e', long, conflicts_with_all = ["forget", "words", "command"])]
    edit: bool,

    #[arg(long, conflicts_with_all = ["words", "command"])]
    forget: bool,

    #[arg(long, value_name = "mode", value_parser = ["auto", "always", "never"])]
    color: Option<String>,

    #[arg(long, value_name = "lang", value_parser = ["auto", "en", "de"])]
    lang: Option<String>,

    #[arg(short = 'h', long, action = ArgAction::SetTrue)]
    help: bool,

    #[arg(short = 'V', long, action = ArgAction::SetTrue)]
    version: bool,
}

pub struct Cli {
    args: Args,
    config: Config,
    storage: Option<Storage>,
}

impl Cli {
    /// Loads config and texts, applies language and color (config first, then the flags),
    /// parses the arguments and runs help, version, forget, one question or the interactive
    /// mode. A parse error prints the translated error and the usage. Returns the exit code.
    pub fn run() -> i32 {
        let storage = Storage::new().ok();
        let config = storage
            .as_ref()
            .and_then(|storage| storage.config().ok())
            .unwrap_or(Config {
                limit: 5,
                color: "auto".into(),
                lang: "auto".into(),
            });
        for (code, json) in LANGUAGES {
            let _ = Lingua::load_translations_from_str(code, json);
        }
        Self::set_language(&config.lang);
        Terminal::parse_color_mode(&config.color);

        let args = match Args::try_parse() {
            Ok(args) => args,
            Err(error) => {
                Self::argument_error(&error);
                return EXIT_ARGS;
            }
        };
        if let Some(lang) = &args.lang {
            Self::set_language(lang);
        }
        if let Some(color) = &args.color {
            Terminal::parse_color_mode(color);
        }
        Cli {
            args,
            config,
            storage,
        }
        .dispatch()
    }

    fn dispatch(&self) -> i32 {
        if self.args.help {
            Output::banner(Logo::LINES, "");
            Self::help().print();
            return EXIT_OK;
        }
        if self.args.version {
            Output::banner(Logo::LINES, env!("CARGO_PKG_VERSION"));
            return EXIT_OK;
        }
        if self.args.forget {
            return match self.storage.as_ref().map(Storage::forget) {
                Some(Ok(true)) => {
                    Output::success(&t("history.forgotten"), "");
                    EXIT_OK
                }
                Some(Ok(false)) => {
                    Output::info(&t("history.none"), "");
                    EXIT_OK
                }
                _ => {
                    Output::error(&t("error.history"), "");
                    EXIT_ERROR
                }
            };
        }

        if self.args.update {
            return match self.manual(true) {
                Some(_) => EXIT_OK,
                None => EXIT_ERROR,
            };
        }
        if self.args.add {
            return self.add();
        }
        if self.args.list {
            return self.list();
        }
        if let Some(id) = self.args.remove {
            return self.remove(id);
        }
        if self.args.edit {
            return self.edit();
        }

        let Some(manual) = self.manual(false) else {
            return EXIT_ERROR;
        };
        let examples = self
            .examples()
            .map(|examples| examples.items)
            .unwrap_or_default();
        let history = match &self.storage {
            Some(storage) => storage.history().unwrap_or_default(),
            None => {
                Output::warn(&t("error.storage"), "");
                Vec::new()
            }
        };
        let loader = thread::spawn(move || Finder::new(manual, history, &examples));

        if self.args.words.is_empty() {
            return match self.interactive(loader) {
                Ok(()) => EXIT_OK,
                Err(_) => EXIT_ERROR,
            };
        }
        let spinner = Spinner::new(&t("spinner.loading"));
        let Some(finder) = Self::finder(loader) else {
            return EXIT_ERROR;
        };
        if !self.known_command(&finder) {
            return EXIT_ERROR;
        }
        let (outcome, _) = finder.ask(
            &self.args.words.join(" "),
            self.limit(),
            &[],
            self.args.command.as_deref(),
        );
        drop(spinner);
        match outcome {
            Outcome::Sure(answer) => Self::show(&answer),
            Outcome::Choices(answers) => {
                Output::info(&t("answer.choices"), "");
                answers.iter().for_each(Self::show);
            }
            Outcome::Unknown => Output::info(&t("answer.unknown"), &t("answer.hint")),
        }
        EXIT_OK
    }

    /// Waits for the finder built in the background; prints the error when it failed.
    fn finder(loader: JoinHandle<Result<Finder, String>>) -> Option<Finder> {
        match loader.join() {
            Ok(Ok(finder)) => Some(finder),
            Ok(Err(detail)) => {
                Output::error(&tw("error.data", &[("detail", &detail)]), "");
                None
            }
            Err(_) => {
                Output::error(&tw("error.data", &[("detail", "")]), "");
                None
            }
        }
    }

    /// Loads the manual of the installed commands in the user's language. A cached manual with
    /// the same fingerprint is used as is unless `fresh` is set; otherwise all pages are read
    /// with a progress line and the result is cached in the data directory.
    fn manual(&self, fresh: bool) -> Option<Manual> {
        let german = Texts::get().german;
        let sources = Manual::sources(german);
        if sources.list.is_empty() {
            Output::error(&t("error.manual"), "");
            return None;
        }
        let name = format!("manual.{}.json", if german { "de" } else { "en" });
        if let Some(storage) = &self.storage
            && !fresh
            && let Ok(Some(text)) = storage.read(&name)
            && let Some(manual) = Manual::from_json(&text, sources.fingerprint)
        {
            return Some(manual);
        }

        let mut progress = Progress::new(
            &t("manual.reading"),
            sources.list.len() as u64,
            ProgressUnit::Count,
            BarStyle::Block,
        );
        let manual = Manual::build(sources, &|| progress.advance(1));
        progress.finish(&tw(
            "manual.read",
            &[("pages", &manual.pages.len().to_string())],
        ));
        if let Some(storage) = &self.storage
            && storage.store(&name, &manual.to_json()).is_err()
        {
            Output::warn(&t("error.cache"), "");
        }
        Some(manual)
    }

    /// Shows title and introduction, then asks one question while the finder is still being
    /// built; a spinner runs when it is not ready yet. A sure answer is shown directly.
    /// Otherwise the user picks one of the choices (explained before the first ones), which is
    /// remembered and shown, or "none of these", which remembers all shown choices as rejected
    /// and asks again without them until nothing is left. A prompt error is already printed by
    /// kd-ui.
    fn interactive(&self, loader: JoinHandle<Result<Finder, String>>) -> Result<(), PromptError> {
        Output::section(&t("intro.title"), "");
        Self::paragraph(&t("intro.text"));
        Terminal::write("\n");
        let input = match Input::new(&t("prompt.query")).text() {
            Ok(input) => input,
            Err(PromptError::Aborted) => return Ok(()),
            Err(error) => return Err(error),
        };
        let spinner = (!loader.is_finished()).then(|| Spinner::new(&t("spinner.loading")));
        let Some(finder) = Self::finder(loader) else {
            return Err(PromptError::Aborted);
        };
        drop(spinner);
        if !self.known_command(&finder) {
            return Err(PromptError::Aborted);
        }

        let mut rejected: Vec<(String, String)> = Vec::new();
        loop {
            let (outcome, tokens) = finder.ask(
                &input,
                self.limit(),
                &rejected,
                self.args.command.as_deref(),
            );
            let answers = match outcome {
                Outcome::Sure(answer) => {
                    Self::show(&answer);
                    return Ok(());
                }
                Outcome::Unknown if rejected.is_empty() => {
                    Output::info(&t("answer.unknown"), &t("answer.hint"));
                    return Ok(());
                }
                Outcome::Unknown => {
                    Output::info(&t("answer.exhausted"), "");
                    return Ok(());
                }
                Outcome::Choices(answers) => answers,
            };

            if rejected.is_empty() {
                Terminal::write("\n");
                Self::paragraph(&t("choice.explain"));
                Terminal::write("\n");
            }
            let label_width = answers
                .iter()
                .map(|answer| Text::width(&answer.command_line))
                .max()
                .unwrap_or(0);
            let hint_width = Terminal::width()
                .saturating_sub(label_width + HINT_MARGIN)
                .max(MIN_HINT);
            let mut choices: Vec<Choice> = answers
                .iter()
                .map(|answer| {
                    let hint = if answer.title == answer.summary {
                        format!("{}: {}", answer.command, answer.summary)
                    } else {
                        format!("{}: {} · {}", answer.command, answer.summary, answer.title)
                    };
                    Choice::new(&answer.command_line, &Text::truncate(&hint, hint_width))
                })
                .collect();
            choices.push(Choice::new(&t("choice.none"), &t("choice.none_hint")));
            let index = match Select::new(&t("prompt.choose"), choices).run() {
                Ok(index) => index,
                Err(PromptError::Aborted) => return Ok(()),
                Err(error) => return Err(error),
            };

            match answers.get(index) {
                Some(answer) => {
                    self.remember(answer, &tokens, true);
                    Self::show(answer);
                    return Ok(());
                }
                None => {
                    for answer in &answers {
                        self.remember(answer, &tokens, false);
                        rejected.push((answer.command.clone(), answer.line.clone()));
                    }
                }
            }
        }
    }

    /// Checks the command given with `--command`; prints an error when there is neither a
    /// manual page nor an own example for it.
    fn known_command(&self, finder: &Finder) -> bool {
        match &self.args.command {
            Some(name) if !finder.knows(name) => {
                Output::error(&tw("error.command", &[("name", name)]), "");
                false
            }
            _ => true,
        }
    }

    /// Reads the own examples; prints the problems of broken blocks. `None` without a data
    /// directory or when the file cannot be read.
    fn examples(&self) -> Option<Examples> {
        let storage = self.storage.as_ref()?;
        match storage.read(EXAMPLES) {
            Ok(text) => {
                let examples = Examples::parse(&text.unwrap_or_default());
                Self::issues(&examples.issues);
                Some(examples)
            }
            Err(_) => {
                Output::error(&t("error.examples"), "");
                None
            }
        }
    }

    /// Prints a warning per problem in `examples.txt` with its line.
    fn issues(issues: &[Issue]) {
        for issue in issues {
            let message = match issue {
                Issue::UnknownKey { line, key } => tw(
                    "issue.unknown_key",
                    &[
                        ("file", EXAMPLES),
                        ("line", &line.to_string()),
                        ("key", key),
                    ],
                ),
                Issue::Unparsable { line } => tw(
                    "issue.unparsable",
                    &[("file", EXAMPLES), ("line", &line.to_string())],
                ),
                Issue::Incomplete { line, id } => tw(
                    "issue.incomplete",
                    &[
                        ("file", EXAMPLES),
                        ("line", &line.to_string()),
                        ("id", &id.to_string()),
                    ],
                ),
                Issue::DuplicateId { line, id } => tw(
                    "issue.duplicate",
                    &[
                        ("file", EXAMPLES),
                        ("line", &line.to_string()),
                        ("id", &id.to_string()),
                    ],
                ),
            };
            Output::warn(&message, "");
        }
    }

    /// Asks command, line, description and tags (prefilled with the command), confirms a command
    /// that is not installed and appends the example.
    fn add(&self) -> i32 {
        let Some(storage) = &self.storage else {
            Output::error(&t("error.storage"), "");
            return EXIT_ERROR;
        };
        let Some(mut examples) = self.examples() else {
            return EXIT_ERROR;
        };
        let asked = (|| -> Result<Option<(String, String, String, String)>, PromptError> {
            let command = Input::new(&t("add.command")).text()?;
            if !Manual::installed().contains(&command)
                && !Confirm::new(&tw("add.not_installed", &[("name", &command)]), false).ask()?
            {
                return Ok(None);
            }
            let line = Input::new(&t("add.line")).text()?;
            let description = Input::new(&t("add.description")).text()?;
            let tags = Input::new(&t("add.tags")).default_value(&command).text()?;
            Ok(Some((command, line, description, tags)))
        })();
        let (command, line, description, tags) = match asked {
            Ok(Some(values)) => values,
            Ok(None) | Err(PromptError::Aborted) => return EXIT_OK,
            Err(PromptError::NotInteractive) => return EXIT_ERROR,
        };
        let tags: Vec<String> = tags.split_whitespace().map(str::to_string).collect();
        let id = examples.add(&command, &line, &description, &tags);
        match storage.store(EXAMPLES, examples.text()) {
            Ok(()) => {
                Output::success(&t("add.saved"), &tw("number", &[("id", &id.to_string())]));
                EXIT_OK
            }
            Err(_) => {
                Output::error(&t("error.examples"), "");
                EXIT_ERROR
            }
        }
    }

    /// Lists the own examples with number, command line and description.
    fn list(&self) -> i32 {
        let Some(examples) = self.examples() else {
            return EXIT_ERROR;
        };
        if examples.items.is_empty() {
            Output::info(&t("list.empty"), "");
            return EXIT_OK;
        }
        Output::section(&t("list.title"), "");
        for example in &examples.items {
            Output::detail(
                &tw("number", &[("id", &example.id.to_string())]),
                &example.line,
            );
            if !example.description.is_empty() {
                Output::detail("", &example.description);
            }
        }
        EXIT_OK
    }

    /// Removes the own example with the id.
    fn remove(&self, id: u32) -> i32 {
        let number = tw("number", &[("id", &id.to_string())]);
        let (Some(storage), Some(mut examples)) = (&self.storage, self.examples()) else {
            return EXIT_ERROR;
        };
        if !examples.remove(id) {
            Output::error(&t("remove.unknown"), &number);
            return EXIT_ERROR;
        }
        match storage.store(EXAMPLES, examples.text()) {
            Ok(()) => {
                Output::success(&t("remove.done"), &number);
                EXIT_OK
            }
            Err(_) => {
                Output::error(&t("error.examples"), "");
                EXIT_ERROR
            }
        }
    }

    /// Creates `examples.txt` when missing and opens it in `$VISUAL`, `$EDITOR` or `vi`. The
    /// editor value is split at whitespace into program and arguments.
    fn edit(&self) -> i32 {
        let Some(path) = self
            .storage
            .as_ref()
            .and_then(|storage| storage.create(EXAMPLES).ok())
        else {
            Output::error(&t("error.examples"), "");
            return EXIT_ERROR;
        };
        let editor = ["VISUAL", "EDITOR"]
            .iter()
            .filter_map(|name| std::env::var(name).ok())
            .find(|value| !value.trim().is_empty())
            .unwrap_or_else(|| "vi".into());
        let mut parts = editor.split_whitespace();
        let program = parts.next().unwrap_or("vi");
        match Command::new(program).args(parts).arg(&path).status() {
            Ok(status) if status.success() => EXIT_OK,
            _ => {
                Output::error(&tw("error.editor", &[("editor", &editor)]), "");
                EXIT_ERROR
            }
        }
    }

    /// Appends the picked or rejected answer with the question tokens to the history.
    fn remember(&self, answer: &Answer, tokens: &[String], picked: bool) {
        let Some(storage) = &self.storage else {
            return;
        };
        let learned = Learned {
            picked,
            command: answer.command.clone(),
            line: answer.line.clone(),
            tokens: tokens.to_vec(),
        };
        if storage.remember(&learned).is_err() {
            Output::warn(&t("error.history"), "");
        }
    }

    /// Prints command and summary as title, the command line, a warning for dangerous commands,
    /// the manual text, which
    /// placeholders to replace, a note when the page exists only in English and where to read
    /// more.
    fn show(answer: &Answer) {
        let title = if answer.own {
            format!("{} · {}", answer.command, t("answer.own"))
        } else {
            format!("{} · {}", answer.command, answer.summary)
        };
        Output::section(&title, "");
        Output::value(&answer.command_line);
        if answer.danger {
            Output::warn(&t("answer.danger"), "");
            Terminal::write("\n");
        }
        if !answer.text.is_empty() {
            Self::paragraph(&answer.text);
        }
        if let Some((last, first)) = answer.placeholders.split_last() {
            if !answer.text.is_empty() {
                Terminal::write("\n");
            }
            let names = if first.is_empty() {
                last.clone()
            } else {
                format!("{} {} {last}", first.join(", "), t("answer.and"))
            };
            Self::paragraph(&tw("answer.placeholders", &[("names", &names)]));
        }
        if answer.english && Texts::get().german {
            Terminal::write("\n");
            Output::info(&t("answer.english"), "");
        }
        Terminal::write("\n");
        let page = if answer.section.is_empty() {
            format!("man {}", answer.command)
        } else {
            format!("man {} {}", answer.section, answer.command)
        };
        Output::detail(&t("answer.more"), &page);
    }

    /// Prints the text muted and wrapped at word boundaries to the terminal width (at most 72
    /// columns).
    fn paragraph(text: &str) {
        let width = Terminal::width()
            .min(PARAGRAPH_WIDTH)
            .saturating_sub(2)
            .max(20);
        let mut line = String::new();
        for word in text.split_whitespace() {
            if !line.is_empty() && Text::width(&line) + 1 + Text::width(word) > width {
                Output::muted(&line);
                line.clear();
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(word);
        }
        if !line.is_empty() {
            Output::muted(&line);
        }
    }

    fn limit(&self) -> usize {
        self.args.limit.map_or(self.config.limit, usize::from)
    }

    /// Builds the help from the clap arguments with translated descriptions (`help.<id>`) and
    /// value names (`value.<id>`).
    fn help() -> HelpFormatter {
        let mut help = Self::usage();
        for arg in Args::command()
            .get_arguments()
            .filter(|arg| !arg.is_positional())
        {
            let id = arg.get_id().as_str();
            let short = arg
                .get_short()
                .map_or("    ".to_string(), |c| format!("-{c}, "));
            let long = arg
                .get_long()
                .map(|name| format!("--{name}"))
                .unwrap_or_default();
            let value = if arg.get_action().takes_values() {
                t(&format!("value.{id}"))
            } else {
                String::new()
            };
            help = help.option(&format!("{short}{long}"), &t(&format!("help.{id}")), &value);
        }
        help
    }

    fn usage() -> HelpFormatter {
        HelpFormatter::new("how", env!("CARGO_PKG_VERSION"), &t("app.description"))
            .usage(&t("usage.interactive"))
            .usage(&t("usage.ask"))
    }

    /// Prints a clap error as translated kd-ui error, followed by the usage on stderr.
    fn argument_error(error: &clap::Error) {
        let context = |kind: ContextKind| match error.get(kind) {
            Some(ContextValue::String(value)) => value.clone(),
            Some(ContextValue::Strings(values)) => values.join(", "),
            _ => String::new(),
        };
        let flag = context(ContextKind::InvalidArg);
        let value = context(ContextKind::InvalidValue);
        let message = match error.kind() {
            ErrorKind::UnknownArgument => tw("error.unknown_flag", &[("flag", &flag)]),
            ErrorKind::InvalidValue if value.is_empty() => {
                tw("error.missing_value", &[("flag", &flag)])
            }
            ErrorKind::InvalidValue | ErrorKind::ValueValidation => {
                tw("error.invalid_value", &[("flag", &flag), ("value", &value)])
            }
            ErrorKind::ArgumentConflict => tw(
                "error.conflict",
                &[(
                    "flags",
                    &format!("{flag}, {}", context(ContextKind::PriorArg)),
                )],
            ),
            _ => t("error.arguments"),
        };
        Output::error(&message, "");
        Terminal::write_error(&format!("\n{}", Self::usage().render()));
    }

    /// Sets kd-ui to German or English for `de`/`en` (keeps the detected language for `auto`)
    /// and switches lingua to the same language.
    fn set_language(lang: &str) {
        match lang {
            "de" => Texts::set_german(true),
            "en" => Texts::set_german(false),
            _ => {}
        }
        let _ = Lingua::set_language(if Texts::get().german { "de" } else { "en" });
    }
}

/// Returns the translation of the key, the key itself when it is missing.
fn t(key: &str) -> String {
    tw(key, &[])
}

/// Returns the translation of the key with `{{name}}` placeholders replaced.
fn tw(key: &str, params: &[(&str, &str)]) -> String {
    Lingua::t(key, params).unwrap_or_else(|_| key.to_string())
}
