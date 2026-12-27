//! Parsers for the CSS Grid properties (CSS Grid Layout Level 1, §7 and §8).
//!
//! Every grid property of a box lives in one shared [`GridStyle`], so this
//! module also owns copying them for `inherit` / `initial`.

use std::rc::Rc;

use super::syntax::{self, Tok};
use super::values::{self, Units};
use crate::diag;
use crate::style::*;

/// Implementation limit on line numbers, spans and repetitions (§5.4 lets
/// an engine clamp them): keeps a hostile `repeat(100000, ...)` or
/// `grid-row: 999999` from allocating a grid nobody can print.
const MAX_LINE: i32 = 1000;

pub fn is_grid_property(name: &str) -> bool {
    matches!(
        name,
        "grid"
            | "grid-template"
            | "grid-template-columns"
            | "grid-template-rows"
            | "grid-template-areas"
            | "grid-auto-columns"
            | "grid-auto-rows"
            | "grid-auto-flow"
            | "grid-area"
            | "grid-row"
            | "grid-column"
            | "grid-row-start"
            | "grid-row-end"
            | "grid-column-start"
            | "grid-column-end"
    )
}

fn grid_mut(style: &mut Style) -> &mut GridStyle {
    Rc::make_mut(style.grid.get_or_insert_with(Default::default))
}

/// Copies the computed value of a grid property (longhand or shorthand).
pub fn copy(style: &mut Style, source: &Style, name: &str) -> bool {
    if !is_grid_property(name) {
        return false;
    }
    if style.grid.is_none() && source.grid.is_none() {
        return true;
    }
    let initial = GridStyle::default();
    let from = source.grid.as_deref().unwrap_or(&initial);
    let to = grid_mut(style);
    let template = |to: &mut GridStyle| {
        to.template_columns = from.template_columns.clone();
        to.template_rows = from.template_rows.clone();
        to.areas = from.areas.clone();
        to.area_rows = from.area_rows;
        to.area_columns = from.area_columns;
    };
    match name {
        "grid-template-columns" => to.template_columns = from.template_columns.clone(),
        "grid-template-rows" => to.template_rows = from.template_rows.clone(),
        "grid-template-areas" => {
            to.areas = from.areas.clone();
            to.area_rows = from.area_rows;
            to.area_columns = from.area_columns;
        }
        "grid-template" => template(to),
        "grid" => {
            template(to);
            to.auto_columns = from.auto_columns.clone();
            to.auto_rows = from.auto_rows.clone();
            to.flow_column = from.flow_column;
            to.dense = from.dense;
        }
        "grid-auto-columns" => to.auto_columns = from.auto_columns.clone(),
        "grid-auto-rows" => to.auto_rows = from.auto_rows.clone(),
        "grid-auto-flow" => {
            to.flow_column = from.flow_column;
            to.dense = from.dense;
        }
        "grid-row-start" => to.row_start = from.row_start.clone(),
        "grid-row-end" => to.row_end = from.row_end.clone(),
        "grid-column-start" => to.column_start = from.column_start.clone(),
        "grid-column-end" => to.column_end = from.column_end.clone(),
        "grid-row" => {
            to.row_start = from.row_start.clone();
            to.row_end = from.row_end.clone();
        }
        "grid-column" => {
            to.column_start = from.column_start.clone();
            to.column_end = from.column_end.clone();
        }
        _ => {
            to.row_start = from.row_start.clone();
            to.row_end = from.row_end.clone();
            to.column_start = from.column_start.clone();
            to.column_end = from.column_end.clone();
        }
    }
    true
}

