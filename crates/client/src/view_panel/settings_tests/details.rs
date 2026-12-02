use super::*;

#[test]
fn configured_details_separate_field_labels_and_binding_identifiers() {
    for id in [
        "wavefront-sensor-image",
        "calibrated-pixels",
        "pyramid-detector-image",
        "pyramid-calibrated-pixels",
        "deformable-mirror",
    ] {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut panel = configured_panel(id);
        panel.set_panel_preview(true);
        let snapshot = ClientSnapshot::default();
        let (output, _) = render(
            &context,
            &mut panel,
            &snapshot,
            PanelContent::Settings,
            "details",
            vec![],
        );
        assert!(label_position(&output, "Live data").is_none());
        let details = label_position(&output, "Details").unwrap();
        render(
            &context,
            &mut panel,
            &snapshot,
            PanelContent::Settings,
            "details",
            click(details),
        );
        let (output, intents) = render(
            &context,
            &mut panel,
            &snapshot,
            PanelContent::Settings,
            "details",
            vec![],
        );
        assert!(intents.is_empty());
        for text in [
            "View ID",
            id,
            "View type",
            panel.kind(),
            "Configured sources",
            "Preview data",
            "Component",
            "Product",
        ] {
            assert!(
                label_position(&output, text).is_some(),
                "missing field {text}"
            );
        }
        if let Some(source) = panel.source_binding() {
            for text in [
                "Pixels",
                "Node name",
                "Media name",
                &source.node_name,
                &source.media_name,
            ] {
                assert!(
                    label_position(&output, text).is_some(),
                    "missing source field {text}"
                );
            }
        }
        for text in ["Agent", "Sample", "Kind", "Configured bindings"] {
            assert!(
                label_position(&output, text).is_none(),
                "retired label {text}"
            );
        }
        for (role, binding) in panel.preview_bindings().into_iter().filter(|(role, _)| {
            !panel.has_dm_panels() || matches!(role, ViewBinding::Layout | ViewBinding::Demanded)
        }) {
            for text in [
                role.label(),
                binding.component.as_str(),
                binding.product.as_str(),
            ] {
                assert!(
                    label_position(&output, text).is_some(),
                    "missing binding {text}"
                );
            }
        }
        if panel.has_dm_panels() {
            assert!(label_position(&output, "Live view").is_some());
            assert!(label_position(&output, "Unimplemented").is_some());
        }
    }
}

#[test]
fn dm_details_show_only_the_selected_products() {
    for (preview, width) in [false, true]
        .into_iter()
        .flat_map(|preview| [260.0, 500.0].map(|width| (preview, width)))
    {
        for (values, control, expected) in [
            (
                DeformableMirrorValues::Demanded,
                false,
                ViewBinding::Demanded,
            ),
            (DeformableMirrorValues::Applied, false, ViewBinding::Applied),
            (
                DeformableMirrorValues::EngineeringOffset,
                false,
                ViewBinding::EngineeringOffset,
            ),
            (
                DeformableMirrorValues::EngineeringOffset,
                true,
                ViewBinding::EngineeringOffset,
            ),
        ] {
            let context = egui::Context::default();
            context.global_style_mut(|style| style.animation_time = 0.0);
            let mut panel = configured_panel("deformable-mirror");
            panel.set_panel_preview(preview);
            let original_bindings = panel
                .preview_bindings()
                .into_iter()
                .map(|(role, binding)| (role, binding.clone()))
                .collect::<Vec<_>>();
            let mut frame = |events| {
                context.run_test_ui(
                    egui::RawInput {
                        screen_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(width, 3000.0),
                        )),
                        events,
                        ..Default::default()
                    },
                    |ui| {
                        if control {
                            panel.show_dm_control_content(ui, PanelContent::Settings);
                        } else {
                            panel.show_dm_values_content(ui, values, PanelContent::Settings);
                        }
                    },
                )
            };
            frame(vec![]);
            let output = frame(vec![]);
            frame(click(label_position(&output, "Details").unwrap()));
            let output = frame(vec![]);
            assert!(
                label_position(&output, "Configured sources").is_some(),
                "missing sources: {values:?}, control={control}, preview={preview}, width={width}"
            );
            assert!(label_position(&output, "Preview data").is_some());
            for label in ["Pixels", "Node name", "Media name", "Preview declarations"] {
                assert!(
                    label_position(&output, label).is_none(),
                    "invented DM source field {label}"
                );
            }
            for (role, binding) in &original_bindings {
                let relevant = *role == ViewBinding::Layout || *role == expected;
                assert_eq!(
                    label_position(&output, role.label()).is_some(),
                    relevant,
                    "unexpected role {role:?} in {values:?}, control={control}, preview={preview}"
                );
                assert_eq!(
                    label_position(&output, &binding.product).is_some(),
                    relevant
                );
            }
            assert_eq!(
                panel.preview_bindings().len(),
                4,
                "display filtering must not remove configured bindings"
            );
        }
    }
}

