//! Presentation-only layouts and slot editing shared by the desktop, browser, and TUI.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use super::{PanelTab, panel_routing::PanelRoute};

const VERSION: u16 = 1;
const MAX_NAMED_LAYOUTS: usize = 32;
pub const MAX_LAYOUT_NAME_BYTES: usize = 96;
const MAX_PANEL_ID_BYTES: usize = 256;
pub const MAX_PANELS: usize = 384;
pub const MAX_LAYOUT_BYTES: usize = 4 * 1024 * 1024;
pub const STORAGE_KEY: &str = "pipewireao-gui-arranged-layouts";

#[derive(Clone, Debug, Eq, Hash, PartialEq, Deserialize, Serialize)]
pub enum LayoutPanel {
    Tab(PanelTab),
    RequestHistory,
    SatelliteSpots,
}

impl LayoutPanel {
    fn valid(&self) -> bool {
        match self {
            Self::RequestHistory | Self::SatelliteSpots => true,
            Self::Tab(tab) => match tab.route() {
                PanelRoute::Removed => false,
                PanelRoute::View(id, _) => !id.is_empty() && id.len() <= MAX_PANEL_ID_BYTES,
                _ => true,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
pub enum Template {
    #[default]
    #[serde(alias = "auto")]
    Auto,
    #[serde(alias = "two_columns")]
    TwoColumns,
    #[serde(alias = "three_columns")]
    ThreeColumns,
    #[serde(alias = "main_and_sidebar")]
    MainAndSidebar,
    #[serde(alias = "four_columns")]
    FourColumns,
}

impl Template {
    pub const GRIDS: [Self; 4] = [
        Self::Auto,
        Self::TwoColumns,
        Self::ThreeColumns,
        Self::FourColumns,
    ];
    pub const ALL: [Self; 5] = [
        Self::Auto,
        Self::TwoColumns,
        Self::ThreeColumns,
        Self::FourColumns,
        Self::MainAndSidebar,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Auto => "Auto grid",
            Self::TwoColumns => "Two columns",
            Self::ThreeColumns => "Three columns",
            Self::FourColumns => "Four columns",
            Self::MainAndSidebar => "Main panel + side stack",
        }
    }

    pub fn columns(self, count: usize) -> usize {
        let count = count.max(1);
        match self {
            Self::Auto => {
                let side = count.isqrt();
                side + usize::from(side * side < count)
            }
            Self::TwoColumns | Self::MainAndSidebar => count.min(2),
            Self::ThreeColumns => count.min(3),
            Self::FourColumns => count.min(4),
        }
    }
}

#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub template: Template,
    /// Configured panel identities, in reading order. The first panel is the main panel
    /// in the side-stack template.
    pub panels: Vec<LayoutPanel>,
}

impl crate::operator_view::LayoutPreset {
    pub fn layout(&self) -> Layout {
        Layout {
            template: self.template,
            panels: self
                .views
                .iter()
                .map(|id| LayoutPanel::Tab(PanelTab::View(id.clone())))
                .collect(),
        }
    }
}

/// Instance zero removes a runtime chart. Display copies start at one. Removing one
/// shifts later copies of the same source in every layout and dock.
pub struct RemovedView {
    pub id: String,
    pub instance: u16,
}

impl RemovedView {
    pub fn retain_tab(&self, tab: &mut PanelTab) -> bool {
        if self.instance == 0 {
            return !matches!(tab,PanelTab::View(id) if *id==self.id);
        }
        if let PanelTab::Instance(id, index) = tab
            && *id == self.id
        {
            if *index == self.instance {
                return false;
            }
            if *index > self.instance {
                *index -= 1;
            }
        }
        true
    }

    pub fn update_layout(&self, layout: &mut Layout) -> bool {
        self.update_panels(&mut layout.panels)
    }

    pub fn update_panels(&self, panels: &mut Vec<LayoutPanel>) -> bool {
        let mut changed = false;
        panels.retain_mut(|panel| {
            let LayoutPanel::Tab(tab) = panel else {
                return true;
            };
            let before =
                matches!(&*tab, PanelTab::Instance(id, i) if *id == self.id && *i >= self.instance);
            let keep = self.retain_tab(tab);
            changed |= before || !keep;
            keep
        });
        changed
    }
}

impl Layout {
    pub fn retain_available(&mut self, mut available: impl FnMut(&LayoutPanel) -> bool) {
        let mut seen = HashSet::new();
        self.panels
            .retain(|panel| available(panel) && seen.insert(panel.clone()));
    }

    fn valid(&self) -> bool {
        let mut seen = HashSet::new();
        self.panels.len() <= MAX_PANELS
            && self
                .panels
                .iter()
                .all(|panel| panel.valid() && seen.insert(panel))
    }
}

/// Terminal view settings in stable instance order, starting with the original panel.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct WfsViewSettings {
    #[serde(skip_serializing_if = "crate::view_panel::SpotLayers::is_default")]
    pub spot_layers: crate::view_panel::SpotLayers,
    pub display: super::WfsDisplay,
    pub table: bool,
    pub compact: bool,
    pub detector: crate::array_display::ScaleSettings,
    pub zoom: u32,
    pub flux: crate::array_display::ScaleSettings,
}

impl Default for WfsViewSettings {
    fn default() -> Self {
        Self {
            display: Default::default(),
            table: false,
            spot_layers: Default::default(),
            compact: false,
            detector: Default::default(),
            zoom: 1,
            flux: crate::array_display::ScaleSettings::flux(),
        }
    }
}

/// A configured terminal map. Multiple products can share the same mirror ID.
#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MirrorMap {
    pub tab: PanelTab,
    pub presentation: crate::view_panel::DeformableMirrorPresentation,
    pub compact: bool,
}

