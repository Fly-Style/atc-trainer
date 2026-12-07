//! Deterministic, pure validation helpers shared between client and server.

/// Returns the SID that corresponds to the active runway for the same SID family,
/// or `None` if the SID is unknown.
#[must_use]
pub fn paired_sid_for_runway(sid: &str, target_runway: &str) -> Option<&'static str> {
    match (sid, target_runway) {
        ("north1a", "36") => Some("north1b"),
        ("east1a", "36") => Some("east1b"),
        ("south1a", "36") => Some("south1b"),
        ("west1a", "36") => Some("west1b"),
        ("north1b", "18") => Some("north1a"),
        ("east1b", "18") => Some("east1a"),
        ("south1b", "18") => Some("south1a"),
        ("west1b", "18") => Some("west1a"),
        (s, r) if matches_runway(s, r) => None, // already matches, no conversion needed
        _ => None,
    }
}

/// Maps a SID variant to its displayed directional outer fix.
#[must_use]
pub fn sid_outer_fix(sid: &str) -> Option<&'static str> {
    if sid.starts_with("north1") {
        Some("NORTH")
    } else if sid.starts_with("east1") {
        Some("EAST")
    } else if sid.starts_with("south1") {
        Some("SOUTH")
    } else if sid.starts_with("west1") {
        Some("WEST")
    } else {
        None
    }
}

fn matches_runway(sid: &str, runway: &str) -> bool {
    matches!(
        (sid.ends_with('a'), sid.ends_with('b'), runway),
        (true, _, "18") | (_, true, "36")
    )
}

/// Returns true for a valid WGS84 latitude and longitude in degrees.
#[must_use]
pub const fn is_valid_coordinates(lat_deg: f64, lon_deg: f64) -> bool {
    lat_deg >= -90.0 && lat_deg <= 90.0 && lon_deg >= -180.0 && lon_deg <= 180.0
}

use crate::aircraft::MAX_SCRATCHPAD_CHARS;

/// Maximum valid student-assigned initial climb altitude in feet.
pub const MAX_ASSIGNED_ALTITUDE_FT: i32 = 60_000;

/// Maximum length of a student-assigned runway or SID identifier, in ASCII characters.
pub const MAX_ASSIGNED_IDENTIFIER_CHARS: usize = 16;

/// Returns true if a student-assigned climb altitude is within `0..=60_000` ft.
#[must_use]
pub const fn is_valid_assigned_altitude(altitude_ft: i32) -> bool {
    altitude_ft >= 0 && altitude_ft <= MAX_ASSIGNED_ALTITUDE_FT
}

/// Validates and trims a student-assigned runway or SID identifier (non-empty ASCII, at most
/// [`MAX_ASSIGNED_IDENTIFIER_CHARS`] characters, without control characters).
///
/// # Errors
///
/// Returns a static message if the input is empty after trimming, non-ASCII, contains control
/// characters, or exceeds 16 characters.
pub fn validate_assigned_identifier(raw: &str) -> Result<String, &'static str> {
    if !raw.is_ascii() || raw.bytes().any(|b| b.is_ascii_control()) {
        return Err("must be plain ASCII without control characters");
    }
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("must not be empty");
    }
    if trimmed.len() > MAX_ASSIGNED_IDENTIFIER_CHARS {
        return Err("must be at most 16 characters");
    }
    Ok(trimmed.to_owned())
}

/// Validates and normalizes a controller scratchpad (`RMK`, trimmed, `<= 8` Unicode scalar values,
/// no control characters). Empty or whitespace-only input normalizes to `Ok(None)`.
///
/// # Errors
///
/// Returns a static message if the scratchpad contains control characters or exceeds
/// [`MAX_SCRATCHPAD_CHARS`].
pub fn validate_scratchpad(raw: &str) -> Result<Option<String>, &'static str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().any(char::is_control) {
        return Err("scratchpad must not contain control characters");
    }
    if trimmed.chars().count() > MAX_SCRATCHPAD_CHARS {
        return Err("scratchpad must be at most 8 characters");
    }
    Ok(Some(trimmed.to_owned()))
}

/// Returns true if an ATC position callsign is trimmed, non-empty, and free of whitespace
/// and control characters.
#[must_use]
pub fn is_valid_atc_callsign(callsign: &str) -> bool {
    !callsign.is_empty()
        && callsign.trim() == callsign
        && !callsign
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
}

