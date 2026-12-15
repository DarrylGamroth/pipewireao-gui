//! Terminal placement for the shared display-only meters.
use std::{sync::OnceLock, time::Instant};

use pipewireao_gui::view_panel::MeterLevel;
use ratatui::{Frame, layout::Rect, style::Color, text::Line};

pub fn time() -> f64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn color(level: MeterLevel, position: f32, segments: f32) -> Color {
    let brightness = 0.2 + 0.8 * level.illumination(position, segments);
    let [r, g, b] = level
        .rgb(position)
        .map(|v| (f32::from(v) * brightness) as u8);
    Color::Rgb(r, g, b)
}

fn bar(frame: &mut Frame<'_>, area: Rect, level: MeterLevel, vertical: bool) {
    // The zero tick gets a cell of its own. Exclude it from the scale so that
    // small excursions still light the first segment on either side.
    let extent = if vertical { area.height } else { area.width };
    let slots = f32::from(extent - u16::from(level.is_signed()));
    let buffer = frame.buffer_mut();
    for row in 0..area.height {
        for column in 0..area.width {
            let cell = &mut buffer[(area.x + column, area.y + row)];
            let mut index = if vertical { extent - 1 - row } else { column };
            if level.is_signed() {
                if index == extent / 2 {
                    cell.set_char(if vertical { '─' } else { '│' })
                        .set_fg(Color::White);
                    continue;
                }
                index -= u16::from(index > extent / 2);
            }
            let at = |offset, resolution| {
                color(
                    level,
                    (f32::from(index) + offset) / slots,
                    resolution * slots,
                )
            };
            if vertical {
                cell.set_char('▀')
                    .set_fg(at(0.75, 2.0))
                    .set_bg(at(0.25, 2.0));
            } else {
                cell.set_char('█').set_fg(at(0.5, 1.0));
            }
        }
    }
}

/// Center the map, colour scale and meters as a group. The caller retains
/// the shifted map rectangle for hit testing. Never resample to make room.
pub fn beside(
    frame: &mut Frame<'_>,
    available: Rect,
    map: &mut Rect,
    scale: u16,
    readings: &[(&str, Option<MeterLevel>)],
) -> bool {
    let width = readings.len() as u16 * 6;
    if map.height < 9 || map.width == 0 || available.width.saturating_sub(map.width) < scale + width
    {
        return false;
    }
    map.x -= width / 2;
    let left = map.right() + scale.div_ceil(2);
    for (i, &(name, level)) in readings.iter().enumerate() {
        let x = left + i as u16 * 6;
        let caption = Rect::new(x, map.bottom() - 1, 6, 1);
        frame.render_widget(Line::raw(name).centered(), caption);
        if let Some(level) = level {
            let height = map.height - 2;
            let height = if level.is_signed() {
                (height - 1) | 1
            } else {
                height
            };
            bar(frame, Rect::new(x + 2, map.y, 2, height), level, true);
        }
    }
    true
}

pub fn horizontal(frame: &mut Frame<'_>, area: Rect, level: MeterLevel) {
    if area.width >= 5 && area.height > 0 {
        let width = area.width.min(32);
        let width = if level.is_signed() {
            (width - 1) | 1
        } else {
            width
        };
        bar(
            frame,
            Rect::new(area.x, area.y, width, area.height),
            level,
            false,
        );
    }
}
