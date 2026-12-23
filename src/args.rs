//! Command-line options.

pub const HELP: &str = "\
wifi-identifier - rank nearby Wi-Fi networks and inspect the active connection

Usage: wifi-identifier [options]

With no options, opens the dashboard in a browser window.

Terminal output:
  --cli                 Scan once and print a table
  --json                Scan once and print JSON
  --watch               Repeat every --interval seconds; add --json for one JSON object per line
  --band <2.4|5|6>      Only show one band (table output)
  --speedtest           Measure this PC's internet speed (up to 140 MB)

Dashboard:
  --port <n>            Port on 127.0.0.1 (default: any free port)
  --no-open             Print the address instead of opening a window
  --keep-alive          Keep running after the window closes

  --interval <seconds>  Time between scans, 2 to 300 (default 5)
  --location-settings   Open the Windows page that lets apps see Wi-Fi details
  -h, --help            Show this help
  -V, --version         Show the version
";

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Dashboard,
    Table,
    Json,
    SpeedTest,
    LocationSettings,
    Help,
    Version,
}

#[derive(Debug, PartialEq)]
pub struct Args {
    pub mode: Mode,
    pub watch: bool,
    pub json: bool,
    pub band: Option<String>,
    pub port: u16,
    pub open: bool,
    pub keep_alive: bool,
    pub interval: u64,
}

pub fn parse(args: impl IntoIterator<Item = String>) -> Result<Args, String> {
    let mut out = Args {
        mode: Mode::Dashboard,
        watch: false,
        json: false,
        band: None,
        port: 0,
        open: true,
        keep_alive: false,
        interval: 5,
    };
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        // accept both "--port 80" and "--port=80"
        let (flag, inline) = match arg.split_once('=') {
            Some((flag, value)) => (flag.to_string(), Some(value.to_string())),
            None => (arg, None),
        };
        let mut value = || inline.clone().or_else(|| args.next()).ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--cli" => out.mode = Mode::Table,
            "--json" => out.json = true,
            "--watch" => out.watch = true,
            "--speedtest" => out.mode = Mode::SpeedTest,
            "--location-settings" => out.mode = Mode::LocationSettings,
            "--no-open" => out.open = false,
            "--keep-alive" => out.keep_alive = true,
            "-h" | "--help" => out.mode = Mode::Help,
            "-V" | "--version" => out.mode = Mode::Version,
            "--band" => {
                let band = value()?;
                if !["2.4", "5", "6"].contains(&band.as_str()) {
                    return Err(format!("unknown band {band}; use 2.4, 5 or 6"));
                }
                out.band = Some(band);
            }
            "--port" => out.port = value()?.parse().map_err(|_| "--port needs a number up to 65535")?,
            "--interval" => {
                let seconds = value()?.parse().ok().filter(|s| (2..=300).contains(s));
                out.interval = seconds.ok_or("--interval needs a number from 2 to 300")?;
            }
            other => return Err(format!("unknown option {other}")),
        }
    }
    // --json and --watch imply terminal output on their own
    if out.mode == Mode::Dashboard && (out.json || out.watch) || out.mode == Mode::Table && out.json {
        out.mode = if out.json { Mode::Json } else { Mode::Table };
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(line: &str) -> Result<Args, String> {
        parse(line.split_whitespace().map(String::from))
    }

    #[test]
    fn picks_the_mode() {
        assert_eq!(args("").unwrap().mode, Mode::Dashboard);
        assert_eq!(args("--cli").unwrap().mode, Mode::Table);
        assert_eq!(args("--watch").unwrap().mode, Mode::Table);
        assert_eq!(args("--watch --json").unwrap().mode, Mode::Json);
        assert_eq!(args("--cli --json").unwrap().mode, Mode::Json);
        let test = args("--speedtest --json").unwrap();
        assert_eq!((test.mode, test.json), (Mode::SpeedTest, true));
    }

    #[test]
    fn reads_and_checks_values() {
        let a = args("--port=8080 --interval 10 --band 6 --no-open").unwrap();
        assert_eq!((a.port, a.interval, a.band.as_deref(), a.open), (8080, 10, Some("6"), false));
        assert!(args("--interval 1").is_err());
        assert!(args("--band 7").is_err());
        assert!(args("--port").is_err());
        assert_eq!(args("--nope"), Err("unknown option --nope".into()));
    }
}
