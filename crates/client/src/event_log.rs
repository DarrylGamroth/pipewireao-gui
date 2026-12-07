//! Recent operator events observed by this GUI.

use std::collections::VecDeque;
use std::fmt::Write as _;

use egui_table::{AutoSizeMode, CellInfo, Column, HeaderCellInfo, HeaderRow, Table, TableDelegate};

use crate::{
    client::{ClientSnapshot, ConnectionGeneration, ConnectionStatus},
    rtc::{RtcEvent, RtcLastOutcome, RtcModel, RtcSelectedSession, RtcSnapshot, RtcState},
};

const MAX_ENTRIES: usize = 256;
const ROW_HEIGHT: f32 = 28.0;

pub struct EventLogEntry {
    pub timestamp: String,
    pub source: &'static str,
    pub message: String,
    pub error: bool,
}

pub struct EventLog {
    entries: VecDeque<EventLogEntry>,
    total_entries: usize,
    pipewire: (ConnectionStatus, Option<ConnectionGeneration>),
    pipewire_error: Option<String>,
    rtc_connection: Option<(u64, String)>,
    rtc_state: Option<RtcState>,
    rtc_error_request: Option<String>,
    messages: [Option<String>; 3],
}

impl Default for EventLog {
    fn default() -> Self {
        Self {
            entries: VecDeque::new(),
            total_entries: 0,
            pipewire: (ConnectionStatus::Disconnected, None),
            pipewire_error: None,
            rtc_connection: None,
            rtc_state: None,
            rtc_error_request: None,
            messages: Default::default(),
        }
    }
}

impl EventLog {
    pub fn entries(&self) -> impl DoubleEndedIterator<Item = &EventLogEntry> + ExactSizeIterator {
        self.entries.iter()
    }

    /// Number of events recorded, including entries retired from the bounded log.
    pub fn total_entries(&self) -> usize {
        self.total_entries
    }

    pub fn observe_pipewire(&mut self, snapshot: &ClientSnapshot) {
        let status = snapshot.connection_status;
        let connection = (status, snapshot.connection_generation);
        if self.pipewire != connection {
            if status != ConnectionStatus::Disconnected || self.pipewire.0 != status {
                let message = match status {
                    ConnectionStatus::Connecting => "Connecting",
                    ConnectionStatus::Connected => "Connected",
                    ConnectionStatus::Disconnected => "Disconnected",
                };
                self.push("PipeWire", message, false);
            }
            self.pipewire = connection;
        }
        if self.pipewire_error.as_deref() != snapshot.diagnostic.as_deref() {
            self.pipewire_error.clone_from(&snapshot.diagnostic);
            if let Some(message) = snapshot.diagnostic.as_deref() {
                self.push("PipeWire", message, true);
            }
        }
    }

    pub fn apply_rtc(
        &mut self,
        model: &mut RtcModel,
        event: RtcEvent,
        selected: Option<&RtcSelectedSession>,
    ) {
        let lost = match &event {
            RtcEvent::ConnectionLost { generation, detail }
                if model.snapshot_ref().connected
                    && model.snapshot_ref().generation == *generation =>
            {
                Some(detail.clone())
            }
            _ => None,
        };
        model.apply(event);
        self.observe_rtc(model.snapshot_ref(), selected);
        if let Some(detail) = lost {
            self.error("RTC", &detail);
        }
    }

