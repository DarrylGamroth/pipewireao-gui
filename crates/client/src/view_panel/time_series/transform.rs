//! Bounded per-channel processing of observed values. No RTC actions or graph writes.
use super::*;
use filtergraph_algorithms::{AlgorithmPlan, ArrayStatisticsPlan, ArrayStatisticsWorkspace};

/// Each operation preserves the channel units.
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operation {
    #[default]
    Identity,
    Absolute,
    Mean,
    Rms,
    Demean,
}
impl Operation {
    pub const ALL: [Self; 5] = [
        Self::Identity,
        Self::Absolute,
        Self::Mean,
        Self::Rms,
        Self::Demean,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Self::Identity => "Pass through",
            Self::Absolute => "Absolute value",
            Self::Mean => "Moving mean",
            Self::Rms => "Moving RMS",
            Self::Demean => "Remove moving mean",
        }
    }
}

/// Two serial stages, independently applied to each selected source channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnalysisGraph {
    pub stages: [Operation; 2],
    pub window: usize,
}
impl Default for AnalysisGraph {
    fn default() -> Self {
        Self {
            stages: [Operation::Identity; 2],
            window: 16,
        }
    }
}
impl AnalysisGraph {
    pub const PRESETS: [(&'static str, [Operation; 2]); 4] = [
        ("Raw", [Operation::Identity; 2]),
        ("Smoothed", [Operation::Mean, Operation::Identity]),
        (
            "Mean absolute value",
            [Operation::Absolute, Operation::Mean],
        ),
        ("Residual RMS", [Operation::Demean, Operation::Rms]),
    ];
    pub const LIMIT: usize = 256;
    pub fn valid(self) -> bool {
        (2..=Self::LIMIT).contains(&self.window)
    }
    pub fn description(self) -> String {
        let labels = self
            .stages
            .into_iter()
            .filter(|op| *op != Operation::Identity)
            .map(Operation::label)
            .collect::<Vec<_>>();
        if labels.is_empty() {
            return "Raw".into();
        }
        if self
            .stages
            .iter()
            .all(|op| matches!(op, Operation::Identity | Operation::Absolute))
        {
            return labels.join(" → ");
        }
        format!("{} · {} samples", labels.join(" → "), self.window)
    }
}

struct Window {
    plan: ArrayStatisticsPlan,
    state: ArrayStatisticsWorkspace,
    input: Vec<f32>,
    mean: Vec<f32>,
    variance: Vec<f32>,
    sd: Vec<f32>,
    samples: usize,
}
impl Window {
    fn new(n: usize, samples: usize) -> Result<Self, String> {
        let plan = ArrayStatisticsPlan::new(vec![n], "sliding", samples, 1., 1., 4 * 1024 * 1024)
            .map_err(|e| e.to_string())?;
        Ok(Self {
            state: plan.workspace(),
            plan,
            input: vec![0.; n],
            mean: vec![0.; n],
            variance: vec![0.; n],
            sd: vec![0.; n],
            samples,
        })
    }
    fn apply(&mut self, op: Operation, values: &mut [f64]) -> Result<(), String> {
        for (dest, &value) in self.input.iter_mut().zip(values.iter()) {
            *dest = value as f32;
            if !dest.is_finite() {
                return Err("Analysis input exceeds Float32 range".into());
            }
        }
        let mut count = [0];
        self.plan
            .process(
                (
                    &mut self.mean,
                    &mut self.variance,
                    &mut self.sd,
                    &mut count,
                    &mut [false],
                    &mut [false],
                ),
                &mut self.state,
                &self.input,
            )
            .map_err(|e| e.to_string())?;
        let n = count[0].min(self.samples as u64) as f64;
        for (i, value) in values.iter_mut().enumerate() {
            let mean = f64::from(self.mean[i]);
            *value = match op {
                Operation::Mean => mean,
                Operation::Demean => *value - mean,
                // FilterGraph publishes sample variance. RMS needs the population moment.
                Operation::Rms => mean.hypot((f64::from(self.variance[i]) * (n - 1.) / n).sqrt()),
                _ => unreachable!(),
            };
            if !value.is_finite() {
                return Err("Analysis result exceeds the supported numeric range".into());
            }
        }
        Ok(())
    }
}
#[derive(Default)]
pub(super) struct Pipeline([Option<Window>; 2]);
impl Pipeline {
    pub fn reset(&mut self) {
        for w in self.0.iter_mut().flatten() {
            w.state.reset();
        }
    }
    pub fn apply(&mut self, graph: AnalysisGraph, values: &mut [f64]) -> Result<(), String> {
        for (slot, op) in self.0.iter_mut().zip(graph.stages) {
            match op {
                Operation::Identity => {}
                Operation::Absolute => values.iter_mut().for_each(|v| *v = v.abs()),
                _ => {
                    if slot
                        .as_ref()
                        .is_none_or(|w| w.input.len() != values.len() || w.samples != graph.window)
                    {
                        *slot = Some(Window::new(values.len(), graph.window)?);
                    }
                    slot.as_mut().unwrap().apply(op, values)?;
                }
            }
        }
        Ok(())
    }
}
impl ChartSettings<'_> {
    pub fn set_graph(&mut self, g: AnalysisGraph) -> Result<(), &'static str> {
        if !g.valid() || self.spec.is_spectrum() || self.spec.indicator().is_some() {
            return Err("Choose 2–256 samples for a measurement chart");
        }
        if self.panel.presentation.graph != g {
            self.panel.clear();
            self.panel.presentation.graph = g;
        }
        Ok(())
    }
}
impl TimeSeriesPanel {
    pub(super) fn transform_settings(&mut self, ui: &mut egui::Ui, spec: &TimeSeriesView) {
        Section::new("Signal processing")
            .keywords("Analysis graph moving mean RMS absolute residual")
            .show(ui, |ui| {
                let mut g = self.presentation.graph;
                show_settings_grid(ui, ("pipeline", &spec.id), |ui| {
                    let preset = ui.label("Preset");
                    let label = AnalysisGraph::PRESETS
                        .iter()
                        .find(|(_, steps)| *steps == g.stages)
                        .map_or("Custom", |p| p.0);
                    egui::ComboBox::from_id_salt("preset")
                        .selected_text(label)
                        .show_ui(ui, |ui| {
                            for (label, steps) in AnalysisGraph::PRESETS {
                                ui.selectable_value(&mut g.stages, steps, label);
                            }
                        })
                        .response
                        .labelled_by(preset.id);
                    ui.end_row();
                    for (i, op) in g.stages.iter_mut().enumerate() {
                        let stage = ui.label(format!("Stage {}", i + 1));
                        egui::ComboBox::from_id_salt(("stage", i))
                            .selected_text(op.label())
                            .show_ui(ui, |ui| {
                                for choice in Operation::ALL {
                                    ui.selectable_value(op, choice, choice.label());
                                }
                            })
                            .response
                            .labelled_by(stage.id);
                        ui.end_row();
                    }
                    let window = ui.label("Window (samples)");
                    ui.add(egui::DragValue::new(&mut g.window).range(2..=AnalysisGraph::LIMIT))
                        .labelled_by(window.id);
                    ui.end_row();
                });
                let _ = ChartSettings { panel: self, spec }.set_graph(g);
            });
    }
}
