//! Table layout: grid construction, fixed and automatic column sizing, row
//! sizing, and fragments structured so that pagination can break between
//! rows and repeat header groups.

use std::collections::HashMap;
use std::rc::Rc;

use super::{BreakInfo, Constraint, Ctx, Edges, FragKind, Fragment, Laid, Margin, WidthMode};
use crate::boxes::{BoxKind, BoxNode, GroupKind, TableBox};
use crate::style::*;

struct Cell<'a> {
    node: &'a BoxNode,
    row: usize,
    column: usize,
    colspan: usize,
    rowspan: usize,
    /// Style with collapsed borders resolved.
    style: Rc<Style>,
}

struct Grid<'a> {
    cells: Vec<Cell<'a>>,
    columns: usize,
    /// `(group index, row node)` for each grid row.
    rows: Vec<(usize, &'a BoxNode)>,
    /// Under the collapsing model, the border-only boxes drawing resolved
    /// borders in slots no cell covers: `(row, column, style)`.
    holes: Vec<(usize, usize, Rc<Style>)>,
}

fn build_grid<'a>(table: &'a BoxNode) -> Grid<'a> {
    let mut cells = Vec::new();
    let mut rows = Vec::new();
    let mut columns = 0usize;
    // Slots still covered by a row-spanning cell from an earlier row.
    let mut occupied: Vec<usize> = Vec::new();
    for (group_index, group) in table.children.iter().enumerate() {
        // Row spans do not cross row groups.
        occupied.iter_mut().for_each(|o| *o = 0);
        for row in &group.children {
            let row_index = rows.len();
            rows.push((group_index, row));
            let mut column = 0usize;
            for cell in &row.children {
                let BoxKind::Cell { colspan, rowspan } = cell.kind else {
                    continue;
                };
                while occupied.get(column).copied().unwrap_or(0) > 0 {
                    column += 1;
                }
                if occupied.len() < column + colspan {
                    occupied.resize(column + colspan, 0);
                }
                for slot in &mut occupied[column..column + colspan] {
                    *slot = rowspan;
                }
                cells.push(Cell {
                    node: cell,
                    row: row_index,
                    column,
                    colspan,
                    rowspan,
                    style: cell.style.clone(),
                });
                column += colspan;
                columns = columns.max(column);
            }
            for slot in &mut occupied {
                *slot = slot.saturating_sub(1);
            }
        }
    }
    // In a right-to-left table the first column is on the right: the grid
    // is kept in physical order, so that widths, borders and positions need
    // no further mirroring.
    if table.style.direction == Direction::Rtl {
        for cell in &mut cells {
            cell.column = columns - cell.column - cell.colspan;
        }
    }
    Grid {
        cells,
        columns,
        rows,
        holes: Vec::new(),
    }
}

/// One side of a box taking part in the collapsing border resolution.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Owner {
    /// A side of a cell: `(cell index, edge)`.
    Cell(usize, usize),
    /// A side of the grid slot `(row, column)` that no cell covers.
    Hole(usize, usize, usize),
}

impl Owner {
    fn edge(self) -> usize {
        match self {
            Owner::Cell(_, edge) | Owner::Hole(_, _, edge) => edge,
        }
    }

    fn is_cell(self) -> bool {
        matches!(self, Owner::Cell(..))
    }

    /// Whether the side is the bottom or right one: the cell above or to
    /// the left of the line it lies on.
    fn is_first(self) -> bool {
        matches!(self.edge(), BOTTOM | RIGHT)
    }
}

/// A unit of a grid line: one column of a horizontal line, one row of a
/// vertical line. Border conflicts are resolved per segment.
struct Segment {
    /// The resolved border, `None` when nothing is drawn there.
    border: Option<BorderSide>,
    /// The sides along the segment on its first (above, left) and second
    /// (below, right) side; `None` outside the table.
    first: Option<Owner>,
    second: Option<Owner>,
}

