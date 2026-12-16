use std::{collections::HashMap, path::Path};

use super::{
    package::{malformed, records, relative_path, PackageFiles},
    SectorError,
};

pub(super) fn load_colors(
    files: &mut PackageFiles,
    definitions: &[(usize, &str)],
) -> Result<HashMap<String, u32>, SectorError> {
    let mut colors = HashMap::new();
    for &(line, record) in definitions {
        let (label, value) = color_definition(files.manifest(), line, record)?;
        if label.eq_ignore_ascii_case("F") {
            let reference = relative_path(value, files.manifest(), line)?;
            let source = files.resolve_include(&reference, false)?;
            for (line, record) in records(files.read(&source)?) {
                let (label, value) = color_definition(&source, line, record)?;
                let color = rgb(value).ok_or_else(|| malformed(&source, line, "DEFINE color"))?;
                colors.insert(label.to_ascii_uppercase(), color);
            }
        } else {
            let color =
                rgb(value).ok_or_else(|| malformed(files.manifest(), line, "DEFINE color"))?;
            colors.insert(label.to_ascii_uppercase(), color);
        }
    }
    Ok(colors)
}

pub(super) fn classify_geo_line(class: &str) -> Option<(u32, bool)> {
    if class.eq_ignore_ascii_case("RUNWAY") {
        Some((0x00e8_e9e5, true))
    } else if class.eq_ignore_ascii_case("TAXIWAY") {
        Some((0x0087_8581, false))
    } else if class.eq_ignore_ascii_case("TAXI_CENTER") {
        Some((0x0065_634b, false))
    } else if class.eq_ignore_ascii_case("APRON")
        || class.eq_ignore_ascii_case("BUILDING")
        || class.eq_ignore_ascii_case("PIER")
        || class.eq_ignore_ascii_case("PARKING")
    {
        Some((0x0074_7674, false))
    } else if class.eq_ignore_ascii_case("STOPBAR") || class.eq_ignore_ascii_case("STOPLINE") {
        Some((0x00d0_be59, false))
    } else {
        None
    }
}

pub(super) fn lookup_color(colors: &HashMap<String, u32>, name: &str) -> Option<u32> {
    if name.is_ascii() && name.len() <= 64 {
        let mut buf = [0u8; 64];
        let slice = &mut buf[..name.len()];
        slice.copy_from_slice(name.as_bytes());
        slice.make_ascii_uppercase();
        let key = std::str::from_utf8(slice).ok()?;
        colors.get(key).copied()
    } else {
        colors.get(&name.to_ascii_uppercase()).copied()
    }
}

pub(super) fn rgb(value: &str) -> Option<u32> {
    if let Some(digits) = value.strip_prefix('#') {
        if !matches!(digits.len(), 6 | 8) || !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return None;
        }
        return Some(u32::from_str_radix(digits, 16).ok()? & 0x00FF_FFFF);
    }
    let mut channels = match value.strip_prefix('%') {
        Some(value) => value.split(':'),
        None => value.split(','),
    };
    let red = channels.next()?.trim().parse::<u8>().ok()?;
    let green = channels.next()?.trim().parse::<u8>().ok()?;
    let blue = channels.next()?.trim().parse::<u8>().ok()?;
    channels
        .next()
        .is_none()
        .then(|| u32::from_be_bytes([0, red, green, blue]))
}

fn color_definition<'a>(
    path: &Path,
    line: usize,
    record: &'a str,
) -> Result<(&'a str, &'a str), SectorError> {
    record
        .trim_end_matches(';')
        .split_once(';')
        .map(|(label, value)| (label.trim(), value.trim()))
        .ok_or_else(|| malformed(path, line, "DEFINE record"))
}