/// Applies a grid declaration; `None` when the value is invalid.
pub fn apply(style: &mut Style, units: Units, name: &str, value: &[Tok]) -> Option<()> {
    match name {
        "grid-template-columns" => {
            let list = track_list(value, units, true)?;
            grid_mut(style).template_columns = list;
        }
        "grid-template-rows" => {
            let list = track_list(value, units, true)?;
            grid_mut(style).template_rows = list;
        }
        "grid-template-areas" => {
            let (areas, rows, columns) = template_areas(&words(value))?;
            let grid = grid_mut(style);
            grid.areas = areas;
            grid.area_rows = rows;
            grid.area_columns = columns;
        }
        "grid-template" => {
            let template = grid_template(value, units)?;
            template.store(grid_mut(style));
        }
        "grid" => grid_shorthand(style, units, value)?,
        "grid-auto-columns" => grid_mut(style).auto_columns = auto_tracks(&words(value), units)?,
        "grid-auto-rows" => grid_mut(style).auto_rows = auto_tracks(&words(value), units)?,
        "grid-auto-flow" => {
            let (column, dense) = auto_flow(&words(value))?;
            let grid = grid_mut(style);
            grid.flow_column = column;
            grid.dense = dense;
        }
        "grid-row-start" => grid_mut(style).row_start = grid_line(&words(value))?,
        "grid-row-end" => grid_mut(style).row_end = grid_line(&words(value))?,
        "grid-column-start" => grid_mut(style).column_start = grid_line(&words(value))?,
        "grid-column-end" => grid_mut(style).column_end = grid_line(&words(value))?,
        "grid-row" | "grid-column" => {
            let lines = slash_lines(value, 2)?;
            let start = lines[0].clone();
            let end = lines.get(1).cloned().unwrap_or_else(|| implied(&start));
            let grid = grid_mut(style);
            if name == "grid-row" {
                grid.row_start = start;
                grid.row_end = end;
            } else {
                grid.column_start = start;
                grid.column_end = end;
            }
        }
        "grid-area" => {
            // row-start / column-start / row-end / column-end; an omitted
            // value repeats a custom identifier and is `auto` otherwise.
            let lines = slash_lines(value, 4)?;
            let row_start = lines[0].clone();
            let column_start = lines.get(1).cloned().unwrap_or_else(|| implied(&row_start));
            let row_end = lines.get(2).cloned().unwrap_or_else(|| implied(&row_start));
            let column_end = lines
                .get(3)
                .cloned()
                .unwrap_or_else(|| implied(&column_start));
            let grid = grid_mut(style);
            grid.row_start = row_start;
            grid.column_start = column_start;
            grid.row_end = row_end;
            grid.column_end = column_end;
        }
        _ => return None,
    }
    Some(())
}

fn words(value: &[Tok]) -> Vec<&Tok> {
    value.iter().filter(|t| **t != Tok::Whitespace).collect()
}

fn split_slash(value: &[Tok]) -> Vec<&[Tok]> {
    value
        .split(|t| *t == Tok::Delim('/'))
        .map(syntax::trim)
        .collect()
}

fn track_breadth(tok: &Tok, units: Units) -> Option<TrackBreadth> {
    match tok {
        Tok::Ident(word) => Some(match word.to_ascii_lowercase().as_str() {
            "auto" => TrackBreadth::Auto,
            "min-content" => TrackBreadth::MinContent,
            "max-content" => TrackBreadth::MaxContent,
            _ => return None,
        }),
        Tok::Dimension(value, unit) if unit == "fr" => {
            (*value >= 0.0).then_some(TrackBreadth::Fr(*value))
        }
        _ => non_negative(tok, units).map(TrackBreadth::Length),
    }
}

/// `<length-percentage [0,∞]>`.
fn non_negative(tok: &Tok, units: Units) -> Option<Len> {
    let length = values::length_pct(tok, units)?;
    // A math function is never out of range at parse time: its result is
    // clamped when it is used (CSS Values 4 §10.12), as the layout does.
    if matches!(tok, Tok::Function(..)) {
        return Some(length);
    }
    // Probing with a positive base tells the sign of lengths and
    // percentages alike without looking inside `Len`.
    length
        .resolve(1.0)
        .is_none_or(|v| v >= 0.0)
        .then_some(length)
}

fn track_size(tok: &Tok, units: Units) -> Option<TrackSize> {
    match tok {
        Tok::Function(name, args) if name == "minmax" => {
            let parts = syntax::split_commas(args);
            let [min, max] = parts.as_slice() else {
                return None;
            };
            let ([min], [max]) = (syntax::trim(min), syntax::trim(max)) else {
                return None;
            };
            let min = track_breadth(min, units)?;
            // A flexible minimum is invalid (§7.2.4).
            if matches!(min, TrackBreadth::Fr(_)) {
                return None;
            }
            Some(TrackSize::MinMax(min, track_breadth(max, units)?))
        }
        Tok::Function(name, args) if name == "fit-content" => {
            let [limit] = syntax::trim(args) else {
                return None;
            };
            non_negative(limit, units).map(TrackSize::FitContent)
        }
        _ => Some(match track_breadth(tok, units)? {
            // `<flex>` alone is `minmax(auto, <flex>)`.
            flex @ TrackBreadth::Fr(_) => TrackSize::MinMax(TrackBreadth::Auto, flex),
            breadth => TrackSize::MinMax(breadth, breadth),
        }),
    }
}