/// In the collapsing border model adjoining borders merge into one, chosen
/// by the conflict resolution of CSS 2.1 §17.6.2.1 among every box whose
/// border lies on that part of a grid line: the cells on both sides, the
/// rows and row groups, and the table, whose border is taken out of the
/// table box (see [`TableBox`](crate::boxes::TableBox)). Rows and row
/// groups draw nothing themselves in this model: their borders reach the
/// page through the cells. (`<col>` elements only declare widths, so
/// columns take no part.)
///
/// The conflict is resolved per segment: one column of a horizontal line,
/// one row of a vertical line. Each resolved border is then drawn, whole,
/// by one cell side inside the cell grid (or by a border-only box in a slot
/// no cell covers), and the other sides along it draw nothing. A cell draws
/// one border per side, so a side draws only when every segment along it
/// resolved to the same border. Sides take their segments in this order:
/// the cell above or to the left when it has a border of its own, then the
/// cell below or to the right when it does, then the same two without, then
/// empty slots, which keeps the drawing cell where it was when cells alone
/// conflict. A side over segments that resolved differently, such as the
/// bottom of a cell spanning two columns above cells with different
/// borders, leaves them to the sides across the line. When no side can take
/// a segment (two spanning cells offset over each other, or a row-spanning
/// cell on the table's edge between rows with different borders), a side
/// along it draws that segment's border over its whole length.
///
/// The whole border is inside the cell grid, which is also where WeasyPrint
/// paints the outer borders: it gives the table half of the widest outer
/// border and paints each border centered on the grid line.
fn collapse_borders(grid: &mut Grid<'_>, table: &BoxNode) {
    let segments = segments(grid, table);

    // The segments along each side, sides in the order they appear.
    let mut along: Vec<(Owner, Vec<usize>)> = Vec::new();
    let mut position: HashMap<Owner, usize> = HashMap::new();
    for (index, segment) in segments.iter().enumerate() {
        for owner in [segment.first, segment.second].into_iter().flatten() {
            let at = *position.entry(owner).or_insert_with(|| {
                along.push((owner, Vec::new()));
                along.len() - 1
            });
            along[at].1.push(index);
        }
    }
    let own_width = |owner: Owner| match owner {
        Owner::Cell(index, edge) => grid.cells[index].style.border(edge),
        Owner::Hole(..) => 0.0,
    };

    // ---- which side draws each segment ----
    let mut drawn = vec![false; segments.len()];
    // The sides that draw, with their border; looked up by side through
    // `drawer`, as a long table has hundreds of thousands of them.
    let mut draws: Vec<(Owner, BorderSide)> = Vec::new();
    let mut drawer: HashMap<Owner, usize> = HashMap::new();
    let passes: [&dyn Fn(Owner) -> bool; 5] = [
        &|o| o.is_cell() && o.is_first() && own_width(o) > 0.0,
        &|o| o.is_cell() && !o.is_first() && own_width(o) > 0.0,
        &|o| o.is_cell() && o.is_first(),
        &|o| o.is_cell() && !o.is_first(),
        &|o| !o.is_cell(),
    ];
    for eligible in passes {
        for (owner, indices) in &along {
            if !eligible(*owner) || indices.iter().any(|&i| drawn[i]) {
                continue;
            }
            let Some(border) = segments[indices[0]].border else {
                continue;
            };
            if indices.iter().all(|&i| segments[i].border == Some(border)) {
                indices.iter().for_each(|&i| drawn[i] = true);
                drawer.insert(*owner, draws.len());
                draws.push((*owner, border));
            }
        }
    }
    for (index, segment) in segments.iter().enumerate() {
        let Some(border) = segment.border else {
            continue;
        };
        if drawn[index] {
            continue;
        }
        let candidates = [segment.first, segment.second].into_iter().flatten();
        let owner = candidates
            .clone()
            .find(|o| o.is_cell() && !drawer.contains_key(o))
            .or_else(|| candidates.clone().next())
            .expect("a segment lies along at least one side");
        for &i in &along[position[&owner]].1 {
            drawn[i] = true;
        }
        // A side drawing again draws this border instead: each side draws
        // once, and the application below does not depend on the order.
        match drawer.get(&owner) {
            Some(&at) => draws[at].1 = border,
            None => {
                drawer.insert(owner, draws.len());
                draws.push((owner, border));
            }
        }
    }

    // ---- apply ----
    for (owner, _) in &along {
        if let Owner::Cell(index, edge) = *owner
            && !drawer.contains_key(owner)
        {
            let own = grid.cells[index].style.border_side(edge);
            if own.used_width() > 0.0 {
                set_side(&mut grid.cells[index], edge, own.undrawn());
            }
        }
    }
    let mut holes: Vec<((usize, usize), Style)> = Vec::new();
    let mut hole_at: HashMap<(usize, usize), usize> = HashMap::new();
    for (owner, border) in draws {
        match owner {
            Owner::Cell(index, edge) => set_side(&mut grid.cells[index], edge, border),
            Owner::Hole(row, column, edge) => {
                let at = *hole_at.entry((row, column)).or_insert_with(|| {
                    let style = Style::anonymous(&table.style, Display::Block);
                    holes.push(((row, column), style));
                    holes.len() - 1
                });
                holes[at].1.set_border_side(edge, border);
            }
        }
    }
    holes.sort_by_key(|(slot, _)| *slot);
    grid.holes = holes
        .into_iter()
        .map(|((row, column), style)| (row, column, Rc::new(style)))
        .collect();
}

