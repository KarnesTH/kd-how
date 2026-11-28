use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{ArgAction, CommandFactory, Parser};
use lingua_i18n_rs::prelude::*;

use crate::core::storage::{Config, Storage};
use crate::core::tasks::{Answer, Tasks};
use crate::core::{Finder, Outcome};
use crate::kd_cli::choice_prompt::Choice;
use crate::kd_cli::help_formatter::HelpFormatter;
use crate::kd_cli::input::Input;
use crate::kd_cli::output::Output;
use crate::kd_cli::prompt::PromptError;
use crate::kd_cli::select::Select;
use crate::kd_cli::terminal::Terminal;
use crate::kd_cli::texts::Texts;

const LANGUAGES: &[(&str, &str)] = &[
    ("en", include_str!("../languages/en.json")),
    ("de", include_str!("../languages/de.json")),
];
const EXIT_OK: i32 = 0;
const EXIT_ERROR: i32 = 1;
const EXIT_ARGS: i32 = 2;

#[derive(Parser)]
#[command(name = "how", disable_help_flag = true, disable_version_flag = true)]
struct Args {
    #[arg(value_name = "question")]
    words: Vec<String>,

    #[arg(short = 'n', long, value_name = "n", value_parser = clap::value_parser!(u16).range(1..))]
    limit: Option<u16>,

    #[arg(long, conflicts_with = "words")]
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
                limit: 3,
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
            Self::help().print();
            return EXIT_OK;
        }
        if self.args.version {
            Terminal::write(&format!("how {}\n", env!("CARGO_PKG_VERSION")));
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

        let tasks = match Tasks::load() {
            Ok(tasks) => tasks,
            Err(detail) => {
                Output::error(&tw("error.data", &[("detail", &detail)]), "");
                return EXIT_ERROR;
            }
        };
        let history = match &self.storage {
            Some(storage) => storage.history().unwrap_or_default(),
            None => {
                Output::warn(&t("error.storage"), "");
                Vec::new()
            }
        };
        let finder = Finder::new(tasks, &history);

        if self.args.words.is_empty() {
            return match self.interactive(&finder) {
                Ok(()) => EXIT_OK,
                Err(_) => EXIT_ERROR,
            };
        }
        let (outcome, _) = finder.ask(
            &self.args.words.join(" "),
            Texts::get().german,
            self.limit(),
        );
        match outcome {
            Outcome::Sure(answer) => Self::show(&answer),
            Outcome::Unsure(answers) => {
                Output::info(&t("answer.unsure"), "");
                answers.iter().for_each(Self::show);
            }
            Outcome::Unknown => Output::info(&t("answer.unknown"), &t("answer.hint")),
        }
        EXIT_OK
    }

    /// Asks one question and answers it. A sure answer is shown directly, an unsure one lets
    /// the user pick and the picked answer is remembered for learning. A prompt error is already
    /// printed by kd-ui.
    fn interactive(&self, finder: &Finder) -> Result<(), PromptError> {
        let input = match Input::new(&t("prompt.query")).text() {
            Ok(input) => input,
            Err(PromptError::Aborted) => return Ok(()),
            Err(error) => return Err(error),
        };
        let (outcome, query) = finder.ask(&input, Texts::get().german, self.limit());
        let picked = match outcome {
            Outcome::Sure(answer) => {
                Self::show(&answer);
                return Ok(());
            }
            Outcome::Unsure(answers) => {
                Output::info(&t("answer.unsure"), "");
                self.pick(answers)?
            }
            Outcome::Unknown => {
                Output::info(&t("answer.unknown"), &t("answer.hint"));
                return Ok(());
            }
        };
        if let (Some(answer), Some(storage)) = (picked, &self.storage)
            && storage.remember(&answer.task, &query.tokens()).is_err()
        {
            Output::warn(&t("error.history"), "");
        }
        Ok(())
    }

    /// Lets the user pick one of the answers (title, command line as hint) or none, shows the
    /// picked one and returns it.
    fn pick(&self, answers: Vec<Answer>) -> Result<Option<Answer>, PromptError> {
        if answers.is_empty() {
            Output::info(&t("answer.unknown"), &t("answer.hint"));
            return Ok(None);
        }
        let mut choices: Vec<Choice> = answers
            .iter()
            .map(|answer| Choice::new(&answer.title, &answer.line))
            .collect();
        choices.push(t("choice.none").as_str().into());
        let index = match Select::new(&t("prompt.choose"), choices).run() {
            Ok(index) => index,
            Err(PromptError::Aborted) => return Ok(None),
            Err(error) => return Err(error),
        };
        let Some(answer) = answers.into_iter().nth(index) else {
            return Ok(None);
        };
        Self::show(&answer);
        Ok(Some(answer))
    }

    /// Prints title, command line, description and the warnings for a missing tool and for
    /// tasks that change or delete data.
    fn show(answer: &Answer) {
        Output::section(&answer.title, "");
        Output::value(&answer.line);
        Output::note(&answer.description, "");
        if !answer.installed {
            Output::warn(&tw("answer.missing", &[("tool", &answer.tool)]), "");
        }
        if answer.danger {
            Output::warn(&t("answer.danger"), "");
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