    pub fn observe_rtc(&mut self, snapshot: &RtcSnapshot, selected: Option<&RtcSelectedSession>) {
        if snapshot.connected {
            let name = selected.map_or("Session", |selection| selection.record.label.as_str());
            if self
                .rtc_connection
                .as_ref()
                .map(|(generation, _)| *generation)
                != Some(snapshot.generation)
            {
                self.push("RTC", format!("{name} connected"), false);
                self.rtc_connection = Some((snapshot.generation, name.to_owned()));
                self.rtc_state = None;
            }
            if snapshot.fresh_status
                && let Some(state) = snapshot.state
                && self.rtc_state != Some(state)
            {
                let message = match self.rtc_state {
                    Some(previous) => format!("{name} · {previous:?} → {state:?}"),
                    None => format!("{name} · {state:?}"),
                };
                self.push("RTC", message, state == RtcState::Fault);
                self.rtc_state = Some(state);
            }
        } else if let Some((_, name)) = self.rtc_connection.take() {
            self.push("RTC", format!("{name} disconnected"), false);
            self.rtc_state = None;
        }
        let issue = match &snapshot.last {
            Some(RtcLastOutcome::Rejected {
                request, rejection, ..
            }) => Some((&request.id, rejection.message.as_str())),
            Some(RtcLastOutcome::Unknown { request, detail }) => {
                Some((&request.id, detail.as_str()))
            }
            _ => None,
        };
        if let Some((id, detail)) = issue
            && self.rtc_error_request.as_ref() != Some(id)
        {
            self.rtc_error_request = Some(id.clone());
            self.push("RTC", detail, true);
        }
    }

    pub fn observe_messages(&mut self, notice: Option<&str>, errors: [Option<&str>; 2]) {
        let incoming = [notice, errors[0], errors[1]];
        for (index, message) in incoming.into_iter().enumerate() {
            if self.messages[index].as_deref() == message {
                continue;
            }
            if let Some(message) = message
                && !self
                    .messages
                    .iter()
                    .any(|previous| previous.as_deref() == Some(message))
            {
                if index == 0 {
                    self.push("Workspace", message, false);
                } else {
                    self.push("GUI", message, true);
                }
            }
            self.messages[index] = message.map(str::to_owned);
        }
    }

    pub fn error(&mut self, source: &'static str, message: &str) {
        if !self
            .entries
            .back()
            .is_some_and(|last| last.error && last.message == message)
        {
            self.push(source, message, true);
        }
    }

    fn push(&mut self, source: &'static str, message: impl Into<String>, error: bool) {
        let timestamp = web_time::SystemTime::now()
            .duration_since(web_time::SystemTime::UNIX_EPOCH)
            .ok()
            .and_then(|elapsed| {
                time::OffsetDateTime::from_unix_timestamp_nanos(
                    elapsed.as_millis() as i128 * 1_000_000,
                )
                .ok()
            })
            .and_then(|time| {
                time.format(&time::format_description::well_known::Rfc3339)
                    .ok()
            })
            .unwrap_or_default();
        if self.entries.len() == MAX_ENTRIES {
            self.entries.pop_front();
        }
        self.total_entries = self.total_entries.saturating_add(1);
        self.entries.push_back(EventLogEntry {
            timestamp,
            source,
            message: message.into(),
            error,
        });
    }

    pub fn show(&self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    crate::export::available(ui.ctx()) && !self.entries.is_empty(),
                    egui::Button::new("Export log…"),
                )
                .clicked()
            {
                crate::export::queue_event_log(ui.ctx(), self.text());
            }
            crate::export::show_status(ui);
        });
        if self.entries.is_empty() {
            ui.weak("No events recorded");
            return;
        }
        let width = ui.available_width();
        Table::new()
            .id_salt("event-log")
            .num_rows(self.entries.len() as u64)
            .columns([
                Column::new(width * 0.25).range(208.0..=340.0),
                Column::new(width * 0.15).range(88.0..=180.0),
                Column::new(width * 0.60).range(140.0..=f32::INFINITY),
            ])
            .headers([HeaderRow::new(ROW_HEIGHT)])
            .auto_size_mode(AutoSizeMode::Always)
            .stick_to_bottom(true)
            .show(ui, &mut EventTable(&self.entries));
    }

    /// Serialize the retained entries for text export.
    pub fn text(&self) -> String {
        let mut text = String::new();
        for entry in &self.entries {
            let level = if entry.error { "ERROR" } else { "INFO" };
            let _ = writeln!(
                text,
                "{} {level} [{}] {}",
                entry.timestamp,
                entry.source,
                entry.message.escape_debug(),
            );
        }
        text
    }
}

struct EventTable<'a>(&'a VecDeque<EventLogEntry>);