/// Every segment of the grid lines with its resolved border: the
/// horizontal lines top to bottom, then the vertical lines row by row.
fn segments(grid: &Grid<'_>, table: &BoxNode) -> Vec<Segment> {
    let rows = grid.rows.len();
    let columns = grid.columns;
    let table_border = table_box(table).collapsed_border.as_deref();
    let rtl = table.style.direction == Direction::Rtl;
    let mut slots: Vec<Vec<Option<usize>>> = vec![vec![None; columns]; rows];
    for (index, cell) in grid.cells.iter().enumerate() {
        let end_row = (cell.row + cell.rowspan).min(rows);
        let end_column = (cell.column + cell.colspan).min(columns);
        for row in &mut slots[cell.row..end_row] {
            row[cell.column..end_column].fill(Some(index));
        }
    }
    let group = |row: usize| &table.children[grid.rows[row].0].style;
    let first_of_group = |row: usize| row == 0 || grid.rows[row - 1].0 != grid.rows[row].0;
    let last_of_group = |row: usize| row + 1 == rows || grid.rows[row + 1].0 != grid.rows[row].0;
    let owner = |row: usize, column: usize, edge: usize| match slots[row][column] {
        Some(index) => Owner::Cell(index, edge),
        None => Owner::Hole(row, column, edge),
    };
    let cell_side = |owner: Option<Owner>| match owner {
        Some(Owner::Cell(index, edge)) => Some(grid.cells[index].style.border_side(edge)),
        _ => None,
    };
    let inside_one_cell = |a: Option<Owner>, b: Option<Owner>| matches!((a, b), (Some(Owner::Cell(a, _)), Some(Owner::Cell(b, _))) if a == b);

    let mut segments = Vec::new();
    // Line `h` is above row `h`. Borders are listed in priority order for
    // equal borders: cells, rows, row groups, the table; above first.
    for h in 0..=rows {
        for column in 0..columns {
            let first = (h > 0).then(|| owner(h - 1, column, BOTTOM));
            let second = (h < rows).then(|| owner(h, column, TOP));
            if inside_one_cell(first, second) {
                continue;
            }
            let mut sides: Vec<BorderSide> = Vec::new();
            sides.extend(cell_side(first));
            sides.extend(cell_side(second));
            if h > 0 {
                sides.push(grid.rows[h - 1].1.style.border_side(BOTTOM));
            }
            if h < rows {
                sides.push(grid.rows[h].1.style.border_side(TOP));
            }
            if h > 0 && last_of_group(h - 1) {
                sides.push(group(h - 1).border_side(BOTTOM));
            }
            if h < rows && first_of_group(h) {
                sides.push(group(h).border_side(TOP));
            }
            if let Some(border) = table_border {
                if h == 0 {
                    sides.push(border[TOP]);
                }
                if h == rows {
                    sides.push(border[BOTTOM]);
                }
            }
            segments.push(Segment {
                border: resolve(&sides),
                first,
                second,
            });
        }
    }
    // Line `v` is left of column `v`.
    for (row, (_, row_box)) in grid.rows.iter().enumerate() {
        for v in 0..=columns {
            let first = (v > 0).then(|| owner(row, v - 1, RIGHT));
            let second = (v < columns).then(|| owner(row, v, LEFT));
            if inside_one_cell(first, second) {
                continue;
            }
            // Between equal borders, the cell nearer the start of the row
            // wins (css-tables-3 §11.2): the left one, or the right one in a
            // right-to-left table.
            let (near, far) = if rtl {
                (second, first)
            } else {
                (first, second)
            };
            let mut sides: Vec<BorderSide> = Vec::new();
            sides.extend(cell_side(near));
            sides.extend(cell_side(far));
            for (on_line, edge) in [(v == 0, LEFT), (v == columns, RIGHT)] {
                if on_line {
                    sides.push(row_box.style.border_side(edge));
                    sides.push(group(row).border_side(edge));
                    sides.extend(table_border.map(|border| border[edge]));
                }
            }
            segments.push(Segment {
                border: resolve(&sides),
                first,
                second,
            });
        }
    }
    segments
}

