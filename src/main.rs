mod cli;
mod core;
mod kd_cli;
mod system;

use cli::app::App;

fn main() {
    std::process::exit(App::run());
}
