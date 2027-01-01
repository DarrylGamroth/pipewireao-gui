//! Each section is one clock interval. Only place a stage inside a follower
//! if both its registry identity and its full measured interval agree.
use super::{Profile, Role, TimeView, Timeline, Timing, timeline_time, us};
use egui::{Align2, Color32, FontId, Rect, Sense, Stroke, Ui, pos2, vec2};
use std::collections::BTreeSet;

const CYCLE: Color32 = Color32::from_rgb(97, 158, 246);
const WAKE: Color32 = Color32::from_rgb(80, 195, 135);
const WORK: Color32 = Color32::from_rgb(235, 125, 174);
const STAGE: Color32 = Color32::from_rgb(166, 135, 241);
const GPU: Color32 = Color32::from_rgb(235, 157, 58);
const ASYNC: Color32 = Color32::from_rgb(70, 187, 193);

/// Shared key for the measured intervals present in this view.
pub fn waterfall_legend(sections: &[Section<'_>]) -> Vec<(&'static str, Color32)> {
    [
        (
            if sections.iter().any(|s| s.spans[0].row.role == Role::Frame) {
                "Frame total"
            } else {
                "Cycle"
            },
            CYCLE,
        ),
        (
            if sections.iter().any(|s| s.spans[0].row.role == Role::Async) {
                "Previous activation"
            } else {
                "Frame phase"
            },
            ASYNC,
        ),
        ("Signal to start", WAKE),
        ("Node", WORK),
        ("Stage", STAGE),
        ("GPU replay", GPU),
    ]
    .into_iter()
    .filter(|&(_, color)| {
        sections
            .iter()
            .flat_map(|s| &s.spans)
            .any(|s| s.color() == color)
    })
    .collect()
}

#[derive(Clone, Copy)]
pub struct Span<'a> {
    pub row: &'a Timing,
    pub(crate) phase: Option<(&'static str, [u64; 2])>,
    pub parent: Option<usize>,
    pub wake: bool,
    pub gpu: Option<&'a super::Replay>,
    pub algorithm: Option<&'a super::AlgorithmSpan>,
}
impl Span<'_> {
    /// Wake-up time has percentiles but no elapsed histogram.
    pub fn distribution(&self) -> (super::Distribution, &[u64]) {
        if self.phase.is_some() {
            return (Default::default(), &[]);
        }
        if let Some(a) = self.algorithm {
            (a.elapsed, &a.elapsed_bins)
        } else if let Some(g) = self.gpu {
            (g.elapsed, &g.elapsed_bins)
        } else if self.wake {
            (self.row.wait, &[])
        } else {
            (self.row.elapsed, &self.row.elapsed_bins)
        }
    }

    pub fn nodes(&self) -> &[super::AlgorithmNode] {
        if self.phase.is_some() {
            return &[];
        }
        self.algorithm
            .map_or(&self.row.nodes, |span| span.members(self.row))
    }

    pub fn interval(&self) -> (u64, u64) {
        if let Some((_, [start, end])) = self.phase {
            let origin = if self.gpu.is_some() {
                0
            } else {
                self.row.start
            };
            return (origin.saturating_add(start), origin.saturating_add(end));
        }
        if let Some(span) = self.algorithm {
            (span.start, span.end)
        } else if let Some(gpu) = self.gpu {
            (0, gpu.ns)
        } else if self.wake {
            (self.row.signal, self.row.start)
        } else {
            (self.row.start, self.row.end)
        }
    }
    pub fn start_offset(&self, origin: u64) -> u64 {
        self.interval()
            .0
            .saturating_sub(if self.gpu.is_some() { 0 } else { origin })
    }
    pub fn name(&self) -> String {
        if let Some((label, _)) = self.phase {
            return label.into();
        }
        if let Some(span) = self.algorithm {
            return span.name(self.row);
        }
        if let Some(gpu) = self.gpu {
            if let Some(plan) = gpu.execution_plan(self.row.nodes.len()) {
                return plan;
            }
            return match &*self.row.nodes {
                [] => "GPU replay".into(),
                [node] => format!("GPU · {}", node.name),
                nodes => format!("GPU · {} nodes", nodes.len()),
            };
        }
        if self.wake {
            return "Wait to start processing".into();
        }
        // A short group can show every configured name on its own row.
        // Keep the count and the full detail list for longer schedules.
        if self.row.nodes.len() > 1 {
            let names = self
                .row
                .nodes
                .iter()
                .map(|node| node.name.as_str())
                .collect::<Vec<_>>()
                .join(" · ");
            if names.chars().count() <= 44 {
                return names;
            }
        }
        if self.row.nodes.len() > 1
            && self
                .row
                .gpu
                .as_ref()
                .is_some_and(|gpu| !gpu.algorithms.is_empty())
        {
            return format!("CUDA graph · {} nodes", self.row.nodes.len());
        }
        self.row.label()
    }
    pub fn key(&self) -> String {
        if let Some((label, _)) = self.phase {
            return format!("{} / {} / {label}", self.row.group, self.row.name);
        }
        format!(
            "{} / {} / {} / {} / {:?}",
            self.row.group,
            self.row.name,
            self.wake,
            self.gpu.is_some(),
            self.algorithm.map(|a| (a.first, a.limit))
        )
    }
    pub fn total(&self) -> String {
        if self.gpu.is_some() || self.phase.is_some() {
            let (a, b) = self.interval();
            us(b.saturating_sub(a))
        } else if self.wake {
            self.row.wait_time()
        } else {
            self.row.duration()
        }
    }

    /// Reserve color for the measured interval. All device rows use the CUDA scale.
    pub fn color(&self) -> Color32 {
        if self.gpu.is_some() {
            return GPU;
        }
        if self.wake {
            return WAKE;
        }
        match self.row.role {
            Role::Driver | Role::Frame => CYCLE,
            Role::FramePhase => ASYNC,
            Role::Follower => WORK,
            Role::Stage => STAGE,
            Role::Async => ASYNC,
        }
    }
}

pub struct Section<'a> {
    pub spans: Vec<Span<'a>>,
}
impl<'a> Section<'a> {
    pub(super) fn push(&mut self, row: &'a Timing, parent: Option<usize>) -> usize {
        self.push_row(row, parent, true)
    }
    fn push_row(&mut self, row: &'a Timing, parent: Option<usize>, include_phases: bool) -> usize {
        let id = self.spans.len();
        let host = Span {
            row,
            parent,
            wake: false,
            gpu: None,
            algorithm: None,
            phase: None,
        };
        self.spans.push(host);
        let child = Span {
            parent: Some(id),
            ..host
        };
        if row.role == Role::Follower || (row.role == Role::Async && row.start > row.signal) {
            self.spans.push(Span {
                wake: true,
                ..child
            });
        }
        if let Some(gpu) = &row.gpu {
            // Phases belong to the same dispatch and have no independent
            // histogram. Keep them out of distribution views.
            let phases = gpu.phases.as_ref().filter(|_| include_phases);
            if let Some(p) = phases {
                self.spans.push(Span {
                    phase: Some(("CUDA graph launch", p.launch)),
                    ..child
                });
                self.spans.push(Span {
                    phase: Some(("Launch return to sync", p.synchronize)),
                    ..child
                });
            }
            let replay = self.spans.len();
            let device = Span {
                gpu: Some(gpu),
                ..child
            };
            self.spans.push(device);
            let step = Span {
                parent: Some(replay),
                ..device
            };
            if let Some(p) = phases {
                self.spans.push(Span {
                    phase: Some(("Input and status setup", p.setup)),
                    ..step
                });
            }
            for algorithm in &gpu.algorithms {
                self.spans.push(Span {
                    algorithm: Some(algorithm),
                    ..step
                });
            }
            if let Some(p) = phases {
                self.spans.push(Span {
                    phase: Some(("Readback", p.readback)),
                    ..step
                });
            }
        }
        id
    }
    pub fn is_branch(&self, index: usize) -> bool {
        self.spans
            .get(index + 1)
            .is_some_and(|next| next.parent == Some(index))
    }

