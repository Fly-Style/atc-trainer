use std::{
    borrow::Cow,
    collections::{btree_map::Entry, BTreeMap},
    fmt::Write,
    fs, io,
    path::{Component, Path, PathBuf},
};

use atc_shared::{ids::SectorId, sector::SectorIdentity};
use sha2::{Digest, Sha256};

use super::{layout_icao, SectorError};

pub(super) enum SectionItem<'a> {
    Record(&'a str),
    Boundary,
}

/// UTF-8 contents of every package file read during load, keyed by package-relative
/// path so the identity depends on content alone, not location or load order.
pub(super) struct PackageFiles {
    package: PathBuf,
    manifest: PathBuf,
    roots: Vec<PathBuf>,
    entries: BTreeMap<PathBuf, String>,
}

impl PackageFiles {
    pub(super) fn new(package: PathBuf, manifest: PathBuf, roots: Vec<PathBuf>) -> Self {
        Self {
            package,
            manifest,
            roots,
            entries: BTreeMap::new(),
        }
    }

    pub(super) fn package(&self) -> &Path {
        &self.package
    }

    pub(super) fn manifest(&self) -> &Path {
        &self.manifest
    }

    pub(super) fn read(&mut self, path: &Path) -> Result<&str, SectorError> {
        let relative =
            path.strip_prefix(&self.package)
                .map_err(|_| SectorError::OutsidePackage {
                    path: path.to_owned(),
                })?;
        match self.entries.entry(relative.to_owned()) {
            Entry::Occupied(entry) => Ok(entry.into_mut().as_str()),
            Entry::Vacant(entry) => {
                let contents = read_utf8(path)?;
                Ok(entry.insert(contents).as_str())
            }
        }
    }

    pub(super) fn resolve_include(
        &self,
        reference: &Path,
        root_fill_fallback: bool,
    ) -> Result<PathBuf, SectorError> {
        let relative = std::iter::once(reference);
        // The loader can discover ICAO-named TFL files at the include root.
        let root_fill = reference
            .file_name()
            .filter(|_| root_fill_fallback)
            .map(Path::new);
        for relative in relative.chain(root_fill) {
            for root in &self.roots {
                let candidate = root.join(relative);
                match canonicalize(&candidate) {
                    Ok(path) if path.starts_with(&self.package) => return Ok(path),
                    Ok(_) => return Err(SectorError::OutsidePackage { path: candidate }),
                    Err(SectorError::Read { source, .. })
                        if source.kind() == io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error),
                }
            }
        }
        Err(SectorError::MissingInclude {
            reference: reference.to_owned(),
            manifest: self.manifest.clone(),
        })
    }

    pub(super) fn optional_include(
        &self,
        reference: &Path,
    ) -> Result<Option<PathBuf>, SectorError> {
        match self.resolve_include(reference, false) {
            Ok(source) => Ok(Some(source)),
            Err(SectorError::MissingInclude { .. }) => Ok(None),
            Err(error) => Err(error),
        }
    }

    pub(super) fn section_records(
        &mut self,
        declarations: &[(usize, &str)],
        mut on_record: impl FnMut(&str),
    ) -> Result<(), SectorError> {
        self.visit_section_records(declarations, |item| {
            if let SectionItem::Record(row) = item {
                on_record(row);
            }
        })
    }

    pub(super) fn visit_section_records(
        &mut self,
        declarations: &[(usize, &str)],
        mut visit: impl FnMut(SectionItem<'_>),
    ) -> Result<(), SectorError> {
        for &(line, record) in declarations {
            if let Some(value) = include_reference(record) {
                visit(SectionItem::Boundary);
                let reference = relative_path(value, &self.manifest, line)?;
                if let Some(source) = self.optional_include(&reference)? {
                    if let Ok(contents) = self.read(&source) {
                        for (_, row) in records(contents) {
                            visit(SectionItem::Record(row));
                        }
                        visit(SectionItem::Boundary);
                    }
                }
            } else {
                visit(SectionItem::Record(record));
            }
        }
        Ok(())
    }

    pub(super) fn airport_file(
        &mut self,
        airport_id: &str,
        ext: &str,
    ) -> Result<Option<&str>, SectorError> {
        let Some(source) = self.find_airport_file(airport_id, ext)? else {
            return Ok(None);
        };
        Ok(self.read(&source).ok())
    }

    fn find_airport_file(
        &self,
        airport_id: &str,
        ext: &str,
    ) -> Result<Option<PathBuf>, SectorError> {
        let ext = ext.trim_start_matches('.');
        let mut candidate = String::with_capacity(airport_id.len() + 1 + ext.len());
        let stems = [Some(airport_id), layout_icao(airport_id)];
        for stem in stems.into_iter().flatten() {
            for (lowercase_stem, lowercase_ext) in [
                (true, true),
                (false, true),
                (false, false),
                (true, false),
            ] {
                candidate.clear();
                candidate.push_str(stem);
                if lowercase_stem {
                    candidate.make_ascii_lowercase();
                }
                candidate.push('.');
                let ext_start = candidate.len();
                candidate.push_str(ext);
                if lowercase_ext {
                    candidate[ext_start..].make_ascii_lowercase();
                } else {
                    candidate[ext_start..].make_ascii_uppercase();
                }
                if let Some(source) = self.optional_include(Path::new(candidate.as_str()))? {
                    return Ok(Some(source));
                }
            }
        }
        Ok(None)
    }

    pub(super) fn identity(&self, manifest_bytes: &[u8], name: String) -> SectorIdentity {
        let mut hasher = Sha256::new();
        hasher.update(manifest_bytes);
        for (relative, contents) in &self.entries {
            hasher.update(relative.as_os_str().as_encoded_bytes());
            hasher.update([0]);
            hasher.update(contents.as_bytes());
            hasher.update([0]);
        }
        let digest = hasher.finalize();
        let mut sector_id = String::with_capacity("sector-".len() + 16);
        sector_id.push_str("sector-");
        for byte in &digest[..8] {
            let _ = write!(sector_id, "{byte:02x}");
        }
        SectorIdentity {
            sector_id: SectorId::new(sector_id),
            name,
        }
    }
}

