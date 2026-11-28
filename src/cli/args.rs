use clap::{ArgAction, Parser};

#[derive(Parser, Debug)]
#[command(name = "how", disable_help_flag = true, disable_version_flag = true)]
pub struct Args {
    #[arg(value_name = "words")]
    pub words: Vec<String>,

    #[arg(short = 'n', long, value_name = "n", value_parser = clap::value_parser!(u16).range(1..))]
    pub limit: Option<u16>,

    #[arg(short = 'c', long, value_name = "name")]
    pub command: Option<String>,

    #[arg(short = 'u', long, conflicts_with_all = ["add", "remove", "list", "edit", "words", "command"])]
    pub update: bool,

    #[arg(long, requires = "update")]
    pub full: bool,

    #[arg(short = 'a', long, conflicts_with_all = ["remove", "list", "edit", "words", "command"])]
    pub add: bool,

    #[arg(short = 'r', long, value_name = "id", conflicts_with_all = ["list", "edit", "words", "command"])]
    pub remove: Option<u32>,

    #[arg(short = 'l', long, conflicts_with_all = ["edit", "words", "command"])]
    pub list: bool,

    #[arg(short = 'e', long, conflicts_with_all = ["words", "command"])]
    pub edit: bool,

    #[arg(long, value_name = "mode", value_parser = ["auto", "always", "never"])]
    pub color: Option<String>,

    #[arg(long, value_name = "lang", value_parser = ["auto", "en", "de"])]
    pub lang: Option<String>,

    #[arg(short = 'h', long, action = ArgAction::SetTrue)]
    pub help: bool,

    #[arg(short = 'V', long, action = ArgAction::SetTrue)]
    pub version: bool,
}