    pub fn gpu_scale(&self) -> u64 {
        self.spans
            .iter()
            .filter_map(|s| s.gpu)
            .map(|g| g.ns.max(g.elapsed.p99))
            .max()
            .unwrap_or(0)
            .max(1)
    }

    pub fn bounds(&self) -> (u64, u64) {
        let low = self
            .spans
            .iter()
            .map(|s| s.row.signal)
            .filter(|&x| x != 0)
            .min()
            .unwrap_or(0);
        let high = self.spans.iter().map(|s| s.row.end).max().unwrap_or(0);
        (low, high.saturating_sub(low).max(1))
    }
    /// Follow the stages after the first host call. Use the next start, not the
    /// first finish, so overlapping work is still visible. Keep GPU clocks separate.
    pub fn later_stages(&self) -> Option<(u64, u64)> {
        let mut host = self.spans.iter().filter(|s| {
            s.row.role == Role::Stage
                && s.gpu.is_none()
                && s.phase.is_none()
                && s.row.start != 0
                && s.row.end > s.row.start
        });
        host.next()?;
        let (mut start, mut end) = host.next()?.interval();
        for s in host {
            start = start.min(s.row.start);
            end = end.max(s.row.end);
        }
        Some((start, end - start))
    }

    pub fn visible(&self, query: &str, folded: &BTreeSet<String>) -> Vec<bool> {
        let mut visible = vec![true; self.spans.len()];
        if query.is_empty() {
            for (i, s) in self.spans.iter().enumerate() {
                if let Some(p) = s.parent {
                    visible[i] = visible[p] && !folded.contains(&self.spans[p].key());
                }
            }
        } else {
            for (i, s) in self.spans.iter().enumerate().rev() {
                visible[i] = s.name().to_lowercase().contains(query)
                    || (s.gpu.is_some() && "gpu replay".contains(query))
                    || s.row.name.to_lowercase().contains(query)
                    || s.row.group.to_lowercase().contains(query)
                    || s.nodes().iter().any(|node| {
                        node.name.to_lowercase().contains(query)
                            || node.algorithm.to_lowercase().contains(query)
                    })
                    || self
                        .spans
                        .iter()
                        .enumerate()
                        .any(|(j, c)| c.parent == Some(i) && visible[j]);
            }
        }
        visible
    }
}

impl Profile {
    /// One independent distribution per measurement, with no frame time origin.
    pub fn distribution_sections(&self) -> Vec<Section<'_>> {
        self.distribution_rows()
            .map(|row| {
                let mut section = Section { spans: vec![] };
                section.push_row(row, None, false);
                section
            })
            .collect()
    }
}

pub fn sections(profile: &Profile) -> Vec<Section<'_>> {
    if !profile.parents.is_empty() && profile.parents.len() == profile.rows.len() {
        let mut section = Section { spans: vec![] };
        let mut indices = Vec::new();
        for (row, parent) in profile.rows.iter().zip(&profile.parents) {
            let parent = parent.and_then(|p| indices.get(p).copied());
            indices.push(section.push(row, parent));
        }
        return vec![section];
    }
    let rows = profile.ordered();
    let mut result = vec![];
    let mut used = BTreeSet::new();
    for &row in rows.iter().filter(|r| r.role != Role::Stage) {
        if row.role == Role::Async
            || !result.last().is_some_and(|s: &Section<'_>| {
                let first = s.spans[0].row;
                first.group == row.group
                    && first.cycle == row.cycle
                    && first.role != Role::Async
                    && (first.role == Role::Frame) == (row.role == Role::FramePhase)
            })
        {
            result.push(Section { spans: vec![] });
        }
        let section = result.last_mut().unwrap();
        let parent = section
            .spans
            .first()
            .filter(|s| matches!(s.row.role, Role::Driver | Role::Frame))
            .map(|_| 0);
        let index = section.push(row, parent);
        if row.role != Role::Follower || row.node_id.is_none() || row.start == 0 {
            continue;
        }
        for (i, &stage) in rows.iter().enumerate() {
            if stage.role == Role::Stage
                && stage.node_id == row.node_id
                && stage.start >= row.start
                && stage.end <= row.end
                && used.insert(i)
            {
                section.push(stage, Some(index));
            }
        }
    }
    for (i, &row) in rows.iter().enumerate() {
        if row.role != Role::Stage || used.contains(&i) {
            continue;
        }
        if !result.last().is_some_and(|s| {
            let first = s.spans[0].row;
            first.role == Role::Stage && first.group == row.group && first.cycle == row.cycle
        }) {
            result.push(Section { spans: vec![] });
        }
        result.last_mut().unwrap().push(row, None);
    }
    // Each async follower describes a previous activation on its own scale.
    // Keep the acquisition, driver and controller invocations together.
    result.sort_by_key(|section| section.spans[0].row.role == Role::Async);
    result
}