pub(super) fn read_utf8(path: &Path) -> Result<String, SectorError> {
    let bytes = fs::read(path).map_err(|source| SectorError::Read {
        path: path.to_owned(),
        source,
    })?;
    String::from_utf8(bytes).map_err(|_| SectorError::Read {
        path: path.to_owned(),
        source: io::Error::new(
            io::ErrorKind::InvalidData,
            "stream did not contain valid UTF-8",
        ),
    })
}

pub(super) fn canonicalize(path: &Path) -> Result<PathBuf, SectorError> {
    path.canonicalize().map_err(|source| SectorError::Read {
        path: path.to_owned(),
        source,
    })
}

pub(super) fn records(contents: &str) -> impl Iterator<Item = (usize, &str)> {
    contents
        .trim_start_matches('\u{feff}')
        .lines()
        .enumerate()
        .filter_map(|(row, line)| {
            let record = line.split("//").next().unwrap_or_default().trim();
            (!record.is_empty() && !record.starts_with(';')).then_some((row + 1, record))
        })
}

pub(super) fn malformed(path: &Path, line: usize, record: &'static str) -> SectorError {
    SectorError::InvalidRecord {
        path: path.to_owned(),
        line,
        record,
    }
}

pub(super) fn relative_path(
    value: &str,
    manifest: &Path,
    line: usize,
) -> Result<PathBuf, SectorError> {
    // A leading slash in a sector reference denotes the include root.
    let normalized: Cow<'_, str> = if value.contains('\\') {
        Cow::Owned(value.replace('\\', "/"))
    } else {
        Cow::Borrowed(value)
    };
    let relative = Path::new(normalized.trim_start_matches('/'));
    if relative.as_os_str().is_empty()
        || normalized.contains([':', '\0'])
        || relative
            .components()
            .any(|component| !matches!(component, Component::Normal(_)))
    {
        return Err(SectorError::InvalidIncludePath {
            path: manifest.to_owned(),
            line,
            value: value.to_owned(),
        });
    }
    Ok(relative.to_owned())
}

fn include_reference(record: &str) -> Option<&str> {
    record
        .trim_end_matches(';')
        .split_once(';')
        .filter(|(tag, value)| tag.trim().eq_ignore_ascii_case("F") && !value.contains(';'))
        .map(|(_, value)| value.trim())
}
