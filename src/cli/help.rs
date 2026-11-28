use clap::error::{ContextKind, ContextValue, ErrorKind};
use clap::{CommandFactory, Error};

use crate::cli::args::Args;
use crate::cli::tr::Tr;
use crate::kd_cli::help_formatter::HelpFormatter;
use crate::kd_cli::output::Output;
use crate::kd_cli::terminal::Terminal;

const USAGES: &[&str] = &[
    "usage.interactive",
    "usage.search",
    "usage.update",
    "usage.examples",
];

pub struct Help;

impl Help {
    /// Prints name, version, description, the usage lines and every option of `Args` with the
    /// translated description (`help.<id>`) and value name (`value.<id>`).
    pub fn print() {
        let mut help = Self::usage();
        for arg in Args::command()
            .get_arguments()
            .filter(|arg| !arg.is_positional())
        {
            let id = arg.get_id().as_str();
            let short = arg
                .get_short()
                .map(|c| format!("-{c}, "))
                .unwrap_or_else(|| "    ".into());
            let long = arg
                .get_long()
                .map(|name| format!("--{name}"))
                .unwrap_or_default();
            let value = if arg.get_action().takes_values() {
                Tr::get(&format!("value.{id}"))
            } else {
                String::new()
            };
            help = help.option(
                &format!("{short}{long}"),
                &Tr::get(&format!("help.{id}")),
                &value,
            );
        }
        help.print();
    }

    /// Prints the version line `how <version>`.
    pub fn version() {
        Terminal::write(&format!("how {}\n", env!("CARGO_PKG_VERSION")));
    }

    /// Prints a clap error as translated kd-ui error line, followed by the usage lines on stderr.
    pub fn error(error: &Error) {
        let context = |kind: ContextKind| match error.get(kind) {
            Some(ContextValue::String(value)) => value.clone(),
            Some(ContextValue::Strings(values)) => values.join(", "),
            _ => String::new(),
        };
        let flag = context(ContextKind::InvalidArg);
        let message = match error.kind() {
            ErrorKind::UnknownArgument => Tr::with("error.unknown_flag", &[("flag", &flag)]),
            ErrorKind::InvalidValue if context(ContextKind::InvalidValue).is_empty() => {
                Tr::with("error.missing_value", &[("flag", &flag)])
            }
            ErrorKind::InvalidValue | ErrorKind::ValueValidation => Tr::with(
                "error.invalid_value",
                &[
                    ("flag", &flag),
                    ("value", &context(ContextKind::InvalidValue)),
                ],
            ),
            ErrorKind::ArgumentConflict => {
                let flags = [flag, context(ContextKind::PriorArg)].join(", ");
                Tr::with("error.conflict", &[("flags", &flags)])
            }
            ErrorKind::MissingRequiredArgument => Tr::with("error.missing", &[("flags", &flag)]),
            _ => Tr::get("error.arguments"),
        };
        Output::error(&message, "");
        Terminal::write_error(&format!("\n{}", Self::usage().render()));
    }

    /// Builds the formatter with name, version, description and the usage lines.
    fn usage() -> HelpFormatter {
        let mut help = HelpFormatter::new(
            "how",
            env!("CARGO_PKG_VERSION"),
            &Tr::get("app.description"),
        );
        for key in USAGES {
            help = help.usage(&Tr::get(key));
        }
        help
    }
}
