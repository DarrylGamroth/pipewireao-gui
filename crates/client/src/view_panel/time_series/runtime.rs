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
}

impl ChartKind {
    /// Picker order shared across clients.
    pub const ALL: [Self; 2] = [Self::Time, Self::Xy];

    /// Short title for a chart type.
    pub fn label(self) -> &'static str {
        match self {
            Self::Time => "Time series",
            Self::Xy => "X–Y",
        }
    }
}

/// A picker holds the identity until acceptance. Never persist a PipeWire ID.
#[derive(Clone, Debug)]
pub struct ChartSource {
    source: SourceMatchCriteria,
    identity: NodeIdentity,
}

impl ChartSource {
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
                Some((Self { source, identity }, label))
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
        panel.select_source(Some(self.source.clone()), spec, snapshot);
        Ok(view)
    }
}

fn chart_id(number: usize) -> String {
    format!("runtime-chart-{number}")
}

pub(super) fn chart_title(id: &str, kind: ChartKind, source: &SourceMatchCriteria) -> String {
    let number = id.trim_start_matches("runtime-chart-");
    let label = if source.media_name.is_empty() {
        &source.name
    } else {
        &source.media_name
    };
    format!("{} {number} · {label}", kind.label())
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
