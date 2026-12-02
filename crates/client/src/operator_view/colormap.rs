//! Configuration-owned runtime scalar colormaps.
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const MAX_PALETTES: usize = 64;

/// Stable scalar palette identity and its admitted color stops.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ScalarColormap {
    /// Linear grayscale.
    Grayscale,
    /// Existing five-stop viridis rendering.
    Viridis,
    /// Palette defined in the configuration's catalog.
    Named(Arc<Colormap>),
}

/// Equally spaced RGB stops for one runtime palette.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Colormap {
    pub id: String,
    pub name: String,
    pub colors: Vec<[u8; 3]>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CatalogDocument {
    schema_version: u16,
    colormap: Vec<Colormap>,
}

/// A bounded catalog owned by one admitted configuration.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ColormapCatalog {
    palettes: Vec<ScalarColormap>,
}
impl ColormapCatalog {
    pub fn append_yaml(&mut self, source: &str) -> Result<(), String> {
        if source.len() > 1024 * 1024 {
            return Err("Colormap catalog exceeds 1 MiB".into());
        }
        let document: CatalogDocument =
            serde_yaml_ng::from_str(source).map_err(|e| e.to_string())?;
        if document.schema_version != 1
            || document.colormap.is_empty()
            || document.colormap.len() + self.palettes.len() > MAX_PALETTES
        {
            return Err(
                "Colormap catalog requires schema_version 1 and 1–64 palettes in total".into(),
            );
        }
        let mut next = self.clone();
        for palette in document.colormap {
            if palette.id.is_empty()
                || palette.id.len() > 96
                || !palette
                    .id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                || palette.name.trim().is_empty()
                || palette.name.len() > 160
                || palette.name.chars().any(char::is_control)
                || !(2..=256).contains(&palette.colors.len())
            {
                return Err(format!(
                    "Invalid colormap {:?}: require an identifier, name and 2–256 RGB stops",
                    palette.id
                ));
            }
            if matches!(palette.id.as_str(), "grayscale" | "viridis")
                || next.palettes.iter().any(|entry| entry.id() == palette.id)
            {
                return Err(format!(
                    "Duplicate or reserved colormap id {:?}",
                    palette.id
                ));
            }
            next.palettes.push(ScalarColormap::Named(Arc::new(palette)));
        }
        *self = next;
        Ok(())
    }
    pub fn choices(&self) -> impl Iterator<Item = ScalarColormap> + '_ {
        [ScalarColormap::Grayscale, ScalarColormap::Viridis]
            .into_iter()
            .chain(
                (!self
                    .palettes
                    .iter()
                    .any(|palette| palette.id() == "blue-white-red"))
                .then(ScalarColormap::blue_white_red),
            )
            .chain(self.palettes.iter().cloned())
    }
    pub fn resolve(&self, id: &str) -> Option<ScalarColormap> {
        self.choices().find(|palette| palette.id() == id)
    }
}
impl ScalarColormap {
    /// Default diverging palette; an explicit YAML entry of this id takes precedence.
    pub fn blue_white_red() -> Self {
        Self::Named(Arc::new(Colormap {
            id: "blue-white-red".into(),
            name: "Blue–white–red".into(),
            colors: vec![[45, 105, 210], [232, 232, 228], [220, 70, 45]],
        }))
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Grayscale => "grayscale",
            Self::Viridis => "viridis",
            Self::Named(palette) => &palette.id,
        }
    }
    pub fn name(&self) -> &str {
        match self {
            Self::Grayscale => "Greys",
            Self::Viridis => "Viridis",
            Self::Named(palette) => &palette.name,
        }
    }
}
impl<'de> Deserialize<'de> for ScalarColormap {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let id = String::deserialize(deserializer)?;
        Ok(match id.as_str() {
            "grayscale" => Self::Grayscale,
            "viridis" => Self::Viridis,
            "blue-white-red" => Self::blue_white_red(),
            _ => Self::Named(Arc::new(Colormap {
                name: id.clone(),
                id,
                colors: Vec::new(),
            })),
        })
    }
}
impl Serialize for ScalarColormap {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.id())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PALETTE: &str = "schema_version: 1\ncolormap:\n- id: blue-white-red\n  name: Blue–white–red\n  colors: [[0, 0, 255], [255, 255, 255], [255, 0, 0]]\n";

    #[test]
    fn catalog_is_typed_bounded_and_rejects_ambiguous_palettes_atomically() {
        let mut catalog = ColormapCatalog::default();
        catalog.append_yaml(PALETTE).unwrap();
        assert_eq!(catalog.choices().count(), 3);
        let before = catalog.clone();
        for invalid in [
            PALETTE.to_owned(),
            PALETTE.replace("blue-white-red", "viridis"),
            PALETTE.replace("blue-white-red", "bad/id"),
            PALETTE.replace("Blue–white–red", "''"),
            PALETTE.replace("[[0, 0, 255], [255, 255, 255], [255, 0, 0]]", "[[0, 0, 0]]"),
            PALETTE.replace("255", "256"),
            PALETTE.replace("255", "-1"),
            PALETTE.replace("255", "0.5"),
            PALETTE.replace("  colors:", "  extra: true\n  colors:"),
            PALETTE.replace("schema_version: 1", "schema_version: 2"),
            format!("{PALETTE}colormap: []\n"),
        ] {
            assert!(catalog.append_yaml(&invalid).is_err(), "{invalid}");
            assert_eq!(catalog, before);
        }
        assert_eq!(ColormapCatalog::default().choices().count(), 3);
        let sixty_five = format!(
            "schema_version: 1\ncolormap:\n{}",
            (0..65)
                .map(|i| format!(
                    "- id: p{i}\n  name: Palette\n  colors: [[0,0,0], [255,255,255]]\n"
                ))
                .collect::<String>()
        );
        assert!(ColormapCatalog::default().append_yaml(&sixty_five).is_err());
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn file_loader_resolves_relative_catalogs_and_rejects_unknown_or_missing_files() {
        use crate::operator_view::{ConfigLimits, load_and_validate};
        use std::{fs, num::NonZeroUsize};
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("palettes")).unwrap();
        let palette = dir.path().join("palettes/colors.yaml");
        fs::write(&palette, PALETTE).unwrap();
        let path = dir.path().join("operator-views.yaml");
        let config = "schema_version: 11\ncolormap_files: [palettes/colors.yaml]\nview:\n- id: image\n  kind: ndarray\n  title: Image\n  source: {node_name: owner, media_name: image}\n  egui: {open_on_start: true, colormap: blue-white-red, preserve_square_elements: true}\n- id: mirror\n  kind: deformable_mirror_actuator_map\n  title: Mirror\n  layout: {component: mirror, product: layout}\n  demanded: {component: mirror, product: demanded}\n  applied: {component: mirror, product: applied}\n  engineering_offset: {component: mirror, product: engineering-offset}\n  egui: {open_on_start: true, colormap: blue-white-red}\n";
        fs::write(&path, config).unwrap();
        let limits = ConfigLimits {
            max_views: NonZeroUsize::new(8).unwrap(),
            max_identifier_bytes: NonZeroUsize::new(96).unwrap(),
            max_title_bytes: NonZeroUsize::new(160).unwrap(),
        };
        let first = load_and_validate(&path, limits).unwrap();
        let super::super::OperatorViewSpec::DeformableMirrorActuatorMap(dm) = &first.views()[1]
        else {
            panic!("mirror")
        };
        assert_eq!(
            dm.egui.as_ref().unwrap().colormap,
            first.colormaps().resolve("blue-white-red").unwrap()
        );
        assert_eq!(
            first.colormaps().resolve("blue-white-red").unwrap().name(),
            "Blue–white–red"
        );
        fs::write(&palette, PALETTE.replace("[255, 0, 0]", "[0, 255, 0]")).unwrap();
        let next = load_and_validate(&path, limits).unwrap();
        assert_ne!(first.colormaps(), next.colormaps());
        fs::write(
            &path,
            config.replace("colormap: blue-white-red", "colormap: absent"),
        )
        .unwrap();
        assert!(load_and_validate(&path, limits).is_err());
        fs::write(&path, config).unwrap();
        fs::remove_file(palette).unwrap();
        assert!(load_and_validate(&path, limits).is_err());
        fs::write(&path, "schema_version: 11\nview: []\nview: []").unwrap();
        assert!(load_and_validate(&path, limits).is_err());
        fs::write(&path, "schema_version = 11\nview = []").unwrap();
        assert!(load_and_validate(&path, limits).is_err());
    }
}
