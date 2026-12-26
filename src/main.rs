mod actions;
mod format;
mod model;
mod parse;
mod sample;
mod startup;
mod ui;

use std::process::ExitCode;

const HELP: &str = "\
ShadowMonitor — a system monitor for Arch Linux

Usage:
  shadowmonitor           Open the window
  shadowmonitor --dump    Print one sample and exit
  shadowmonitor --version
  shadowmonitor --help
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        print!("{HELP}");
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|arg| arg == "--version" || arg == "-V") {
        println!("shadowmonitor {}", env!("CARGO_PKG_VERSION"));
        return ExitCode::SUCCESS;
    }
    if args.iter().any(|arg| arg == "--dump") {
        sample::dump_stdout();
        return ExitCode::SUCCESS;
    }
    if let Some(unknown) = args.first() {
        eprintln!("Unknown argument: {unknown}\n{HELP}");
        return ExitCode::FAILURE;
    }
    ui::run();
    ExitCode::SUCCESS
}