#[derive(Default)]
pub(crate) struct Waterfall {
    pub(crate) comparison: Option<std::sync::Arc<super::Comparison>>,
    search: String,
    folded: BTreeSet<String>,
    later_stages: bool,
    pub(crate) show_breakdown: bool,
    pub(crate) timeline: Timeline,
    selected: Option<String>,
}
impl Waterfall {
    pub(crate) fn fit(&mut self) {
        self.later_stages = false;
        self.timeline.fit();
    }
    fn scale(&mut self, factor: f64, anchor: f64, push: bool) {
        self.later_stages = false;
        let view = self.timeline.view();
        let point = view.offset + anchor / view.zoom;
        let zoom = (view.zoom * factor).clamp(1., 256_f64.max(view.zoom));
        let offset = (point - anchor / zoom).clamp(0., 1. - 1. / zoom);
        self.timeline
            .set(TimeView { offset, zoom }, push && factor > 1.);
    }
    fn pan(&mut self, offset: f64) {
        self.later_stages = false;
        let zoom = self.timeline.view().zoom;
        let offset = offset.clamp(0., 1. - 1. / zoom);
        self.timeline.set(TimeView { offset, zoom }, false);
    }
    fn focus(&mut self, start: f64, duration: f64) {
        self.later_stages = false;
        let zoom = (0.88 / duration).clamp(1., 256.);
        let offset = (start - 0.06 / zoom).clamp(0., 1. - 1. / zoom);
        self.timeline.set(TimeView { offset, zoom }, true);
    }
    fn navigation(&mut self, ui: &mut Ui, ns: u64) {
        // Use one row even before a gesture so the chart stays under the pointer.
        ui.horizontal(|ui| {
            if self.timeline.range().is_some() {
                if ui.button("Zoom to range").clicked() {
                    self.timeline.zoom_range(ns);
                }
                if ui.button("Clear").clicked() {
                    self.timeline.clear();
                }
                if let Some(label) = self.timeline.measurement() {
                    ui.monospace(label);
                }
            } else if self.timeline.levels().is_empty() {
                ui.weak("Drag the ruler or Shift-drag across spans to measure");
            } else {
                let mut target = None;
                egui::ScrollArea::horizontal()
                    .id_salt("zoom-history")
                    .stick_to_right(true)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for (index, level) in self.timeline.levels().iter().enumerate() {
                                let name = if index == 0 {
                                    "Full trace".to_string()
                                } else {
                                    level.label(ns)
                                };
                                if ui.small_button(name).clicked() {
                                    target = Some(index);
                                }
                                ui.weak("/");
                            }
                            ui.monospace(self.timeline.view().label(ns));
                        });
                    });
                if let Some(i) = target {
                    self.later_stages = false;
                    self.timeline.back_to(i);
                }
            }
        });
    }
    pub(crate) fn show(&mut self, ui: &mut Ui, profile: &Profile) {
        if !profile.parents.is_empty() {
            profile.show_fields(ui);
        }
        self.show_sections(ui, profile, sections(profile));
    }

    pub(crate) fn show_replays(&mut self, ui: &mut Ui, profile: &Profile) {
        let sections = profile.replay_sections();
        if sections.is_empty() {
            ui.strong("No CUDA events for this call");
            ui.label(
                "For host stages, open Waterfall and choose Controller invocation in Settings.",
            );
            return;
        }
        ui.weak("Host time from dispatch · CUDA time from each replay start");
        self.show_sections(ui, profile, sections);
    }

    fn show_sections(&mut self, ui: &mut Ui, profile: &Profile, sections: Vec<Section<'_>>) {
        let later = match sections.as_slice() {
            [section] => section.later_stages().map(|(start, duration)| {
                let (origin, ns) = section.bounds();
                let a = start.saturating_sub(origin);
                TimeView::window(a, a + duration, ns)
            }),
            _ => None,
        };
        if self.later_stages {
            self.timeline.set(later.unwrap_or_default(), false);
        }
        let view = self.timeline.view();
        let total = sections
            .iter()
            .map(|section| section.spans.len())
            .sum::<usize>();
        let parents: BTreeSet<_> = sections
            .iter()
            .flat_map(|section| {
                section
                    .spans
                    .iter()
                    .filter_map(|s| s.parent.map(|i| section.spans[i].key()))
            })
            .collect();
        if !parents.is_empty() {
            self.folded.retain(|key| parents.contains(key));
        }
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Search spans")
                    .desired_width(180.),
            );
            if self.search.trim().is_empty() {
                if !parents.is_empty() && ui.button("Expand all").clicked() {
                    self.folded.clear();
                }
                if !parents.is_empty() && ui.button("Collapse all").clicked() {
                    self.folded = parents;
                }
            } else if ui.button("Clear search").clicked() {
                self.search.clear();
            }
            ui.separator();
            if ui
                .add_enabled(view.offset > 0., egui::Button::new("‹"))
                .on_hover_text("Pan earlier")
                .clicked()
            {
                self.pan(view.offset - 0.25 / view.zoom);
            }
            if ui.button("−").clicked() {
                self.scale(0.5, 0.5,true);
            }
            if ui.button("+").clicked() {
                self.scale(2., 0.5,true);
            }
            if ui
                .add_enabled(view.offset < 1. - 1. / view.zoom, egui::Button::new("›"))
                .on_hover_text("Pan later")
                .clicked()
            {
                self.pan(view.offset + 0.25 / view.zoom);
            }
            if ui.button("Fit").clicked() {
                self.fit();
            }
            if later.is_some() && ui.selectable_label(self.later_stages, "Later stages")
                .on_hover_text("Follow the second host stage through the last. Fit restores the full timeline.").clicked() {
                self.later_stages = !self.later_stages;
                self.timeline.set(later.filter(|_|self.later_stages).unwrap_or_default(), true);
            }
            ui.label(format!("{:.1}×", self.timeline.view().zoom));
        });
        ui.horizontal_wrapped(|ui| {
            for (label, color) in waterfall_legend(&sections) {
                ui.colored_label(color, "■");
                ui.label(label);
            }
            if profile.parents.is_empty() {
                ui.label("Counters").on_hover_text(format!(
                    "{} counter gaps · {} omitted",
                    profile.gaps, profile.omitted
                ));
            }
        });
        if let [section] = sections.as_slice() {
            self.navigation(ui, section.bounds().1);
        }
        let report = match sections.as_slice() {
            [section] if !self.timeline.selecting() => self.timeline.breakdown(section),
            _ => None,
        };
        let split = self.show_breakdown && report.is_some();
        let query = self.search.trim().to_lowercase();
        let mut chart = egui::ScrollArea::both().id_salt("waterfall");
        if report.is_some() {
            let height = ui.available_height().min(ui.clip_rect().height());
            // Leave room for the three totals, which wrap on narrow panels.
            let totals = if ui.available_width().min(ui.clip_rect().width()) < 280. {
                88.
            } else {
                48.
            };
            let available = (height - totals).max(0.);
            let chart_height = if split {
                (available * 0.6).max(112.).min((available - 52.).max(0.))
            } else {
                available
            };
            chart = chart
                .max_height(chart_height.max(64.))
                .min_scrolled_height(64.);
        }
        chart.show(ui, |ui| {
            let mut shown = 0;
            for (i, section) in sections.iter().enumerate() {
                let visible = section.visible(&query, &self.folded);
                let count = visible.iter().filter(|&&v| v).count();
                if count == 0 {
                    continue;
                }
                shown += count;
                ui.push_id(i, |ui| self.section(ui, section, &visible, count, !profile.parents.is_empty()));
            }
            if shown == 0 && !sections.is_empty() {
                ui.label("No matching spans");
            } else if shown > 0 && !split {
                let help =
                    "Scroll for rows · Pinch or use +/− to zoom · Drag to pan · Double-click to focus";
                ui.weak(format!("{shown} of {total} spans   ·   {help}"));
            }
        });
        if let Some(report) = report {
            ui.separator();
            super::overview::show_fields(
                ui,
                &report.fields(),
                "Wall time with one, multiple or no recorded host stages. Shared time counts toward each overlapping stage.",
            );
            if self.show_breakdown {
                Self::show_range_table(ui, &report);
            }
        }
    }

    fn show_range_table(ui: &mut Ui, report: &super::RangeBreakdown) {
        egui::ScrollArea::both()
            .id_salt("range-breakdown")
            .min_scrolled_height(32.)
            .show(ui, |ui| {
                egui::Grid::new("range-table")
                    .striped(true)
                    .min_col_width(76.)
                    .spacing([14., 5.])
                    .show(ui, |ui| {
                        let [stage, rest @ ..] = super::RangeBreakdown::HEADERS;
                        ui.strong(stage);
                        for label in rest {
                            ui.add_sized(
                                [96., 20.],
                                egui::Label::new(egui::RichText::new(label).strong())
                                    .halign(egui::Align::RIGHT),
                            );
                        }
                        ui.end_row();
                        for [name, start, end, elapsed, shared] in report.rows() {
                            ui.add(egui::Label::new(name).extend());
                            for value in [start, end, elapsed, shared] {
                                ui.add_sized(
                                    [96., 20.],
                                    egui::Label::new(egui::RichText::new(value).monospace())
                                        .halign(egui::Align::RIGHT),
                                );
                            }
                            ui.end_row();
                        }
                    });
            });
    }

    fn section(
        &mut self,
        ui: &mut Ui,
        section: &Section<'_>,
        visible: &[bool],
        count: usize,
        pinned: bool,
    ) {
        let (origin, ns) = section.bounds();
        let first = section.spans[0].row;
        ui.separator();
        if !pinned {
            first.show_trace_header(ui);
        }
        if let Some(frame) = &first.frame {
            first.show_frame_statistics(ui, frame);
        }
        let width = ui.available_width().max(620.);
        let step = 25.;
        let selection = section
            .spans
            .iter()
            .zip(visible)
            .find(|(s, v)| **v && self.selected.as_ref() == Some(&s.key()));
        let open = selection.is_some();
        let detail_height = selection.map_or(0., |(s, _)| 64. + 19. * s.nodes().len() as f32);
        let (rect, response) = ui.allocate_exact_size(
            vec2(
                width,
                74. + count as f32 * step + if open { detail_height } else { 0. },
            ),
            Sense::click_and_drag(),
        );
        let p = ui.painter_at(rect);
        let left = rect.left() + (width * 0.34).clamp(185., 345.);
        let right = rect.right() - 168.;
        let w = right - left;
        let top = rect.top();
        let ruler = top + 45.;
        let pointer = response.hover_pos();
        let text = ui.visuals().text_color();
        let emphasis = ui.visuals().strong_text_color();
        let grid = Stroke::new(1., text.linear_multiply(0.16));
        let font = FontId::proportional(13.);
        let mono = FontId::monospace(12.);
        let view = self.timeline.view();
        let fraction = |t: u64| t.saturating_sub(origin) as f64 / ns as f64;
        let at = |x: f32| view.at(((x - left) / w) as f64, ns);
        let on_host = |pt: egui::Pos2| {
            if !(left..=right).contains(&pt.x) || pt.y < ruler {
                return false;
            }
            let mut y = ruler + 29.;
            if pt.y < y {
                return true;
            }
            for (span, show) in section.spans.iter().zip(visible) {
                if !show {
                    continue;
                }
                y += step;
                if pt.y < y {
                    return span.gpu.is_none();
                }
                if selection.is_some_and(|(selected, _)| std::ptr::eq(selected, span)) {
                    y += detail_height;
                    if pt.y < y {
                        return false;
                    }
                }
            }
            false
        };
        let (pos, pressed, down, shift) = ui.input(|i| {
            (
                i.pointer.interact_pos(),
                i.pointer.primary_pressed(),
                i.pointer.primary_down(),
                i.modifiers.shift,
            )
        });
        if pressed
            && response.is_pointer_button_down_on()
            && let Some(pt) = pos.filter(|pt| on_host(*pt) && (shift || pt.y < ruler + 29.))
        {
            self.later_stages = false;
            self.timeline.start(at(pt.x));
        }
        let measuring = self.timeline.selecting();
        if measuring {
            if let Some(pt) = pos {
                self.timeline.cursor = Some(at(pt.x));
            }
            if !down {
                self.timeline.finish();
            }
        }
        if !measuring
            && let Some(pt) = pointer
            && (left..=right).contains(&pt.x)
        {
            let zoom = ui.input(|i| i.zoom_delta());
            if zoom != 1. {
                self.scale(zoom.into(), ((pt.x - left) / w).into(), false);
            }
        }
        if !measuring
            && let Some(pt) = pointer
            && pt.y < ruler
            && (response.clicked() || response.dragged())
        {
            let center = (pt.x - rect.left()) / width;
            self.pan(center as f64 - 0.5 / view.zoom);
        } else if !measuring && response.dragged() {
            self.pan(view.offset - (response.drag_delta().x / w) as f64 / view.zoom);
        }
        let view = self.timeline.view();
        let zoom = view.zoom as f32;
        let offset = view.offset as f32;
        let x = |t: u64| left + (view.position(t.saturating_sub(origin), ns) as f32 * w);
        let overview = Rect::from_min_size(rect.min, vec2(width, 40.));
        p.rect_filled(overview, 4., ui.visuals().extreme_bg_color);
        p.rect_stroke(overview, 4., grid, egui::StrokeKind::Inside);
        let mut level = Vec::new();
        let mut lanes = Vec::new();
        let mut lane_ends = Vec::new();
        for s in &section.spans {
            let depth = s.parent.map_or(0, |i| level[i] + 1);
            level.push(depth);
            let (a, b) = s.interval();
            if s.gpu.is_some() || a == 0 {
                continue;
            }
            let lane = lane_ends
                .iter()
                .enumerate()
                .find(|(i, end)| *i >= depth && **end <= a)
                .map_or(lane_ends.len(), |(i, _)| i);
            if lane == lane_ends.len() {
                lane_ends.push(b);
            } else {
                lane_ends[lane] = b;
            }
            lanes.push((lane, a, b, s.color()));
        }
        let spacing = 32. / lane_ends.len().max(1) as f32;
        for (lane, a, b, color) in lanes {
            let y = top + 4. + lane as f32 * spacing;
            let start = rect.left() + fraction(a) as f32 * width;
            let end = rect.left() + fraction(b) as f32 * width;
            p.rect_filled(
                Rect::from_min_max(
                    pos2(start, y),
                    pos2(end.max(start + 1.), y + (spacing - 1.).clamp(1., 9.)),
                ),
                2.,
                color.linear_multiply(0.85),
            );
        }
        if zoom > 1. {
            let a = rect.left() + width * offset;
            let b = a + width / zoom;
            for (l, r) in [(rect.left(), a), (b, rect.right())] {
                p.rect_filled(
                    Rect::from_min_max(pos2(l, top), pos2(r, overview.bottom())),
                    0.,
                    Color32::from_black_alpha(130),
                );
            }
        }
        for edge in [offset, offset + 1. / zoom] {
            let a = (rect.left() + width * edge).clamp(rect.left() + 1., rect.right() - 1.);
            p.vline(a, (top + 13.)..=(top + 27.), Stroke::new(3., text));
        }
        let table = Rect::from_min_max(pos2(rect.left(), ruler), rect.max);
        p.rect_stroke(table, 6., grid, egui::StrokeKind::Inside);
        p.hline(table.x_range(), ruler + 28., grid);
        p.text(
            pos2(rect.left() + 9., ruler + 14.),
            Align2::LEFT_CENTER,
            "Span",
            font.clone(),
            text,
        );
        p.text(
            pos2(right + 78., ruler + 14.),
            Align2::RIGHT_CENTER,
            "Total (µs)",
            font.clone(),
            text,
        );
        p.text(
            pos2(rect.right() - 10., ruler + 14.),
            Align2::RIGHT_CENTER,
            if self.comparison.is_some() {
                "Δ (µs)"
            } else if pinned {
                "Start (µs)"
            } else {
                "p99 (µs)"
            },
            font.clone(),
            text,
        );
        let cursor = if measuring {
            self.timeline.cursor
        } else {
            pointer
                .filter(|pt| on_host(*pt) && !response.dragged())
                .map(|pt| at(pt.x))
        };
        let host_x = |time| left + (view.position(time, ns) as f32 * w).clamp(0., w);
        let guide = Stroke::new(1., emphasis);
        let cursor_rect = cursor.map(|t| {
            let label = format!("{} µs", timeline_time(t));
            let galley = p.layout_no_wrap(label, mono.clone(), emphasis);
            let half = (galley.size().x / 2.).min(w / 2.);
            let center = host_x(t).clamp(left + half, right - half);
            let tag = Rect::from_center_size(pos2(center, ruler + 14.), galley.size());
            p.rect_filled(tag.expand(4.), 3., ui.visuals().extreme_bg_color);
            p.galley(tag.min, galley, emphasis);
            tag.expand(7.)
        });
        let ticks = (w / 130.).floor().clamp(1., 6.) as usize;
        for i in 0..=ticks {
            let f = i as f32 / ticks as f32;
            let a = left + f * w;
            let value = view.at(f.into(), ns) as f64 / 1000.;
            let align = if i == 0 {
                Align2::LEFT_CENTER
            } else if i == ticks {
                Align2::RIGHT_CENTER
            } else {
                Align2::CENTER_CENTER
            };
            let label = if value == 0. {
                "0 µs".to_owned()
            } else if ns as f32 / zoom < 500. {
                format!("{value:.3} µs")
            } else {
                format!("{value:.2} µs")
            };
            let galley = p.layout_no_wrap(label, mono.clone(), text);
            let tick = align.anchor_size(pos2(a, ruler + 14.), galley.size());
            if cursor_rect.is_none_or(|tag| !tag.intersects(tick)) {
                p.galley(tick.min, galley, text);
            }
            p.vline(a, (ruler + 28.)..=rect.bottom(), grid);
        }
        // Event timestamps have no host epoch. Use a shared, independent
        // duration ruler and never include device spans in the host overview.
        let gpu_max = section.gpu_scale();
        let mut y = ruler + 29.;
        let mut detail_drawn = false;
        let mut tooltip = None;
        let mut row_num = 0;
        for (i, s) in section.spans.iter().enumerate() {
            if !visible[i] {
                continue;
            }
            let row_rect = Rect::from_min_size(pos2(rect.left(), y), vec2(width, step));
            let cy = row_rect.center().y;
            let key = s.key();
            let selected = open && !detail_drawn && self.selected.as_ref() == Some(&key);
            let hover = pointer.filter(|pt| row_rect.contains(*pt));
            let (a, b) = s.interval();
            let (d, _) = s.distribution();
            let label_x = rect.left() + 15. + level[i] as f32 * 19.;
            let parent = section.is_branch(i);
            if selected || hover.is_some() || row_num % 2 == 0 {
                let fill = if selected {
                    CYCLE.linear_multiply(0.18)
                } else {
                    text.linear_multiply(if hover.is_some() { 0.1 } else { 0.042 })
                };
                p.rect_filled(row_rect, 0., fill);
            }
            if parent && visible.get(i + 1) == Some(&true) && section.spans[i + 1].parent == Some(i)
            {
                p.vline(label_x + 5., (cy + 10.)..=y + step, grid);
            }
            let mut parent_index = s.parent;
            while let Some(n) = parent_index {
                let branch_x = rect.left() + 20. + level[n] as f32 * 19.;
                if section
                    .spans
                    .iter()
                    .enumerate()
                    .skip(i + 1)
                    .any(|(k, c)| visible[k] && c.parent == Some(n))
                {
                    p.vline(branch_x, y..=y + step, grid);
                }
                parent_index = section.spans[n].parent;
            }
            if level[i] > 0 {
                p.vline(label_x - 14., y..=cy, grid);
                p.hline((label_x - 14.)..=label_x - 5., cy, grid);
            }
            if parent {
                let tri = if self.folded.contains(&key) && self.search.trim().is_empty() {
                    [(-3., -5.), (4., 0.), (-3., 5.)]
                } else {
                    [(-5., -3.), (5., -3.), (0., 4.)]
                };
                p.add(egui::Shape::convex_polygon(
                    tri.iter()
                        .map(|(dx, dy)| pos2(label_x + dx, cy + dy))
                        .collect(),
                    text,
                    Stroke::NONE,
                ));
            }
            let clipped = p.with_clip_rect(
                p.clip_rect()
                    .intersect(Rect::from_min_max(row_rect.min, pos2(left - 3., y + step))),
            );
            clipped.text(
                pos2(label_x + 10., cy),
                Align2::LEFT_CENTER,
                s.name(),
                font.clone(),
                if selected {
                    ui.visuals().hyperlink_color
                } else if parent {
                    emphasis
                } else {
                    text
                },
            );
            if s.gpu.is_some() {
                let l = left + 56.;
                let r = right - 87.;
                p.rect_filled(
                    Rect::from_min_max(pos2(left, y), pos2(right, y + step)),
                    0.,
                    ui.visuals().panel_fill,
                );
                if s.algorithm.is_none() && s.phase.is_none() {
                    p.text(
                        pos2(l - 8., cy),
                        Align2::RIGHT_CENTER,
                        "0 µs",
                        mono.clone(),
                        text,
                    );
                    p.text(
                        pos2(r + 8., cy),
                        Align2::LEFT_CENTER,
                        format!("{} µs", us(gpu_max)),
                        mono.clone(),
                        text,
                    );
                }
                let lane = Rect::from_min_max(pos2(l, cy - 5.), pos2(r, cy + 5.));
                p.rect_filled(lane, 3., GPU.linear_multiply(0.14));
                let start = (l + (r - l) * a as f32 / gpu_max as f32).min(r - 1.);
                let end = l + (r - l) * b as f32 / gpu_max as f32;
                p.rect_filled(
                    Rect::from_min_max(
                        pos2(start, lane.top()),
                        pos2(end.max(start + 1.), lane.bottom()),
                    ),
                    3.,
                    s.color(),
                );
            } else if a != 0 && x(b) > left && x(a) < right {
                let l = x(a).max(left);
                let r = x(b).max(l + 1.).min(right);
                p.rect_filled(
                    Rect::from_min_max(pos2(l, cy - 6.), pos2(r, cy + 6.)),
                    3.,
                    s.color(),
                );
            }
            if s.gpu.is_none() {
                if let Some((a, b)) = self.timeline.range() {
                    let (start, end) = (host_x(a), host_x(b));
                    p.rect_filled(
                        Rect::from_min_max(pos2(start, y), pos2(end, y + step)),
                        0.,
                        CYCLE.linear_multiply(0.23),
                    );
                    for edge in [start, end] {
                        p.vline(edge, y..=y + step, Stroke::new(1., CYCLE));
                    }
                }
                if let Some(t) = cursor {
                    p.vline(host_x(t), y..=y + step, guide);
                    if hover.is_some() {
                        p.hline(
                            left..=right,
                            cy,
                            Stroke::new(1., emphasis.linear_multiply(0.55)),
                        );
                    }
                }
            }
            let total = s.total();
            p.text(
                pos2(right + 78., cy),
                Align2::RIGHT_CENTER,
                &total,
                mono.clone(),
                text,
            );
            p.text(
                pos2(rect.right() - 10., cy),
                Align2::RIGHT_CENTER,
                if let Some(reference) = &self.comparison {
                    reference.delta(s)
                } else if pinned {
                    us(s.start_offset(origin))
                } else {
                    d.display(d.p99)
                },
                mono.clone(),
                text,
            );
            let metrics = if pinned || s.phase.is_some() {
                format!("Start {} µs   Total {total} µs", us(s.start_offset(origin)))
            } else {
                format!(
                    "p50 {}   p99 {}   p99.9 {}   max {} µs   ·   n {}",
                    d.display(d.p50),
                    d.display(d.p99),
                    if d.n >= 1000 {
                        us(d.p999)
                    } else {
                        "—".into()
                    },
                    d.display(d.max),
                    d.n
                )
            };
            let extra = if s.wake {
                format!(
                    "{} · time from PipeWire signalling the node until its data thread begins processing",
                    s.row.name
                )
            } else if pinned
                && matches!(s.row.role, Role::Follower | Role::FramePhase)
                && s.row.node_id != first.node_id
            {
                format!(
                    "{} · invocation #{}\n{}",
                    s.row.source_name(),
                    s.row.cycle,
                    s.row.measurement()
                )
            } else if matches!(s.row.role, Role::Frame | Role::FramePhase) {
                format!(
                    "{} · frame #{}\n{}",
                    s.row.source_name(),
                    s.row.cycle,
                    s.row.measurement()
                )
            } else if s.row.role == Role::Stage {
                format!(
                    "{} · {} · invocation #{}",
                    s.row.source_name(),
                    s.row.name,
                    s.row.cycle
                )
            } else {
                format!("{} · {} xruns", s.row.name, s.row.xruns)
            };
            if !measuring && let Some(pt) = hover {
                if !selected {
                    let clock = if s.gpu.is_some() {
                        format!(
                            "CUDA events · {a} – {b} ns from replay start · independent device scale"
                        )
                    } else {
                        format!("Host monotonic ns   {a} – {b}")
                    };
                    let mut info = format!("{}   ·   {metrics}\n{extra}\n{clock}", s.name());
                    for node in s.nodes().iter() {
                        info.push('\n');
                        info.push_str(&node.description());
                    }
                    tooltip = Some(info);
                }
                if response.double_clicked() && s.gpu.is_none() && b > a {
                    self.focus(fraction(a), (b - a) as f64 / ns as f64);
                } else if response.clicked() {
                    if parent && pt.x < label_x + 10. && self.search.trim().is_empty() {
                        if !self.folded.remove(&key) {
                            self.folded.insert(key);
                        }
                    } else {
                        self.selected = (!selected).then_some(key);
                    }
                }
            }
            y += step;
            if selected {
                let detail = Rect::from_min_size(pos2(rect.left(), y), vec2(width, detail_height));
                p.rect_filled(detail, 0., ui.visuals().panel_fill);
                p.hline(detail.x_range(), detail.bottom(), grid);
                let l = rect.left() + 15.;
                let state = if s.row.status.is_empty() {
                    "Complete"
                } else {
                    &s.row.status
                };
                let meta = if s.algorithm.is_some() || (s.gpu.is_some() && s.phase.is_some()) {
                    format!(
                        "{}    ·    GPU start +{} µs    End +{} µs    Total {total} µs",
                        s.name(),
                        us(a),
                        us(b)
                    )
                } else if s.gpu.is_some() {
                    format!(
                        "CUDA graph replay    ·    {total} µs    ·    Device time relative to the start event"
                    )
                } else {
                    format!(
                        "{}    ·    Start {} µs    End {} µs    Total {} µs    {}",
                        s.name(),
                        us(a.saturating_sub(origin)),
                        us(b.saturating_sub(origin)),
                        total,
                        state
                    )
                };
                let inner = p.with_clip_rect(p.clip_rect().intersect(detail));
                let mut heading = detail;
                heading.max.x -= 150.;
                inner
                    .with_clip_rect(inner.clip_rect().intersect(heading))
                    .text(
                        pos2(l, y + 16.),
                        Align2::LEFT_CENTER,
                        meta,
                        font.clone(),
                        text,
                    );
                inner.text(
                    pos2(l, y + 42.),
                    Align2::LEFT_CENTER,
                    format!("{metrics}    ·    {extra}"),
                    font.clone(),
                    text,
                );
                for (index, node) in s.nodes().iter().enumerate() {
                    let cy = y + 65. + index as f32 * 19.;
                    inner.text(
                        pos2(l, cy),
                        Align2::LEFT_CENTER,
                        format!(
                            "Node {}    {}",
                            s.algorithm.map_or(0, |a| a.first) + index + 1,
                            node.description()
                        ),
                        mono.clone(),
                        emphasis,
                    );
                }
                let bar = Rect::from_min_size(pos2(rect.right() - 143., y + 4.), vec2(135., 24.));
                ui.scope_builder(
                    egui::UiBuilder::new()
                        .max_rect(bar)
                        .layout(egui::Layout::right_to_left(egui::Align::Center)),
                    |ui| {
                        if ui
                            .small_button("×")
                            .on_hover_text("Close details")
                            .clicked()
                        {
                            self.selected = None;
                        }
                        if s.gpu.is_none() && b > a && ui.small_button("Zoom to span").clicked() {
                            self.focus(fraction(a), (b - a) as f64 / ns as f64);
                        }
                    },
                );
                y += detail_height;
                detail_drawn = true;
            }
            row_num += 1;
        }
        if let Some(tip) = tooltip {
            response.on_hover_text(tip);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(role: Role, node_id: u32, start: u64, end: u64) -> Timing {
        Timing {
            role,
            display_name: None,
            frame: None,
            nodes: Default::default(),
            gpu: None,
            node_id: Some(node_id),
            name: format!("{role:?} {node_id}"),
            group: if role == Role::Stage {
                "Julia"
            } else {
                "Driver"
            }
            .into(),
            cycle: if role == Role::Stage { 11 } else { 22 },
            signal: if role == Role::Follower { 110 } else { start },
            start,
            end,
            period: 500,
            xruns: 0,
            status: String::new(),
            elapsed_bins: vec![],
            elapsed: Default::default(),
            wait: Default::default(),
        }
    }

    #[test]
    fn latency_filter_keeps_pre_subscription_history() {
        use crate::profiling::{Distribution, FrameSummary};
        let mut latency = sample(Role::Frame, 1, 10, 650);
        latency.frame = Some(FrameSummary {
            cumulative: true,
            generation: 3,
            received: 90001,
            ..Default::default()
        });
        latency.elapsed = Distribution {
            n: 90001,
            p50: 640,
            p99: 640,
            p999: 640,
            max: 640,
            overflow: 0,
        };
        latency.elapsed_bins = vec![0; 75];
        latency.elapsed_bins[74] = 90001;
        let mut profile = Profile::default();
        profile
            .rows
            .extend([latency, sample(Role::Driver, 2, 10, 100)]);
        let mut selected = Profile::decode(&serde_json::to_vec(&profile).unwrap())
            .unwrap()
            .latency_only();
        assert_eq!(selected.rows.len(), 1);
        assert_eq!(selected.rows[0].elapsed.n, 90001);
        let mut harness = egui_kittest::Harness::builder()
            .with_size(egui::vec2(960., 660.))
            .build_ui(|ui| {
                Waterfall::default().show(ui, &selected);
                selected.show_histogram(ui, Default::default(), true);
            });
        harness.run_steps(3);
        drop(harness);
        selected.rows[0].elapsed_bins[0] = u64::MAX;
        assert!(Profile::decode(&serde_json::to_vec(&selected).unwrap()).is_err());
    }

    #[test]
    fn acquisition_has_its_own_expandable_section_and_period() {
        let mut frame = sample(Role::Frame, 1, 10, 650);
        frame.frame = Some(crate::profiling::FrameSummary {
            cumulative: false,
            generation: 2,
            received: 1000,
            late: 1,
            missing: 0,
            peaks: vec![100, 640],
            windows: None,
            intervals: Vec::new(),
            last_late: None,
        });
        let mut profile = Profile::default();
        profile.rows.extend([
            sample(Role::Driver, 1, 100, 400),
            frame,
            sample(Role::FramePhase, 1, 10, 120),
            sample(Role::FramePhase, 1, 120, 650),
        ]);
        let mut decoded = Profile::decode(&serde_json::to_vec(&profile).unwrap()).unwrap();
        let tree = sections(&decoded);
        assert_eq!(tree.len(), 2);
        assert_eq!(tree[0].spans.len(), 3);
        assert_eq!(tree[0].spans[2].parent, Some(0));
        let header = tree[0].spans[0].row.trace_header();
        assert_eq!(
            header.iter().map(|f| f.label).collect::<Vec<_>>(),
            ["WFS", "Frame", "Elapsed · µs", "Period · µs"]
        );
        assert_eq!(header[1].value, "22");
        assert!(decoded.lines().join(" ").contains("1 over period"));
        let mut h = egui_kittest::Harness::builder()
            .with_size(vec2(1010., 680.))
            .build_ui_state(
                |ui, view: &mut Waterfall| view.show(ui, &decoded),
                Waterfall::default(),
            );
        h.run_steps(3);
        drop(h);
        decoded.rows[1].frame.as_mut().unwrap().peaks.resize(65, 0);
        assert!(Profile::decode(&serde_json::to_vec(&decoded).unwrap()).is_err());
    }

    #[test]
    fn stages_require_matching_owner_and_containment() {
        let mut profile = Profile::default();
        profile.rows.extend([
            sample(Role::Driver, 1, 100, 230),
            sample(Role::Follower, 2, 125, 210),
            sample(Role::Stage, 2, 130, 190),
            sample(Role::Stage, 3, 130, 190),
            sample(Role::Stage, 2, 110, 125),
        ]);
        let result = sections(&profile);
        assert_eq!(result.len(), 2);
        let s = &result[0];
        assert_eq!(s.bounds(), (100, 130));
        assert_eq!(s.spans.len(), 4);
        assert_eq!(s.spans[2].interval(), (110, 125));
        assert_eq!(s.spans[3].parent, Some(1));
        assert_eq!(result[1].spans.len(), 2);
        let folded = BTreeSet::from([s.spans[1].key()]);
        assert_eq!(s.visible("", &folded), [true, true, false, false]);
        assert_eq!(s.visible("stage", &folded), [true, true, false, true]);
        assert_eq!(s.visible("missing", &folded), [false; 4]);
    }

    #[test]
    fn search_temporarily_opens_branches_and_span_details_can_zoom() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        let mut profile = Profile::default();
        let mut node = sample(Role::Follower, 2, 125, 210);
        node.name = "2 · raw-controller".into();
        node.display_name = Some("Rust filter chain".into());
        let mut stage = sample(Role::Stage, 2, 130, 150);
        stage.name = "add-inputs".into();
        assert_eq!(stage.label(), "Add inputs");
        profile
            .rows
            .extend([sample(Role::Driver, 1, 100, 230), node, stage]);
        let tree = sections(&profile);
        let key = tree[0].spans[3].key();
        assert_eq!(tree[0].spans[1].name(), "Rust filter chain");
        let mut h = Harness::builder()
            .with_size(vec2(1010., 590.))
            .build_ui_state(
                |ui, view: &mut Waterfall| view.show(ui, &profile),
                Waterfall::default(),
            );
        h.get_by_label("Collapse all").click();
        h.run_steps(3);
        assert_eq!(h.state().folded.len(), 2);
        h.state_mut().search = "ADD-inputs".into();
        h.run_steps(3);
        assert_eq!(
            tree[0].visible("add-inputs", &h.state().folded),
            [true, true, false, true]
        );
        h.get_by_label("Clear search").click();
        h.run_steps(3);
        assert!(h.state().search.is_empty());
        assert_eq!(h.state().folded.len(), 2);
        h.get_by_label("Expand all").click();
        h.run_steps(3);
        assert!(h.state().folded.is_empty());
        // Click the actual painted row regardless of title and clock layout.
        let point = h
            .output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "Add inputs" => {
                    Some(t.pos + t.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .expect("stage label");
        h.hover_at(point);
        h.run_steps(3);
        h.drag_at(point);
        h.run_steps(2);
        h.event(egui::Event::PointerButton {
            pos: point,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        });
        h.run_steps(3);
        assert_eq!(h.state().selected, Some(key));
        for button in ["Zoom to span", "‹", "›", "+", "−"] {
            h.get_by_label(button).click();
            h.run_steps(3);
            assert!(h.state().timeline.view().zoom > 1.);
        }
        h.get_by_label("Fit").click();
        h.run_steps(3);
        assert_eq!(h.state().timeline.view().zoom, 1.);
        h.get_by_label("×").click();
        h.run_steps(3);
        assert!(h.state().selected.is_none());
    }

    #[test]
    fn controller_panel_only_pairs_measured_replays_with_host_calls() {
        use egui_kittest::{Harness, kittest::Queryable};
        let mut stage = sample(Role::Stage, 2, 130, 190);
        stage.group = "FGN · revolt-classic-controller · 20".into();
        stage.name = "host-only".into();
        let mut p = Profile {
            rows: vec![stage.clone()],
            ..Default::default()
        };
        let header = sections(&p)[0].spans[0].row.trace_header();
        assert_eq!(
            header[0].value,
            "revolt-classic-controller · filtergraph-rs"
        );
        assert_eq!(header[1].label, "Call");
        assert_eq!(header[1].value, "11");
        let mut h = Harness::builder()
            .with_size(egui::vec2(750., 400.))
            .build_ui(|ui| Waterfall::default().show_replays(ui, &p));
        h.run_steps(2);
        h.get_by_label("No CUDA events for this call");
        assert!(h.query_by_label("Host only").is_none());
        drop(h);
        stage.nodes = vec![super::super::AlgorithmNode {
            name: "centroids".into(),
            algorithm: "slopes".into(),
        }]
        .into();
        stage.gpu = Some(super::super::Replay {
            ns: 45,
            phases: Some(super::super::ReplayPhases {
                launch: [1, 4],
                synchronize: [4, 48],
                setup: [0, 3],
                readback: [29, 45],
            }),
            algorithms: vec![super::super::AlgorithmSpan {
                first: 0,
                limit: 1,
                start: 4,
                end: 29,
                ..Default::default()
            }],
            ..Default::default()
        });
        p.rows.push(stage);
        let mut h = Harness::builder()
            .with_size(egui::vec2(750., 400.))
            .build_ui(|ui| Waterfall::default().show_replays(ui, &p));
        h.run_steps(3);
        h.get_by_label("Collapse all");
        let sections = p.replay_sections();
        let spans = &sections[0].spans;
        assert_eq!(spans.len(), 7);
        assert_eq!(spans[1].interval(), (131, 134));
        assert_eq!(spans[3].interval(), (0, 45));
        assert_eq!(spans[5].name(), "centroids");
        assert_eq!(spans[5].interval(), (4, 29));
        assert_eq!(spans[6].name(), "Readback");
        assert_eq!(spans[6].parent, Some(3));
        assert!(h.query_by_label("Host only").is_none());
    }

    #[test]
    fn execution_plan_uses_recorded_ranges_even_for_later_fusions() {
        let mut stage = sample(Role::Stage, 1, 10, 90);
        stage.nodes = ["Camera", "Flat", "Offset"]
            .map(|name| super::super::AlgorithmNode {
                name: name.into(),
                algorithm: String::new(),
            })
            .into();
        let mut gpu = super::super::Replay::default();
        assert!(gpu.execution_plan(3).is_none());
        for (first, limit) in [(0, 1), (1, 3)] {
            gpu.algorithms.push(super::super::AlgorithmSpan {
                first,
                limit,
                ..Default::default()
            });
        }
        assert_eq!(gpu.execution_plan(4).as_deref(), Some("Partial GPU plan"));
        stage.gpu = Some(gpu);
        let mut section = Section { spans: vec![] };
        section.push(&stage, None);
        assert_eq!(section.spans[1].name(), "GPU plan · 2 steps · 1 fused");
        assert_eq!(section.spans[3].name(), "Fused · Flat + Offset");
        assert_eq!(section.spans[3].nodes().len(), 2);
    }

    #[test]
    fn gpu_replay_is_a_foldable_child_with_an_independent_origin() {
        let mut stage = sample(Role::Stage, 2, 130, 190);
        stage.nodes = std::sync::Arc::from([
            super::super::AlgorithmNode {
                name: "slope_est".into(),
                algorithm: "pyramid-f32".into(),
            },
            super::super::AlgorithmNode {
                name: "control".into(),
                algorithm: "integrator".into(),
            },
        ]);
        stage.gpu = Some(super::super::Replay {
            ns: 45,
            algorithms: vec![
                super::super::AlgorithmSpan {
                    first: 0,
                    limit: 1,
                    start: 4,
                    end: 29,
                    ..Default::default()
                },
                super::super::AlgorithmSpan {
                    first: 1,
                    limit: 2,
                    start: 23,
                    end: 44,
                    ..Default::default()
                },
            ],
            ..Default::default()
        });
        let mut profile = Profile::default();
        profile.rows.extend([
            sample(Role::Driver, 1, 100, 230),
            sample(Role::Follower, 2, 125, 210),
            stage,
        ]);
        let tree = sections(&profile);
        let s = &tree[0];
        let child = &s.spans[4];
        assert_eq!(child.parent, Some(3));
        assert_eq!(child.interval(), (0, 45));
        assert_eq!(s.bounds(), (100, 130));
        let folded = BTreeSet::from([s.spans[3].key()]);
        assert!(!s.visible("", &folded)[4]);
        assert_eq!(
            s.visible("gpu", &folded),
            [true, true, false, true, true, true, true]
        );
        assert_eq!(s.spans[5].parent, Some(4));
        assert_eq!(s.spans[6].interval(), (23, 44));
        let replay_folded = BTreeSet::from([child.key()]);
        assert_eq!(
            s.visible("", &replay_folded),
            [true, true, true, true, true, false, false]
        );
        assert_eq!(s.spans[3].name(), "slope_est · control");
        assert_eq!(
            s.visible("slope_est", &folded),
            [true, true, false, true, true, true, false]
        );
        assert_eq!(
            s.visible("integrator", &folded),
            [true, true, false, true, true, false, true]
        );
        assert_eq!(child.name(), "GPU plan · 2 steps");
        let decoded = Profile::decode(&serde_json::to_vec(&profile).unwrap()).unwrap();
        let text = decoded.lines().join(" ");
        assert!(text.contains("GPU replay") && text.contains("slope_est  ·  pyramid-f32"));
        assert!(text.contains("control  +0.02 µs"));
        let mut invalid = decoded.clone();
        let span = &mut invalid.rows[2].gpu.as_mut().unwrap().algorithms[0];
        span.end = 46;
        assert!(Profile::decode(&serde_json::to_vec(&invalid).unwrap()).is_err());
        let mut view = Waterfall {
            selected: Some(s.spans[5].key()),
            ..Default::default()
        };
        let mut h = egui_kittest::Harness::builder()
            .with_size(vec2(960., 590.))
            .build_ui(|ui| view.show(ui, &profile));
        h.run_steps(3);
    }

    #[test]
    fn later_stages_follow_the_next_call_even_when_the_first_overlaps() {
        let mut p = Profile::default();
        let mut first = sample(Role::Stage, 1, 100, 900);
        first.gpu = Some(super::super::Replay {
            ns: 200,
            ..Default::default()
        });
        p.rows.push(first);
        assert_eq!(sections(&p)[0].later_stages(), None);
        p.rows.extend([
            sample(Role::Stage, 1, 875, 925),
            sample(Role::Stage, 1, 930, 950),
        ]);
        assert_eq!(sections(&p)[0].later_stages(), Some((875, 75)));
        p.rows[1].start = 910;
        p.rows[1].signal = 910;
        assert_eq!(sections(&p)[0].later_stages(), Some((910, 40)));
        use egui_kittest::{Harness, kittest::Queryable};
        let mut h = Harness::builder()
            .with_size(vec2(960., 500.))
            .build_ui_state(|ui, v: &mut Waterfall| v.show(ui, &p), Waterfall::default());
        h.get_by_label("Later stages").click();
        h.run_steps(3);
        assert_eq!(h.state().timeline.view().at(0., 850), 810);
        h.get_by_label("Full trace").click();
        h.run_steps(3);
        assert!(!h.state().later_stages);
    }

    #[test]
    fn breakdown_clips_host_calls_and_partitions_three_way_overlap() {
        let mut fused = sample(Role::Stage, 2, 100, 110);
        fused.nodes = ["Pixels", "Slopes"]
            .map(|n| super::super::AlgorithmNode {
                name: n.into(),
                algorithm: n.into(),
            })
            .into();
        fused.gpu = Some(super::super::Replay {
            ns: 12,
            ..Default::default()
        });
        let mut rejected = sample(Role::Stage, 7, 100, 130);
        rejected.status = "Deferred".into();
        let p = Profile {
            rows: vec![
                sample(Role::Frame, 1, 100, 130),
                fused,
                sample(Role::Stage, 3, 105, 114),
                sample(Role::Stage, 4, 107, 109),
                sample(Role::Stage, 5, 114, 116),
                sample(Role::Stage, 6, 120, 130),
                rejected,
                sample(Role::Stage, 8, 124, 124),
            ],
            parents: vec![None; 8],
            ..Default::default()
        };
        let section = &sections(&p)[0];
        let mut t = Timeline::default();
        assert!(t.breakdown(section).is_none());
        t.start(24);
        t.cursor = Some(3);
        t.finish();
        let report = t.breakdown(section).unwrap();
        assert_eq!(
            (report.solo, report.overlap, report.unaccounted),
            (12, 5, 4)
        );
        let rows = report.rows().collect::<Vec<_>>();
        assert_eq!(rows.len(), 9);
        assert_eq!(
            rows[0],
            ["Pixels + Slopes", "0.003", "0.010", "0.007", "0.005"]
        );
        assert_eq!(rows[2][4], "0.002");
        assert_eq!(rows[4][3], "0.004");
        assert_eq!(
            rows[6],
            [
                "Overlap · Pixels + Slopes / Stage 3 / Stage 4",
                "0.007",
                "0.009",
                "0.002",
                ""
            ]
        );
        assert_eq!(rows[8], ["Unaccounted", "0.016", "0.020", "0.004", ""]);
        t.start(16);
        t.cursor = Some(20);
        let gap = t.breakdown(section).unwrap();
        assert_eq!(gap.unaccounted, 4);
        assert_eq!(gap.rows().count(), 1);
    }

    #[test]
    fn ruler_drag_measures_and_restores_the_parent_view() {
        use egui_kittest::{Harness, kittest::Queryable};
        let profile = Profile {
            rows: vec![sample(Role::Driver, 1, 100, 100_100)],
            ..Default::default()
        };
        let mut h = Harness::builder()
            .with_size(vec2(960., 500.))
            .build_ui_state(
                |ui, view: &mut Waterfall| view.show(ui, &profile),
                Waterfall::default(),
            );
        h.run_steps(3);
        let tick = h
            .output()
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                egui::Shape::Text(t) if t.galley.text() == "0 µs" => {
                    Some(t.pos + t.galley.rect.center().to_vec2())
                }
                _ => None,
            })
            .unwrap();
        // Hover across the host row without changing scale or starting a measurement.
        h.hover_at(tick + vec2(100., 28.));
        h.run_steps(2);
        assert!(h.output().shapes.iter().any(|s| matches!(&s.shape,egui::Shape::Text(t) if t.galley.text().ends_with(" µs") && t.galley.text().split('.').nth(1).is_some_and(|frac|frac.len()==7))));
        assert!(!h.state().timeline.selecting());
        for dx in [245., 150.] {
            let start = tick + vec2(dx, 0.);
            let end = tick + vec2(48., 0.);
            h.hover_at(start);
            h.run_steps(2);
            h.drag_at(start);
            h.run_steps(2);
            h.event(egui::Event::PointerMoved(end));
            h.run_steps(2);
            h.event(egui::Event::PointerButton {
                pos: end,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: Default::default(),
            });
            h.run_steps(3);
            let (a, b) = h.state().timeline.range().expect("measured interval");
            assert!(a < b && b < 100_000);
            h.state_mut().show_breakdown = true;
            h.run_steps(3);
            let table = h.get_by_label("In range").rect();
            assert!(h.output().shapes.iter().any(|s| matches!(&s.shape,
                egui::Shape::Text(t) if t.galley.text() == "Span"
                    && s.clip_rect.contains(t.pos) && t.pos.y < table.top()
            )));
            h.get_by_label("Unaccounted");
            h.state_mut().show_breakdown = false;
            h.run_steps(3);
            h.get_by_label("Zoom to range").click();
            h.run_steps(4);
            assert_eq!(h.state().timeline.view().at(0., 100_000), a);
        }
        assert_eq!(h.state().timeline.levels().len(), 2);
        h.get_by_label("Full trace").click();
        h.run_steps(3);
        assert_eq!(h.state().timeline.view(), TimeView::default());
    }

    #[test]
    fn scaling_preserves_pointer_and_clamps_view() {
        let mut view = Waterfall::default();
        view.scale(4., 0.5, true);
        assert_eq!(view.timeline.view().offset, 0.375);
        view.scale(100., 1., true);
        assert_eq!(view.timeline.view().zoom, 256.);
        view.fit();
        assert_eq!(
            (view.timeline.view().offset, view.timeline.view().zoom),
            (0., 1.)
        );
    }
}
