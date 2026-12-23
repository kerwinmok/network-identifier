mod args;
mod cli;
mod snapshot;
mod speedtest;
mod ui;
mod wifi;

use args::Mode;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args = match args::parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(why) => {
            eprintln!("{why}\nTry --help.");
            return ExitCode::from(2);
        }
    };
    let ok = match args.mode {
        Mode::Help => {
            print!("{}", args::HELP);
            true
        }
        Mode::Version => {
            println!("wifi-identifier {}", env!("CARGO_PKG_VERSION"));
            true
        }
        Mode::Table | Mode::Json => cli::scan(&args),
        Mode::SpeedTest => cli::speed_test(args.json),
        Mode::LocationSettings => ui::open_location_settings(),
        Mode::Dashboard => {
            let options = ui::Options {
                port: args.port,
                interval: args.interval,
                open: args.open,
                keep_alive: args.keep_alive,
            };
            ui::run(&options).inspect_err(|e| eprintln!("Could not start the dashboard: {e}")).is_ok()
        }
    };
    if ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}