/// Returns true if an ATC VHF/UHF frequency string is trimmed, non-empty, and composed
/// of ASCII digits with at most one decimal point (e.g., `"118.050"`).
#[must_use]
pub fn is_valid_atc_frequency(frequency_mhz: &str) -> bool {
    if frequency_mhz.is_empty() || frequency_mhz.trim() != frequency_mhz {
        return false;
    }
    let mut saw_digit = false;
    let mut dot_count = 0usize;
    for byte in frequency_mhz.bytes() {
        if byte.is_ascii_digit() {
            saw_digit = true;
        } else if byte == b'.' {
            dot_count += 1;
            if dot_count > 1 {
                return false;
            }
        } else {
            return false;
        }
    }
    saw_digit && !frequency_mhz.starts_with('.') && !frequency_mhz.ends_with('.')
}

/// Returns true if a squawk code is four octal digits.
#[must_use]
pub const fn is_valid_squawk(code: &str) -> bool {
    let bytes = code.as_bytes();
    if bytes.len() != 4 {
        return false;
    }
    let mut i = 0;
    while i < 4 {
        if bytes[i] < b'0' || bytes[i] > b'7' {
            return false;
        }
        i += 1;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sid_conversion_18_to_36() {
        assert_eq!(paired_sid_for_runway("east1a", "36"), Some("east1b"));
        assert_eq!(paired_sid_for_runway("north1a", "36"), Some("north1b"));
    }

    #[test]
    fn sid_conversion_36_to_18() {
        assert_eq!(paired_sid_for_runway("east1b", "18"), Some("east1a"));
    }

    #[test]
    fn sid_already_matches_runway() {
        assert_eq!(paired_sid_for_runway("east1a", "18"), None);
    }

    #[test]
    fn squawk_validation() {
        assert!(is_valid_squawk("4123"));
        assert!(!is_valid_squawk("123"));
        assert!(!is_valid_squawk("12a4"));
    }

    #[test]
    fn sid_to_outer_fix() {
        assert_eq!(sid_outer_fix("north1a"), Some("NORTH"));
        assert_eq!(sid_outer_fix("west1b"), Some("WEST"));
        assert_eq!(sid_outer_fix("unknown"), None);
    }

    #[test]
    fn scratchpad_validation_trims_and_enforces_eight_char_limit() {
        assert_eq!(validate_scratchpad("  HP B  "), Ok(Some("HP B".into())));
        assert_eq!(validate_scratchpad("   "), Ok(None));
        assert_eq!(validate_scratchpad("12345678"), Ok(Some("12345678".into())));
        assert!(validate_scratchpad("123456789").is_err());
        assert!(validate_scratchpad("HP\nB").is_err());
        assert!(is_valid_assigned_altitude(5_000));
        assert!(is_valid_assigned_altitude(60_000));
        assert!(!is_valid_assigned_altitude(-100));
        assert!(!is_valid_assigned_altitude(60_100));
    }

    #[test]
    fn atc_callsign_and_frequency_validation_rejects_paths_and_whitespace() {
        assert!(is_valid_atc_callsign("UKBB_GND"));
        assert!(!is_valid_atc_callsign(""));
        assert!(!is_valid_atc_callsign(" UKBB_GND"));
        assert!(!is_valid_atc_callsign("BAD CALL"));
        assert!(!is_valid_atc_callsign("UKBB\nGND"));

        assert!(is_valid_atc_frequency("118.050"));
        assert!(is_valid_atc_frequency("121.9"));
        assert!(!is_valid_atc_frequency(""));
        assert!(!is_valid_atc_frequency("/Airspaces/artcc/ukbu.atc"));
        assert!(!is_valid_atc_frequency("118.05.0"));
        assert!(!is_valid_atc_frequency(".118"));
        assert!(!is_valid_atc_frequency("118."));
    }

    #[test]
    fn assigned_identifier_validation_trims_and_enforces_ascii_and_length() {
        assert_eq!(validate_assigned_identifier(" 36R "), Ok("36R".into()));
        assert_eq!(validate_assigned_identifier("BASO1R"), Ok("BASO1R".into()));
        assert_eq!(
            validate_assigned_identifier("  1234567890123456  "),
            Ok("1234567890123456".into())
        );
        assert!(validate_assigned_identifier("").is_err());
        assert!(validate_assigned_identifier("   ").is_err());
        assert!(validate_assigned_identifier("12345678901234567").is_err());
        assert!(validate_assigned_identifier("36R\n").is_err());
        assert!(validate_assigned_identifier("36\tR").is_err());
        assert!(validate_assigned_identifier("BASO\x071R").is_err());
        assert!(validate_assigned_identifier("36Я").is_err());
    }
}
