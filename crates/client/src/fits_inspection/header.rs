use egui_table::{CellInfo, Column, HeaderCellInfo, HeaderRow, Table, TableDelegate};
use fitsio_pure::value::{Value, parse_value};
use std::borrow::Cow;

use super::MAX_HEADER_CARDS;
use crate::settings_search::{Section, matches, matches_any, query};

const COLUMNS: [&str; 3] = ["Keyword", "Value", "Comment"];
const ROW_HEIGHT: f32 = 24.0;

pub(super) fn show(ui: &mut egui::Ui, cards: &[String]) {
    const KEYWORDS: &str = "FITS header Keyword Value Comment Card";
    Section::new("FITS header")
        .keywords(KEYWORDS)
        .matching_child(matches_any(ui, cards))
        .show(ui, |ui| {
            let filter = query(ui).filter(|query| !matches(query, KEYWORDS));
            let mut rows = HeaderTable {
                cards: cards
                    .iter()
                    .map(String::as_str)
                    .filter(|card| filter.is_none_or(|query| matches(query, card)))
                    .collect(),
            };
            if cards.len() == MAX_HEADER_CARDS {
                ui.weak(format!("Showing up to {MAX_HEADER_CARDS} cards."));
            }
            let width = ui.available_width();
            let height = (ROW_HEIGHT * (rows.cards.len() + 1) as f32 + 12.0).min(240.0);
            ui.allocate_ui(egui::vec2(width, height), |ui| {
                Table::new()
                    .id_salt("fits-header")
                    .num_rows(rows.cards.len() as u64)
                    .columns([
                        Column::new(width * 0.24).range(64.0..=f32::INFINITY),
                        Column::new(width * 0.32).range(72.0..=f32::INFINITY),
                        Column::new(width * 0.44).range(80.0..=f32::INFINITY),
                    ])
                    .headers([HeaderRow::new(ROW_HEIGHT)])
                    .auto_size_mode(egui_table::AutoSizeMode::Always)
                    .show(ui, &mut rows);
            });
        });
}

struct HeaderTable<'a> {
    cards: Vec<&'a str>,
}

impl TableDelegate for HeaderTable<'_> {
    fn default_row_height(&self) -> f32 {
        ROW_HEIGHT
    }

    fn header_cell_ui(&mut self, ui: &mut egui::Ui, cell: &HeaderCellInfo) {
        egui::Frame::new().inner_margin(3).show(ui, |ui| {
            ui.strong(COLUMNS[cell.group_index]);
        });
    }

    fn cell_ui(&mut self, ui: &mut egui::Ui, cell: &CellInfo) {
        let raw = self.cards[cell.row_nr as usize];
        let (keyword, value, comment) = parse_card(raw);
        let text = match cell.col_nr {
            0 => keyword,
            1 => &value,
            _ => comment,
        };
        egui::Frame::new().inner_margin(3).show(ui, |ui| {
            let response = ui.add(egui::Label::new(text).truncate().selectable(true));
            if cell.col_nr == 0 {
                response.on_hover_text(egui::RichText::new(raw).monospace());
            }
        });
    }
}

fn parse_card(raw: &str) -> (&str, Cow<'_, str>, &str) {
    let Some((keyword, body)) = raw.split_at_checked(8) else {
        return (raw, "".into(), "");
    };
    let keyword = keyword.trim_end();
    if keyword == "HIERARCH"
        && let Some((name, field)) = body.split_once('=')
    {
        return parse_field(name.trim(), field);
    }
    if keyword == "CONTINUE" {
        return parse_field(keyword, body.strip_prefix('=').unwrap_or(body));
    }
    if !matches!(keyword, "" | "COMMENT" | "HISTORY")
        && let Some(field) = body.strip_prefix('=')
    {
        return parse_field(keyword, field);
    }
    (keyword, "".into(), body.trim_start())
}

fn parse_field<'a>(keyword: &'a str, field: &'a str) -> (&'a str, Cow<'a, str>, &'a str) {
    let (literal, comment) = field.split_once(" /").unwrap_or((field, ""));
    match parse_value(field.as_bytes()) {
        Some((Value::String(value), comment)) => {
            let value = if value.is_empty() {
                "''".into()
            } else {
                value.into()
            };
            (keyword, value, comment.unwrap_or_default())
        }
        // Keep the exact numeric spelling and precision from the FITS card.
        Some((_, comment)) => (keyword, literal.trim().into(), comment.unwrap_or_default()),
        None if literal.trim().is_empty() => (keyword, "Undefined".into(), comment.trim_start()),
        None => (keyword, field.trim().into(), ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn separates_fits_keywords_values_and_comments() {
        for (card, expected) in [
            (
                "OBJECT  = 'O''Brien / target' / target name",
                ("OBJECT", "O'Brien / target", "target name"),
            ),
            (
                "EXPTIME = 1.25D-3 / seconds",
                ("EXPTIME", "1.25D-3", "seconds"),
            ),
            (
                "BZERO   = 9223372036854775808",
                ("BZERO", "9223372036854775808", ""),
            ),
            (
                "HISTORY processing step",
                ("HISTORY", "", "processing step"),
            ),
            (
                "HIERARCH ESO DET CHIP = 'CCD 1' / detector",
                ("ESO DET CHIP", "CCD 1", "detector"),
            ),
            (
                "CONTINUE  'remaining text' / description",
                ("CONTINUE", "remaining text", "description"),
            ),
            ("EMPTY   = ''", ("EMPTY", "''", "")),
            ("UNDEF   =   / no value", ("UNDEF", "Undefined", "no value")),
            ("ODD     = malformed value", ("ODD", "malformed value", "")),
            ("END", ("END", "", "")),
        ] {
            let (keyword, value, comment) = parse_card(card);
            assert_eq!((keyword, value.as_ref(), comment), expected, "{card}");
        }
    }
}
