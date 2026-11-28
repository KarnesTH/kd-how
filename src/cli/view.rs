use crate::cli::tr::Tr;
use crate::core::danger::Danger;
use crate::core::examples::{Example, Issue};
use crate::core::indexer::Report;
use crate::core::search::{CommandResult, Hit, HitKind, SearchResult};
use crate::kd_cli::output::Output;
use crate::kd_cli::style::Style;
use crate::kd_cli::theme::Theme;

pub struct View;

impl View {
    /// Prints every command as section with its summary, the synopsis line when present, each hit
    /// as labeled detail with its description below and one danger warning when a hit is
    /// dangerous. Without commands prints the searched terms as info.
    pub fn results(result: &SearchResult) {
        if result.commands.is_empty() {
            Output::info(
                &Tr::get("search.none"),
                &Tr::with("search.terms", &[("terms", &result.terms.join(", "))]),
            );
            return;
        }
        for command in &result.commands {
            Self::command(command);
        }
    }

    /// Prints one command block, see `results`.
    pub fn command(command: &CommandResult) {
        Output::section(&command.name, &command.summary);
        if let Some(synopsis) = &command.synopsis {
            Output::detail(&Tr::get("result.synopsis"), synopsis);
        }
        for hit in &command.hits {
            Output::detail(&Self::label(hit.kind), &Self::highlight(&hit.text));
            if !hit.description.is_empty() {
                Output::detail("", &hit.description);
            }
        }
        if !command.documented && command.hits.is_empty() {
            Output::muted(&Tr::get("result.no_page"));
        }
        if command.hits.iter().any(|hit| hit.dangerous) {
            Output::warn(&Tr::get("warn.danger"), "");
        }
    }

    /// Prints the detail view of one hit: section, the command line alone as value, the
    /// description and the danger warning.
    pub fn hit(command: &CommandResult, hit: &Hit) {
        Output::section(&command.name, &command.summary);
        Output::value(&hit.text);
        if !hit.description.is_empty() {
            Output::detail(&Self::label(hit.kind), &hit.description);
        }
        if hit.dangerous {
            Output::warn(&Tr::get("warn.danger"), "");
        }
    }

    /// Prints the detail view of a command without hits: section with summary and the first
    /// synopsis line as value, or the muted no page note.
    pub fn overview(command: &CommandResult) {
        Output::section(&command.name, &command.summary);
        match &command.synopsis {
            Some(synopsis) => Output::value(synopsis),
            None if !command.documented => Output::muted(&Tr::get("result.no_page")),
            None => {}
        }
    }

    /// Prints the own examples as section with count, one item per example with id and command,
    /// its description and a danger warning when needed.
    pub fn examples(examples: &[Example]) {
        if examples.is_empty() {
            Output::info(&Tr::get("list.empty"), "");
            return;
        }
        Output::section(&Tr::get("list.title"), &examples.len().to_string());
        for example in examples {
            let detail = format!("{} · {}", example.id, example.command);
            Output::item(&Self::highlight(&example.line), &detail);
            if !example.description.is_empty() {
                Output::detail("", &example.description);
            }
            if Danger::check(&example.line) {
                Output::warn(&Tr::get("warn.danger"), "");
            }
        }
    }

    /// Prints the index summary as success line.
    pub fn report(report: &Report) {
        let detail = Tr::with(
            "index.report",
            &[
                ("commands", &report.commands.to_string()),
                ("man", &report.with_man.to_string()),
                ("changed", &report.changed.to_string()),
                ("removed", &report.removed.to_string()),
            ],
        );
        Output::success(&Tr::get("index.done"), &detail);
    }

    /// Prints each problem of `examples.txt` as warning with line number.
    pub fn issues(issues: &[Issue]) {
        let file = "examples.txt";
        for issue in issues {
            let message = match issue {
                Issue::UnknownKey { line, key } => Tr::with(
                    "issue.unknown_key",
                    &[("file", file), ("line", &line.to_string()), ("key", key)],
                ),
                Issue::Unparsable { line } => Tr::with(
                    "issue.unparsable",
                    &[("file", file), ("line", &line.to_string())],
                ),
                Issue::Incomplete { line, id } => Tr::with(
                    "issue.incomplete",
                    &[
                        ("file", file),
                        ("line", &line.to_string()),
                        ("id", &id.to_string()),
                    ],
                ),
                Issue::DuplicateId { line, id } => Tr::with(
                    "issue.duplicate",
                    &[
                        ("file", file),
                        ("line", &line.to_string()),
                        ("id", &id.to_string()),
                    ],
                ),
            };
            Output::warn(&message, "");
        }
    }

    /// Prints each invalid config line as warning.
    pub fn config_issues(invalid: &[(usize, String)]) {
        for (line, _) in invalid {
            Output::warn(
                &Tr::with(
                    "issue.config",
                    &[("file", "config"), ("line", &line.to_string())],
                ),
                "",
            );
        }
    }

    /// Returns the translated label of a hit kind.
    pub fn label(kind: HitKind) -> String {
        Tr::get(match kind {
            HitKind::Own => "result.own",
            HitKind::Example => "result.example",
            HitKind::Option => "result.option",
        })
    }

    /// Paints every `<...>` placeholder in the info color.
    fn highlight(line: &str) -> String {
        let mut out = String::new();
        let mut rest = line;
        while let Some(start) = rest.find('<') {
            let Some(length) = rest[start..].find('>') else {
                break;
            };
            out.push_str(&rest[..start]);
            out.push_str(&Style::paint(
                &rest[start..=start + length],
                Theme::INFO,
                false,
            ));
            rest = &rest[start + length + 1..];
        }
        out.push_str(rest);
        out
    }
}
