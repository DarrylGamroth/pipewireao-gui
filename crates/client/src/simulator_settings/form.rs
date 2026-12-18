//! Bounded recursive projection of the owner's JSON Schema form vocabulary.
use serde_json::{Map, Value};

const MAX_ITEMS: usize = 512;

pub(super) fn check(schema: &Value, value: &Value) -> Result<(), String> {
    let mut remaining = 4096;
    check_at(schema, value, 0, &mut remaining)
}
fn check_at(
    schema: &Value,
    value: &Value,
    depth: usize,
    remaining: &mut usize,
) -> Result<(), String> {
    if depth > 16 || *remaining == 0 {
        return Err("Startup settings exceed the form budget".into());
    }
    *remaining -= 1;
    if !schema.is_object()
        || ["$ref", "oneOf", "anyOf", "allOf", "if", "not"]
            .iter()
            .any(|key| schema.get(key).is_some())
    {
        return Err("Startup schema uses unsupported form structure".into());
    }
    display_scale(schema)?;
    let compatible = match schema["type"].as_str() {
        Some("object") => {
            let properties = schema["properties"]
                .as_object()
                .ok_or("Object schema omitted properties")?;
            let values = value.as_object().ok_or("Object settings required")?;
            if properties.len() > MAX_ITEMS
                || properties.len() != values.len()
                || !properties.keys().all(|key| values.contains_key(key))
            {
                return Err("Settings and declared object properties differ".into());
            }
            for (key, child) in properties {
                check_at(child, &values[key], depth + 1, remaining)?;
            }
            true
        }
        Some("array") => {
            let values = value.as_array().ok_or("Array settings required")?;
            if values.len() > MAX_ITEMS || !primitive(&schema["items"]) {
                return Err("Only bounded primitive arrays are supported".into());
            }
            // Validate the item annotation even when the array is empty.
            display_scale(&schema["items"])?;
            for value in values {
                check_at(&schema["items"], value, depth + 1, remaining)?;
            }
            true
        }
        Some("number") => value.is_number(),
        Some("integer") => value.is_i64() || value.is_u64(),
        Some("boolean") => value.is_boolean(),
        Some("string") => value.as_str().is_some_and(|text| text.len() <= 4096),
        _ => false,
    };
    if !compatible {
        return Err("Settings do not match a supported schema type".into());
    }
    if let Some(choices) = schema.get("enum") {
        let choices = choices.as_array().ok_or("Enum must be an array")?;
        if choices.is_empty() || choices.len() > MAX_ITEMS || !choices.contains(value) {
            return Err("Invalid settings enum".into());
        }
    }
    Ok(())
}
fn display_scale(schema: &Value) -> Result<f64, String> {
    let Some(scale) = schema.get("x-display-scale") else {
        if schema.get("x-display-title").is_some() {
            return Err("Display title requires a display scale".into());
        }
        return Ok(1.0);
    };
    if schema["type"] != "number" || schema.get("enum").is_some() {
        return Err("Display scale requires a non-enumerated number field".into());
    }
    if let Some(title) = schema.get("x-display-title")
        && !title
            .as_str()
            .is_some_and(|title| !title.is_empty() && title.len() <= 4096)
    {
        return Err("Display title must be a nonempty string of at most 4096 bytes".into());
    }
    scale
        .as_f64()
        .filter(|scale| scale.is_finite() && *scale > 0.0)
        .ok_or_else(|| "Display scale must be a finite positive number".into())
}
fn primitive(schema: &Value) -> bool {
    matches!(
        schema["type"].as_str(),
        Some("number" | "integer" | "boolean" | "string")
    )
}
fn readonly(schema: &Value, inherited: bool) -> bool {
    inherited || schema["readOnly"].as_bool() == Some(true)
}
fn label<'a>(key: &'a str, schema: &'a Value) -> &'a str {
    schema["x-display-title"]
        .as_str()
        .or_else(|| schema["title"].as_str())
        .unwrap_or(key)
}
pub(super) fn matches_field(key: &str, schema: &Value, query: &str) -> bool {
    let matches = |text| crate::settings_search::matches(query, text);
    matches(key)
        || matches(label(key, schema))
        || schema["properties"].as_object().is_some_and(|children| {
            children
                .iter()
                .any(|(key, child)| matches_field(key, child, query))
        })
}
fn help(schema: &Value) -> String {
    let mut text = schema["description"].as_str().unwrap_or("").to_owned();
    if let Some(units) = schema["units"].as_str() {
        text.push_str(&format!("\nUnits: {}", crate::units::compact_units(units)));
    }
    text
}

