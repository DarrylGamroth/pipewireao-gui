//! Local, read-only charts. Only display preferences survive a connection.
use super::{
    ClientSnapshot, NodeIdentity, SourceMatchCriteria, TimeSeriesPresentation, TimeSeriesView,
    input,
};
use crate::{
    client::{ConnectionStatus, NodeSnapshot},
    operator_view::{OperatorViewSpec, SourceBinding},
    view_panel::{ViewPanel, ViewState, resolve_source_match},
    workspace::arrange::MAX_PANELS,
};
use serde::{Deserialize, Serialize};

/// Geometry selected when opening an independent chart.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ChartKind {
    /// Plot channels against time.
    #[default]
    Time,
    /// Plot two channels against each other.
    Xy,
    /// Dockable statistics of the selected channels.
    Analysis,
}

impl ChartKind {
    /// Picker order shared across clients.
    pub const ALL: [Self; 3] = [Self::Time, Self::Xy, Self::Analysis];

    /// Short title for a chart type.
    pub fn label(self) -> &'static str {
        match self {
            Self::Time => "Time series",
            Self::Xy => "X–Y",
            Self::Analysis => "Analysis",
        }
    }
}

/// A picker holds the identity until acceptance. Never persist a PipeWire ID.
#[derive(Clone, Debug)]
pub struct ChartSource {
    source: SourceMatchCriteria,
    identity: NodeIdentity,
    preset: Option<Preset>,
    companion: Option<Box<ChartSource>>,
}

impl ChartSource {
    /// Short display name for a chart source. The full binding is still used for matching.
    pub(crate) fn display_name(&self) -> &str {
        source_label(&self.source)
    }

    pub(crate) fn node_name(&self) -> &str {
        &self.source.name
    }

    /// Current observable sources in stable label order.
    pub fn choices(snapshot: &ClientSnapshot) -> Vec<(Self, String)> {
        if snapshot.connection_status != ConnectionStatus::Connected {
            return vec![];
        }
        let mut choices: Vec<_> = super::ChartSettings::source_choices(None, snapshot)
            .filter_map(|(node, label)| {
                let node = node?;
                let identity = node.identity?;
                let source = SourceMatchCriteria::from_node(node);
                if !input::valid_source(&source) {
                    return None;
                }
                Some((
                    Self {
                        source,
                        identity,
                        preset: None,
                        companion: None,
                    },
                    label,
                ))
            })
            .collect();
        choices.sort_by(|a, b| a.1.cmp(&b.1));
        choices
    }

    /// Revalidate the selection before assigning an independent observation ID.
    pub fn create(
        &self,
        kind: ChartKind,
        snapshot: &ClientSnapshot,
        id_in_use: impl Fn(&str) -> bool,
    ) -> Result<ViewPanel, &'static str> {
        if snapshot.connection_status != ConnectionStatus::Connected
            || resolve_source_match(snapshot, &self.source, NodeSnapshot::is_ndarray_source)
                .and_then(|n| n.identity)
                != Some(self.identity)
        {
            return Err("Source changed or ambiguous. Choose a unique live source.");
        }
        let number = (1..=MAX_PANELS)
            .find(|i| !id_in_use(&chart_id(*i)))
            .ok_or("Chart limit reached")?;
        let mut view = chart(number, kind, &self.source);
        let ViewState::TimeSeries { panel, spec } = &mut view.state else {
            unreachable!()
        };
        if let Some(p) = &self.preset {
            panel.presentation.selected_source = Some(self.source.clone());
            if p.kind != kind {
                return Err("Chart geometry changed");
            }
            panel.presentation.preset_schema = (!p.schema.is_empty()).then(|| p.schema.clone());
            panel.presentation.graph = p.graph;
            panel.presentation.period = p.period;
            panel.presentation.time_window_seconds = p.window;
            panel.presentation.link_cursor = p.link;
            let mut settings = super::ChartSettings { panel, spec };
            settings
                .rename(&p.label)
                .map_err(|_| "Invalid preset title")?;
            settings.set_channels(p.channels.clone(), vec![true; p.channels.len()])?;
            settings.set_units(&p.units)?;
            if kind == ChartKind::Xy {
                let mut axes = input::raw_axes(true);
                axes.x_index = p.channels[0].index;
                axes.y_index = p.channels[1].index;
                axes.x_axis_title = p.channels[0].title.clone();
                axes.y_axis_title = p.channels[1].title.clone();
                axes.x_units = p.units.clone();
                axes.y_units = p.units.clone();
                settings.set_axes(axes)?;
            }
            panel.update(snapshot, spec);
        } else {
            panel.select_source(Some(self.source.clone()), spec, snapshot);
        }
        Ok(view)
    }
}