/// The border resolved from the borders along one segment, given in
/// priority order for equal borders; `None` when nothing is drawn there.
fn resolve(sides: &[BorderSide]) -> Option<BorderSide> {
    let won = sides.iter().copied().reduce(winner)?;
    (won.used_width() > 0.0).then_some(won)
}

/// The border that wins a conflict (CSS 2.1 §17.6.2.1): `hidden` wins over
/// everything, then the wider border, then the style in the order double,
/// solid, dashed, dotted; `a` wins what remains.
fn winner(a: BorderSide, b: BorderSide) -> BorderSide {
    if a.style == BorderStyle::Hidden {
        return a;
    }
    if b.style == BorderStyle::Hidden {
        return b;
    }
    let (wa, wb) = (a.used_width(), b.used_width());
    if wa != wb {
        return if wb > wa { b } else { a };
    }
    let rank = |style: BorderStyle| match style {
        BorderStyle::Double => 4,
        BorderStyle::Solid => 3,
        BorderStyle::Dashed => 2,
        BorderStyle::Dotted => 1,
        BorderStyle::None | BorderStyle::Hidden => 0,
    };
    if rank(b.style) > rank(a.style) { b } else { a }
}

/// Gives a cell one side of its border, leaving the style shared when it
/// does not change.
fn set_side(cell: &mut Cell<'_>, edge: usize, side: BorderSide) {
    if cell.style.border_side(edge) == side {
        return;
    }
    let mut style = (*cell.style).clone();
    style.set_border_side(edge, side);
    cell.style = Rc::new(style);
}

struct Metrics {
    /// Border plus padding of the table box itself.
    edges: Edges,
    spacing: (f32, f32),
}

fn metrics(table: &BoxNode, cb_width: f32) -> Metrics {
    let style = &table.style;
    let mut edges = Edges::of(style, cb_width);
    let spacing = if style.border_collapse {
        // Padding does not apply to tables in the collapsing model.
        edges.padding = [0.0; 4];
        (0.0, 0.0)
    } else {
        style.border_spacing
    };
    Metrics { edges, spacing }
}