/// Parallel primitive arrays of equal length share one index table.
fn array_groups<'a>(
    properties: &'a Map<String, Value>,
    values: &Map<String, Value>,
) -> Vec<Vec<&'a str>> {
    let mut lengths = std::collections::BTreeMap::<usize, Vec<&str>>::new();
    for (key, schema) in properties {
        if schema["type"] == "array"
            && primitive(&schema["items"])
            && let Some(array) = values[key].as_array()
        {
            lengths.entry(array.len()).or_default().push(key);
        }
    }
    lengths
        .into_values()
        .filter(|group| group.len() > 1)
        .collect()
}

pub(super) fn show(ui: &mut egui::Ui, schema: &Value, value: &mut Value, inherited: bool) {
    let disabled = readonly(schema, inherited);
    match schema["type"].as_str() {
        Some("object") => {
            let properties = schema["properties"]
                .as_object()
                .expect("checked properties");
            let values = value.as_object_mut().expect("checked object");
            let groups = array_groups(properties, values);
            let query = crate::settings_search::query(ui)
                .unwrap_or_default()
                .to_owned();
            let matches =
                |key: &str, child: &Value| query.is_empty() || matches_field(key, child, &query);
            for (key, child) in properties {
                if !matches(key, child)
                    || primitive(child)
                    || groups.iter().any(|group| group.contains(&key.as_str()))
                {
                    continue;
                }
                ui.push_id(key, |ui| {
                    if matches!(child["type"].as_str(), Some("object" | "array")) {
                        crate::settings_search::Section::new(label(key, child))
                            .matching_child(matches(key, child))
                            .default_open(true)
                            .show(ui, |ui| {
                                show(ui, child, values.get_mut(key).unwrap(), disabled);
                            })
                            .map(|section| section.header_response.on_hover_text(help(child)));
                    }
                });
            }
            if properties.values().any(primitive) {
                let label_width =
                    crate::view_panel::layout::settings_label_width(ui.available_width());
                crate::view_panel::layout::show_settings_grid(ui, "simulator-fields", |ui| {
                    for (key, child) in properties {
                        if primitive(child) && matches(key, child) {
                            crate::view_panel::layout::settings_label(
                                ui,
                                label(key, child),
                                label_width,
                            )
                            .on_hover_text(help(child));
                            ui.push_id(key, |ui| {
                                ui.set_min_width(ui.available_width());
                                scalar(ui, child, values.get_mut(key).unwrap(), disabled);
                            });
                            ui.end_row();
                        }
                    }
                });
            }
            for group in groups {
                if !group.iter().any(|key| matches(key, &properties[*key])) {
                    continue;
                }
                let rows = values[group[0]].as_array().unwrap().len();
                array_table(ui, properties, values, &group, rows, disabled);
            }
        }
        Some("array") => {
            let values = value.as_array_mut().expect("checked array");
            for (index, value) in values.iter_mut().enumerate() {
                ui.push_id(index, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(index.to_string());
                        scalar(ui, &schema["items"], value, disabled);
                    });
                });
            }
        }
        _ => scalar(ui, schema, value, inherited),
    }
}

