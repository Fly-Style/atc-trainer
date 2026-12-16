use std::{collections::HashMap, path::Path};

use super::{
    color::{classify_geo_line, lookup_color, rgb},
    package::{malformed, records},
    projection::AirportProjection,
    Fill, Line, SectorError,
};

/// Parses airport linework directly into projected local metre coordinates.
///
/// When `existing` is `None`, the first valid line's start coordinate defines the
/// airport's [`AirportProjection`]. Returns `None` if the file contains no matching lines.
pub(super) fn parse_lines(
    path: &Path,
    contents: &str,
    existing: Option<AirportProjection>,
) -> Result<Option<(AirportProjection, Vec<Line>)>, SectorError> {
    let mut projection = existing;
    let mut lines = Vec::new();
    for (number, record) in records(contents) {
        let mut fields = record.split(';').map(str::trim);
        let (Some(lat1), Some(lon1), Some(lat2), Some(lon2), Some(class)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) else {
            return Err(malformed(path, number, "GEO line"));
        };
        let Some((color, runway)) = classify_geo_line(class) else {
            continue;
        };
        let error = || malformed(path, number, "GEO coordinate");
        let start_geo = coordinates(lat1, lon1).ok_or_else(error)?;
        let end_geo = coordinates(lat2, lon2).ok_or_else(error)?;
        let proj = *projection.get_or_insert_with(|| AirportProjection::from_origin(start_geo));
        lines.push(Line {
            start: proj.project(start_geo),
            end: proj.project(end_geo),
            color,
            runway,
        });
    }
    Ok(projection.filter(|_| !lines.is_empty()).map(|proj| (proj, lines)))
}

pub(super) fn parse_fills(
    path: &Path,
    contents: &str,
    colors: &HashMap<String, u32>,
    projection: AirportProjection,
) -> Result<Vec<Fill>, SectorError> {
    let mut fills = Vec::new();
    let mut current: Option<(usize, Fill)> = None;
    let finish = |current: Option<(usize, Fill)>, fills: &mut Vec<Fill>| {
        if let Some((line, fill)) = current {
            if fill.vertices.len() < 3 {
                return Err(malformed(
                    path,
                    line,
                    "TFL polygon with fewer than three vertices",
                ));
            }
            fills.push(fill);
        }
        Ok(())
    };

    for (number, record) in records(contents) {
        let mut fields = record.trim_end_matches(';').split(';').map(str::trim);
        let f0 = fields.next();
        let f1 = fields.next();
        let f2 = fields.next();
        let f3 = fields.next();
        match (f0, f1, f2, f3) {
            (Some(lat), Some(lon), None, None) => {
                if let Some((_, fill)) = &mut current {
                    let geo = coordinates(lat, lon)
                        .ok_or_else(|| malformed(path, number, "TFL coordinate"))?;
                    fill.vertices.push(projection.project(geo));
                } else {
                    return Err(malformed(path, number, "TFL vertex without a polygon"));
                }
            }
            (Some(kind), Some(color), Some(_width), Some(_stroke))
                if kind.eq_ignore_ascii_case("STATIC") =>
            {
                finish(current.take(), &mut fills)?;
                current = Some((
                    number,
                    Fill {
                        vertices: Vec::new(),
                        color: rgb(color)
                            .or_else(|| lookup_color(colors, color))
                            .ok_or_else(|| malformed(path, number, "TFL fill color"))?,
                    },
                ));
            }
            _ => return Err(malformed(path, number, "TFL record")),
        }
    }
    finish(current, &mut fills)?;
    Ok(fills)
}

pub(super) fn coordinates(lat: &str, lon: &str) -> Option<[f64; 2]> {
    Some([
        angle(lon, b'E', b'W', 180.0)?,
        angle(lat, b'N', b'S', 90.0)?,
    ])
}

fn angle(value: &str, positive: u8, negative: u8, limit: f64) -> Option<f64> {
    let first = value.as_bytes().first()?.to_ascii_uppercase();
    let degrees = if first == positive || first == negative {
        let digits = &value[1..];
        let (degrees, minutes, seconds) =
            if digits.len() == 10 && digits.bytes().all(|byte| byte.is_ascii_digit()) {
                (
                    digits[..3].parse::<u32>().ok()?,
                    digits[3..5].parse::<u32>().ok()?,
                    f64::from(digits[5..].parse::<u32>().ok()?) / 1000.0,
                )
            } else {
                let mut parts = digits.splitn(3, '.');
                (
                    parts.next()?.parse::<u32>().ok()?,
                    parts.next()?.parse::<u32>().ok()?,
                    parts.next()?.parse::<f64>().ok()?,
                )
            };
        if minutes >= 60 || !(0.0..60.0).contains(&seconds) {
            return None;
        }
        let angle = f64::from(degrees) + f64::from(minutes) / 60.0 + seconds / 3600.0;
        if first == negative {
            -angle
        } else {
            angle
        }
    } else {
        value.parse::<f64>().ok()?
    };
    (-limit..=limit).contains(&degrees).then_some(degrees)
}