#[derive(Clone, Debug)]
struct Preset {
    link: bool,
    graph: super::AnalysisGraph,
    period: Option<f64>,
    window: f64,
    label: String,
    kind: ChartKind,
    channels: Vec<crate::operator_view::TimeSeriesChannel>,
    units: String,
    schema: String,
}

type Choices = Vec<(ChartKind, ChartSource, String)>;

impl ChartSource {
    fn preset(
        snapshot: &ClientSnapshot,
        source: &SourceBinding,
        schema: &str,
        units: &str,
        kind: ChartKind,
        label: String,
        indices: &[(usize, &str)],
    ) -> Option<Self> {
        if snapshot.connection_status != ConnectionStatus::Connected {
            return None;
        }
        let node = snapshot.resolve_ndarray_source(source)?;
        let identity = node.identity?;
        let source = SourceMatchCriteria::from_node(node);
        if !input::valid_source(&source) {
            return None;
        }
        let channels = indices
            .iter()
            .map(|&(index, title)| crate::operator_view::TimeSeriesChannel {
                index,
                title: title.into(),
            })
            .collect();
        Some(Self {
            source,
            identity,
            preset: Some(Preset {
                label,
                kind,
                channels,
                units: units.into(),
                schema: schema.into(),
                link: false,
                graph: Default::default(),
                period: None,
                window: 10.,
            }),
            companion: None,
        })
    }

    /// Single-source charts share a clock cursor for comparison without inventing paired frames.
    pub fn create_group(
        &self,
        kind: ChartKind,
        snapshot: &ClientSnapshot,
        in_use: impl Fn(&str) -> bool,
    ) -> Result<Vec<ViewPanel>, &'static str> {
        let mut first = self.create(kind, snapshot, &in_use)?;
        if let Some(other) = &self.companion {
            let mut second = other.create(kind, snapshot, |id| id == first.id() || in_use(id))?;
            for view in [&mut first, &mut second] {
                view.chart_settings().unwrap().link_cursor(true);
            }
            Ok(vec![first, second])
        } else {
            Ok(vec![first])
        }
    }

    /// Connect a second output to the selected source, channels and processing recipe.
    pub fn linked(snapshot: &ClientSnapshot, view: &ViewPanel) -> Choices {
        let ViewState::TimeSeries { panel, spec } = &view.state else {
            return vec![];
        };
        if spec.is_spectrum() || spec.indicator().is_some() {
            return vec![];
        }
        let Some(identity) = panel.source else {
            return vec![];
        };
        let Some(node) = snapshot.nodes.iter().find(|n| n.identity == Some(identity)) else {
            return vec![];
        };
        let source = SourceMatchCriteria::from_node(node);
        if !input::valid_source(&source) {
            return vec![];
        }
        let channels: Vec<_> = panel
            .channels(spec)
            .iter()
            .zip(&panel.presentation.selected_channels)
            .filter(|(_, show)| **show)
            .map(|(c, _)| c.clone())
            .collect();
        if channels.is_empty() {
            return vec![];
        }
        let period = panel.period(spec);
        [ChartKind::Analysis, ChartKind::Time]
            .into_iter()
            .map(|kind| {
                let mut label = format!("{} · {}", kind.label(), view.title());
                while label.len() > 160 {
                    label.pop();
                }
                let preset = Preset {
                    kind,
                    link: true,
                    channels: channels.clone(),
                    units: panel.units(spec).into(),
                    label,
                    schema: snapshot
                        .ndarray_frame(identity)
                        .map(|f| f.schema.clone())
                        .unwrap_or_default(),
                    graph: panel.presentation.graph,
                    period,
                    window: panel.presentation.time_window_seconds,
                };
                (
                    kind,
                    Self {
                        source: source.clone(),
                        identity,
                        preset: Some(preset),
                        companion: None,
                    },
                    view.title().to_owned(),
                )
            })
            .collect()
    }

    pub fn mirror(snapshot: &ClientSnapshot, view: &ViewPanel) -> Choices {
        let ViewState::DeformableMirror { spec, .. } = &view.state else {
            return vec![];
        };
        let i = view.selected_dm_actuator().unwrap_or(0);
        let mut choices = vec![];
        for (role, product) in [
            ("Demanded", &spec.native_demanded),
            ("Applied", &spec.native_applied),
        ] {
            let Some(p) = product else { continue };
            if i >= p.layout.command_positions().len() {
                continue;
            }
            let label = format!("{} · {role} · actuator {}", view.title(), i + 1);
            if let Some(s) = Self::preset(
                snapshot,
                &p.source,
                &p.expected_schema,
                &p.units,
                ChartKind::Time,
                label.clone(),
                &[(i, role)],
            ) {
                choices.push((ChartKind::Time, s, label));
            }
        }
        if let [(_, first, _), (_, second, _)] = choices.as_slice() {
            let mut pair = first.clone();
            pair.companion = Some(Box::new(second.clone()));
            choices.push((
                ChartKind::Time,
                pair,
                format!("Compare demanded and applied · actuator {}", i + 1),
            ));
        }
        choices
    }

    pub fn sensor(
        snapshot: &ClientSnapshot,
        readout: &crate::view_panel::WfsReadout,
        title: &str,
    ) -> Choices {
        let Some(p) = readout.chart_products() else {
            return vec![];
        };
        let i = readout.selected();
        let mut choices = vec![];
        let mut add = |product: &crate::operator_view::NativeShackHartmannProduct,
                       units: &str,
                       kind,
                       label: String,
                       channels: &[(usize, &str)]| {
            let label = format!("{title} · {label}");
            if let Some(source) = Self::preset(
                snapshot,
                &product.source,
                &product.expected_schema,
                units,
                kind,
                label.clone(),
                channels,
            ) {
                choices.push((kind, source, label));
            }
        };
        add(
            &p.flux,
            &p.flux_units,
            ChartKind::Time,
            format!("Flux · subaperture {}", i + 1),
            &[(i, "Flux")],
        );
        for kind in ChartKind::ALL {
            add(
                &p.slopes,
                &p.slope_units,
                kind,
                format!("Slopes · subaperture {}", i + 1),
                &[(2 * i, "Slope X"), (2 * i + 1, "Slope Y")],
            );
        }
        if let Some(summary) = &p.summary {
            add(
                summary,
                &p.flux_units,
                ChartKind::Time,
                "Mean flux".into(),
                &[(2, "Mean flux")],
            );
            add(
                summary,
                &p.slope_units,
                ChartKind::Time,
                "Slope RMS".into(),
                &[(3, "RMS X"), (4, "RMS Y"), (5, "Magnitude")],
            );
        }
        choices
    }
}