fn scalar(ui: &mut egui::Ui, schema: &Value, value: &mut Value, inherited: bool) {
    ui.add_enabled_ui(!readonly(schema, inherited), |ui| {
        if let Some(choices) = schema["enum"].as_array() {
            egui::ComboBox::from_id_salt("enum")
                .selected_text(crate::configuration::value_text(value))
                .show_ui(ui, |ui| {
                    for choice in choices {
                        ui.selectable_value(
                            value,
                            choice.clone(),
                            crate::configuration::value_text(choice),
                        );
                    }
                });
        } else {
            match schema["type"].as_str() {
                Some("boolean") => {
                    let mut current = value.as_bool().unwrap();
                    if ui.checkbox(&mut current, "").changed() {
                        *value = current.into();
                    }
                }
                Some("string") => {
                    let mut current = value.as_str().unwrap().to_owned();
                    if ui.text_edit_singleline(&mut current).changed() {
                        *value = current.into();
                    }
                }
                Some("integer") if value.is_i64() => {
                    let mut current = value.as_i64().unwrap();
                    if ui.add(egui::DragValue::new(&mut current)).changed() {
                        *value = current.into();
                    }
                }
                Some("integer") => {
                    let mut current = value.as_u64().unwrap();
                    if ui.add(egui::DragValue::new(&mut current)).changed() {
                        *value = current.into();
                    }
                }
                Some("number") => {
                    let mut current = value.as_f64().unwrap();
                    let scale = display_scale(schema).expect("checked display scale");
                    let speed = if current == 0.0 {
                        0.01
                    } else {
                        current.abs() * 0.01
                    };
                    if ui
                        .add(
                            egui::DragValue::new(&mut current)
                                .speed(speed)
                                .custom_formatter(move |number, _| (number * scale).to_string())
                                .custom_parser(move |text| {
                                    let text: String = text
                                        .chars()
                                        .filter(|character| !character.is_whitespace())
                                        .map(
                                            |character| {
                                                if character == '−' { '-' } else { character }
                                            },
                                        )
                                        .collect();
                                    text.parse::<f64>()
                                        .ok()
                                        .map(|number| number / scale)
                                        .filter(|number| number.is_finite())
                                }),
                        )
                        .changed()
                        && let Some(number) = serde_json::Number::from_f64(current)
                    {
                        *value = number.into();
                    }
                }
                _ => {
                    ui.weak("Unsupported field");
                }
            }
        }
        if let Some(units) = schema["units"].as_str() {
            ui.weak(crate::units::compact_units(units));
        }
    });
}