/// Min-content and max-content width of each column.
fn column_intrinsics<'a>(ctx: &Ctx<'a, '_>, grid: &Grid<'a>) -> (Vec<f32>, Vec<f32>) {
    let mut min = vec![0.0f32; grid.columns];
    let mut max = vec![0.0f32; grid.columns];
    let cell_sizes = |cell: &Cell<'a>| -> (f32, f32) {
        let (lo, hi) = ctx.intrinsic_content(cell.node);
        let e = Edges::of(&cell.style, 0.0);
        let inset = e.inset_x();
        match cell.style.width {
            Len::Abs(w) => {
                let content = match cell.style.box_sizing {
                    BoxSizing::BorderBox => (w - inset).max(0.0),
                    BoxSizing::ContentBox => w,
                };
                (lo.max(content) + inset, lo.max(content) + inset)
            }
            _ => (lo + inset, hi + inset),
        }
    };
    for cell in grid.cells.iter().filter(|c| c.colspan == 1) {
        let (lo, hi) = cell_sizes(cell);
        min[cell.column] = min[cell.column].max(lo);
        max[cell.column] = max[cell.column].max(hi);
    }
    // Spanning cells widen their columns evenly when they need more room.
    for cell in grid.cells.iter().filter(|c| c.colspan > 1) {
        let (lo, hi) = cell_sizes(cell);
        let range = cell.column..cell.column + cell.colspan;
        for (sizes, need) in [(&mut min, lo), (&mut max, hi)] {
            let have: f32 = sizes[range.clone()].iter().sum();
            if need > have {
                let add = (need - have) / cell.colspan as f32;
                sizes[range.clone()].iter_mut().for_each(|s| *s += add);
            }
        }
    }
    for column in 0..grid.columns {
        max[column] = max[column].max(min[column]);
    }
    (min, max)
}

/// Column widths for `table-layout: fixed`: declared columns, then the first
/// row's cells; the remaining columns share what is left.
fn fixed_columns(table: &BoxNode, grid: &Grid<'_>, declared: &[Len], area: f32) -> Vec<f32> {
    let mut widths: Vec<Option<f32>> = vec![None; grid.columns];
    // `<col>` elements are in source order, the grid in physical order.
    let rtl = table.style.direction == Direction::Rtl;
    for (column, len) in declared.iter().enumerate().take(grid.columns) {
        let column = if rtl {
            grid.columns - 1 - column
        } else {
            column
        };
        widths[column] = len.resolve(area).map(|w| w.max(0.0));
    }
    for cell in grid.cells.iter().filter(|c| c.row == 0) {
        let Some(specified) = cell.style.width.resolve(area) else {
            continue;
        };
        let e = Edges::of(&cell.style, area);
        let outer = match cell.style.box_sizing {
            BoxSizing::BorderBox => specified,
            BoxSizing::ContentBox => specified + e.inset_x(),
        };
        let share = outer / cell.colspan as f32;
        for slot in &mut widths[cell.column..cell.column + cell.colspan] {
            if slot.is_none() {
                *slot = Some(share);
            }
        }
    }
    let fixed: f32 = widths.iter().flatten().sum();
    let auto_count = widths.iter().filter(|w| w.is_none()).count();
    if auto_count > 0 {
        let share = ((area - fixed) / auto_count as f32).max(0.0);
        widths.into_iter().map(|w| w.unwrap_or(share)).collect()
    } else if fixed > 0.0 && fixed < area {
        // No flexible column: spread the remainder proportionally.
        widths
            .into_iter()
            .map(|w| w.unwrap_or(0.0) * area / fixed)
            .collect()
    } else {
        widths.into_iter().map(|w| w.unwrap_or(0.0)).collect()
    }
}

