//! A bounded deliberate export handoff from shared panels to their host.

use crate::fits_export::FitsExportRequest;

const HISTORY_FILENAME: &str = "measurements.csv";
pub(crate) fn queue_history(context: &egui::Context, text: String) {
    queue_text(context, HISTORY_FILENAME, text);
}

pub const SPECTRUM_FILENAME: &str = "spectrum.csv";

pub const EVENT_LOG_FILENAME: &str = "event-log.txt";

#[derive(Clone)]
pub struct PendingExport {
    pub filename: String,
    pub request: FitsExportRequest,
}

impl PendingExport {
    /// Retain cold source descriptions observed at export, without rebinding identities.
    /// These are distinct from the facts embedded in the captured buffer.
    pub fn attach_source_info(&mut self, snapshot: &crate::client::ClientSnapshot) {
        fn attach(properties: &mut serde_json::Value, snapshot: &crate::client::ClientSnapshot) {
            let identity = &properties["node_identity"];
            let number = |name| {
                identity[name]
                    .as_str()
                    .and_then(|text| text.parse::<u64>().ok())
            };
            let (Some(generation), Some(object_id)) =
                (number("connection_generation"), number("object_id"))
            else {
                return;
            };
            let Some(serial) = number("object_serial") else {
                return;
            };
            if snapshot.connection_status != crate::client::ConnectionStatus::Connected
                || snapshot.connection_generation.map(|value| value.0) != Some(generation)
            {
                return;
            }
            let source = crate::client::NodeIdentity::with_object_serial(
                crate::client::ConnectionGeneration(generation),
                object_id,
                Some(serial),
            );
            if let Some(node) = snapshot
                .nodes
                .iter()
                .find(|node| node.identity == Some(source))
            {
                let describe = |entry: &crate::client::ChannelDescription| serde_json::json!({"name":entry.name,"index":entry.index,"title":entry.title,"units":entry.units});
                let channels =
                    snapshot
                        .ndarray_channels(source)
                        .ok()
                        .flatten()
                        .map(|description| {
                            description
                                .channels
                                .iter()
                                .map(describe)
                                .collect::<Vec<_>>()
                        });
                let planes = snapshot
                    .ndarray_planes(source)
                    .ok()
                    .flatten()
                    .map(|description| description.planes.iter().map(describe).collect::<Vec<_>>());
                properties["source_node_at_export"] =
                    serde_json::json!({"name":node.name,"channels":channels,"planes":planes});
            }
        }
        attach(&mut self.request.properties, snapshot);
        if let Some(reference) = self.request.properties.get_mut("observed_reference") {
            attach(reference, snapshot);
        }
    }
}

fn key() -> egui::Id {
    egui::Id::unique("fits-export")
}

pub fn set_available(context: &egui::Context) {
    context.data_mut(|data| data.insert_temp(key().with("available"), true));
}

pub(crate) fn available(context: &egui::Context) -> bool {
    context.data(|data| {
        data.get_temp::<bool>(key().with("available"))
            .unwrap_or(false)
            && !data.get_temp::<bool>(key().with("busy")).unwrap_or(false)
    })
}

pub fn button(ui: &mut egui::Ui, has_sample: bool) -> egui::Response {
    ui.add_enabled(available(ui.ctx()) && has_sample, egui::Button::new("Export FITS…"))
        .on_hover_text("Save the current owned sample and its available metadata; colour mapping and smoothing do not change source values.")
}

pub fn queue(context: &egui::Context, filename: &str, request: Result<FitsExportRequest, String>) {
    match request {
        Ok(mut request) => context.data_mut(|data| {
            // One user click freezes one snapshot; no later live frame can replace it.
            if !data.get_temp::<bool>(key().with("busy")).unwrap_or(false) {
                if let Ok(now) =
                    web_time::SystemTime::now().duration_since(web_time::SystemTime::UNIX_EPOCH)
                {
                    request.properties["exported_at_unix_nanoseconds"] =
                        serde_json::json!(now.as_nanos().to_string());
                }
                let filename: String = filename
                    .chars()
                    .map(|c| {
                        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') {
                            c
                        } else {
                            '_'
                        }
                    })
                    .take(96)
                    .collect();
                data.insert_temp(
                    key(),
                    Some(PendingExport {
                        filename: format!("{filename}.fits"),
                        request,
                    }),
                );
                data.insert_temp(key().with("busy"), true);
                data.remove::<String>(key().with("status"));
            }
        }),
        Err(error) => finish(context, format!("Export failed: {error}")),
    }
}

pub fn take(context: &egui::Context) -> Option<PendingExport> {
    context.data_mut(|data| data.remove_temp::<Option<PendingExport>>(key()).flatten())
}