fn array_table(
    ui: &mut egui::Ui,
    properties: &Map<String, Value>,
    values: &mut Map<String, Value>,
    keys: &[&str],
    rows: usize,
    inherited: bool,
) {
    let width = ui.available_width();
    ui.push_id(keys, |ui| {
        ui.allocate_ui(
            egui::vec2(width, ((rows + 1) as f32 * 30.0 + 16.0).min(350.0)),
            |ui| {
                egui_table::Table::new()
                    .id_salt("parallel-arrays")
                    .num_rows(rows as u64)
                    .columns(
                        std::iter::once(
                            egui_table::Column::new(45.0)
                                .range(45.0..=45.0)
                                .resizable(false),
                        )
                        .chain(
                            keys.iter().map(|_| {
                                egui_table::Column::new(150.0).range(90.0..=f32::INFINITY)
                            }),
                        )
                        .collect::<Vec<_>>(),
                    )
                    .auto_size_mode(egui_table::AutoSizeMode::Always)
                    .num_sticky_cols(1)
                    .headers([egui_table::HeaderRow::new(30.0)])
                    .show(
                        ui,
                        &mut ArrayTable {
                            properties,
                            values,
                            keys,
                            inherited,
                        },
                    );
            },
        );
    });
}
struct ArrayTable<'a> {
    properties: &'a Map<String, Value>,
    values: &'a mut Map<String, Value>,
    keys: &'a [&'a str],
    inherited: bool,
}
impl egui_table::TableDelegate for ArrayTable<'_> {
    fn header_cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::HeaderCellInfo) {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
        if cell.group_index == 0 {
            ui.strong("Index");
        } else {
            let key = self.keys[cell.group_index - 1];
            ui.strong(label(key, &self.properties[key]))
                .on_hover_text(format!(
                    "{}\n{}",
                    label(key, &self.properties[key]),
                    help(&self.properties[key])
                ));
        }
    }
    fn default_row_height(&self) -> f32 {
        30.0
    }
    fn row_ui(&mut self, ui: &mut egui::Ui, row: u64) {
        if !row.is_multiple_of(2) {
            ui.painter()
                .rect_filled(ui.max_rect(), 0.0, ui.visuals().faint_bg_color);
        }
    }
    fn cell_ui(&mut self, ui: &mut egui::Ui, cell: &egui_table::CellInfo) {
        if cell.col_nr == 0 {
            ui.label(cell.row_nr.to_string());
        } else {
            let key = self.keys[cell.col_nr - 1];
            let schema = &self.properties[key];
            scalar(
                ui,
                &schema["items"],
                &mut self.values.get_mut(key).unwrap().as_array_mut().unwrap()
                    [cell.row_nr as usize],
                readonly(schema, self.inherited),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_ui::HeadlessContext as _;
    use serde_json::json;

    #[test]
    fn pixel_help_preserves_schema_units() {
        let schema = json!({"description":"Width", "units":"pixels"});
        assert_eq!(help(&schema), "Width\nUnits: px");
        assert_eq!(schema["units"], "pixels");
    }

    #[test]
    fn groups_parallel_arrays_by_length_without_instrument_names() {
        let schema = json!({"height":{"type":"array","items":{"type":"number"}},"wind":{"type":"array","items":{"type":"number"}},"other":{"type":"array","items":{"type":"integer"}}});
        let values = json!({"height":[0.0,1.0],"wind":[2.0,3.0],"other":[1,2,3]});
        assert_eq!(
            array_groups(schema.as_object().unwrap(), values.as_object().unwrap()),
            vec![vec!["height", "wind"]]
        );
    }
    #[test]
    fn parallel_array_table_fills_resized_panes_and_scrolls_below_readable_width() {
        let context = egui::Context::default();
        let schema = json!({"type":"object","properties":{
            "a":{"type":"array","title":"Altitude","items":{"type":"number"}},
            "b":{"type":"array","title":"Speed","items":{"type":"number"}},
            "c":{"type":"array","title":"Direction","items":{"type":"number"}}}});
        let mut values = json!({"a":[0.0,1000.0],"b":[5.0,10.0],"c":[0.0,90.0]});
        let original = values.clone();
        let mut widths = Vec::new();
        for width in [360.0, 1200.0, 360.0, 180.0] {
            let mut pane = egui::Rect::NOTHING;
            let mut row_color = egui::Color32::TRANSPARENT;
            let output = context.run_test_ui(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(width, 250.0),
                    )),
                    ..Default::default()
                },
                |ui| {
                    pane = ui.available_rect_before_wrap();
                    row_color = ui.visuals().faint_bg_color;
                    show(ui, &schema, &mut values, false);
                },
            );
            let row = output
                .shapes
                .iter()
                .filter_map(|paint| match &paint.shape {
                    egui::Shape::Rect(rect)
                        if rect.fill == row_color && (rect.rect.height() - 30.0).abs() < 1.0 =>
                    {
                        Some(rect.rect)
                    }
                    _ => None,
                })
                .max_by(|a, b| a.width().total_cmp(&b.width()))
                .expect("painted alternating table row");
            if width >= 360.0 {
                assert!(
                    (row.right() - pane.right()).abs() < 2.0,
                    "table right {} must reach pane right {} at width {width}",
                    row.right(),
                    pane.right()
                );
                let left = |label: &str| {
                    output
                        .shapes
                        .iter()
                        .find_map(|paint| match &paint.shape {
                            egui::Shape::Text(text) if text.galley.text() == label => {
                                Some(text.pos.x)
                            }
                            _ => None,
                        })
                        .unwrap_or_else(|| panic!("missing header {label}"))
                };
                assert!(
                    left("Direction") > pane.left() + pane.width() * 0.6,
                    "last header must spread across the pane at width {width}"
                );
                widths.push(left("Speed") - left("Altitude"));
            } else {
                assert!(
                    row.width() > pane.width() + 80.0,
                    "narrow panes retain readable columns with horizontal overflow"
                );
            }
        }
        assert!(
            widths[1] > widths[0] * 2.0,
            "data columns share pane growth"
        );
        assert!(
            (widths[0] - widths[2]).abs() < 2.0,
            "columns shrink again with the pane"
        );
        assert_eq!(
            values, original,
            "layout changes cannot mutate scientific settings"
        );
    }

    #[test]
    fn unsupported_or_unbounded_forms_are_rejected_before_rendering() {
        for (schema, value) in [
            (json!({"type":"array","items":{"type":"object"}}), json!([])),
            (json!({"type":"number","$ref":"external"}), json!(1)),
            (json!({"type":"integer"}), json!(1.5)),
            (json!({"type":"string","enum":["one"]}), json!("two")),
            (
                json!({"type":"array","items":{"type":"integer"}}),
                json!(vec![0; 513]),
            ),
            (
                json!({"type":"object","properties":{}}),
                json!({"undeclared":1}),
            ),
        ] {
            assert!(check(&schema, &value).is_err());
        }
    }
    #[test]
    fn small_numbers_keep_their_display_precision_without_mutating_settings() {
        let context = egui::Context::default();
        let mut value = json!(5e-7);
        let output = context.run_test_ui(Default::default(), |ui| {
            scalar(ui, &json!({"type":"number"}), &mut value, false)
        });
        assert!(output.shapes.iter().any(|paint|matches!(&paint.shape,egui::Shape::Text(text) if text.galley.text() == "0.0000005")));
        assert_eq!(value, json!(5e-7));
    }
    #[test]
    fn scaled_numbers_display_and_edit_in_owner_units_without_render_mutation() {
        let context = egui::Context::default();
        let schema =
            json!({"type":"number","title":"Reference wavelength (nm)","x-display-scale":1e9});
        let mut value = json!(5e-7);
        assert!(check(&schema, &value).is_ok());
        let original = value.as_f64().unwrap().to_bits();
        let mut position = egui::Pos2::ZERO;
        for _ in 0..3 {
            let output = context.run_test_ui(Default::default(), |ui| {
                scalar(ui, &schema, &mut value, false);
            });
            position = output
                .shapes
                .iter()
                .find_map(|paint| match &paint.shape {
                    egui::Shape::Text(text) if text.galley.text() == "500" => {
                        Some(text.pos + text.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .expect("owner-scaled display value");
            assert_eq!(value.as_f64().unwrap().to_bits(), original);
        }
        let _ = context.run_test_ui(
            egui::RawInput {
                events: vec![
                    egui::Event::PointerMoved(position),
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ui| scalar(ui, &schema, &mut value, false),
        );
        let _ = context.run_test_ui(Default::default(), |ui| {
            scalar(ui, &schema, &mut value, false)
        });
        let _ = context.run_test_ui(
            egui::RawInput {
                events: vec![
                    egui::Event::Text("650".into()),
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ui| scalar(ui, &schema, &mut value, false),
        );
        assert!((value.as_f64().unwrap() - 6.5e-7).abs() < 1e-22);
        let edited = value.as_f64().unwrap().to_bits();
        for _ in 0..3 {
            let _ = context.run_test_ui(Default::default(), |ui| {
                scalar(ui, &schema, &mut value, false)
            });
            assert_eq!(value.as_f64().unwrap().to_bits(), edited);
        }
    }

    #[test]
    fn display_title_labels_scaled_values_while_schema_and_draft_retain_si_units() {
        let context = egui::Context::default();
        let schema = json!({"type":"object","properties":{
            "reference_wavelength_m":{"type":"number","title":"Reference wavelength (m)",
                "x-display-title":"Reference wavelength (nm)","x-display-scale":1e9}}});
        let mut value = json!({"reference_wavelength_m":5e-7});
        let original = value.clone();
        assert!(check(&schema, &value).is_ok());
        let output = context.run_test_ui(Default::default(), |ui| {
            show(ui, &schema, &mut value, false)
        });
        let labels: Vec<_> = output
            .shapes
            .iter()
            .filter_map(|paint| match &paint.shape {
                egui::Shape::Text(text) => Some(text.galley.text()),
                _ => None,
            })
            .collect();
        assert!(labels.contains(&"Reference wavelength (nm)"));
        assert!(!labels.contains(&"Reference wavelength (m)"));
        assert!(labels.contains(&"500"));
        assert_eq!(
            schema["properties"]["reference_wavelength_m"]["title"],
            "Reference wavelength (m)"
        );
        assert_eq!(value, original);
    }

    #[test]
    fn invalid_display_titles_are_rejected_before_rendering() {
        for title in [
            json!(""),
            json!("x".repeat(4097)),
            json!(null),
            json!(1),
            json!(false),
            json!([]),
            json!({}),
        ] {
            let schema = json!({"type":"number","x-display-scale":1e9,"x-display-title":title});
            assert!(check(&schema, &json!(5e-7)).is_err(), "accepted {schema}");
            assert!(check(&json!({"type":"array","items":schema}), &json!([])).is_err());
        }
        for schema in [
            json!({"type":"number","x-display-title":"Display units"}),
            json!({"type":"integer","x-display-scale":1e9,"x-display-title":"Display units"}),
            json!({"type":"number","enum":[1],"x-display-scale":1e9,"x-display-title":"Display units"}),
        ] {
            assert!(check(&schema, &json!(1)).is_err(), "accepted {schema}");
        }
    }

    #[test]
    fn invalid_display_scales_are_rejected_before_rendering() {
        for scale in [
            json!(0),
            json!(-1),
            json!("1e9"),
            json!(null),
            json!(true),
            json!([]),
            json!({}),
            json!(f64::INFINITY),
            json!(f64::NAN),
        ] {
            let schema = json!({"type":"number","x-display-scale":scale});
            assert!(check(&schema, &json!(5e-7)).is_err(), "accepted {schema}");
            let array = json!({"type":"array","items":schema});
            assert!(check(&array, &json!([])).is_err(), "accepted {array}");
        }
        for (schema, value) in [
            (json!({"type":"integer","x-display-scale":1e9}), json!(1)),
            (json!({"type":"string","x-display-scale":1e9}), json!("one")),
            (
                json!({"type":"number","enum":[1],"x-display-scale":1e9}),
                json!(1),
            ),
        ] {
            assert!(check(&schema, &value).is_err(), "accepted {schema}");
        }
    }

    #[test]
    fn readonly_and_ancestor_readonly_disable_scalar_widgets() {
        for (schema, inherited, expected) in [
            (json!({"type":"boolean"}), false, true),
            (json!({"type":"boolean","readOnly":true}), false, false),
            (json!({"type":"boolean"}), true, false),
        ] {
            let context = egui::Context::default();
            let mut value = json!(false);
            let mut position = egui::Pos2::ZERO;
            let _ = context.run_test_ui(Default::default(), |ui| {
                position = ui
                    .scope(|ui| scalar(ui, &schema, &mut value, inherited))
                    .response
                    .rect
                    .center();
            });
            let input = egui::RawInput {
                events: vec![
                    egui::Event::PointerMoved(position),
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Default::default(),
                    },
                    egui::Event::PointerButton {
                        pos: position,
                        button: egui::PointerButton::Primary,
                        pressed: false,
                        modifiers: Default::default(),
                    },
                ],
                ..Default::default()
            };
            let _ = context.run_test_ui(input, |ui| {
                ui.scope(|ui| scalar(ui, &schema, &mut value, inherited));
            });
            assert_eq!(value, json!(expected));
        }
    }
}
