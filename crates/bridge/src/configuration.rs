//! Immutable, bounded operator configuration and its explicitly declared palettes.
use pipewireao_gui::operator_view::{
    ConfigLimits, OperatorViewDocument, parse_and_validate_with_colormaps,
};
use std::{fs::File, io::Read, num::NonZeroUsize, path::Path};

pub(super) struct Configuration {
    pub text: Vec<u8>,
    pub colormaps: Vec<Vec<u8>>,
    pub document: OperatorViewDocument,
}

fn read(path: &Path) -> Result<String, String> {
    let mut text = String::new();
    File::open(path)
        .and_then(|file| file.take(1024 * 1024 + 1).read_to_string(&mut text))
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if text.len() > 1024 * 1024 {
        return Err("Configuration resource exceeds 1 MiB".into());
    }
    Ok(text)
}

impl Configuration {
    pub fn empty() -> Result<Self, String> {
        let text = format!(
            "schema_version: {}\nview: []\n",
            pipewireao_gui::operator_view::OPERATOR_VIEW_SCHEMA_VERSION
        );
        let document = parse_and_validate_with_colormaps(
            &text,
            &[],
            ConfigLimits {
                max_views: NonZeroUsize::new(64).unwrap(),
                max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
                max_title_bytes: NonZeroUsize::new(160).unwrap(),
            },
        )
        .map_err(|error| error.to_string())?;
        Ok(Self {
            text: text.into_bytes(),
            colormaps: Vec::new(),
            document,
        })
    }

    pub fn load(path: &Path) -> Result<Self, String> {
        let text = read(path)?;
        let candidate: OperatorViewDocument =
            serde_yaml_ng::from_str(&text).map_err(|error| error.to_string())?;
        if candidate.colormap_files().len() > 16 {
            return Err("At most sixteen palette catalogs are allowed".into());
        }
        let base = path.parent().unwrap_or_else(|| Path::new("."));
        let catalogs = candidate
            .colormap_files()
            .iter()
            .map(|file| {
                if file.is_empty() || file.len() > 4096 {
                    return Err("Invalid colormap file path".into());
                }
                read(&base.join(file))
            })
            .collect::<Result<Vec<_>, String>>()?;
        let document = parse_and_validate_with_colormaps(
            &text,
            &catalogs,
            ConfigLimits {
                max_views: NonZeroUsize::new(64).unwrap(),
                max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
                max_title_bytes: NonZeroUsize::new(160).unwrap(),
            },
        )
        .map_err(|error| error.to_string())?;
        Ok(Self {
            text: text.into_bytes(),
            colormaps: catalogs.into_iter().map(String::into_bytes).collect(),
            document,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const VIEW: &str = "schema_version: 11\ncolormap_files: [palette.yaml]\nview: []\n";
    const PALETTE: &str = "schema_version: 1\ncolormap: [{id: test-palette, name: Test, colors: [[0,0,0],[255,0,0]]}]\n";
    #[test]
    fn snapshots_only_declared_catalogs_and_rejects_incomplete_candidates() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("views.yaml");
        std::fs::write(&path, VIEW).unwrap();
        assert!(Configuration::load(&path).is_err());
        std::fs::write(directory.path().join("palette.yaml"), PALETTE).unwrap();
        let loaded = Configuration::load(&path).unwrap();
        std::fs::write(directory.path().join("palette.yaml"), "invalid").unwrap();
        assert_eq!(loaded.colormaps, vec![PALETTE.as_bytes()]);
        assert!(
            loaded
                .document
                .colormaps()
                .resolve("test-palette")
                .is_some()
        );
        assert!(Configuration::load(&path).is_err());
        std::fs::write(
            directory.path().join("palette.yaml"),
            "x".repeat(1024 * 1024 + 1),
        )
        .unwrap();
        assert!(Configuration::load(&path).is_err());
    }
}