/// `[<line-names>]`: the names inside a bracketed block.
fn line_names(tok: &Tok) -> Option<Vec<String>> {
    let Tok::Block('[', inner) = tok else {
        return None;
    };
    words(inner)
        .into_iter()
        .map(|t| match t.as_ident()? {
            name if name.eq_ignore_ascii_case("span") || name.eq_ignore_ascii_case("auto") => None,
            name => Some(name.to_string()),
        })
        .collect()
}

fn count_tracks(items: &[TrackItem]) -> usize {
    items
        .iter()
        .filter(|item| !matches!(item, TrackItem::Line(_)))
        .count()
}

/// `none | <track-list> | <auto-track-list>` (§7.2).
fn track_list(value: &[Tok], units: Units, allow_auto_repeat: bool) -> Option<Vec<TrackItem>> {
    let tokens = words(value);
    if let [tok] = tokens.as_slice()
        && tok.is_ident("none")
    {
        return Some(Vec::new());
    }
    let mut items = Vec::new();
    let mut has_auto_repeat = false;
    for tok in tokens {
        match tok {
            Tok::Block('[', _) => items.extend(line_names(tok)?.into_iter().map(TrackItem::Line)),
            Tok::Function(name, args) if name == "repeat" => {
                let comma = args.iter().position(|t| *t == Tok::Comma)?;
                let [count] = syntax::trim(&args[..comma]) else {
                    return None;
                };
                let body = track_list(&args[comma + 1..], units, false)?;
                let tracks = count_tracks(&body);
                if tracks == 0 {
                    return None;
                }
                match count {
                    Tok::Number(n) if *n >= 1.0 && n.fract() == 0.0 => {
                        if *n as usize * tracks > MAX_LINE as usize {
                            diag::warn(format!(
                                "repeat() producing more than {MAX_LINE} tracks was ignored"
                            ));
                            return None;
                        }
                        for _ in 0..*n as usize {
                            items.extend(body.iter().cloned());
                        }
                    }
                    Tok::Ident(word)
                        if word.eq_ignore_ascii_case("auto-fill")
                            || word.eq_ignore_ascii_case("auto-fit") =>
                    {
                        // One automatic repetition per list, never nested (§7.2.3).
                        if !allow_auto_repeat || has_auto_repeat {
                            return None;
                        }
                        has_auto_repeat = true;
                        items.push(TrackItem::AutoRepeat {
                            fit: word.eq_ignore_ascii_case("auto-fit"),
                            items: body,
                        });
                    }
                    _ => return None,
                }
            }
            Tok::Ident(word)
                if word.eq_ignore_ascii_case("subgrid") || word.eq_ignore_ascii_case("masonry") =>
            {
                diag::warn(format!(
                    "`{}` track lists are not supported; the declaration was ignored",
                    word.to_ascii_lowercase()
                ));
                return None;
            }
            _ => items.push(TrackItem::Track(track_size(tok, units)?)),
        }
    }
    (count_tracks(&items) > 0).then_some(items)
}

/// `<track-size>+` for `grid-auto-rows` / `grid-auto-columns`.
fn auto_tracks(tokens: &[&Tok], units: Units) -> Option<Vec<TrackSize>> {
    if tokens.is_empty() {
        return None;
    }
    tokens.iter().map(|tok| track_size(tok, units)).collect()
}

fn auto_flow(tokens: &[&Tok]) -> Option<(bool, bool)> {
    let mut column = None;
    let mut dense = false;
    for tok in tokens {
        match tok.as_ident()?.to_ascii_lowercase().as_str() {
            "row" if column.is_none() => column = Some(false),
            "column" if column.is_none() => column = Some(true),
            "dense" if !dense => dense = true,
            _ => return None,
        }
    }
    (!tokens.is_empty()).then_some((column.unwrap_or(false), dense))
}