impl TableDelegate for EventTable<'_> {
    fn header_cell_ui(&mut self, ui: &mut egui::Ui, cell: &HeaderCellInfo) {
        egui::Frame::new().inner_margin(4).show(ui, |ui| {
            ui.strong(["Time (UTC)", "Source", "Message"][cell.group_index]);
        });
    }

    fn default_row_height(&self) -> f32 {
        ROW_HEIGHT
    }

    fn row_ui(&mut self, ui: &mut egui::Ui, row_nr: u64) {
        if !row_nr.is_multiple_of(2) {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, ui.visuals().faint_bg_color);
        }
    }

    fn cell_ui(&mut self, ui: &mut egui::Ui, cell: &CellInfo) {
        let entry = &self.0[cell.row_nr as usize];
        let text = match cell.col_nr {
            0 => egui::RichText::new(&entry.timestamp).weak(),
            1 => egui::RichText::new(entry.source),
            _ if entry.error => {
                egui::RichText::new(&entry.message).color(ui.visuals().error_fg_color)
            }
            _ => egui::RichText::new(&entry.message),
        };
        egui::Frame::new().inner_margin(4).show(ui, |ui| {
            // The label shows its full text on hover when truncated.
            ui.add(egui::Label::new(text).truncate().selectable(true));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rtc::{RtcCommand, RtcOutcome, RtcReply, RtcResult};

    #[test]
    fn retains_rtc_fault_and_disconnect_in_event_order() {
        let mut log = EventLog::default();
        let mut rtc = RtcModel::new();
        let generation = rtc.connect();
        log.observe_rtc(rtc.snapshot_ref(), None);
        for state in [RtcState::Running, RtcState::Running, RtcState::Fault] {
            let request = rtc.request(RtcCommand::Status).unwrap();
            log.apply_rtc(
                &mut rtc,
                RtcEvent::Reply {
                    generation,
                    reply: RtcReply {
                        id: request.id,
                        accepted: None,
                        session_id: Some("fixture-session".into()),
                        state: Some(state),
                        response: Ok((
                            RtcOutcome::Observed,
                            RtcResult::Status {
                                lifecycle_state: state,
                                running: state == RtcState::Running,
                                owned_nodes: 1,
                                owned_links: 0,
                                discarded_buffers: 0,
                            },
                        )),
                    },
                },
                None,
            );
        }
        log.apply_rtc(
            &mut rtc,
            RtcEvent::ConnectionLost {
                generation,
                detail: "Owner unavailable".into(),
            },
            None,
        );
        assert_eq!(
            log.entries
                .iter()
                .map(|entry| entry.message.as_str())
                .collect::<Vec<_>>(),
            [
                "Session connected",
                "Session · Running",
                "Session · Running → Fault",
                "Session disconnected",
                "Owner unavailable",
            ]
        );
        assert!(log.entries[2].error);
        assert!(
            log.entries
                .iter()
                .all(|entry| entry.timestamp.ends_with('Z'))
        );
    }

    #[test]
    fn deduplicates_active_errors_and_keeps_the_latest_entries() {
        let mut log = EventLog::default();
        log.observe_messages(None, [Some("Request failed"), Some("Request failed")]);
        log.observe_messages(None, [Some("Request failed"), Some("Request failed")]);
        assert_eq!(log.entries.len(), 1);
        log.observe_messages(None, [None, None]);
        log.observe_messages(None, [Some("Request failed"), None]);
        assert_eq!(log.entries.len(), 2);
        for index in 0..=MAX_ENTRIES {
            log.error("RTC", &format!("Error {index}"));
        }
        assert_eq!(log.entries.len(), MAX_ENTRIES);
        assert_eq!(log.entries.front().unwrap().message, "Error 1");
        assert_eq!(
            log.entries.back().unwrap().message,
            format!("Error {MAX_ENTRIES}")
        );
    }

    #[test]
    fn exports_utf8_history_with_levels_and_one_line_per_event() {
        let mut log = EventLog::default();
        log.push("PipeWire", "Connected", false);
        log.error("RTC", "Running → Fault\nRetry unavailable");
        let export = log.text();
        let lines: Vec<_> = export.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with("Z INFO [PipeWire] Connected"));
        assert!(lines[1].ends_with(r"Z ERROR [RTC] Running → Fault\nRetry unavailable"));
    }
}