/// Column widths for the automatic table layout.
fn auto_columns(min: &[f32], max: &[f32], area: Option<f32>) -> Vec<f32> {
    let min_total: f32 = min.iter().sum();
    let max_total: f32 = max.iter().sum();
    match area {
        None => max.to_vec(),
        Some(area) if max_total <= area => {
            if max_total > 0.0 {
                max.iter().map(|m| m * area / max_total).collect()
            } else {
                vec![area / max.len().max(1) as f32; max.len()]
            }
        }
        Some(area) if min_total <= area => {
            let spread = max_total - min_total;
            let extra = area - min_total;
            min.iter()
                .zip(max)
                .map(|(lo, hi)| {
                    if spread > 0.0 {
                        lo + (hi - lo) * extra / spread
                    } else {
                        *lo
                    }
                })
                .collect()
        }
        Some(_) => min.to_vec(),
    }
}

fn table_box(table: &BoxNode) -> &TableBox {
    let BoxKind::Table(data) = &table.kind else {
        unreachable!("table layout called on a table box");
    };
    data
}

/// The cell grid of `table`, its borders collapsed when the table uses the
/// collapsing model.
fn grid_of(table: &BoxNode) -> Grid<'_> {
    let mut grid = build_grid(table);
    if table.style.border_collapse {
        collapse_borders(&mut grid, table);
    }
    grid
}

pub fn intrinsic<'a>(ctx: &Ctx<'a, '_>, table: &'a BoxNode) -> (f32, f32) {
    // Measured with the borders `layout` will use.
    let grid = grid_of(table);
    let m = metrics(table, 0.0);
    let (min, max) = column_intrinsics(ctx, &grid);
    let extra = m.spacing.0 * (grid.columns + 1) as f32;
    (
        min.iter().sum::<f32>() + extra,
        max.iter().sum::<f32>() + extra,
    )
}

