use std::process::ExitCode;

use voidforge_lib::{tui, VERSION};

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        None => run_tui(),
        Some("--version" | "-V" | "version") => {
            println!("VoidForge {VERSION}");
            ExitCode::SUCCESS
        }
        Some("--help" | "-h" | "help") => {
            print_help();
            ExitCode::SUCCESS
        }
        Some(other) => {
            eprintln!("voidforge: unknown argument `{other}`");
            eprintln!("Run `voidforge --help` for usage.");
            ExitCode::from(2)
        }
    }
}

fn run_tui() -> ExitCode {
    match tui::run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("VoidForge: {error}");
            eprintln!("VoidForge needs a real terminal (TTY) to run its interface.");
            ExitCode::FAILURE
        }
    }
}

fn print_help() {
    println!(
        "VoidForge {VERSION} — the visual package workshop for Void Linux\n\
         \n\
         Usage:\n\
         \x20 voidforge              launch the terminal interface\n\
         \x20 voidforge --version    print the version\n\
         \x20 voidforge --help       show this help\n\
         \n\
         Inside VoidForge press ? or F1 for the complete in-app guide,\n\
         or Ctrl+K for the command palette."
    );
}