#[test]
fn plain_pixel_and_status_details() {
    let document = crate::operator_view::parse_and_validate(
        include_str!("../../../../../config/science-camera.example.yaml"),
        crate::operator_view::ConfigLimits {
            max_views: std::num::NonZeroUsize::new(64).unwrap(),
            max_identifier_bytes: std::num::NonZeroUsize::new(96).unwrap(),
            max_title_bytes: std::num::NonZeroUsize::new(160).unwrap(),
        },
    )
    .unwrap();
    for preview in [false, true] {
        for mut panel in ViewPanel::from_document(&document)
            .into_iter()
            .chain([configured_panel("correction-controller-status")])
        {
            let context = egui::Context::default();
            context.global_style_mut(|style| style.animation_time = 0.0);
            panel.set_panel_preview(preview);
            let snapshot = ClientSnapshot::default();
            render(
                &context,
                &mut panel,
                &snapshot,
                PanelContent::Settings,
                "sources",
                vec![],
            );
            let (output, _) = render(
                &context,
                &mut panel,
                &snapshot,
                PanelContent::Settings,
                "sources",
                vec![],
            );
            let position = label_position(&output, "Details").unwrap();
            render(
                &context,
                &mut panel,
                &snapshot,
                PanelContent::Settings,
                "sources",
                click(position),
            );
            let (output, intents) = render(
                &context,
                &mut panel,
                &snapshot,
                PanelContent::Settings,
                "sources",
                vec![],
            );
            assert!(intents.is_empty());
            assert!(label_position(&output, "View ID").is_some());
            assert!(label_position(&output, panel.id()).is_some());
            let source = panel.source_binding();
            for label in ["Configured sources", "Pixels", "Node name", "Media name"] {
                assert_eq!(
                    label_position(&output, label).is_some(),
                    source.is_some(),
                    "{label} in {}",
                    panel.id()
                );
            }
            if let Some(source) = source {
                assert!(label_position(&output, &source.node_name).is_some());
                assert!(label_position(&output, &source.media_name).is_some());
            } else {
                assert!(label_position(&output, "Configured component").is_some());
                assert!(label_position(&output, "Unimplemented").is_some());
            }
            for label in [
                "Preview data",
                "Component",
                "Product",
                "Preview declarations",
            ] {
                assert!(
                    label_position(&output, label).is_none(),
                    "invented source field {label}"
                );
            }
        }
    }
}