/// `none | <string>+`: returns the areas with the row and column counts.
fn template_areas(tokens: &[&Tok]) -> Option<(Vec<NamedArea>, usize, usize)> {
    if let [tok] = tokens
        && tok.is_ident("none")
    {
        return Some((Vec::new(), 0, 0));
    }
    let mut areas: Vec<(NamedArea, usize)> = Vec::new();
    let mut columns = 0;
    for (row, tok) in tokens.iter().enumerate() {
        let Tok::Str(line) = tok else {
            return None;
        };
        let cells: Vec<&str> = line.split_whitespace().collect();
        if cells.is_empty() || (row > 0 && cells.len() != columns) {
            return None;
        }
        columns = cells.len();
        for (column, cell) in cells.into_iter().enumerate() {
            // A run of dots is a null cell.
            if cell.chars().all(|c| c == '.') {
                continue;
            }
            match areas.iter_mut().find(|(area, _)| area.name == cell) {
                Some((area, cells)) => {
                    area.rows = (area.rows.0.min(row), area.rows.1.max(row + 1));
                    area.columns = (area.columns.0.min(column), area.columns.1.max(column + 1));
                    *cells += 1;
                }
                None => areas.push((
                    NamedArea {
                        name: cell.to_string(),
                        rows: (row, row + 1),
                        columns: (column, column + 1),
                    },
                    1,
                )),
            }
        }
    }
    if tokens.is_empty() {
        return None;
    }
    // Every area must be one filled rectangle.
    let rectangular = areas.iter().all(|(area, cells)| {
        (area.rows.1 - area.rows.0) * (area.columns.1 - area.columns.0) == *cells
    });
    if !rectangular {
        return None;
    }
    Some((
        areas.into_iter().map(|(area, _)| area).collect(),
        tokens.len(),
        columns,
    ))
}

struct Template {
    rows: Vec<TrackItem>,
    columns: Vec<TrackItem>,
    areas: Vec<NamedArea>,
    area_rows: usize,
    area_columns: usize,
}

impl Template {
    fn store(self, grid: &mut GridStyle) {
        grid.template_rows = self.rows;
        grid.template_columns = self.columns;
        grid.areas = self.areas;
        grid.area_rows = self.area_rows;
        grid.area_columns = self.area_columns;
    }
}

/// The `grid-template` shorthand (§7.4): `none`, `<rows> / <columns>`, or
/// area strings with their row sizes, optionally followed by `/ <columns>`.
fn grid_template(value: &[Tok], units: Units) -> Option<Template> {
    let none = Template {
        rows: Vec::new(),
        columns: Vec::new(),
        areas: Vec::new(),
        area_rows: 0,
        area_columns: 0,
    };
    if let [tok] = value
        && tok.is_ident("none")
    {
        return Some(none);
    }
    let parts = split_slash(value);
    if !value.iter().any(|t| matches!(t, Tok::Str(_))) {
        let [rows, columns] = parts.as_slice() else {
            return None;
        };
        return Some(Template {
            rows: track_list(rows, units, true)?,
            columns: track_list(columns, units, true)?,
            ..none
        });
    }
    let (strings_part, columns) = match parts.as_slice() {
        [strings] => (strings, Vec::new()),
        // The columns of this form are an explicit list: no `repeat()`.
        [strings, columns]
            if !columns
                .iter()
                .any(|t| matches!(t, Tok::Function(name, _) if name == "repeat")) =>
        {
            (strings, track_list(columns, units, false)?)
        }
        _ => return None,
    };
    let mut rows = Vec::new();
    let mut strings = Vec::new();
    // A string was read and its row size is still to come.
    let mut open = false;
    for tok in words(strings_part) {
        match tok {
            Tok::Str(_) => {
                if open {
                    rows.push(TrackItem::Track(TrackSize::AUTO));
                }
                strings.push(tok);
                open = true;
            }
            Tok::Block('[', _) => {
                if open {
                    rows.push(TrackItem::Track(TrackSize::AUTO));
                    open = false;
                }
                rows.extend(line_names(tok)?.into_iter().map(TrackItem::Line));
            }
            _ if open => {
                rows.push(TrackItem::Track(track_size(tok, units)?));
                open = false;
            }
            _ => return None,
        }
    }
    if open {
        rows.push(TrackItem::Track(TrackSize::AUTO));
    }
    let (areas, area_rows, area_columns) = template_areas(&strings)?;
    Some(Template {
        rows,
        columns,
        areas,
        area_rows,
        area_columns,
    })
}

