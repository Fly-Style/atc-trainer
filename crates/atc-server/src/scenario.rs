use atc_shared::scenario::{
    ResolvedScenario, ScenarioFile, ScenarioValidationError, StandLookupError,
};

/// The standalone server has no local Aurora stand data.
pub(crate) fn resolve_standalone_scenario(
    scenario: &ScenarioFile,
) -> Result<ResolvedScenario, ScenarioValidationError> {
    scenario.resolve(|stand| {
        Err(StandLookupError::Unavailable {
            stand: stand.to_owned(),
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standalone_server_requires_explicit_positions() {
        let scenario = ScenarioFile::from_toml_str(include_str!(
            "../../../docs/scenarios/ukbb-ground-sample.toml"
        ))
        .unwrap();
        assert!(matches!(
            resolve_standalone_scenario(&scenario),
            Err(ScenarioValidationError::StandLookup {
                source: StandLookupError::Unavailable { stand },
                ..
            }) if stand == "100"
        ));
    }
}