pub(crate) fn queue_event_log(context: &egui::Context, text: String) {
    queue_text(context, EVENT_LOG_FILENAME, text);
}

pub(crate) fn queue_spectrum(context: &egui::Context, text: String) {
    queue_text(context, SPECTRUM_FILENAME, text);
}

pub(crate) fn queue_text(context: &egui::Context, filename: &'static str, text: String) {
    context.data_mut(|data| {
        if !data.get_temp::<bool>(key().with("busy")).unwrap_or(false) {
            data.insert_temp(key().with(filename), text);
            data.insert_temp(key().with("busy"), true);
            data.remove::<String>(key().with("status"));
        }
    });
}

pub fn take_event_log(context: &egui::Context) -> Option<String> {
    context.data_mut(|data| data.remove_temp(key().with(EVENT_LOG_FILENAME)))
}

pub fn take_text(context: &egui::Context) -> Option<(&'static str, String)> {
    [
        EVENT_LOG_FILENAME,
        SPECTRUM_FILENAME,
        HISTORY_FILENAME,
        crate::profiling::ProfileExport::Frame.filename(),
        crate::profiling::ProfileExport::Intervals.filename(),
    ]
    .into_iter()
    .find_map(|filename| {
        context
            .data_mut(|data| data.remove_temp(key().with(filename)))
            .map(|text| (filename, text))
    })
}

pub fn finish(context: &egui::Context, status: String) {
    context.data_mut(|data| {
        data.insert_temp(key().with("busy"), false);
        data.insert_temp(key().with("status"), status);
    });
    context.request_repaint();
}

pub fn show_status(ui: &mut egui::Ui) {
    if let Some(status) = ui
        .ctx()
        .data(|data| data.get_temp::<String>(key().with("status")))
    {
        ui.label(status);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::client::{
        ClientSnapshot, ConnectionGeneration, ConnectionStatus, NdArrayElementType, NdArrayLayout,
        NodeIdentity, NodeSnapshot, SampleBytes,
    };

    #[test]
    fn pending_log_export_keeps_the_snapshot_from_the_first_click() {
        let context = egui::Context::default();
        set_available(&context);
        assert!(available(&context));
        queue_event_log(&context, "original\n".into());
        assert!(!available(&context));
        queue_event_log(&context, "later\n".into());
        assert_eq!(take_event_log(&context).as_deref(), Some("original\n"));
        finish(&context, "Saved event log".into());
        assert!(available(&context));
    }
    #[test]
    fn source_descriptions_require_exact_current_identity_and_never_rebind() {
        let source =
            NodeIdentity::with_object_serial(ConnectionGeneration(u64::MAX), 42, Some(u64::MAX));
        let mut snapshot = ClientSnapshot {
            connection_status: ConnectionStatus::Connected,
            connection_generation: Some(source.connection_generation),
            nodes: vec![NodeSnapshot {
                identity: Some(source),
                name: "owner-source".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        let original = PendingExport {
            filename: "sample.fits".into(),
            request: FitsExportRequest {
                array: crate::fits_export::FitsArray {
                    shape: vec![1],
                    element_type: NdArrayElementType::U8,
                    layout: NdArrayLayout::RowMajor,
                    bytes: std::sync::Arc::new(SampleBytes::new(vec![7])),
                },
                properties: serde_json::json!({"node_identity":{"connection_generation":u64::MAX.to_string(),"object_id":"42","object_serial":u64::MAX.to_string()}}),
                dm: None,
            },
        };
        let mut export = original.clone();
        export.attach_source_info(&snapshot);
        assert_eq!(
            export.request.properties["source_node_at_export"]["name"],
            "owner-source"
        );
        snapshot.nodes[0].name = "replacement".into();
        assert_eq!(
            export.request.properties["source_node_at_export"]["name"],
            "owner-source"
        );
        for (generation, serial, status) in [
            (
                Some(source.connection_generation),
                Some(7),
                ConnectionStatus::Connected,
            ),
            (
                Some(ConnectionGeneration(7)),
                Some(u64::MAX),
                ConnectionStatus::Connected,
            ),
            (
                Some(source.connection_generation),
                Some(u64::MAX),
                ConnectionStatus::Disconnected,
            ),
        ] {
            let mut export = original.clone();
            snapshot.connection_generation = generation;
            snapshot.connection_status = status;
            snapshot.nodes[0].identity = Some(NodeIdentity::with_object_serial(
                source.connection_generation,
                42,
                serial,
            ));
            export.attach_source_info(&snapshot);
            assert!(
                export
                    .request
                    .properties
                    .get("source_node_at_export")
                    .is_none()
            );
        }
    }
}