pub type LinkedViews = BTreeMap<String, Vec<crate::view_panel::SavedDisplay>>;

pub type WfsViews = BTreeMap<String, Vec<WfsViewSettings>>;

#[derive(Clone, Debug, PartialEq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SavedLayouts {
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub profiles: crate::profiling::ProfilePreferences,
    // Accept and validate legacy priority lists. New saves only need layout order.
    #[serde(default, skip_serializing)]
    pub pinned: Vec<LayoutPanel>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mirror_maps: Vec<MirrorMap>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub linked_views: LinkedViews,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub wfs_views: WfsViews,
    version: u16,
    pub current: Option<Layout>,
    pub named: BTreeMap<String, Layout>,
}

impl Default for SavedLayouts {
    fn default() -> Self {
        Self {
            version: VERSION,
            pinned: Vec::new(),
            mirror_maps: Vec::new(),
            profiles: Default::default(),
            wfs_views: BTreeMap::new(),
            linked_views: BTreeMap::new(),
            current: None,
            named: BTreeMap::new(),
        }
    }
}

impl SavedLayouts {
    pub fn decode(serialized: &str) -> Result<Self, &'static str> {
        if serialized.len() > MAX_LAYOUT_BYTES {
            return Err("Saved layouts exceed the storage limit.");
        }
        let layouts: Self =
            serde_json::from_str(serialized).map_err(|_| "Could not read saved layouts.")?;
        layouts.validate()?;
        Ok(layouts)
    }

    /// Enforce the same limits before replacing a catalog and when loading one.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.version != VERSION {
            return Err("Saved layouts use an unsupported version.");
        }
        if self.pinned.len() > MAX_PANELS
            || self.pinned.iter().any(|panel| !panel.valid())
            || self.mirror_maps.len() > MAX_PANELS
            || self.mirror_maps.iter().any(|map| {
                !matches!(map.tab.route(), PanelRoute::View(id, _) if !id.is_empty() && id.len() <= MAX_PANEL_ID_BYTES)
                    || matches!(map.tab, PanelTab::Instance(..))
            })
            || self
            .wfs_views
            .values()
            .map(Vec::len)
            .chain(self.linked_views.values().map(Vec::len))
            .sum::<usize>()
            > MAX_PANELS
            || self
                .wfs_views
                .keys()
                .chain(self.linked_views.keys())
                .any(|id| id.is_empty() || id.len() > MAX_PANEL_ID_BYTES)
            || self.named.len() > MAX_NAMED_LAYOUTS
            || self
                .current
                .as_ref()
                .is_some_and(|layout| !layout.valid())
            || self
                .named
                .iter()
                .any(|(name, layout)| !valid_name(name) || !layout.valid())
        {
            return Err("Saved layouts contain an invalid entry.");
        }
        Ok(())
    }

    pub fn save(&mut self, name: &str, layout: &Layout) -> Result<(), &'static str> {
        let name = name.trim();
        if !valid_name(name) {
            return Err("Enter a layout name of up to 96 bytes.");
        }
        if !layout.valid() {
            return Err("The layout contains an invalid panel.");
        }
        if self.named.len() == MAX_NAMED_LAYOUTS && !self.named.contains_key(name) {
            return Err("Up to 32 layouts can be saved.");
        }
        self.named.insert(name.to_owned(), layout.clone());
        Ok(())
    }
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.trim() == name
        && name.len() <= MAX_LAYOUT_NAME_BYTES
        && !name.chars().any(char::is_control)
}