/// The `grid` shorthand (§7.8): a `grid-template` value, or one axis as a
/// template and the other as `auto-flow [dense] <auto-tracks>`.
fn grid_shorthand(style: &mut Style, units: Units, value: &[Tok]) -> Option<()> {
    let is_auto_flow = |part: &[Tok]| part.iter().any(|t| t.is_ident("auto-flow"));
    let parts = split_slash(value);
    let auto_side = parts.iter().position(|part| is_auto_flow(part));
    let Some(auto_side) = auto_side else {
        let template = grid_template(value, units)?;
        let grid = grid_mut(style);
        template.store(grid);
        grid.auto_rows = Vec::new();
        grid.auto_columns = Vec::new();
        grid.flow_column = false;
        grid.dense = false;
        return Some(());
    };
    let [first, second] = parts.as_slice() else {
        return None;
    };
    let (flow, template) = if auto_side == 0 {
        (first, second)
    } else {
        (second, first)
    };
    let mut tokens = words(flow);
    if !tokens.first()?.is_ident("auto-flow") {
        return None;
    }
    tokens.remove(0);
    let dense = tokens.first().is_some_and(|t| t.is_ident("dense"));
    if dense {
        tokens.remove(0);
    }
    let auto = if tokens.is_empty() {
        Vec::new()
    } else {
        auto_tracks(&tokens, units)?
    };
    let template = track_list(template, units, true)?;
    let grid = grid_mut(style);
    grid.areas = Vec::new();
    grid.area_rows = 0;
    grid.area_columns = 0;
    grid.dense = dense;
    if auto_side == 0 {
        // `auto-flow ... / <columns>`: rows are generated.
        grid.flow_column = false;
        grid.template_rows = Vec::new();
        grid.template_columns = template;
        grid.auto_rows = auto;
        grid.auto_columns = Vec::new();
    } else {
        grid.flow_column = true;
        grid.template_rows = template;
        grid.template_columns = Vec::new();
        grid.auto_columns = auto;
        grid.auto_rows = Vec::new();
    }
    Some(())
}

/// `<grid-line>` (§8.3).
fn grid_line(tokens: &[&Tok]) -> Option<GridLine> {
    let integer = |tok: &Tok| match tok {
        Tok::Number(n) if n.fract() == 0.0 && *n != 0.0 => {
            Some((*n as i32).clamp(-MAX_LINE, MAX_LINE))
        }
        _ => None,
    };
    let name = |tok: &Tok| match tok.as_ident()? {
        word if word.eq_ignore_ascii_case("span") || word.eq_ignore_ascii_case("auto") => None,
        word => Some(word.to_string()),
    };
    if let [tok] = tokens
        && tok.is_ident("auto")
    {
        return Some(GridLine::Auto);
    }
    if let Some(at) = tokens.iter().position(|t| t.is_ident("span")) {
        let rest: Vec<&Tok> = tokens
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != at)
            .map(|(_, t)| *t)
            .collect();
        return match rest.as_slice() {
            [count] if integer(count).is_some() => {
                Some(GridLine::Span(integer(count).filter(|n| *n > 0)? as u32))
            }
            [ident] => Some(GridLine::SpanNamed(name(ident)?, 1)),
            [a, b] => {
                let (count, ident) = match (integer(a), integer(b)) {
                    (Some(n), None) => (n, name(b)?),
                    (None, Some(n)) => (n, name(a)?),
                    _ => return None,
                };
                (count > 0).then_some(GridLine::SpanNamed(ident, count as u32))
            }
            _ => None,
        };
    }
    match tokens {
        [tok] => match integer(tok) {
            Some(n) => Some(GridLine::Line(n)),
            None => Some(GridLine::Named(name(tok)?, None)),
        },
        [a, b] => match (integer(a), integer(b)) {
            (Some(n), None) => Some(GridLine::Named(name(b)?, Some(n))),
            (None, Some(n)) => Some(GridLine::Named(name(a)?, Some(n))),
            _ => None,
        },
        _ => None,
    }
}

/// One to `max` grid lines separated by slashes.
fn slash_lines(value: &[Tok], max: usize) -> Option<Vec<GridLine>> {
    let parts = split_slash(value);
    if parts.is_empty() || parts.len() > max {
        return None;
    }
    parts.iter().map(|part| grid_line(&words(part))).collect()
}