pub fn layout<'a>(ctx: &Ctx<'a, '_>, table: &'a BoxNode, c: Constraint) -> Laid<'a> {
    let style = &table.style;
    let grid = grid_of(table);
    let m = metrics(table, c.cb_width);
    let mut edges = m.edges;
    let (sx, sy) = m.spacing;
    let spacing_total = sx * (grid.columns + 1) as f32;
    let declared = &table_box(table).columns;

    // ---- table and column widths ----
    let specified = match c.width {
        WidthMode::Exact(w) => Some(w),
        _ => style
            .width
            .resolve(c.cb_width)
            .map(|w| match style.box_sizing {
                BoxSizing::BorderBox => w,
                BoxSizing::ContentBox => w + edges.inset_x(),
            }),
    };
    let available = (c.cb_width - edges.margin_x()).max(0.0);
    let columns: Vec<f32> = if grid.columns == 0 {
        Vec::new()
    } else if let (true, Some(border_box)) = (style.table_layout_fixed, specified) {
        let area = (border_box - edges.inset_x() - spacing_total).max(0.0);
        fixed_columns(table, &grid, declared, area)
    } else {
        let (min, max) = column_intrinsics(ctx, &grid);
        match specified {
            Some(border_box) => {
                let area = (border_box - edges.inset_x() - spacing_total).max(0.0);
                auto_columns(&min, &max, Some(area.max(min.iter().sum())))
            }
            None => {
                // Shrink-to-fit: max-content when it fits, never below min-content.
                let area = (available - edges.inset_x() - spacing_total).max(0.0);
                if max.iter().sum::<f32>() <= area {
                    auto_columns(&min, &max, None)
                } else {
                    auto_columns(&min, &max, Some(area))
                }
            }
        }
    };
    let grid_width: f32 = columns.iter().sum::<f32>() + spacing_total;
    let table_width = specified.map_or(grid_width + edges.inset_x(), |w| {
        w.max(grid_width + edges.inset_x())
    });
    let inner_width = table_width - edges.inset_x();

    let free = c.cb_width - table_width - edges.margin_x();
    if free > 0.0 {
        match (edges.margin_auto[LEFT], edges.margin_auto[RIGHT]) {
            (true, true) => {
                edges.margin[LEFT] = free / 2.0;
                edges.margin[RIGHT] = free / 2.0;
            }
            (true, false) => edges.margin[LEFT] = free,
            (false, true) => edges.margin[RIGHT] = free,
            (false, false) => {}
        }
    }

    let column_x: Vec<f32> = columns
        .iter()
        .scan(sx, |x, w| {
            let start = *x;
            *x += w + sx;
            Some(start)
        })
        .collect();
    let span_width = |cell: &Cell<'_>| -> f32 {
        columns[cell.column..cell.column + cell.colspan]
            .iter()
            .sum::<f32>()
            + sx * (cell.colspan - 1) as f32
    };

    // ---- cells at their natural height ----
    let layout_cell = |cell: &Cell<'a>, height: Option<f32>| -> Fragment<'a> {
        let mut laid = ctx.layout_cell(cell.node, &cell.style, span_width(cell), height);
        laid.node = cell.node.node;
        laid
    };
    let mut cell_frags: Vec<Fragment<'a>> = grid
        .cells
        .iter()
        .map(|cell| layout_cell(cell, None))
        .collect();

    // ---- resolved borders in slots no cell covers ----
    let hole_borders = &grid.holes;

    // ---- row heights ----
    let mut row_heights = vec![0.0f32; grid.rows.len()];
    for (row, (_, node)) in grid.rows.iter().enumerate() {
        if let Some(h) = node.style.height.resolve(0.0) {
            row_heights[row] = h;
        }
    }
    for (cell, frag) in grid.cells.iter().zip(&cell_frags) {
        if cell.rowspan == 1 {
            let wanted = frag.h.max(cell.style.height.resolve(0.0).unwrap_or(0.0));
            row_heights[cell.row] = row_heights[cell.row].max(wanted);
        }
    }
    // Like an empty cell, a slot's border takes room in its row.
    for (row, _, edge) in hole_borders {
        row_heights[*row] = row_heights[*row].max(edge.border(TOP) + edge.border(BOTTOM));
    }
    for (cell, frag) in grid.cells.iter().zip(&cell_frags) {
        if cell.rowspan > 1 {
            let last = (cell.row + cell.rowspan).min(grid.rows.len());
            let have: f32 =
                row_heights[cell.row..last].iter().sum::<f32>() + sy * (last - cell.row - 1) as f32;
            if frag.h > have {
                row_heights[last - 1] += frag.h - have;
            }
        }
    }

    // ---- assemble groups, rows and cells ----
    // Rows and row groups never draw a border of their own. Under the
    // collapsing model theirs were resolved into the cells' borders; under
    // the separated model they have none (CSS 2.1 §17.6.1).
    let box_style = |own: &Rc<Style>| -> Rc<Style> {
        if own.border_style.iter().any(|s| *s != BorderStyle::None) {
            let mut stripped = (**own).clone();
            stripped.border_style = [BorderStyle::None; 4];
            Rc::new(stripped)
        } else {
            own.clone()
        }
    };
    let mut group_frags: Vec<Fragment<'a>> = Vec::new();
    let mut y = edges.content_top() + sy;
    let x0 = edges.content_left();
    let mut cell_iter = grid.cells.iter().zip(cell_frags.drain(..)).peekable();
    let mut row_index = 0usize;
    let mut header: Option<usize> = None;
    let mut footer: Option<usize> = None;
    for (group_index, group) in table.children.iter().enumerate() {
        let BoxKind::RowGroup(kind) = group.kind else {
            continue;
        };
        let mut group_frag = Fragment::new(
            FragKind::RowGroup,
            box_style(&group.style),
            inner_width,
            0.0,
        );
        group_frag.x = x0;
        group_frag.y = y;
        group_frag.node = group.node;
        let mut row_y = 0.0f32;
        for row in &group.children {
            let height = row_heights[row_index];
            let mut row_frag =
                Fragment::new(FragKind::Row, box_style(&row.style), inner_width, height);
            row_frag.y = row_y;
            row_frag.node = row.node;
            row_frag.brk = BreakInfo {
                before: row.style.break_before,
                after: row.style.break_after,
                avoid_inside: row.style.break_inside == Break::Avoid,
                // Rows split across pages, their cells breaking side by side.
                parallel: true,
                cohesive: true,
                ..BreakInfo::default()
            };
            while let Some((cell, _)) = cell_iter.peek() {
                if cell.row != row_index {
                    break;
                }
                let (cell, natural) = cell_iter.next().expect("peeked");
                let last = (cell.row + cell.rowspan).min(grid.rows.len());
                let full: f32 = row_heights[cell.row..last].iter().sum::<f32>()
                    + sy * (last - cell.row - 1) as f32;
                let mut frag = if (full - natural.h).abs() > super::EPSILON {
                    layout_cell(cell, Some(full))
                } else {
                    natural
                };
                frag.x = column_x[cell.column];
                frag.y = 0.0;
                row_frag.children.push(frag);
            }
            for (_, column, edge) in hole_borders.iter().filter(|(r, ..)| *r == row_index) {
                let mut frag = Fragment::new(FragKind::Box, edge.clone(), columns[*column], height);
                frag.x = column_x[*column];
                row_frag.children.push(frag);
            }
            group_frag.children.push(row_frag);
            row_y += height + sy;
            row_index += 1;
        }
        group_frag.h = (row_y - sy).max(0.0);
        if kind == GroupKind::Header && header.is_none() && table.children.len() > 1 {
            header = Some(group_frags.len());
            // Never strand the header from the first body row.
            group_frag.brk.after = Break::Avoid;
        }
        if kind == GroupKind::Footer && footer.is_none() && table.children.len() > 1 {
            footer = Some(group_frags.len());
        }
        group_frag.brk.avoid_inside = group.style.break_inside == Break::Avoid;
        let _ = group_index;
        if !group.children.is_empty() {
            y += group_frag.h + sy;
        }
        group_frags.push(group_frag);
    }
    let table_height = y + edges.padding[BOTTOM] + edges.border[BOTTOM];

    let mut frag = Fragment::new(
        FragKind::Table { header, footer },
        style.clone(),
        table_width,
        table_height,
    );
    frag.node = table.node;
    frag.margin_top = edges.margin[TOP];
    frag.children = group_frags;
    frag.brk = BreakInfo {
        before: style.break_before,
        after: style.break_after,
        avoid_inside: style.break_inside == Break::Avoid,
        monolithic: table.is_inline_level(),
        ..BreakInfo::default()
    };
    if style.is_positioned() {
        ctx.resolve_positioned(&mut frag, &edges);
    }
    Laid {
        frag,
        edges,
        top: Margin::of(edges.margin[TOP]),
        bottom: Margin::of(edges.margin[BOTTOM]),
        through: false,
        float_excess: 0.0,
    }
}

impl<'a> Ctx<'a, '_> {
    /// Lays out a table cell at an imposed border-box width and, once row
    /// heights are known, at an imposed height with its content aligned.
    fn layout_cell(
        &self,
        cell: &'a BoxNode,
        style: &Rc<Style>,
        width: f32,
        height: Option<f32>,
    ) -> Fragment<'a> {
        // Laid out with the collapsed-border style, not the box's own: the
        // column widths were measured with it, so the content box must be
        // computed from the same borders or text that fits would wrap.
        let laid = self.layout_container(
            cell,
            style,
            Constraint {
                cb_width: width,
                cb_height: None,
                width: WidthMode::Exact(width),
                height: None,
            },
        );
        let mut frag = laid.frag;
        if let Some(height) = height {
            let extra = height - frag.h;
            if extra > 0.0 {
                let shift = match style.vertical_align {
                    VAlign::Middle => extra / 2.0,
                    VAlign::Bottom => extra,
                    _ => 0.0,
                };
                if shift > 0.0 {
                    for child in &mut frag.children {
                        child.y += shift;
                    }
                    frag.brk.align_shift = shift;
                }
                frag.h = height;
            }
        }
        frag
    }
}
