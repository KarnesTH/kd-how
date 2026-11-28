mod cli;
mod core;
mod kd_cli;

fn main() {
    std::process::exit(cli::Cli::run());
}