#[test]
fn details_fields_use_the_body_font() {
    for id in [
        "wavefront-sensor-image",
        "calibrated-pixels",
        "pyramid-detector-image",
        "pyramid-calibrated-pixels",
        "deformable-mirror",
        "correction-controller-status",
    ] {
        let context = egui::Context::default();
        context.global_style_mut(|style| {
            style.animation_time = 0.0;
            style
                .text_styles
                .insert(egui::TextStyle::Monospace, egui::FontId::monospace(21.0));
        });
        let body_font = egui::TextStyle::Body.resolve(&context.global_style());
        let mut panel = configured_panel(id);
        panel.set_panel_preview(true);
        let snapshot = ClientSnapshot::default();
        render(
            &context,
            &mut panel,
            &snapshot,
            PanelContent::Settings,
            "fonts",
            vec![],
        );
        let (output, _) = render(
            &context,
            &mut panel,
            &snapshot,
            PanelContent::Settings,
            "fonts",
            vec![],
        );
        render(
            &context,
            &mut panel,
            &snapshot,
            PanelContent::Settings,
            "fonts",
            click(label_position(&output, "Details").unwrap()),
        );
        let (output, _) = render(
            &context,
            &mut panel,
            &snapshot,
            PanelContent::Settings,
            "fonts",
            vec![],
        );
        let mut fields = vec![panel.id(), panel.kind(), "View ID", "View type"];
        if let Some(component) = panel.target_component() {
            fields.extend(["Configured component", component]);
        }
        if let Some(source) = panel.source_binding() {
            fields.extend([
                "Configured sources",
                "Pixels",
                "Node name",
                "Media name",
                &source.node_name,
                &source.media_name,
            ]);
        }
        if !panel.preview_bindings().is_empty() {
            fields.extend(["Configured sources", "Preview data", "Component", "Product"]);
        }
        fields.extend(
            panel
                .preview_bindings()
                .into_iter()
                .filter(|(role, _)| {
                    !panel.has_dm_panels()
                        || matches!(role, ViewBinding::Layout | ViewBinding::Demanded)
                })
                .flat_map(|(_, binding)| [binding.component.as_str(), binding.product.as_str()]),
        );
        for field in fields {
            let text = output
                .shapes
                .iter()
                .find_map(|shape| match &shape.shape {
                    egui::Shape::Text(text) if text.galley.text() == field => Some(text),
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing Details field {field}"));
            for section in &text.galley.job.sections {
                assert_eq!(section.format.font_id, body_font, "wrong font for {field}");
            }
        }
    }
}

#[test]
fn source_tree_and_role_labels_toggle_their_contents() {
    for id in ["pyramid-calibrated-pixels", "deformable-mirror"] {
        let context = egui::Context::default();
        context.global_style_mut(|style| style.animation_time = 0.0);
        let mut panel = configured_panel(id);
        panel.set_panel_preview(true);
        let layout = panel
            .preview_bindings()
            .into_iter()
            .find(|(role, _)| *role == ViewBinding::Layout)
            .unwrap()
            .1
            .product
            .clone();
        let snapshot = ClientSnapshot::default();
        let mut frame = |events| {
            render(
                &context,
                &mut panel,
                &snapshot,
                PanelContent::Settings,
                "tree",
                events,
            )
            .0
        };
        frame(vec![]);
        let output = frame(vec![]);
        frame(click(label_position(&output, "Details").unwrap()));
        let output = frame(vec![]);
        assert!(label_position(&output, &layout).is_some());
        frame(click(label_position(&output, "layout").unwrap()));
        let output = frame(vec![]);
        assert!(label_position(&output, &layout).is_none());
        assert!(label_position(&output, "layout").is_some());
        frame(click(label_position(&output, "layout").unwrap()));
        let output = frame(vec![]);
        assert!(label_position(&output, &layout).is_some());
        frame(click(
            label_position(&output, "Configured sources").unwrap(),
        ));
        let output = frame(vec![]);
        for label in [
            "Pixels",
            "Node name",
            "Media name",
            "layout",
            "Component",
            "Product",
            "Preview data",
        ] {
            assert!(
                label_position(&output, label).is_none(),
                "collapsed tree retained {label}"
            );
        }
        assert!(label_position(&output, "View ID").is_some());
    }
}