fn chart_id(number: usize) -> String {
    format!("runtime-chart-{number}")
}

pub(super) fn chart_title(id: &str, kind: ChartKind, source: &SourceMatchCriteria) -> String {
    let number = id.trim_start_matches("runtime-chart-");
    format!("{} {number} · {}", kind.label(), source_label(source))
}

fn source_label(source: &SourceMatchCriteria) -> &str {
    if source.media_name.is_empty() {
        &source.name
    } else {
        &source.media_name
    }
}

fn chart(number: usize, kind: ChartKind, source: &SourceMatchCriteria) -> ViewPanel {
    let id = chart_id(number);
    let mut view = ViewPanel::new(OperatorViewSpec::TimeSeries(TimeSeriesView {
        title: chart_title(&id, kind, source),
        id,
        group: None,
        source: SourceBinding {
            node_name: source.name.clone(),
            media_name: source.media_name.clone(),
            optical_classification: None,
            trigger_state: None,
        },
        // Exploratory selection establishes an input contract on the first owned frame.
        expected_schema: String::new(),
        channels: vec![],
        channel_names: None,
        xy_channels: None,
        xy_equal_axes: None,
        xy_axes: (kind == ChartKind::Xy).then(|| input::raw_axes(true)),
        units: "raw value".into(),
        y_axis_title: "Value".into(),
        time_axis_title: "Elapsed time (s)".into(),
        sample_period_seconds: None,
        history_capacity: 2048,
        egui: None,
    }));
    if let ViewState::TimeSeries { panel, .. } = &mut view.state {
        panel.presentation.runtime = Some(kind);
    }
    view
}

impl ViewPanel {
    /// Whether the workspace owns this chart definition.
    pub fn is_runtime_chart(&self) -> bool {
        matches!(&self.state,ViewState::TimeSeries{panel,..} if panel.presentation.runtime.is_some())
    }

    pub(crate) fn runtime_source(&self) -> Option<&SourceMatchCriteria> {
        let ViewState::TimeSeries { panel, .. } = &self.state else {
            return None;
        };
        panel.presentation.runtime?;
        panel.presentation.selected_source.as_ref()
    }

    /// Rebuild the bounded local spec. Never adopt a serialized owner spec as configuration.
    pub fn restore_runtime_chart(id: &str, display: &TimeSeriesPresentation) -> Option<Self> {
        let kind = display.runtime?;
        let number: usize = id.strip_prefix("runtime-chart-")?.parse().ok()?;
        let source = display.selected_source.as_ref()?;
        if !(1..=MAX_PANELS).contains(&number)
            || chart_id(number) != id
            || !input::valid_source(source)
        {
            return None;
        }
        let mut view = chart(number, kind, source);
        let ViewState::TimeSeries { panel, spec } = &mut view.state else {
            unreachable!()
        };
        panel.restore(display, spec).then_some(view)
    }
}
