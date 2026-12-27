use std::{env, path::PathBuf, process::ExitCode};
use topbar::{bar, config::Config};

const HELP: &str = "\
topbar, en statusrad för Hyprland

Användning: topbar [--config FIL]

  -c, --config FIL  läs inställningarna härifrån i stället för ~/.config/topbar/config.toml
  -h, --help        visa den här texten
  -V, --version     visa versionen

Signaler:
  SIGUSR1  dölj eller visa baren
  SIGUSR2  läs om inställningarna";

fn main() -> ExitCode {
    let mut config = Config::default_path();
    let mut args = env::args_os().skip(1);
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("-h" | "--help") => {
                println!("{HELP}");
                return ExitCode::SUCCESS;
            }
            Some("-V" | "--version") => {
                println!("topbar {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            Some("-c" | "--config") => match args.next().map(PathBuf::from) {
                // Förvalet får saknas, men en fil som någon pekar ut ska finnas.
                Some(path) if path.is_file() => config = Some(path),
                Some(path) => return fail(&format!("hittar inte {}", path.display())),
                None => return fail("--config behöver en fil"),
            },
            _ => return fail(&format!("okänt argument: {}\n\n{HELP}", arg.display())),
        }
    }
    let Some(config) = config else { return fail("HOME saknas") };
    match bar::run(config) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => fail(&e.to_string()),
    }
}

fn fail(message: &str) -> ExitCode {
    eprintln!("topbar: {message}");
    ExitCode::FAILURE
}
