use std::path::Path;

use crate::cli::tr::Tr;
use crate::cli::view::View;
use crate::core::examples::Examples;
use crate::core::search::{HitKind, Search, SearchResult};
use crate::kd_cli::choice_prompt::Choice;
use crate::kd_cli::input::Input;
use crate::kd_cli::output::Output;
use crate::kd_cli::prompt::PromptError;
use crate::kd_cli::select::Select;

pub struct Interactive<'a> {
    search: Search<'a>,
    limit: usize,
    only: Option<&'a str>,
    examples_path: &'a Path,
}

impl<'a> Interactive<'a> {
    pub fn new(
        search: Search<'a>,
        limit: usize,
        only: Option<&'a str>,
        examples_path: &'a Path,
    ) -> Self {
        Interactive {
            search,
            limit,
            only,
            examples_path,
        }
    }

    /// Asks for a query, lists the hits of all found commands plus "new search" and "quit",
    /// shows the detail view of the chosen hit and offers to save it as own example. An empty
    /// query, "quit" or Esc ends the loop.
    pub fn run(&self) -> Result<(), PromptError> {
        loop {
            let query = match Input::new(&Tr::get("prompt.query")).text() {
                Ok(query) => query,
                Err(PromptError::Aborted) => return Ok(()),
                Err(error) => return Err(error),
            };
            let result = self.search.run(&query, self.limit, self.only);
            if result.commands.is_empty() {
                View::results(&result);
                continue;
            }
            if !self.pick(&result)? {
                return Ok(());
            }
        }
    }

    /// Shows the hit list until "new search" (returns true) or "quit"/Esc (returns false). Each
    /// row starts with the command name padded to the longest one. A command without hits gets
    /// one row with its first synopsis line (or its name) and the summary as hint.
    fn pick(&self, result: &SearchResult) -> Result<bool, PromptError> {
        let rows: Vec<(usize, Option<usize>)> = result
            .commands
            .iter()
            .enumerate()
            .flat_map(|(c, command)| {
                let hits: Vec<(usize, Option<usize>)> =
                    (0..command.hits.len()).map(|h| (c, Some(h))).collect();
                if hits.is_empty() {
                    vec![(c, None)]
                } else {
                    hits
                }
            })
            .collect();
        let width = result
            .commands
            .iter()
            .map(|command| command.name.chars().count())
            .max()
            .unwrap_or(0);
        loop {
            let mut choices: Vec<Choice> = rows
                .iter()
                .map(|&(c, h)| {
                    let command = &result.commands[c];
                    let (text, hint) = match h {
                        Some(h) => (
                            command.hits[h].text.as_str(),
                            command.hits[h].description.as_str(),
                        ),
                        None => (
                            command.synopsis.as_deref().unwrap_or(&command.name),
                            command.summary.as_str(),
                        ),
                    };
                    Choice::new(&format!("{:<width$}  {text}", command.name), hint)
                })
                .collect();
            choices.push(Tr::get("choice.new_search").as_str().into());
            choices.push(Tr::get("choice.quit").as_str().into());
            let index = match Select::new(&Tr::get("prompt.results"), choices).run() {
                Ok(index) => index,
                Err(PromptError::Aborted) => return Ok(false),
                Err(error) => return Err(error),
            };
            if index == rows.len() {
                return Ok(true);
            }
            if index > rows.len() {
                return Ok(false);
            }
            let (c, h) = rows[index];
            let command = &result.commands[c];
            let hit = h.map(|h| &command.hits[h]);
            match hit {
                Some(hit) => View::hit(command, hit),
                None => View::overview(command),
            }

            let mut actions = Vec::new();
            if hit.is_some_and(|hit| hit.kind != HitKind::Own) {
                actions.push(Tr::get("choice.save"));
            }
            actions.push(Tr::get("choice.back"));
            actions.push(Tr::get("choice.quit"));
            let choices = actions
                .iter()
                .map(|action| action.as_str().into())
                .collect();
            let action = match Select::new(&Tr::get("prompt.next"), choices).run() {
                Ok(index) => actions[index].clone(),
                Err(PromptError::Aborted) => return Ok(false),
                Err(error) => return Err(error),
            };
            if action == Tr::get("choice.quit") {
                return Ok(false);
            }
            if let Some(hit) = hit
                && action == Tr::get("choice.save")
            {
                self.save(&command.name, &hit.text, &hit.description)?;
            }
        }
    }

    /// Asks for description and tags, prefilled with the hit description and the command name,
    /// and appends the example to `examples.txt`.
    fn save(&self, command: &str, line: &str, description: &str) -> Result<(), PromptError> {
        let mut description_prompt = Input::new(&Tr::get("add.description"));
        if !description.is_empty() {
            description_prompt = description_prompt.default_value(description);
        }
        let description = description_prompt.text()?;
        let tags = Input::new(&Tr::get("add.tags"))
            .default_value(command)
            .text()?;
        let tags: Vec<String> = tags.split_whitespace().map(str::to_string).collect();
        match Examples::load(self.examples_path)
            .and_then(|mut examples| examples.add(command, line, &description, &tags))
        {
            Ok(id) => Output::success(
                &Tr::get("add.saved"),
                &Tr::with("number", &[("id", &id.to_string())]),
            ),
            Err(_) => Output::error(&Tr::get("error.examples"), ""),
        }
        Ok(())
    }
}
