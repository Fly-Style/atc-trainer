use std::{ffi::OsString, path::PathBuf, process::ExitCode};

const USAGE: &str =
    "Usage: atc-client [<sector.isc>] [--scenario <scenario.toml>] [--session-log[=<dir>]]";
const POSITIONAL_DELIMITER: &str = "--";
const SHORT_HELP_FLAG: &str = "-h";
const LONG_HELP_FLAG: &str = "--help";
const SCENARIO_FLAG: &str = "--scenario";
const SCENARIO_FLAG_PREFIX: &str = "--scenario=";
const SESSION_LOG_FLAG: &str = "--session-log";
const SESSION_LOG_FLAG_PREFIX: &str = "--session-log=";
const DEFAULT_SESSION_LOG_DIR: &str = "logs";
const MISSING_SCENARIO_ERR: &str = "Missing path after --scenario.";
const DUPLICATE_SCENARIO_ERR: &str = "Specify --scenario at most once.";
const MISSING_SESSION_LOG_DIR_ERR: &str = "Missing directory after --session-log=.";
const DUPLICATE_SESSION_LOG_ERR: &str = "Specify --session-log at most once.";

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
            if arg == POSITIONAL_DELIMITER {
                positional_only = true;
                continue;
            }
            if arg == SHORT_HELP_FLAG || arg == LONG_HELP_FLAG {
                return Ok(ParseOutcome::Help);
            }
            if arg == SCENARIO_FLAG {
                let value = iter
                    .next()
                    .ok_or_else(|| MISSING_SCENARIO_ERR.to_owned())?;
                if value.is_empty() {
                    return Err(MISSING_SCENARIO_ERR.to_owned());
                }
                if parsed.scenario.replace(PathBuf::from(value)).is_some() {
                    return Err(DUPLICATE_SCENARIO_ERR.to_owned());
                }
                continue;
            }
            if let Some(value) = arg
                .to_str()
                .and_then(|s| s.strip_prefix(SCENARIO_FLAG_PREFIX))
            {
                if value.is_empty() {
                    return Err("Missing path after --scenario=.".to_owned());
                }
                if parsed.scenario.replace(PathBuf::from(value)).is_some() {
                    return Err(DUPLICATE_SCENARIO_ERR.to_owned());
                }
                continue;
            }
            if arg == SESSION_LOG_FLAG {
                if parsed
                    .session_log_dir
                    .replace(PathBuf::from(DEFAULT_SESSION_LOG_DIR))
                    .is_some()
                {
                    return Err(DUPLICATE_SESSION_LOG_ERR.to_owned());
                }
                continue;
            }
            if let Some(value) = arg
                .to_str()
                .and_then(|s| s.strip_prefix(SESSION_LOG_FLAG_PREFIX))
            {
                if value.is_empty() {
                    return Err(MISSING_SESSION_LOG_DIR_ERR.to_owned());
                }
                if parsed
                    .session_log_dir
                    .replace(PathBuf::from(value))
                    .is_some()
                {
                    return Err(DUPLICATE_SESSION_LOG_ERR.to_owned());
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

    const SAMPLE_SECTOR: &str = "ukbu-sector/UKBU.isc";
    const SAMPLE_GROUND_SCENARIO: &str = "docs/scenarios/ukbb-ground-sample.toml";
    const SAMPLE_TOWER_SCENARIO: &str = "docs/scenarios/ukbb-tower-sample.toml";
    const CUSTOM_LOG_DIR: &str = "/tmp/atc-logs";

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
            parse(&[SAMPLE_SECTOR]).unwrap(),
            LaunchArgs {
                sector: Some(PathBuf::from(SAMPLE_SECTOR)),
                scenario: None,
                session_log_dir: None,
            }
        );
        assert_eq!(
            parse(&[SAMPLE_SECTOR, SCENARIO_FLAG, SAMPLE_GROUND_SCENARIO]).unwrap(),
            LaunchArgs {
                sector: Some(PathBuf::from(SAMPLE_SECTOR)),
                scenario: Some(PathBuf::from(SAMPLE_GROUND_SCENARIO)),
                session_log_dir: None,
            }
        );
        assert_eq!(
            parse(&[
                &format!("{SCENARIO_FLAG_PREFIX}{SAMPLE_GROUND_SCENARIO}"),
                SAMPLE_SECTOR,
            ])
            .unwrap(),
            LaunchArgs {
                sector: Some(PathBuf::from(SAMPLE_SECTOR)),
                scenario: Some(PathBuf::from(SAMPLE_GROUND_SCENARIO)),
                session_log_dir: None,
            }
        );
        assert_eq!(
            parse(&[SCENARIO_FLAG, SAMPLE_GROUND_SCENARIO]).unwrap(),
            LaunchArgs {
                sector: None,
                scenario: Some(PathBuf::from(SAMPLE_GROUND_SCENARIO)),
                session_log_dir: None,
            }
        );
    }

    #[test]
    fn parses_session_log_flag_with_default_or_custom_directory() {
        assert_eq!(
            parse(&[SESSION_LOG_FLAG, SAMPLE_SECTOR]).unwrap(),
            LaunchArgs {
                sector: Some(PathBuf::from(SAMPLE_SECTOR)),
                scenario: None,
                session_log_dir: Some(PathBuf::from(DEFAULT_SESSION_LOG_DIR)),
            }
        );
        assert_eq!(
            parse(&[
                SAMPLE_SECTOR,
                &format!("{SESSION_LOG_FLAG_PREFIX}{CUSTOM_LOG_DIR}"),
                &format!("{SCENARIO_FLAG_PREFIX}{SAMPLE_TOWER_SCENARIO}"),
            ])
            .unwrap(),
            LaunchArgs {
                sector: Some(PathBuf::from(SAMPLE_SECTOR)),
                scenario: Some(PathBuf::from(SAMPLE_TOWER_SCENARIO)),
                session_log_dir: Some(PathBuf::from(CUSTOM_LOG_DIR)),
            }
        );
    }

    #[test]
    fn rejects_missing_values_duplicate_args_and_unknown_flags() {
        for invalid in [
            &[SCENARIO_FLAG][..],
            &[SCENARIO_FLAG_PREFIX][..],
            &[SCENARIO_FLAG, "a.toml", SCENARIO_FLAG, "b.toml"][..],
            &[SESSION_LOG_FLAG_PREFIX][..],
            &[SESSION_LOG_FLAG, SESSION_LOG_FLAG][..],
            &[SESSION_LOG_FLAG, "--session-log=custom"][..],
            &["a.isc", "b.isc"][..],
            &["--unknown"][..],
        ] {
            assert!(parse(invalid).is_err(), "{invalid:?}");
        }
    }

    #[test]
    fn recognizes_help_flag() {
        assert!(matches!(
            parse_args([OsString::from(LONG_HELP_FLAG)]),
            Ok(ParseOutcome::Help)
        ));
    }
}
