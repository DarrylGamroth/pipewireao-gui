use crossterm::event::KeyCode;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Style, Stylize},
    text::Line,
    widgets::{Block, ListItem, Paragraph, Row, Table},
};

use super::{draw_actions, draw_list};
use crate::{
    app::{App, ArtifactImportView, ArtifactPicker, Edit, TransactionRow},
    mouse::{Button, List as MouseList, MouseTargets},
};

pub(super) fn draw(frame: &mut Frame<'_>, area: Rect, app: &App, mouse: &mut MouseTargets) {
    let block = Block::bordered().title("RTC transaction");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.is_empty() {
        return;
    }
    if let Some(Edit::Artifact(picker)) = &app.edit {
        draw_artifact_picker(frame, inner, picker, mouse);
        return;
    }
    if let Some(Edit::TransactionTarget(row)) = &app.edit {
        draw_transaction_targets(frame, inner, app, *row, mouse);
        return;
    }
    let Some(graph) = app.transaction_graph() else {
        frame.render_widget(Line::raw("No graph controls configured."), inner);
        return;
    };
    let conflict = app.transaction_conflicts();
    let [graph_row, table, note, actions] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    let [choices, name] =
        Layout::horizontal([Constraint::Length(9), Constraint::Fill(1)]).areas(graph_row);
    draw_actions(
        frame,
        choices,
        mouse,
        [
            (
                "<",
                Button::TransactionGraph(false),
                app.can_switch_transaction_graph(false),
            ),
            (
                ">",
                Button::TransactionGraph(true),
                app.can_switch_transaction_graph(true),
            ),
        ],
    );
    frame.render_widget(Line::raw(format!("Graph  {graph}")), name);

    let rows = app.transaction_rows();
    draw_transaction_table(frame, table, app, &rows, mouse);
    if conflict {
        let [choice, detail] =
            Layout::horizontal([Constraint::Length(24), Constraint::Fill(1)]).areas(note);
        draw_actions(
            frame,
            choice,
            mouse,
            [(
                "Keep proposed values",
                Button::KeepTransactionProposals,
                app.transaction_is_editable(),
            )],
        );
        frame.render_widget(
            Line::raw("Observed values changed. Review the transaction.").yellow(),
            detail,
        );
    } else if let Some(error) = app.transaction_proposal_conflict() {
        frame.render_widget(Line::raw(error).yellow(), note);
    } else if rows.is_empty() {
        let message = if !app.graph_matches() {
            "Attach to the configured RTC to view graph controls."
        } else if !app.rtc.snapshot_ref().properties.contains_key(graph) {
            "Waiting for RTC values…"
        } else {
            "No pending changes."
        };
        frame.render_widget(Line::raw(message).dim(), note);
    } else if rows
        .iter()
        .filter(|row| matches!(row, TransactionRow::Artifact { .. }))
        .count()
        + usize::from(
            rows.iter()
                .any(|row| matches!(row, TransactionRow::Scalar(_))),
        )
        > 1
    {
        frame.render_widget(
            Line::raw("Updates run in sequence and stop on a failed or unknown result.").yellow(),
            note,
        );
    }
    draw_actions(
        frame,
        actions,
        mouse,
        [
            (
                "Submit transaction",
                Button::SubmitTransaction,
                app.transaction_is_editable() && app.transaction_has_drafts() && !conflict,
            ),
            (
                "Discard transaction",
                Button::DiscardTransaction,
                app.can_discard_transaction(),
            ),
            (
                "Reload values",
                Button::ReloadTransaction,
                app.can_reload_transaction(),
            ),
        ],
    );
}

const TRANSACTION_COLUMNS: [Constraint; 3] = [
    Constraint::Fill(2),
    Constraint::Fill(1),
    Constraint::Fill(1),
];

