//! Static CSS grid track sizing and area placement for the HyperFrames importer.
use super::{Rect, add, decimal_ratio, length, split_gap, sub};
use std::collections::{BTreeMap, BTreeSet};

const MAX_TRACKS: usize = 256;
const MAX_ITEMS: usize = 4096;
const SCALE: i128 = 1_000_000;

type Style = BTreeMap<String, String>;

#[derive(Clone, Copy)]
enum Track {
    Fixed(i64),
    Fraction(i128),
}

#[derive(Clone, Copy)]
struct Axis {
    start: Option<usize>,
    span: usize,
}

#[derive(Clone, Copy)]
struct Item {
    ordinal: usize,
    row: Axis,
    col: Axis,
}

fn tracks(raw: &str, basis: i64) -> Result<Vec<Track>, String> {
    fn parse(input: &str, basis: i64, out: &mut Vec<Track>, depth: usize) -> Result<(), String> {
        if depth > 4 {
            return Err("grid repeat nesting exceeds limit".into());
        }
        let mut rest = input.trim();
        while !rest.is_empty() {
            if let Some(body) = rest.strip_prefix("repeat(") {
                let mut level = 1usize;
                let mut end = None;
                for (i, byte) in body.bytes().enumerate() {
                    match byte {
                        b'(' => level += 1,
                        b')' => {
                            level -= 1;
                            if level == 0 {
                                end = Some(i);
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                let end = end.ok_or("unterminated grid repeat")?;
                let (count, pattern) = body[..end]
                    .split_once(',')
                    .ok_or("grid repeat requires a count and track list")?;
                let count: usize = count
                    .trim()
                    .parse()
                    .map_err(|_| "grid repeat count must be an integer")?;
                if count == 0 || count > MAX_TRACKS {
                    return Err("grid repeat count exceeds limit".into());
                }
                let mut part = Vec::new();
                parse(pattern, basis, &mut part, depth + 1)?;
                if part.is_empty()
                    || out
                        .len()
                        .checked_add(part.len().checked_mul(count).ok_or("grid track overflow")?)
                        .is_none_or(|n| n > MAX_TRACKS)
                {
                    return Err("grid track limit exceeded".into());
                }
                for _ in 0..count {
                    out.extend_from_slice(&part);
                }
                if body[end + 1..]
                    .chars()
                    .next()
                    .is_some_and(|c| !c.is_whitespace())
                {
                    return Err("grid separator required".into());
                }
                rest = body[end + 1..].trim_start();
            } else {
                let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
                let token = &rest[..end];
                let track = if let Some(fraction) = token.strip_suffix("fr") {
                    let (n, d) = decimal_ratio(fraction)?;
                    if n < 0 {
                        return Err("grid fraction cannot be negative".into());
                    }
                    Track::Fraction(n.checked_mul(SCALE / d).ok_or("grid fraction overflow")?)
                } else {
                    Track::Fixed(length(token, basis, "grid track", false)?)
                };
                out.push(track);
                if out.len() > MAX_TRACKS {
                    return Err("grid track limit exceeded".into());
                }
                rest = rest[end..].trim_start();
            }
        }
        Ok(())
    }
    let mut result = Vec::new();
    parse(raw, basis, &mut result, 0)?;
    if result.is_empty() {
        return Err("grid requires explicit track sizes".into());
    }
    Ok(result)
}

fn line(raw: &str, count: usize) -> Result<Option<usize>, String> {
    let raw = raw.trim();
    if raw == "auto" {
        return Ok(None);
    }
    let n: i64 = raw
        .parse()
        .map_err(|_| "grid lines require numeric indices")?;
    if n == 0 {
        return Err("grid line zero is invalid".into());
    }
    let position = if n > 0 {
        n - 1
    } else {
        i64::try_from(count).map_err(|_| "grid line overflow")? + 1 + n
    };
    if position < 0 || position > MAX_TRACKS as i64 {
        return Err("grid line outside supported range".into());
    }
    Ok(Some(position as usize))
}

fn span(raw: &str) -> Result<Option<usize>, String> {
    let Some(raw) = raw.trim().strip_prefix("span ") else {
        return Ok(None);
    };
    let n: usize = raw
        .trim()
        .parse()
        .map_err(|_| "grid span requires a positive integer")?;
    if n == 0 || n > MAX_TRACKS {
        return Err("grid span outside supported range".into());
    }
    Ok(Some(n))
}

fn axis(style: &Style, name: &str, count: usize) -> Result<Axis, String> {
    let start_name = format!("{name}-start");
    let end_name = format!("{name}-end");
    if style.contains_key(name)
        && (style.contains_key(&start_name) || style.contains_key(&end_name))
    {
        return Err(format!(
            "{name} shorthand combined with longhands is unsupported"
        ));
    }
    let (start, end) = if let Some(raw) = style.get(name) {
        let mut parts = raw.split('/');
        let first = parts.next().unwrap_or("auto");
        let second = parts.next().unwrap_or("auto");
        if parts.next().is_some() {
            return Err(format!("invalid {name}"));
        }
        (first.trim(), second.trim())
    } else {
        (
            style.get(&start_name).map(String::as_str).unwrap_or("auto"),
            style.get(&end_name).map(String::as_str).unwrap_or("auto"),
        )
    };
    let a_span = span(start)?;
    let b_span = span(end)?;
    if a_span.is_some() && b_span.is_some() {
        return Err("grid placement cannot have two spans".into());
    }
    let a = if a_span.is_some() {
        None
    } else {
        line(start, count)?
    };
    let b = if b_span.is_some() {
        None
    } else {
        line(end, count)?
    };
    match (a, b, a_span, b_span) {
        (Some(a), Some(b), _, _) if b > a => Ok(Axis {
            start: Some(a),
            span: b - a,
        }),
        (Some(_), Some(_), _, _) => Err("reversed grid line ranges are unsupported".into()),
        (Some(a), None, _, b) => Ok(Axis {
            start: Some(a),
            span: b.unwrap_or(1),
        }),
        (None, Some(b), a, _) => {
            let n = a.unwrap_or(1);
            Ok(Axis {
                start: Some(
                    b.checked_sub(n)
                        .ok_or("grid span starts before explicit grid")?,
                ),
                span: n,
            })
        }
        (None, None, a, b) => Ok(Axis {
            start: None,
            span: a.or(b).unwrap_or(1),
        }),
    }
}

fn sizes(tracks: &[Track], basis: i64, gap: i64) -> Result<Vec<i64>, String> {
    let gaps = gap
        .checked_mul(
            i64::try_from(tracks.len().saturating_sub(1)).map_err(|_| "grid gap overflow")?,
        )
        .ok_or("grid gap overflow")?;
    let fixed = tracks.iter().try_fold(gaps, |sum, t| match t {
        Track::Fixed(v) => add(sum, *v),
        Track::Fraction(_) => Ok(sum),
    })?;
    // Fractional tracks cannot shrink fixed tracks; overflow remains visible as CSS requires.
    let free = sub(basis, fixed)?.max(0);
    let weight = tracks.iter().try_fold(0_i128, |sum, t| match t {
        Track::Fraction(v) => sum.checked_add(*v).ok_or("grid fraction overflow"),
        _ => Ok(sum),
    })?;
    let denominator = weight.max(SCALE);
    tracks
        .iter()
        .map(|t| match t {
            Track::Fixed(v) => Ok(*v),
            Track::Fraction(v) => {
                let amount = i128::from(free)
                    .checked_mul(*v)
                    .ok_or("grid fraction overflow")?;
                if amount % denominator != 0 {
                    return Err("grid track resolves to fractional pixels".into());
                }
                i64::try_from(amount / denominator).map_err(|_| "grid track overflow".into())
            }
        })
        .collect()
}

fn mark(occupied: &mut BTreeSet<(usize, usize)>, row: usize, col: usize, h: usize, w: usize) {
    for y in row..row + h {
        for x in col..col + w {
            occupied.insert((y, x));
        }
    }
}
fn vacant(occupied: &BTreeSet<(usize, usize)>, row: usize, col: usize, h: usize, w: usize) -> bool {
    (row..row + h).all(|y| (col..col + w).all(|x| !occupied.contains(&(y, x))))
}

// Separate in-flow areas from the containing areas for absolutely positioned children.
type GridAreas = (BTreeMap<usize, Rect>, BTreeMap<usize, Rect>);

pub(super) fn areas(
    style: &Style,
    children: &[(usize, &Style)],
    absolute: &[(usize, &Style)],
    content: Rect,
    padding_box: Rect,
) -> Result<GridAreas, String> {
    if children.len() > MAX_ITEMS {
        return Err("grid item limit exceeded".into());
    }
    let (row_gap, col_gap) = split_gap(style, content.width, content.height)?;
    let mut rows = tracks(
        style
            .get("grid-template-rows")
            .ok_or("grid requires explicit rows")?,
        content.height,
    )?;
    let mut cols = tracks(
        style
            .get("grid-template-columns")
            .ok_or("grid requires explicit columns")?,
        content.width,
    )?;
    let explicit_rows = rows.len();
    let explicit_cols = cols.len();
    let flow = style
        .get("grid-auto-flow")
        .map(String::as_str)
        .unwrap_or("row");
    let mut column_flow = false;
    let mut dense = false;
    let mut direction_seen = false;
    let mut token_seen = false;
    for token in flow.split_whitespace() {
        token_seen = true;
        match token {
            "row" | "column" if !direction_seen => {
                direction_seen = true;
                column_flow = token == "column";
            }
            "dense" if !dense => dense = true,
            _ => return Err("invalid grid-auto-flow".into()),
        }
    }
    if !token_seen {
        return Err("invalid grid-auto-flow".into());
    }
    let auto_row = style
        .get("grid-auto-rows")
        .map(|v| tracks(v, content.height))
        .transpose()?;
    let auto_col = style
        .get("grid-auto-columns")
        .map(|v| tracks(v, content.width))
        .transpose()?;
    if auto_row.as_ref().is_some_and(|v| v.len() != 1)
        || auto_col.as_ref().is_some_and(|v| v.len() != 1)
    {
        return Err("implicit grid requires one track size".into());
    }
    let mut items = Vec::new();
    for (ordinal, item_style) in children {
        items.push(Item {
            ordinal: *ordinal,
            row: axis(item_style, "grid-row", explicit_rows)?,
            col: axis(item_style, "grid-column", explicit_cols)?,
        });
    }
    let mut occupied = BTreeSet::new();
    let mut placed = BTreeMap::new();
    // Definite placements are reserved before auto placement, even when they occur later in DOM order.
    for item in &items {
        if let (Some(row), Some(col)) = (item.row.start, item.col.start) {
            if row + item.row.span > MAX_TRACKS || col + item.col.span > MAX_TRACKS {
                return Err("grid placement exceeds track limit".into());
            }
            mark(&mut occupied, row, col, item.row.span, item.col.span);
            placed.insert(item.ordinal, (row, col));
        }
    }
    // Transpose row and column flow into major/minor axes, so both modes obey
    // the same placement rules without changing the final row/column geometry.
    let axes = |item: &Item| {
        if column_flow {
            (item.col, item.row)
        } else {
            (item.row, item.col)
        }
    };
    let coordinates = |major: usize, minor: usize| {
        if column_flow {
            (minor, major)
        } else {
            (major, minor)
        }
    };
    let mut minor_limit = if column_flow {
        explicit_rows
    } else {
        explicit_cols
    };
    for item in &items {
        let (_, minor) = axes(item);
        minor_limit = minor_limit.max(
            minor
                .start
                .unwrap_or(0)
                .checked_add(minor.span)
                .ok_or("grid track overflow")?,
        );
    }
    if minor_limit > MAX_TRACKS {
        return Err("grid track limit exceeded".into());
    }

    // Locked major-axis items are placed before the remaining auto items. Sparse
    // placement keeps the end of each major track; dense placement fills earlier holes.
    let mut locked_cursor = BTreeMap::<usize, usize>::new();
    for item in &items {
        let (major_axis, minor_axis) = axes(item);
        let Some(major) = major_axis.start else {
            continue;
        };
        if placed.contains_key(&item.ordinal) {
            continue;
        }
        if major + major_axis.span > MAX_TRACKS {
            return Err("grid placement exceeds track limit".into());
        }
        let mut minor = if dense {
            0
        } else {
            *locked_cursor.get(&major).unwrap_or(&0)
        };
        loop {
            if minor + minor_axis.span > MAX_TRACKS {
                return Err("grid placement exceeds track limit".into());
            }
            let (row, col) = coordinates(major, minor);
            if vacant(&occupied, row, col, item.row.span, item.col.span) {
                break;
            }
            minor += 1;
        }
        let (row, col) = coordinates(major, minor);
        mark(&mut occupied, row, col, item.row.span, item.col.span);
        placed.insert(item.ordinal, (row, col));
        minor_limit = minor_limit.max(minor + minor_axis.span);
        if !dense {
            // A spanning item is previously placed in every track it covers.
            for covered in major..major + major_axis.span {
                let cursor = locked_cursor.entry(covered).or_insert(0);
                *cursor = (*cursor).max(minor + minor_axis.span);
            }
        }
    }

    let mut cursor = (0usize, 0usize);
    for item in &items {
        if placed.contains_key(&item.ordinal) {
            continue;
        }
        let (major_axis, minor_axis) = axes(item);
        let (mut major, mut minor) = if dense { (0, 0) } else { cursor };
        if let Some(fixed) = minor_axis.start {
            if !dense && fixed < minor {
                major += 1;
            }
            minor = fixed;
        }
        loop {
            if major + major_axis.span > MAX_TRACKS {
                return Err("grid placement exceeds track limit".into());
            }
            if minor + minor_axis.span <= minor_limit {
                let (row, col) = coordinates(major, minor);
                if vacant(&occupied, row, col, item.row.span, item.col.span) {
                    break;
                }
            }
            if minor_axis.start.is_some() {
                major += 1;
            } else {
                minor += 1;
                if minor + minor_axis.span > minor_limit {
                    major += 1;
                    minor = 0;
                }
            }
        }
        let (row, col) = coordinates(major, minor);
        mark(&mut occupied, row, col, item.row.span, item.col.span);
        placed.insert(item.ordinal, (row, col));
        if !dense {
            cursor = (major, minor);
        }
    }
    let row_count = items
        .iter()
        .map(|i| placed[&i.ordinal].0 + i.row.span)
        .max()
        .unwrap_or(0)
        .max(rows.len());
    let col_count = items
        .iter()
        .map(|i| placed[&i.ordinal].1 + i.col.span)
        .max()
        .unwrap_or(0)
        .max(cols.len());
    if row_count > MAX_TRACKS || col_count > MAX_TRACKS {
        return Err("grid implicit track limit exceeded".into());
    }
    while rows.len() < row_count {
        rows.push(
            *auto_row
                .as_ref()
                .and_then(|v| v.first())
                .ok_or("implicit grid rows need grid-auto-rows")?,
        );
    }
    while cols.len() < col_count {
        cols.push(
            *auto_col
                .as_ref()
                .and_then(|v| v.first())
                .ok_or("implicit grid columns need grid-auto-columns")?,
        );
    }
    let row_sizes = sizes(&rows, content.height, row_gap)?;
    let col_sizes = sizes(&cols, content.width, col_gap)?;
    fn area(sizes: &[i64], gap: i64, start: usize, span: usize) -> Result<(i64, i64), String> {
        let offset = sizes[..start]
            .iter()
            .try_fold(0_i64, |sum, size| add(add(sum, *size)?, gap))?;
        let extent = sizes[start..start + span]
            .iter()
            .try_fold(0_i64, |sum, size| add(sum, *size))?;
        Ok((
            offset,
            add(
                extent,
                gap.checked_mul((span - 1) as i64)
                    .ok_or("grid gap overflow")?,
            )?,
        ))
    }
    let mut result = BTreeMap::new();
    for item in items {
        let (row, col) = placed[&item.ordinal];
        let (x, width) = area(&col_sizes, col_gap, col, item.col.span)?;
        let (y, height) = area(&row_sizes, row_gap, row, item.row.span)?;
        result.insert(
            item.ordinal,
            Rect {
                x: add(content.x, x)?,
                y: add(content.y, y)?,
                width,
                height,
            },
        );
    }
    // Out-of-flow children use existing lines only and never create implicit tracks.
    fn absolute_axis(
        style: &Style,
        name: &str,
        explicit: usize,
        sizes: &[i64],
        gap: i64,
        origin: i64,
        edges: (i64, i64),
    ) -> Result<(i64, i64), String> {
        let (edge_start, edge_end) = edges;
        let start_name = format!("{name}-start");
        let end_name = format!("{name}-end");
        if style.contains_key(name)
            && (style.contains_key(&start_name) || style.contains_key(&end_name))
        {
            return Err(format!(
                "{name} shorthand combined with longhands is unsupported"
            ));
        }
        let (start, end) = if let Some(raw) = style.get(name) {
            let mut parts = raw.split('/');
            let a = parts.next().unwrap_or("auto").trim();
            let b = parts.next().unwrap_or("auto").trim();
            if parts.next().is_some() {
                return Err(format!("invalid {name}"));
            }
            (a, b)
        } else {
            (
                style.get(&start_name).map(String::as_str).unwrap_or("auto"),
                style.get(&end_name).map(String::as_str).unwrap_or("auto"),
            )
        };
        let start_span = span(start)?;
        let end_span = span(end)?;
        if start_span.is_some() && end_span.is_some() {
            return Err("grid placement cannot have two spans".into());
        }
        let mut a = if start_span.is_some() {
            None
        } else {
            line(start, explicit)?
        };
        let mut b = if end_span.is_some() {
            None
        } else {
            line(end, explicit)?
        };
        if a.is_some_and(|v| v > sizes.len()) {
            a = None;
        }
        if b.is_some_and(|v| v > sizes.len()) {
            b = None;
        }
        if let (Some(end), Some(n)) = (b, start_span) {
            a = end.checked_sub(n);
        }
        if let (Some(start), Some(n)) = (a, end_span) {
            b = start.checked_add(n).filter(|v| *v <= sizes.len());
        }
        if matches!((a, b), (Some(x), Some(y)) if x >= y) {
            return Err("reversed or empty absolute grid area is unsupported".into());
        }
        let coordinate = |index: usize, ending: bool| -> Result<i64, String> {
            let offset = sizes[..index]
                .iter()
                .try_fold(0_i64, |sum, size| add(sum, *size))?;
            let gaps = if ending {
                index.saturating_sub(1)
            } else {
                index.min(sizes.len().saturating_sub(1))
            };
            add(
                origin,
                add(
                    offset,
                    gap.checked_mul(gaps as i64).ok_or("grid gap overflow")?,
                )?,
            )
        };
        let first = a
            .map(|v| coordinate(v, false))
            .transpose()?
            .unwrap_or(edge_start);
        let last = b
            .map(|v| coordinate(v, true))
            .transpose()?
            .unwrap_or(edge_end);
        if last < first {
            return Err("absolute grid area has negative extent".into());
        }
        Ok((first, sub(last, first)?))
    }
    let mut absolute_areas = BTreeMap::new();
    for (ordinal, item_style) in absolute {
        let (x, width) = absolute_axis(
            item_style,
            "grid-column",
            explicit_cols,
            &col_sizes,
            col_gap,
            content.x,
            (padding_box.x, add(padding_box.x, padding_box.width)?),
        )?;
        let (y, height) = absolute_axis(
            item_style,
            "grid-row",
            explicit_rows,
            &row_sizes,
            row_gap,
            content.y,
            (padding_box.y, add(padding_box.y, padding_box.height)?),
        )?;
        absolute_areas.insert(
            *ordinal,
            Rect {
                x,
                y,
                width,
                height,
            },
        );
    }
    Ok((result, absolute_areas))
}