#[derive(Clone, Copy)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

pub struct Arrange {
    draft: Layout,
    cursor: usize,
    picked: Option<usize>,
}

impl Arrange {
    pub fn new(draft: Layout) -> Self {
        Self {
            draft,
            cursor: 0,
            picked: None,
        }
    }

    pub fn draft(&self) -> &Layout {
        &self.draft
    }

    pub fn into_layout(self) -> Layout {
        self.draft
    }

    pub fn set_layout(&mut self, layout: Layout) {
        *self = Self::new(layout);
    }

    pub fn set_template(&mut self, template: Template) {
        self.draft.template = template;
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn picked(&self) -> Option<usize> {
        self.picked
    }

    pub fn select(&mut self, index: usize) {
        self.cursor = index.min(self.draft.panels.len().saturating_sub(1));
    }

    pub fn move_slot(&mut self, direction: Direction) {
        use Direction::*;
        let count = self.draft.panels.len();
        if count < 2 {
            return;
        }
        let cursor = self.cursor;
        let target = if self.draft.template == Template::MainAndSidebar {
            match direction {
                Left => 0,
                Right => cursor.max(1),
                Up if cursor > 1 => cursor - 1,
                Down if cursor > 0 => cursor + 1,
                _ => cursor,
            }
        } else {
            let columns = self.draft.template.columns(count);
            let column = cursor % columns;
            match direction {
                Left if column > 0 => cursor - 1,
                Right if column + 1 < columns => cursor + 1,
                Up if cursor >= columns => cursor - columns,
                Down if cursor / columns < (count - 1) / columns => cursor + columns,
                _ => cursor,
            }
        };
        self.select(target);
    }

    pub fn place(&mut self) {
        if self.draft.panels.is_empty() {
            return;
        }
        if let Some(source) = self.picked {
            self.swap_slots(source, self.cursor);
        } else {
            self.picked = Some(self.cursor);
        }
    }

    pub(super) fn swap_slots(&mut self, source: usize, destination: usize) {
        self.draft.panels.swap(source, destination);
        self.cursor = destination;
        self.picked = None;
    }

    pub fn cancel_placement(&mut self) -> bool {
        self.picked.take().is_some()
    }

    pub fn add(&mut self, panel: LayoutPanel) {
        if let Some(index) = self.draft.panels.iter().position(|entry| *entry == panel) {
            self.cursor = index;
        } else if self.draft.panels.len() < MAX_PANELS {
            self.cursor = self.draft.panels.len();
            self.draft.panels.push(panel);
        }
        self.cancel_placement();
    }

    pub fn remove(&mut self) {
        if self.cursor < self.draft.panels.len() {
            self.draft.panels.remove(self.cursor);
            self.select(self.cursor);
        }
        self.cancel_placement();
    }
}

#[cfg(test)]
mod tests;
