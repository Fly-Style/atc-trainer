use std::{ffi::OsString, path::PathBuf, process::ExitCode};

const USAGE: &str =
    "Usage: atc-client [<sector.isc>] [--scenario <scenario.toml>] [--session-log[=<dir>]]";
const DEFAULT_SESSION_LOG_DIR: &str = "logs";

#[derive(Debug, Default, PartialEq, Eq)]
struct LaunchArgs {
    sector: Option<PathBuf>,
    scenario: Option<PathBuf>,
    session_log_dir: Option<PathBuf>,
}

enum ParseOutcome {
    Run(LaunchArgs),
    Help,
}

fn parse_args<I>(args: I) -> Result<ParseOutcome, String>
where
    I: IntoIterator<Item = OsString>,
{
    let mut parsed = LaunchArgs::default();
    let mut iter = args.into_iter();
    let mut positional_only = false;

    while let Some(arg) = iter.next() {
        if !positional_only {
            if arg == "--" {
                positional_only = true;
                continue;
            }
            if arg == "-h" || arg == "--help" {
                return Ok(ParseOutcome::Help);
            }
            if arg == "--scenario" {
                let value = iter
                    .next()
                    .ok_or_else(|| "Missing path after --scenario.".to_owned())?;
                if value.is_empty() {
                    return Err("Missing path after --scenario.".to_owned());
                }
                if parsed.scenario.replace(PathBuf::from(value)).is_some() {
                    return Err("Specify --scenario at most once.".to_owned());
                }
                continue;
            }
            if let Some(value) = arg.to_str().and_then(|s| s.strip_prefix("--scenario=")) {
                if value.is_empty() {
                    return Err("Missing path after --scenario=.".to_owned());
                }
                if parsed.scenario.replace(PathBuf::from(value)).is_some() {
                    return Err("Specify --scenario at most once.".to_owned());
                }
                continue;
            }
            if arg == "--session-log" {
                if parsed
                    .session_log_dir
                    .replace(PathBuf::from(DEFAULT_SESSION_LOG_DIR))
                    .is_some()
                {
                    return Err("Specify --session-log at most once.".to_owned());
                }
                continue;
            }
            if let Some(value) = arg
                .to_str()
                .and_then(|s| s.strip_prefix("--session-log="))
            {
                if value.is_empty() {
                    return Err("Missing directory after --session-log=.".to_owned());
                }
                if parsed
                    .session_log_dir
                    .replace(PathBuf::from(value))
                    .is_some()
                {
                    return Err("Specify --session-log at most once.".to_owned());
                }
                continue;
            }
            if let Some(flag) = arg.to_str().filter(|s| s.starts_with('-')) {
                return Err(format!("Unknown option {flag:?}."));
            }
        }
        if parsed.sector.replace(PathBuf::from(arg)).is_some() {
            return Err("Specify at most one sector .isc path.".to_owned());
        }
    }

    Ok(ParseOutcome::Run(parsed))
}

fn main() -> ExitCode {
    match parse_args(std::env::args_os().skip(1)) {
        Ok(ParseOutcome::Help) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Ok(ParseOutcome::Run(args)) => {
            atc_client::shell::run(args.sector, args.scenario, args.session_log_dir);
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("{error}\n{USAGE}");
            ExitCode::from(2)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<LaunchArgs, String> {
        match parse_args(args.iter().map(OsString::from))? {
            ParseOutcome::Run(parsed) => Ok(parsed),
            ParseOutcome::Help => Err("unexpected help".into()),
        }
    }

    #[test]
    fn parses_optional_sector_and_scenario_in_either_order() {
        assert_eq!(parse(&[]).unwrap(), LaunchArgs::default());
        assert_eq!(
            parse(&["ukbu-sector/UKBU.isc"]).unwrap(),
            LaunchArgs {
                sector: Some(PathBuf::from("ukbu-sector/UKBU.isc")),
                scenario: None,
                session_log_dir: None,
            }
        );
        assert_eq!(
            parse(&[
                "ukbu-sector/UKBU.isc",
                "--scenario",
                "docs/scenarios/ukbb-ground-sample.toml",
            ])
            .unwrap(),
            LaunchArgs {
                sector: Some(PathBuf::from("ukbu-sector/UKBU.isc")),
                scenario: Some(PathBuf::from("docs/scenarios/ukbb-ground-sample.toml")),
                session_log_dir: None,
            }
        );
        assert_eq!(
            parse(&[
                "--scenario=docs/scenarios/ukbb-ground-sample.toml",
                "ukbu-sector/UKBU.isc",
            ])
            .unwrap(),
            LaunchArgs {
                sector: Some(PathBuf::from("ukbu-sector/UKBU.isc")),
                scenario: Some(PathBuf::from("docs/scenarios/ukbb-ground-sample.toml")),
                session_log_dir: None,
            }
        );
        assert_eq!(
            parse(&["--scenario", "docs/scenarios/ukbb-ground-sample.toml"]).unwrap(),
            LaunchArgs {
                sector: None,
                scenario: Some(PathBuf::from("docs/scenarios/ukbb-ground-sample.toml")),
                session_log_dir: None,
            }
        );
    }

    #[test]
    fn parses_session_log_flag_with_default_or_custom_directory() {
        assert_eq!(
            parse(&["--session-log", "ukbu-sector/UKBU.isc"]).unwrap(),
            LaunchArgs {
                sector: Some(PathBuf::from("ukbu-sector/UKBU.isc")),
                scenario: None,
                session_log_dir: Some(PathBuf::from("logs")),
            }
        );
        assert_eq!(
            parse(&[
                "ukbu-sector/UKBU.isc",
                "--session-log=/tmp/atc-logs",
                "--scenario=docs/scenarios/ukbb-tower-sample.toml",
            ])
            .unwrap(),
            LaunchArgs {
                sector: Some(PathBuf::from("ukbu-sector/UKBU.isc")),
                scenario: Some(PathBuf::from("docs/scenarios/ukbb-tower-sample.toml")),
                session_log_dir: Some(PathBuf::from("/tmp/atc-logs")),
            }
        );
    }

    #[test]
    fn rejects_missing_values_duplicate_args_and_unknown_flags() {
        for invalid in [
            &["--scenario"][..],
            &["--scenario="][..],
            &["--scenario", "a.toml", "--scenario", "b.toml"][..],
            &["--session-log="][..],
            &["--session-log", "--session-log"][..],
            &["--session-log", "--session-log=custom"][..],
            &["a.isc", "b.isc"][..],
            &["--unknown"][..],
        ] {
            assert!(parse(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn recognizes_help_flag() {
        assert!(matches!(
            parse_args([OsString::from("--help")]),
            Ok(ParseOutcome::Help)
        ));
    }
}