fn draw_transaction_table(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &App,
    rows: &[TransactionRow<'_>],
    mouse: &mut MouseTargets,
) {
    let [values, actions] =
        Layout::horizontal([Constraint::Fill(1), Constraint::Length(10)]).areas(area);
    let editor = if let Some(Edit::Property(input)) = &app.edit {
        let row = match input.staged_key() {
            Some(key) => rows.iter().position(
                |row| matches!(row, TransactionRow::Scalar(control) if control.key == key),
            ),
            None => Some(rows.len()),
        };
        row.map(|row| (row, input.text.as_str()))
    } else {
        None
    };
    let selected = editor.map_or_else(|| app.transaction.row.min(rows.len()), |(row, _)| row);
    let visible = usize::from(area.height.saturating_sub(2));
    let first = selected
        .min(rows.len())
        .saturating_sub(visible.saturating_sub(1))
        .min(rows.len().saturating_sub(visible));
    let shown = rows.iter().enumerate().skip(first).take(visible);
    let editable = app.transaction_is_editable();
    let row_y = |index: usize| values.y + 1 + (index - first) as u16;
    let entries = shown.clone().map(|(index, row)| {
        let mut cells = match row {
            TransactionRow::Scalar(control) => [
                row.label().into(),
                control.observed_text(),
                control.proposed_text(),
            ],
            TransactionRow::Artifact { binding, proposed } => [
                binding.title.clone(),
                "Unobserved".into(),
                proposed.map_or_else(
                    || "Select artifact".into(),
                    |artifact| artifact.prepared.preview.file.clone(),
                ),
            ],
        };
        if editor.is_some_and(|(row, _)| row == index) {
            cells[2].clear();
        }
        let row = Row::new(cells);
        if selected == index {
            row.style(Style::new().reversed())
        } else {
            row
        }
    });
    let mut proposal = app.transaction_proposal();
    let has_proposal = proposal.is_some();
    if let Some(cells) = proposal.as_mut()
        && editor.is_some_and(|(row, _)| row == rows.len())
    {
        cells[2].clear();
    }
    let composer = Row::new(
        proposal.unwrap_or_else(|| ["Select target".into(), String::new(), String::new()]),
    );
    let composer = if selected == rows.len() {
        composer.style(Style::new().reversed())
    } else {
        composer
    };
    frame.render_widget(
        Table::new(entries.chain([composer]), TRANSACTION_COLUMNS)
            .header(Row::new(["Property", "Observed", "Proposed"]).bold()),
        values,
    );
    if area.height < 2 {
        return;
    }
    let count = shown.clone().count();
    let [target, _, proposed] = Layout::horizontal(TRANSACTION_COLUMNS)
        .spacing(1)
        .areas(Rect::new(values.x, values.y, values.width, 1));
    for (index, _) in shown {
        let y = row_y(index);
        draw_actions(
            frame,
            Rect::new(actions.x, y, actions.width, 1),
            mouse,
            [("- Remove", Button::RemoveTransactionRow(index), editable)],
        );
        if editable {
            mouse
                .buttons
                .push((Rect { y, ..proposed }, Button::EditTransactionRow(index)));
        }
    }
    mouse.list(
        Rect::new(values.x, values.y + 1, values.width, count as u16),
        MouseList::Transaction,
        first,
        rows.len(),
    );
    let y = values.y + 1 + count as u16;
    if editable {
        if !app.transaction_targets().is_empty() {
            mouse
                .buttons
                .push((Rect { y, ..target }, Button::ChooseTransactionTarget));
        }
        if has_proposal {
            mouse.buttons.push((
                Rect { y, ..proposed },
                Button::EditTransactionRow(rows.len()),
            ));
        }
    }
    if let Some((row, text)) = editor
        && !proposed.is_empty()
        && (row == rows.len() || (first..first + count).contains(&row))
    {
        let y = if row == rows.len() { y } else { row_y(row) };
        let line = Line::raw(text);
        let width = u16::try_from(line.width()).unwrap_or(u16::MAX);
        let scroll = width.saturating_sub(proposed.width - 1);
        frame.render_widget(
            Paragraph::new(line)
                .style(Style::new().cyan().reversed())
                .scroll((0, scroll)),
            Rect { y, ..proposed },
        );
        frame.set_cursor_position((proposed.x + (width - scroll), y));
    }
    draw_actions(
        frame,
        Rect::new(actions.x, y, actions.width, 1),
        mouse,
        [(
            "+ Add",
            Button::AddTransactionProposal,
            app.can_add_transaction_proposal(),
        )],
    );
}

fn draw_transaction_targets(
    frame: &mut Frame<'_>,
    area: Rect,
    app: &App,
    selected: usize,
    mouse: &mut MouseTargets,
) {
    let [title, table] = Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
    frame.render_widget(Line::raw("Select target").bold(), title);
    let targets = app.transaction_targets();
    let visible = usize::from(table.height.saturating_sub(1));
    let first = (selected + 1).saturating_sub(visible);
    let rows = targets
        .iter()
        .enumerate()
        .skip(first)
        .take(visible)
        .map(|(index, target)| {
            let (label, kind) = match target {
                TransactionRow::Scalar(row) => {
                    let label = row.info.group.as_ref().map_or_else(
                        || target.label().to_owned(),
                        |group| format!("{} / {}", group.join(" / "), target.label()),
                    );
                    (label, "Scalar")
                }
                TransactionRow::Artifact { .. } => (target.label().to_owned(), "Artifact"),
            };
            let row = Row::new([label, kind.into()]);
            if index == selected {
                row.style(Style::new().reversed())
            } else {
                row
            }
        });
    frame.render_widget(
        Table::new(rows, [Constraint::Fill(1), Constraint::Length(12)])
            .header(Row::new(["Property", "Type"]).bold()),
        table,
    );
    mouse.list(
        Rect::new(
            table.x,
            table.y + 1,
            table.width,
            table.height.saturating_sub(1),
        ),
        MouseList::TransactionTargets,
        first,
        targets.len(),
    );
}

fn draw_artifact_picker(
    frame: &mut Frame<'_>,
    area: Rect,
    picker: &ArtifactPicker,
    mouse: &mut MouseTargets,
) {
    let [target, choices] =
        Layout::vertical([Constraint::Length(1), Constraint::Fill(1)]).areas(area);
    frame.render_widget(Line::raw(picker.binding.title.as_str()).bold(), target);
    if let Some(import) = picker.import_view() {
        draw_artifact_import(frame, choices, import, picker.row, mouse);
        return;
    }
    let [actions, choices] = Layout::vertical([
        Constraint::Length(u16::from(picker.choosing_catalog())),
        Constraint::Fill(1),
    ])
    .areas(choices);
    draw_actions(
        frame,
        actions,
        mouse,
        [("Import FITS", Button::ArtifactKey(KeyCode::Char('i')), true)],
    );
    let items = picker.items();
    if items.is_empty() {
        frame.render_widget(Line::raw(picker.message()).dim(), choices);
        return;
    }
    let visible = usize::from(choices.height.saturating_sub(1));
    let first = (picker.row + 1).saturating_sub(visible);
    let rows = items
        .iter()
        .enumerate()
        .skip(first)
        .take(visible)
        .map(|(index, item)| {
            let row = Row::new([item.label(), item.id.as_str()]);
            if index == picker.row {
                row.style(Style::new().reversed())
            } else {
                row
            }
        });
    frame.render_widget(
        Table::new(rows, [Constraint::Fill(1), Constraint::Fill(1)])
            .header(Row::new(["Artifact", "ID"]).bold()),
        choices,
    );
    mouse.list(
        Rect::new(
            choices.x,
            choices.y + 1,
            choices.width,
            choices.height.saturating_sub(1),
        ),
        MouseList::TransactionArtifacts,
        first,
        items.len(),
    );
}

fn draw_artifact_import(
    frame: &mut Frame<'_>,
    area: Rect,
    import: ArtifactImportView<'_>,
    row: usize,
    mouse: &mut MouseTargets,
) {
    let [actions, detail, list] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Fill(1),
    ])
    .areas(area);
    let back = Button::ArtifactKey(KeyCode::Esc);
    let clean = |text: &str| text.replace(char::is_control, "�");
    match import {
        ArtifactImportView::Files(browser) => {
            draw_actions(
                frame,
                actions,
                mouse,
                [
                    (
                        "Parent directory",
                        Button::ArtifactKey(KeyCode::Left),
                        browser.directory.parent().is_some(),
                    ),
                    ("Enter path", Button::ArtifactKey(KeyCode::Char('p')), true),
                    ("Catalog", back, true),
                ],
            );
            frame.render_widget(
                Line::raw(clean(&browser.directory.to_string_lossy())),
                detail,
            );
            if browser.entries.is_empty() {
                frame.render_widget(Line::raw("No FITS files or folders.").dim(), list);
                return;
            }
            let rows = browser
                .entries
                .iter()
                .filter_map(|entry| {
                    let name = clean(&entry.path.file_name()?.to_string_lossy());
                    Some(ListItem::new(if entry.directory {
                        format!("{name}/")
                    } else {
                        name
                    }))
                })
                .collect();
            draw_list(
                frame,
                list,
                "FITS files and folders",
                rows,
                row,
                MouseList::TransactionArtifacts,
                mouse,
            );
        }
        ArtifactImportView::Path(path) => {
            draw_actions(frame, actions, mouse, [("Back", back, true)]);
            frame.render_widget(Line::raw(format!("FITS file or directory  {path}")), detail);
        }
        ArtifactImportView::Inspecting => {
            draw_actions(frame, actions, mouse, [("Back", back, true)]);
            frame.render_widget(Line::raw("Inspecting FITS file…").dim(), detail);
        }
        ArtifactImportView::Hdu(path, datasets) => {
            draw_actions(frame, actions, mouse, [("Back", back, true)]);
            frame.render_widget(Line::raw(clean(&path.to_string_lossy())), detail);
            let rows = datasets
                .iter()
                .map(|dataset| {
                    let dims = dataset
                        .shape
                        .iter()
                        .map(usize::to_string)
                        .collect::<Vec<_>>()
                        .join(" × ");
                    let hdu = dataset.index + 1;
                    let name = dataset.attributes.get("EXTNAME").map(|name| clean(name));
                    ListItem::new(match name {
                        Some(name) => format!("HDU {hdu}  {name}  ({dims})"),
                        None => format!("HDU {hdu}  ({dims})"),
                    })
                })
                .collect();
            draw_list(
                frame,
                list,
                "Select FITS image HDU",
                rows,
                row,
                MouseList::TransactionArtifacts,
                mouse,
            );
        }
    }
}