/// The value an omitted line of a placement shorthand takes (§8.4).
fn implied(line: &GridLine) -> GridLine {
    match line {
        GridLine::Named(name, None) => GridLine::Named(name.clone(), None),
        _ => GridLine::Auto,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNITS: Units = Units {
        em: 10.0,
        rem: 10.0,
    };

    fn grid(declarations: &[(&str, &str)]) -> GridStyle {
        let mut style = Style::default();
        for (name, value) in declarations {
            let tokens = syntax::parse(value);
            assert!(
                apply(&mut style, UNITS, name, syntax::trim(&tokens)).is_some(),
                "`{name}: {value}` should be valid"
            );
        }
        style.grid.as_deref().cloned().unwrap_or_default()
    }

    fn invalid(name: &str, value: &str) -> bool {
        let tokens = syntax::parse(value);
        apply(&mut Style::default(), UNITS, name, syntax::trim(&tokens)).is_none()
    }

    fn fixed(pt: f32) -> TrackItem {
        let length = TrackBreadth::Length(Len::Abs(pt));
        TrackItem::Track(TrackSize::MinMax(length, length))
    }

    fn fr(factor: f32) -> TrackItem {
        TrackItem::Track(TrackSize::MinMax(
            TrackBreadth::Auto,
            TrackBreadth::Fr(factor),
        ))
    }

    #[test]
    fn parses_track_lists() {
        let g = grid(&[(
            "grid-template-columns",
            "[full-start] 100pt [content-start] 1fr minmax(2em, max-content) fit-content(50%) auto [full-end]",
        )]);
        assert_eq!(
            g.template_columns,
            vec![
                TrackItem::Line("full-start".into()),
                fixed(100.0),
                TrackItem::Line("content-start".into()),
                fr(1.0),
                TrackItem::Track(TrackSize::MinMax(
                    TrackBreadth::Length(Len::Abs(20.0)),
                    TrackBreadth::MaxContent
                )),
                TrackItem::Track(TrackSize::FitContent(Len::Pct(0.5))),
                TrackItem::Track(TrackSize::AUTO),
                TrackItem::Line("full-end".into()),
            ]
        );
        assert!(
            grid(&[("grid-template-rows", "none")])
                .template_rows
                .is_empty()
        );
    }

    #[test]
    fn expands_fixed_repetitions_and_keeps_automatic_ones() {
        let g = grid(&[("grid-template-columns", "repeat(2, [a] 10pt 2fr) 30pt")]);
        assert_eq!(
            g.template_columns,
            vec![
                TrackItem::Line("a".into()),
                fixed(10.0),
                fr(2.0),
                TrackItem::Line("a".into()),
                fixed(10.0),
                fr(2.0),
                fixed(30.0),
            ]
        );
        let g = grid(&[(
            "grid-template-columns",
            "10pt repeat(auto-fit, minmax(50pt, 1fr))",
        )]);
        assert_eq!(
            g.template_columns,
            vec![
                fixed(10.0),
                TrackItem::AutoRepeat {
                    fit: true,
                    items: vec![TrackItem::Track(TrackSize::MinMax(
                        TrackBreadth::Length(Len::Abs(50.0)),
                        TrackBreadth::Fr(1.0)
                    ))],
                },
            ]
        );
    }

    #[test]
    fn rejects_invalid_track_lists() {
        assert!(invalid("grid-template-columns", "minmax(1fr, 10pt)"));
        assert!(invalid("grid-template-columns", "[only-names]"));
        assert!(invalid("grid-template-columns", "repeat(0, 10pt)"));
        assert!(invalid(
            "grid-template-columns",
            "repeat(auto-fill, 10pt) repeat(auto-fit, 10pt)"
        ));
        assert!(invalid(
            "grid-template-columns",
            "repeat(2, repeat(auto-fill, 10pt))"
        ));
        assert!(invalid("grid-template-columns", "10pt banana"));
        assert!(invalid("grid-template-columns", "-10pt 1fr"));
        assert!(invalid("grid-template-columns", "fit-content(-5%)"));
        assert!(invalid("grid-auto-flow", "row column"));
    }

    #[test]
    fn parses_template_areas() {
        let g = grid(&[("grid-template-areas", "'head head' 'side main' '. main'")]);
        assert_eq!((g.area_rows, g.area_columns), (3, 2));
        assert_eq!(
            g.areas,
            vec![
                NamedArea {
                    name: "head".into(),
                    rows: (0, 1),
                    columns: (0, 2)
                },
                NamedArea {
                    name: "side".into(),
                    rows: (1, 2),
                    columns: (0, 1)
                },
                NamedArea {
                    name: "main".into(),
                    rows: (1, 3),
                    columns: (1, 2)
                },
            ]
        );
        // Not a rectangle, and rows of unequal length.
        assert!(invalid("grid-template-areas", "'a a' 'a b'"));
        assert!(invalid("grid-template-areas", "'a a' 'b'"));
    }

    #[test]
    fn parses_placement() {
        let g = grid(&[("grid-column", "2 / span 3"), ("grid-row", "-1")]);
        assert_eq!(g.column_start, GridLine::Line(2));
        assert_eq!(g.column_end, GridLine::Span(3));
        assert_eq!(g.row_start, GridLine::Line(-1));
        assert_eq!(g.row_end, GridLine::Auto);

        let g = grid(&[("grid-area", "main")]);
        let main = GridLine::Named("main".into(), None);
        assert_eq!(
            [&g.row_start, &g.column_start, &g.row_end, &g.column_end],
            [&main; 4]
        );

        let g = grid(&[("grid-area", "1 / 2 / span 2 / col 3")]);
        assert_eq!(g.row_start, GridLine::Line(1));
        assert_eq!(g.column_start, GridLine::Line(2));
        assert_eq!(g.row_end, GridLine::Span(2));
        assert_eq!(g.column_end, GridLine::Named("col".into(), Some(3)));

        let g = grid(&[("grid-column-start", "span gutter 2")]);
        assert_eq!(g.column_start, GridLine::SpanNamed("gutter".into(), 2));
        assert!(invalid("grid-row-start", "0"));
        assert!(invalid("grid-row-start", "span -1"));
        assert!(invalid("grid-row", "1 / 2 / 3"));
    }

    #[test]
    fn parses_the_template_shorthands() {
        let g = grid(&[("grid-template", "10pt 20pt / 1fr 2fr")]);
        assert_eq!(g.template_rows, vec![fixed(10.0), fixed(20.0)]);
        assert_eq!(g.template_columns, vec![fr(1.0), fr(2.0)]);

        let g = grid(&[(
            "grid-template",
            "[top] 'a b' 30pt [middle] 'c c' [bottom] / 1fr 40pt",
        )]);
        assert_eq!(
            g.template_rows,
            vec![
                TrackItem::Line("top".into()),
                fixed(30.0),
                TrackItem::Line("middle".into()),
                TrackItem::Track(TrackSize::AUTO),
                TrackItem::Line("bottom".into()),
            ]
        );
        assert_eq!(g.template_columns, vec![fr(1.0), fixed(40.0)]);
        assert_eq!((g.area_rows, g.area_columns, g.areas.len()), (2, 2, 3));

        let g = grid(&[
            ("grid-auto-rows", "5pt"),
            ("grid", "auto-flow dense 20pt / 1fr 1fr"),
        ]);
        assert!(g.dense && !g.flow_column);
        assert_eq!(g.auto_rows.len(), 1);
        assert_eq!(g.template_columns, vec![fr(1.0), fr(1.0)]);

        let g = grid(&[("grid", "10pt / auto-flow 30pt")]);
        assert!(g.flow_column);
        assert_eq!(g.template_rows, vec![fixed(10.0)]);
        assert_eq!(g.auto_columns.len(), 1);
    }

    #[test]
    fn copies_grid_properties() {
        let mut source = Style::default();
        let tokens = syntax::parse("1 / 3");
        apply(&mut source, UNITS, "grid-column", &tokens).unwrap();
        let mut style = Style::default();
        assert!(copy(&mut style, &source, "grid-column"));
        assert_eq!(style.grid.as_ref().unwrap().column_end, GridLine::Line(3));
        // `initial` on a style without grid properties stays allocation-free.
        let mut plain = Style::default();
        assert!(copy(&mut plain, &Style::default(), "grid-area"));
        assert!(plain.grid.is_none());
        assert!(!copy(&mut plain, &source, "color"));
    }
}
