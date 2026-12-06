use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Trainer,
    Student,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudentPositionType {
    Del,
    Gnd,
    Twr,
}

impl StudentPositionType {
    /// Derive the student position category from an ATC callsign suffix.
    ///
    /// Maps `*_DEL` to [`Self::Del`], `*_GND` to [`Self::Gnd`], and other
    /// aerodrome/facility suffixes (`*_TWR`, `*_APP`, `*_CTR`, etc.) to [`Self::Twr`].
    #[must_use]
    pub fn from_callsign(callsign: &str) -> Self {
        let Some((_, suffix)) = callsign.trim().rsplit_once('_') else {
            return Self::Twr;
        };
        if suffix.eq_ignore_ascii_case("DEL") {
            Self::Del
        } else if suffix.eq_ignore_ascii_case("GND") {
            Self::Gnd
        } else {
            Self::Twr
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derives_position_type_from_atc_callsign_suffix() {
        assert_eq!(
            StudentPositionType::from_callsign("UKBB_DEL"),
            StudentPositionType::Del
        );
        assert_eq!(
            StudentPositionType::from_callsign(" ukbb_gnd "),
            StudentPositionType::Gnd
        );
        assert_eq!(
            StudentPositionType::from_callsign("UKBB_A_GND"),
            StudentPositionType::Gnd
        );
        assert_eq!(
            StudentPositionType::from_callsign("UKBB_1_TWR"),
            StudentPositionType::Twr
        );
        assert_eq!(
            StudentPositionType::from_callsign("UKBB_1_APP"),
            StudentPositionType::Twr
        );
        assert_eq!(
            StudentPositionType::from_callsign("UKBU_CTR"),
            StudentPositionType::Twr
        );
        assert_eq!(
            StudentPositionType::from_callsign("DEL"),
            StudentPositionType::Twr
        );
        assert_eq!(
            StudentPositionType::from_callsign("GND"),
            StudentPositionType::Twr
        );
    }

    #[test]
    fn student_position_type_roundtrips_snake_case() {
        for (variant, wire) in [
            (StudentPositionType::Del, "\"del\""),
            (StudentPositionType::Gnd, "\"gnd\""),
            (StudentPositionType::Twr, "\"twr\""),
        ] {
            assert_eq!(serde_json::to_string(&variant).unwrap(), wire);
            assert_eq!(
                serde_json::from_str::<StudentPositionType>(wire).unwrap(),
                variant
            );
        }
    }
}
