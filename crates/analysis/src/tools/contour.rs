//! Contour (#4089): contour lines, or contour polygons (the bands between two levels), of a band of
//! a raster, from one marching squares on the cell centres.
//!
//! The values at the centres of four neighbouring cells make a square; a level cuts the square where
//! its corners lie on both sides of it ("above" is `value >= level`, so a cell exactly at a level is
//! above it), at the point along each cut edge that linear interpolation gives. The same edge
//! crossing, the same interpolation and the same choice at a saddle (four corners alternately above
//! and below: the average of the four tells whether the centre is above) serve the lines and the
//! polygons, so a band's edges are the contour lines, vertex for vertex. A square with a corner that
//! has no value takes no part: nothing is drawn through it, and the bands stop at the squares that
//! have four values, which is the area between the first and last valid cell centres (half a cell
//! inside the raster's edge) and around the holes of no-data.
//!
//! Lines: each segment goes from the edge where the square's border leaves the values above the
//! level to the edge where it comes back, so the higher side is on its left; each edge of the grid
//! is an end of at most one segment going out and one coming in, and segments are joined through
//! them into polylines (open ones first, from where they begin, then closed ones). A ridge one cell
//! wide, which the squares on its two sides cut one each way along the same cells, is written once.
//!
//! Polygons: the band `[lo, hi)` is what lies above `lo` and not above `hi`: its boundary is the
//! segments at `lo`, those at `hi` the other way round, and the pieces of the border of the squares
//! with four values (a border with the squares on its left) that lie inside the band, which meet the
//! segments at the very edge crossings they end at. The pieces are followed into closed rings (where
//! several leave one vertex, a cell exactly at a level, the one that turns most to the left, by the
//! pieces' real directions, goes on, so two interiors that meet there stay two rings), which
//! are cut where they pass a point twice, so every ring is simple (a hole touching its outer ring at
//! a point is a hole and a ring, never one ring through the point twice), told apart as outer rings
//! and holes by their direction and nested by what contains what.
use super::*;
use rustgis_data::loss::{LossCode, LossMessage};
use rustgis_data::raster::Raster;

/// The most levels one run may make, from an interval or a list.
const MAX_LEVELS: usize = 10_000;
/// The bits of a crossing's key that hold its level's number (below [`MAX_LEVELS`]).
const LEVEL_BITS: u32 = 14;
/// What a record (a segment) of a Lines run holds, in bytes, for the memory plan: the segment (two
/// edges, 16) and the point it makes in the line written (16).
const LINE_RECORD_BYTES: u64 = 32;

/// The bytes of a hash table of entries of `entry` bytes, at most: a control byte each, and a number
/// of slots that is a power of two, which is up to twice what the entries need.
const fn table_bytes(entry: usize) -> usize {
    2 * (entry + 1)
}

/// What joining one segment into a line holds in [`polylines`] at most, in bytes, beyond the segment
/// itself: its place in the table of where segments start (an edge and an index, 34) and in the set
/// of where they end (an edge, 18), its flag that it is used (1), its edge in the line being
/// followed (8), and its entry in the list of the ridges that may be there twice (two edges and an
/// index, 24, up to twice that in a list that grows): 109. Only the biggest level's segments are joined
/// at a time. About 3.4 times a Lines record, so a run is charged for them before they are built.
const LINE_ASSEMBLY_BYTES: u64 = (table_bytes(size_of::<(u64, usize)>())
    + table_bytes(size_of::<u64>())
    + size_of::<bool>()
    + size_of::<u64>()
    + 2 * size_of::<(u64, u64, usize)>()) as u64;

/// What a record of a Polygons run holds at most, in bytes, worked out from the types.
///
/// A record is a segment (16), a border side ([`Border`], 24) or a piece of a band's border
/// ([`Piece`], 16): it is held from the march on (at most 24), and its piece is in the list of the
/// band being traced. A band is traced one at a time, and the most any step of it holds for each
/// piece of the band, besides the 24 held, is the largest of:
/// - pairing ([`cancel_pairs`]): the piece (16) and two hash tables over the pieces (50 each, the
///   table of how many go each way and the one of how many pair off): 116;
/// - following ([`trace`]): the piece (16), the order of the pieces (4), the flag that it is used
///   (1) and its key in a ring, a list that grows by pushing (8, up to twice that): 37;
/// - making a ring of coordinates ([`band_polygons`]): the piece (16) and its key in a ring (16, as
///   above), and in [`simple_rings`] a ring and a stack of coordinates (16 each), the table that
///   finds a point seen before (50) and the rings it makes (16): 130;
/// - writing the band: the piece (16), the ring of the band (16) and the ring written (16): 48.
///
/// So 24 + 130 = 154, about 5 times a Lines record. The floor and the ceiling of the limit hold the
/// same bytes as those of a Lines run.
const POLYGON_RECORD_BYTES: u64 = {
    let (segment, border, piece, coord, key) =
        (size_of::<(u64, u64)>(), size_of::<Border>(), size_of::<Piece>(), size_of::<Coord>(), size_of::<u64>());
    let held = if border > segment { border } else { segment };
    let table = table_bytes(size_of::<((u64, u64), usize)>());
    let pairing = piece + 2 * table;
    let following = piece + size_of::<u32>() + size_of::<bool>() + 2 * key;
    let rings = piece + 2 * key + 3 * coord + table;
    let writing = piece + 2 * coord;
    let mut peak = pairing;
    if following > peak {
        peak = following;
    }
    if rings > peak {
        peak = rings;
    }
    if writing > peak {
        peak = writing;
    }
    (held + peak) as u64
};
/// The bytes a run may hold when the memory is not known (`floor`) and at most (`ceiling`), the
/// same for Lines and Polygons (8 million and 200 million records of 32 bytes).
const RECORD_FLOOR_BYTES: u64 = 256_000_000;
const RECORD_CEILING_BYTES: u64 = 6_400_000_000;

/// The most records a run of `kind` may hold, for the memory there is.
fn record_limit(kind: Kind) -> usize {
    let record = match kind {
        Kind::Lines => LINE_RECORD_BYTES,
        Kind::Polygons => POLYGON_RECORD_BYTES,
    };
    let records = |bytes: u64| usize::try_from(bytes / record).unwrap_or(usize::MAX);
    rustgis_data::memory::planned(records(RECORD_FLOOR_BYTES), records(RECORD_CEILING_BYTES), record)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Lines,
    Polygons,
}

/// Where the levels come from.
enum Spacing {
    Every { interval: f64, base: f64 },
    List(Vec<f64>),
}

/// A number from the parameters; `None` when left out or empty.
fn optional(p: &Json, key: &str) -> Result<Option<f64>, String> {
    match p.get(key) {
        None | Some(Json::Null) => Ok(None),
        Some(Json::String(t)) if t.trim().is_empty() => Ok(None),
        Some(_) => num(p, key).map(Some).ok_or_else(|| format!("{key} must be a number")),
    }
}

/// The levels listed: numbers in a list, or in text separated by commas or semicolons.
fn level_list(v: &Json) -> Result<Vec<f64>, String> {
    let bad = || "levels must be numbers: a list such as [100, 200] or text such as \"100, 200\"".to_string();
    let number = |x: &Json| x.as_f64().or_else(|| x.as_str().and_then(|t| t.trim().parse().ok())).filter(|n: &f64| n.is_finite());
    let mut out: Vec<f64> = Vec::new();
    let mut push = |n: Option<f64>| -> Result<(), String> {
        if out.len() >= 4 * MAX_LEVELS {
            return Err(format!("levels lists more than {} numbers: give at most {MAX_LEVELS}", 4 * MAX_LEVELS));
        }
        out.push(n.ok_or_else(bad)?);
        Ok(())
    };
    match v {
        Json::Null => {}
        Json::Array(items) => items.iter().try_for_each(|x| push(number(x)))?,
        Json::String(text) => {
            // The form sends what was typed as text: "[100, 250]" is a list written as in JSON.
            let text = text.trim();
            let text = text.strip_prefix('[').and_then(|t| t.strip_suffix(']')).unwrap_or(text);
            for part in text.split([',', ';']).map(str::trim).filter(|t| !t.is_empty()) {
                push(part.parse().ok().filter(|n: &f64| n.is_finite()))?;
            }
        }
        other => push(number(other))?,
    }
    out.sort_by(f64::total_cmp);
    out.dedup();
    Ok(out)
}

/// What the parameters ask for.
struct Plan {
    band: usize,
    z_factor: f64,
    kind: Kind,
    spacing: Spacing,
}

fn plan(p: &Json, bands: usize) -> Result<Plan, String> {
    let bands = zonal_bands(p.get("band").unwrap_or(&Json::Null), bands)?;
    let [band] = bands.as_slice() else { return Err("choose one band to contour".into()) };
    let z_factor = optional(p, "zFactor")?.unwrap_or(1.0);
    if z_factor == 0.0 {
        return Err("zFactor must be a number other than 0".into());
    }
    let kind = match s(p, "outputType").trim().to_ascii_lowercase().as_str() {
        "" | "lines" => Kind::Lines,
        "polygons" => Kind::Polygons,
        other => return Err(format!("outputType must be Lines or Polygons (not '{other}')")),
    };
    let interval = optional(p, "interval")?;
    let levels = level_list(p.get("levels").unwrap_or(&Json::Null))?;
    let spacing = match (interval, levels.is_empty()) {
        (Some(_), false) => return Err("give either an interval or a list of levels, not both".into()),
        (None, true) => return Err("give an interval (with a base to count from, 0 by default) or a list of levels".into()),
        (Some(interval), true) => {
            if interval <= 0.0 {
                return Err("interval must be more than 0".into());
            }
            Spacing::Every { interval, base: optional(p, "base")?.unwrap_or(0.0) }
        }
        (None, false) => {
            // The form always sends the default base, 0: only another base is one that was asked for.
            if optional(p, "base")?.is_some_and(|base| base != 0.0) {
                return Err("base counts the levels of an interval from a starting level, and a list of levels has none: give an interval, or leave the base out".into());
            }
            Spacing::List(levels)
        }
    };
    Ok(Plan { band: *band, z_factor, kind, spacing })
}

/// The levels that cut a surface whose values run from `lowest` to `highest`: those above the
/// lowest value and at most the highest, ascending, and how many listed fall outside that.
fn levels_within(spacing: &Spacing, lowest: f64, highest: f64) -> Result<(Vec<f64>, usize), String> {
    match spacing {
        Spacing::List(listed) => {
            let kept: Vec<f64> = listed.iter().copied().filter(|l| *l > lowest && *l <= highest).collect();
            if kept.len() > MAX_LEVELS {
                return Err(format!(
                    "levels lists {} levels between {lowest} and {highest}, more than the {MAX_LEVELS} allowed: give fewer levels",
                    kept.len()
                ));
            }
            let outside = listed.len() - kept.len();
            Ok((kept, outside))
        }
        Spacing::Every { interval, base } => {
            let (interval, base) = (*interval, *base);
            // How many intervals from the base: by halves where the difference of two finite numbers
            // is too big for a number.
            let steps = |x: f64| {
                let d = x - base;
                if d.is_finite() { d / interval } else { (x / 2.0 - base / 2.0) / (interval / 2.0) }
            };
            let (first, last) = (steps(lowest).floor(), steps(highest).floor());
            if !(first.abs() < 1e15 && last.abs() < 1e15) {
                return Err(format!(
                    "an interval of {interval} is too small for values from {lowest} to {highest}, counted from {base}: its levels would not be distinct numbers"
                ));
            }
            // The first level above the lowest value, and the last at most the highest (a step or
            // two off the division, where it rounds).
            let at = |k: f64| {
                // Fused, so the product is not rounded before the base is added to it.
                let level = k.mul_add(interval, base);
                // By halves where the sum passes through a number too big for one.
                if level.is_finite() { level } else { k.mul_add(interval / 2.0, base / 2.0) * 2.0 }
            };
            let (mut k0, mut k1) = (first, last);
            for _ in 0..3 {
                if at(k0) <= lowest {
                    k0 += 1.0;
                } else if at(k0 - 1.0) > lowest {
                    k0 -= 1.0;
                }
                if at(k1) > highest {
                    k1 -= 1.0;
                } else if at(k1 + 1.0) <= highest {
                    k1 += 1.0;
                }
            }
            let count = k1 - k0 + 1.0;
            if count > MAX_LEVELS as f64 {
                return Err(format!(
                    "an interval of {interval} would make {count:.0} contour levels between {lowest} and {highest}, more than the {MAX_LEVELS} allowed: use a larger interval"
                ));
            }
            let levels: Vec<f64> =
                (0..count.max(0.0) as usize).map(|i| at(k0 + i as f64)).filter(|l| *l > lowest && *l <= highest).collect();
            if levels.windows(2).any(|w| w[0] >= w[1]) || levels.iter().any(|l| !l.is_finite()) {
                return Err(format!(
                    "an interval of {interval} is too small for values from {lowest} to {highest}, counted from {base}: its levels would not be distinct numbers"
                ));
            }
            Ok((levels, 0))
        }
    }
}

/// One band of a raster, its values multiplied by the z factor: `None` where a cell has no value.
struct Surface<'a> {
    r: &'a Raster,
    data: &'a [f32],
    w: usize,
    h: usize,
    z_factor: f64,
}

impl Surface<'_> {
    /// The value of cell `i` as stored, `None` where it has none.
    fn raw(&self, i: usize) -> Option<f64> {
        let v = *self.data.get(i)?;
        self.r.is_valid(v).then(|| f64::from(v))
    }

    /// The value times the z factor; [`range`] has refused a z factor that makes a value overflow.
    fn z(&self, i: usize) -> Option<f64> {
        self.raw(i).map(|v| v * self.z_factor).filter(|z| z.is_finite())
    }

    /// Row `row`'s values in `buf`, NaN where a cell has none.
    fn fill_row(&self, row: usize, buf: &mut Vec<f64>) {
        buf.clear();
        buf.extend((0..self.w).map(|c| self.z(row * self.w + c).unwrap_or(f64::NAN)));
    }

    /// Where the contour at `level` cuts the grid edge `edge` (see [`h_edge`]), in cells from the
    /// first cell's centre. The edge is walked from its lower-numbered corner, so both squares
    /// that share it find the same point.
    fn crossing(&self, edge: u64, level: f64) -> Option<(f64, f64)> {
        let i = usize::try_from(edge >> 1).ok()?;
        let (c, r) = (i % self.w, i / self.w);
        let horizontal = edge & 1 == 0;
        let j = if horizontal { i + 1 } else { i + self.w };
        let (a, b) = (self.z(i)?, self.z(j)?);
        // Halves, when a difference of two finite values is too big for a number.
        let (up, span) = (level - a, b - a);
        let t = if up.is_finite() && span.is_finite() { up / span } else { (level / 2.0 - a / 2.0) / (b / 2.0 - a / 2.0) };
        let t = t.clamp(0.0, 1.0);
        if !t.is_finite() {
            return None;
        }
        Some(if horizontal { (c as f64 + t, r as f64) } else { (c as f64, r as f64 + t) })
    }

    /// The vertex where the contour at `levels[level]` cuts the grid edge `edge`: the cell itself
    /// when its value is exactly the level, so that pieces meeting there share one vertex.
    fn vertex(&self, edge: u64, level: usize, levels: &[f64]) -> u64 {
        let i = usize::try_from(edge >> 1).unwrap_or(0);
        let j = if edge & 1 == 0 { i + 1 } else { i + self.w };
        let at = levels.get(level).copied();
        if at.is_some() && self.z(i) == at {
            cell_key(i)
        } else if at.is_some() && self.z(j) == at {
            cell_key(j)
        } else {
            crossing_key(edge, level)
        }
    }

    /// Where the vertex `key` of a band's boundary is, in cells from the first cell's centre.
    fn place(&self, key: u64, levels: &[f64]) -> Option<(f64, f64)> {
        if key & 1 == 0 {
            let i = usize::try_from(key >> 1).ok()?;
            Some(((i % self.w) as f64, (i / self.w) as f64))
        } else {
            let (edge, level) = (key >> (1 + LEVEL_BITS), (key >> 1) & ((1 << LEVEL_BITS) - 1));
            self.crossing(edge, *levels.get(level as usize)?)
        }
    }

    /// A place counted in cells from the first cell's centre, in the raster's own system.
    fn world(&self, at: (f64, f64)) -> Coord {
        self.r.transform.to_world(at.0 + 0.5, at.1 + 0.5)
    }
}

/// The grid edge from cell (`c`, `r`) to the one to its right, as a number (twice the first cell's
/// index) and the edge from it to the one below (that plus one).
fn h_edge(w: usize, c: usize, r: usize) -> u64 {
    2 * (r * w + c) as u64
}

fn v_edge(w: usize, c: usize, r: usize) -> u64 {
    2 * (r * w + c) as u64 + 1
}

/// The segments, as (edge it starts at, edge it ends at), that level number `at` makes in one square
/// whose corners, listed anticlockwise (top left, bottom left, bottom right, top right), have the
/// values `z`; the square's edges are `edges`, in the same order (left, bottom, right, top).
///
/// Walking the square's border anticlockwise, the higher side is on the left of the segment that
/// goes from where the border leaves the values at or above the level to where it comes back.
fn square_segments(z: [f64; 4], edges: [u64; 4], level: f64, out: &mut Vec<(u64, u64)>) {
    let above = [z[0] >= level, z[1] >= level, z[2] >= level, z[3] >= level];
    // The edges cut, in order, each with whether the walk leaves the higher side there.
    let mut cuts = [(0u64, false); 4];
    let mut n = 0;
    for i in 0..4 {
        let next = (i + 1) % 4;
        if above[i] != above[next] {
            cuts[n] = (edges[i], above[i]);
            n += 1;
        }
    }
    match n {
        2 => {
            let ((a, leaves), (b, _)) = (cuts[0], cuts[1]);
            out.push(if leaves { (a, b) } else { (b, a) });
        }
        4 => {
            // A saddle: the average says whether the higher corners are joined through the centre,
            // each lower corner then being cut off alone, or the other way round.
            // (Quarters, not the sum over four, which can be too big for a number.)
            let joined = z.iter().map(|v| v / 4.0).sum::<f64>() >= level;
            for j in 0..4 {
                let (edge, leaves) = cuts[j];
                if leaves {
                    let partner = if joined { cuts[(j + 1) % 4].0 } else { cuts[(j + 3) % 4].0 };
                    out.push((edge, partner));
                }
            }
        }
        _ => {}
    }
}

/// A side of a square with four values that no other such square shares, going with the squares on
/// its left: the grid edge it lies on and the cells at its two ends (the first is where it starts).
#[derive(Clone, Copy)]
struct Border {
    edge: u64,
    from: usize,
    to: usize,
}

/// What [`march`] found.
struct Marched {
    /// By level, the segments of its contour line.
    segs: Vec<Vec<(u64, u64)>>,
    borders: Vec<Border>,
    /// Squares that have a corner with no value.
    unusable: u64,
    squares: u64,
}

/// The work units (see [`crate::control::Pace`]) a segment made by [`march_within`] counts.
const SEGMENT_WORK: usize = 16;

/// The error for a run whose work would hold more than `cap` records of `what`.
fn too_much(name: &str, cap: usize, what: &str) -> String {
    format!(
        "the contours of '{name}' at these levels would hold more than {cap} {what}, more than fit in memory: use a larger interval or fewer levels, or clip the raster to the area you need first"
    )
}

/// Adds a border side to those held, unless the records held (the `segments` made so far and the
/// border sides) would then be more than `cap`: so the cap holds at every record, not once a row.
fn add_border(sides: &mut Vec<Border>, side: Border, segments: usize, cap: usize, name: &str) -> Result<(), String> {
    if segments + sides.len() >= cap {
        return Err(too_much(name, cap, "segments and border sides"));
    }
    sides.push(side);
    Ok(())
}

/// Cuts every square of the surface with each level that crosses it (looking at Cancel between rows
/// and every few thousand segments within one), holding at most `cap` records (segments and border
/// sides together).
/// With `borders`, also lists the sides of the squares that have four values and no neighbour that has.
fn march_within(s: &Surface<'_>, levels: &[f64], borders: bool, name: &str, cap: usize) -> Result<Marched, String> {
    let (w, h) = (s.w, s.h);
    let mut found = Marched { segs: vec![Vec::new(); levels.len()], borders: Vec::new(), unusable: 0, squares: 0 };
    let mut total = 0usize;
    let what = if borders { "segments and border sides" } else { "segments" };
    let (mut top, mut bottom) = (Vec::with_capacity(w), Vec::with_capacity(w));
    s.fill_row(0, &mut top);
    let (mut before, mut here) = (vec![false; w - 1], vec![false; w - 1]);
    let mut pace = crate::control::Pace::default();
    crate::control::begin(h - 1);
    for r in 0..h - 1 {
        crate::control::check()?;
        crate::control::reached(r);
        s.fill_row(r + 1, &mut bottom);
        for c in 0..w - 1 {
            let z = [top[c], bottom[c], bottom[c + 1], top[c + 1]];
            found.squares += 1;
            here[c] = z.iter().all(|v| !v.is_nan());
            if !here[c] {
                found.unusable += 1;
                continue;
            }
            let (low, high) = z.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(lo, hi), v| (lo.min(*v), hi.max(*v)));
            let (first, end) = (levels.partition_point(|l| *l <= low), levels.partition_point(|l| *l <= high));
            let before_square = total;
            if first < end {
                let edges = [v_edge(w, c, r), h_edge(w, c, r + 1), v_edge(w, c + 1, r), h_edge(w, c, r)];
                for (at, level) in levels.iter().enumerate().take(end).skip(first) {
                    let list = &mut found.segs[at];
                    let had = list.len();
                    square_segments(z, edges, *level, list);
                    total += list.len() - had;
                    if total + found.borders.len() > cap {
                        return Err(too_much(name, cap, what));
                    }
                }
            }
            if pace.stop(4 + SEGMENT_WORK * (total - before_square)) {
                return Err(crate::control::Cancelled.into());
            }
        }
        if borders {
            for c in 0..w - 1 {
                let i = r * w + c;
                let side = |edge: u64, from: usize, to: usize| Border { edge, from, to };
                if here[c] {
                    if c == 0 || !here[c - 1] {
                        add_border(&mut found.borders, side(v_edge(w, c, r), i, i + w), total, cap, name)?;
                    }
                    if c == w - 2 || !here[c + 1] {
                        add_border(&mut found.borders, side(v_edge(w, c + 1, r), i + w + 1, i + 1), total, cap, name)?;
                    }
                    if !before[c] {
                        add_border(&mut found.borders, side(h_edge(w, c, r), i + 1, i), total, cap, name)?;
                    }
                } else if before[c] {
                    let i = (r - 1) * w + c;
                    add_border(&mut found.borders, side(h_edge(w, c, r), i + w, i + w + 1), total, cap, name)?;
                }
            }
        }
        std::mem::swap(&mut top, &mut bottom);
        std::mem::swap(&mut before, &mut here);
    }
    if borders {
        let r = h - 2;
        for (c, _) in before.iter().enumerate().take(w - 1).filter(|(_, on)| **on) {
            let i = r * w + c;
            add_border(&mut found.borders, Border { edge: h_edge(w, c, r + 1), from: i + w, to: i + w + 1 }, total, cap, name)?;
        }
    }
    crate::control::finish();
    Ok(found)
}

/// The lowest and highest values of the band, and how many cells have one.
fn range(s: &Surface<'_>) -> Result<Option<(f64, f64, u64)>, String> {
    let mut found: Option<(f64, f64, u64)> = None;
    crate::control::begin(s.h);
    for row in 0..s.h {
        crate::control::check()?;
        crate::control::reached(row);
        for c in 0..s.w {
            if let Some(v) = s.raw(row * s.w + c) {
                let z = v * s.z_factor;
                if !z.is_finite() {
                    return Err(format!("zFactor is too large: {v} times {} is not a number", s.z_factor));
                }
                found = Some(found.map_or((z, z, 1), |(lo, hi, n)| (lo.min(z), hi.max(z), n + 1)));
            }
        }
    }
    crate::control::finish();
    Ok(found)
}

/// A line's coordinates in the raster's system, with a point repeated in a row once, and nothing
/// when fewer than two points (three for a closed one) are left.
fn line_points(s: &Surface<'_>, keys: &[u64], level: f64) -> Option<Vec<Coord>> {
    let mut pts: Vec<Coord> = Vec::with_capacity(keys.len());
    for key in keys {
        let c = s.world(s.crossing(*key, level)?);
        if pts.last() != Some(&c) {
            pts.push(c);
        }
    }
    let closed = keys.len() > 1 && keys.first() == keys.last();
    let distinct = if closed { pts.len().saturating_sub(1) } else { pts.len() };
    (distinct >= if closed { 3 } else { 2 }).then_some(pts)
}

/// Refuses a Lines run whose segments, and the index that joins those of its biggest level into
/// lines ([`LINE_ASSEMBLY_BYTES`] for each), would hold more than `cap` records: before the index
/// is built, with the same way out as the march gives. A run of many levels that each fit is fine.
fn lines_within(segs: &[Vec<(u64, u64)>], cap: usize, name: &str) -> Result<(), String> {
    let held: usize = segs.iter().map(Vec::len).sum();
    let biggest = segs.iter().map(Vec::len).max().unwrap_or(0);
    let index = (biggest as u64).saturating_mul(LINE_ASSEMBLY_BYTES).div_ceil(LINE_RECORD_BYTES);
    if (held as u64).saturating_add(index) > cap as u64 {
        return Err(too_much(
            name,
            cap,
            "segments and the index that joins them into lines (about 3.4 records for each segment of the level with most)",
        ));
    }
    Ok(())
}

/// Where a level's segments lie twice: the segments that run between two cells exactly at the level
/// the other way round from one that comes before them in the list, as the two sides of a ridge one
/// cell wide do, each from the square on its side. They are one line on the ground, so only the
/// first is kept. Distinct contours on the two sides of a ridge have other ends, and stay.
fn repeated_ridges(s: &Surface<'_>, segs: &[(u64, u64)], at: usize, levels: &[f64]) -> Vec<usize> {
    // (from, to, index) with the ends as vertices: a cell's key has no low bit, a crossing's has it.
    let mut ridge: Vec<(u64, u64, usize)> = Vec::new();
    for (i, (a, b)) in segs.iter().enumerate() {
        let (from, to) = (s.vertex(*a, at, levels), s.vertex(*b, at, levels));
        if from & 1 == 0 && to & 1 == 0 && from != to {
            ridge.push((from, to, i));
        }
    }
    ridge.sort_unstable();
    ridge
        .iter()
        .filter(|(from, to, i)| {
            let back = ridge.partition_point(|e| (e.0, e.1) < (*to, *from));
            ridge.get(back).is_some_and(|e| (e.0, e.1) == (*to, *from) && e.2 < *i)
        })
        .map(|e| e.2)
        .collect()
}

/// The polylines of one level's segments (number `at` of `levels`): open ones from where they
/// begin, then closed ones. How many were left out for having no length (a loop that shrank to a
/// point at a cell exactly at the level) or for an end that couldn't be placed.
///
/// It holds an index of where the segments start and end ([`LINE_ASSEMBLY_BYTES`] each): [`run`]
/// checks the memory for it before it joins a level.
fn polylines(s: &Surface<'_>, segs: &[(u64, u64)], at: usize, levels: &[f64]) -> Result<(Vec<Vec<Coord>>, usize), String> {
    let level = levels.get(at).copied().unwrap_or(f64::NAN);
    let mut seen = vec![false; segs.len()];
    for twice in repeated_ridges(s, segs, at, levels) {
        seen[twice] = true;
    }
    let mut starts: HashMap<u64, usize> = HashMap::with_capacity(segs.len());
    let mut ends: HashSet<u64> = HashSet::with_capacity(segs.len());
    for (i, (a, b)) in segs.iter().enumerate().filter(|(i, _)| !seen[*i]) {
        starts.entry(*a).or_insert(i);
        ends.insert(*b);
    }
    let (mut lines, mut left_out) = (Vec::new(), 0usize);
    let mut pace = crate::control::Pace::default();
    for open in [true, false] {
        for first in 0..segs.len() {
            if seen[first] || (open && ends.contains(&segs[first].0)) {
                continue;
            }
            let mut keys = vec![segs[first].0];
            let mut at = first;
            loop {
                if pace.stop(8) {
                    return Err(crate::control::Cancelled.into());
                }
                seen[at] = true;
                keys.push(segs[at].1);
                match starts.get(&segs[at].1) {
                    Some(next) if !seen[*next] => at = *next,
                    _ => break,
                }
            }
            match line_points(s, &keys, level) {
                Some(pts) => lines.push(pts),
                None => left_out += 1,
            }
        }
    }
    Ok((lines, left_out))
}

/// A piece of a band's boundary, from one vertex to another: a vertex is a cell (`index << 1`) or
/// a crossing of a level with an edge (`((edge << LEVEL_BITS | level number) << 1) | 1`). The band
/// is on its left, as the pieces really go ([`Surface::place`]).
#[derive(Clone, Copy)]
struct Piece {
    from: u64,
    to: u64,
}

fn cell_key(i: usize) -> u64 {
    (i as u64) << 1
}

fn crossing_key(edge: u64, level: usize) -> u64 {
    (((edge << LEVEL_BITS) | level as u64) << 1) | 1
}

/// The pieces of each band's boundary that lie along the border of the squares with four values.
///
/// Band `b` is what is at or above level `b - 1` and below level `b` (the first has no lower level,
/// the last no upper one). A cell's band is the number of levels at or below its value; along a
/// border side the value changes steadily, so the side is cut at each level between its two ends,
/// and the part in band `b` is one piece: from the cell (when its value is in the band) or the
/// crossing of the band's lower or upper level.
///
/// Holds at most `room` pieces in all: a side that spans many levels makes a piece for each band.
/// `cap` is the run's whole limit, which a refusal names (`room` is what the march left of it).
fn border_pieces(
    s: &Surface<'_>,
    borders: &[Border],
    levels: &[f64],
    room: usize,
    cap: usize,
    name: &str,
) -> Result<Vec<Vec<Piece>>, String> {
    let mut by_band: Vec<Vec<Piece>> = vec![Vec::new(); levels.len() + 1];
    let (mut pace, mut held) = (crate::control::Pace::default(), 0usize);
    for side in borders {
        if pace.stop(16) {
            return Err(crate::control::Cancelled.into());
        }
        let (Some(a), Some(b)) = (s.z(side.from), s.z(side.to)) else { continue };
        let (band_a, band_b) = (levels.partition_point(|l| *l <= a), levels.partition_point(|l| *l <= b));
        for band in band_a.min(band_b)..=band_a.max(band_b) {
            held += 1;
            if held > room {
                return Err(too_much(name, cap, "segments, border sides and pieces of band borders"));
            }
            if pace.stop(1) {
                return Err(crate::control::Cancelled.into());
            }
            // 0 below the band, 1 in it, 2 above it.
            let class = |of: usize| match of.cmp(&band) {
                std::cmp::Ordering::Less => 0,
                std::cmp::Ordering::Equal => 1,
                std::cmp::Ordering::Greater => 2,
            };
            let (from, to) = (cell_key(side.from), cell_key(side.to));
            let low = || s.vertex(side.edge, band.wrapping_sub(1), levels);
            let high = || s.vertex(side.edge, band, levels);
            let ends = match (class(band_a), class(band_b)) {
                (1, 1) => Some((from, to)),
                (1, 0) => Some((from, low())),
                (1, 2) => Some((from, high())),
                (0, 1) => Some((low(), to)),
                (2, 1) => Some((high(), to)),
                (0, 2) => Some((low(), high())),
                (2, 0) => Some((high(), low())),
                _ => None,
            };
            if let (Some((from, to)), Some(list)) = (ends, by_band.get_mut(band)) {
                list.push(Piece { from, to });
            }
        }
    }
    Ok(by_band)
}

/// Drops pieces that start where they end, and pairs of pieces that run opposite ways between the
/// same two vertices (the band lies on both sides of them, so they are not part of its boundary).
///
/// Cancel is looked at every few thousand pieces while the tables are filled and the pieces
/// dropped (a stop leaves the list as it is, and is an error).
fn cancel_pairs(pieces: &mut Vec<Piece>) -> Result<(), String> {
    let mut pace = crate::control::Pace::default();
    let stopped = || String::from(crate::control::Cancelled);
    crate::control::check()?;
    pieces.retain(|p| p.from != p.to);
    let mut count: HashMap<(u64, u64), usize> = HashMap::with_capacity(pieces.len());
    for p in pieces.iter() {
        if pace.stop(8) {
            return Err(stopped());
        }
        *count.entry((p.from, p.to)).or_default() += 1;
    }
    let mut budget: HashMap<(u64, u64), usize> = HashMap::new();
    for (&(a, b), &n) in &count {
        if pace.stop(8) {
            return Err(stopped());
        }
        let back = count.get(&(b, a)).copied().unwrap_or(0);
        if back > 0 {
            budget.insert((a, b), n.min(back));
        }
    }
    if budget.is_empty() {
        return Ok(());
    }
    drop(count);
    let mut looked = false;
    pieces.retain(|p| {
        if looked || pace.stop(8) {
            looked = true;
            return true;
        }
        match budget.get_mut(&(p.from, p.to)) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        }
    });
    if looked { Err(stopped()) } else { Ok(()) }
}

/// The way a piece goes, north up (the grid's rows go down): `None` where an end can't be placed.
fn heading(spot: &dyn Fn(u64) -> Option<(f64, f64)>, piece: Piece) -> Option<(f64, f64)> {
    let (a, b) = (spot(piece.from)?, spot(piece.to)?);
    Some((b.0 - a.0, a.1 - b.1))
}

/// How far to the right of a piece that arrived going `came` another that goes `goes` lies: the
/// least is the sharpest turn to the left, then straight on, then right, and the way back last.
fn right_of(came: Option<(f64, f64)>, goes: Option<(f64, f64)>) -> f64 {
    let (Some(c), Some(g)) = (came, goes) else { return f64::INFINITY };
    let (cross, dot) = (c.0 * g.1 - c.1 * g.0, c.0 * g.0 + c.1 * g.1);
    if cross == 0.0 && dot < 0.0 { f64::INFINITY } else { -cross.atan2(dot) }
}

/// Follows `pieces` into closed rings of vertices, each piece once, and how many pieces ended
/// where nothing goes on (none in a consistent grid). Where several pieces leave a vertex (squares
/// that meet at a cell exactly at a level), the one that turns most to the left, by the way the
/// pieces really go (`spot` places a vertex), goes on: it follows the band's own wedge there, so
/// two interiors that meet at the vertex are two rings.
///
/// Cancel is looked at before and after the sort of the band's pieces and every few thousand pieces
/// while following them; the sort itself (one call of the standard library) has no look.
fn trace(pieces: &[Piece], spot: &dyn Fn(u64) -> Option<(f64, f64)>) -> Result<(Vec<Vec<u64>>, usize), String> {
    crate::control::check()?;
    let mut order: Vec<u32> = (0..pieces.len() as u32).collect();
    order.sort_unstable_by_key(|i| (pieces[*i as usize].from, *i));
    crate::control::check()?;
    let leaving = |key: u64| {
        let start = order.partition_point(|i| pieces[*i as usize].from < key);
        let len = order[start..].partition_point(|i| pieces[*i as usize].from == key);
        &order[start..start + len]
    };
    let mut used = vec![false; pieces.len()];
    let (mut rings, mut broken) = (Vec::new(), 0usize);
    let mut pace = crate::control::Pace::default();
    for first in 0..pieces.len() {
        if used[first] {
            continue;
        }
        let (mut ring, mut at) = (Vec::new(), first);
        loop {
            if pace.stop(16) {
                return Err(crate::control::Cancelled.into());
            }
            used[at] = true;
            let piece = pieces[at];
            ring.push(piece.from);
            let mut open = leaving(piece.to).iter().map(|i| *i as usize).filter(|i| !used[*i]);
            let next = match (open.next(), open.next()) {
                (Some(only), None) => Some(only),
                (Some(a), Some(b)) => {
                    let came = heading(spot, piece);
                    let key = |i: usize| right_of(came, pieces.get(i).and_then(|p| heading(spot, *p)));
                    [a, b].into_iter().chain(open).min_by(|x, y| key(*x).total_cmp(&key(*y)).then(x.cmp(y)))
                }
                _ => None,
            };
            match next {
                Some(i) => at = i,
                None => {
                    if piece.to == pieces[first].from {
                        rings.push(ring);
                    } else {
                        broken += 1;
                    }
                    break;
                }
            }
        }
    }
    Ok((rings, broken))
}

/// A ring in cells (columns and rows from the first cell's centre, the rows going down), open (its
/// end joins its start), simple, and what it encloses.
struct Loop {
    pts: Vec<Coord>,
    /// The signed area in cells, negative for a ring that goes anticlockwise as the grid is drawn.
    area: f64,
    bounds: [f64; 4],
}

/// The signed area of a ring (positive anticlockwise), measured from its first point.
fn signed_area(pts: &[Coord]) -> f64 {
    let Some(o) = pts.first() else { return 0.0 };
    let mut sum = 0.0;
    for (a, b) in pts.iter().zip(pts.iter().cycle().skip(1)) {
        sum += (a.x - o.x) * (b.y - o.y) - (b.x - o.x) * (a.y - o.y);
    }
    sum / 2.0
}

/// Cuts a ring where it passes the same point twice: each piece between two visits of a point is a
/// ring of its own (a pinched ring becomes an outer ring and a hole that touches it, or two rings
/// that touch). Consecutive repeats are dropped first.
fn simple_rings(pts: Vec<Coord>) -> Vec<Vec<Coord>> {
    let key = |c: &Coord| ((c.x + 0.0).to_bits(), (c.y + 0.0).to_bits());
    let mut ring: Vec<Coord> = Vec::with_capacity(pts.len());
    for c in pts {
        if ring.last() != Some(&c) {
            ring.push(c);
        }
    }
    while ring.len() > 1 && ring.first() == ring.last() {
        ring.pop();
    }
    let (mut out, mut stack) = (Vec::new(), Vec::with_capacity(ring.len()));
    let mut at: HashMap<(u64, u64), usize> = HashMap::with_capacity(ring.len());
    let first = ring.first().copied();
    for c in ring.iter().copied().chain(first) {
        match at.get(&key(&c)).copied() {
            Some(i) => {
                let cut: Vec<Coord> = stack.drain(i + 1..).collect();
                for gone in &cut {
                    at.remove(&key(gone));
                }
                let mut lp = Vec::with_capacity(cut.len() + 1);
                lp.extend(stack.get(i).copied());
                lp.extend(cut);
                out.push(lp);
            }
            None => {
                at.insert(key(&c), stack.len());
                stack.push(c);
            }
        }
    }
    out
}

/// Whether `p` is inside the ring (by crossings of a ray to the right: a point on the ring is not
/// asked about).
fn inside(ring: &[Coord], p: Coord) -> bool {
    let mut inside = false;
    for (a, b) in ring.iter().zip(ring.iter().cycle().skip(1)) {
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            inside = !inside;
        }
    }
    inside
}

/// What one band came to.
struct Band {
    polygons: Vec<Vec<Vec<Coord>>>,
    /// Rings with no area, left out.
    flat: usize,
    /// Pieces that led nowhere, and holes with no outer ring: left out.
    broken: usize,
}

/// A ring of cells placed on the ground, open, with a place that comes twice in a row once (rings
/// closer than the coordinates can tell collapse to fewer places).
fn world_ring(s: &Surface<'_>, ring: &[Coord]) -> Vec<Coord> {
    let mut pts: Vec<Coord> = Vec::with_capacity(ring.len());
    for c in ring {
        let c = s.world((c.x, c.y));
        if pts.last() != Some(&c) {
            pts.push(c);
        }
    }
    while pts.len() > 1 && pts.first() == pts.last() {
        pts.pop();
    }
    pts
}

/// The area, in cells, that a ring within `bounds` can't be told from none by: what the rounding of
/// its coordinates (each good to a few units in the last place of its distance from the first
/// cell's centre) amounts to along the ring's own length. A ring with more area than that is a
/// shape, however small.
fn rounding_area(bounds: [f64; 4]) -> f64 {
    let extent = (bounds[2] - bounds[0]).max(bounds[3] - bounds[1]);
    let reach = bounds.iter().fold(0.0_f64, |m, v| m.max(v.abs()));
    8.0 * f64::EPSILON * (reach + extent) * extent
}

/// The most cells of a [`ShellGrid`] one outer ring is listed in: a bigger one is looked at for
/// every hole.
const GRID_CELLS_A_RING: usize = 16;

/// Which outer rings may hold a place: a grid over their bounds, each ring listed in the cells its
/// bounds reach (by its rank, the order of its area), so a hole is tested against the few outer
/// rings near it and not against all of them.
struct ShellGrid {
    low: [f64; 2],
    cell: [f64; 2],
    n: usize,
    cells: Vec<Vec<u32>>,
    /// The rings listed in no cell, being too big for it.
    big: Vec<u32>,
}

impl ShellGrid {
    /// The grid over `shells`, `by_size` being their numbers from the smallest area.
    fn new(shells: &[Loop], by_size: &[usize]) -> Self {
        let n = (shells.len() as f64).sqrt().ceil().clamp(1.0, 1024.0) as usize;
        let all = shells.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, l| {
            [b[0].min(l.bounds[0]), b[1].min(l.bounds[1]), b[2].max(l.bounds[2]), b[3].max(l.bounds[3])]
        });
        let side = |axis: usize| ((all[axis + 2] - all[axis]) / n as f64).max(f64::MIN_POSITIVE);
        let mut grid = ShellGrid { low: [all[0], all[1]], cell: [side(0), side(1)], n, cells: vec![Vec::new(); n * n], big: Vec::new() };
        for (rank, si) in by_size.iter().enumerate() {
            let b = shells[*si].bounds;
            let ((x0, x1), (y0, y1)) = ((grid.index(b[0], 0), grid.index(b[2], 0)), (grid.index(b[1], 1), grid.index(b[3], 1)));
            let rank = rank as u32;
            if (x1 - x0 + 1) * (y1 - y0 + 1) > GRID_CELLS_A_RING {
                grid.big.push(rank);
            } else {
                for y in y0..=y1 {
                    for x in x0..=x1 {
                        grid.cells[y * n + x].push(rank);
                    }
                }
            }
        }
        grid
    }

    /// The column (`axis` 0) or row (1) of the grid that the coordinate `v` is in.
    fn index(&self, v: f64, axis: usize) -> usize {
        (((v - self.low[axis]) / self.cell[axis]) as usize).min(self.n - 1)
    }

    /// The ranks of the rings listed where `p` is: all that can hold it, besides the big ones.
    fn near(&self, p: Coord) -> &[u32] {
        self.cells.get(self.index(p.y, 1) * self.n + self.index(p.x, 0)).map_or(&[], Vec::as_slice)
    }
}

/// The outer rings' holes: for each outer ring the numbers of the holes it holds, and how many holes
/// no outer ring holds. A hole goes to the smallest outer ring that contains it (the middle of its
/// first side is inside the ring, or outside, never on it), looked for among the rings near it by
/// a [`ShellGrid`], and in the order of their area, so the result is that of looking through all of
/// them. Cancel is looked at by the points of the outlines that are scanned.
fn assign_holes(shells: &[Loop], holes: &[Loop], pace: &mut crate::control::Pace) -> Result<(Vec<Vec<usize>>, usize), String> {
    let mut by_size: Vec<usize> = (0..shells.len()).collect();
    by_size.sort_by(|a, b| shells[*a].area.abs().total_cmp(&shells[*b].area.abs()));
    let grid = ShellGrid::new(shells, &by_size);
    let mut members: Vec<Vec<usize>> = vec![Vec::new(); shells.len()];
    let mut unplaced = 0usize;
    for (n, hole) in holes.iter().enumerate() {
        let probe = match (hole.pts.first(), hole.pts.get(1)) {
            (Some(a), Some(b)) => Coord::new((a.x + b.x) / 2.0, (a.y + b.y) / 2.0),
            _ => continue,
        };
        let (listed, big) = (grid.near(probe), grid.big.as_slice());
        let (mut i, mut j) = (0, 0);
        let mut holder = None;
        while holder.is_none() {
            // The next rank of the two lists, each ascending.
            let from_listed = match (listed.get(i), big.get(j)) {
                (Some(a), Some(b)) => a < b,
                (Some(_), None) => true,
                (None, Some(_)) => false,
                (None, None) => break,
            };
            let rank = if from_listed {
                i += 1;
                listed[i - 1]
            } else {
                j += 1;
                big[j - 1]
            };
            let Some(&si) = by_size.get(rank as usize) else { continue };
            let shell = &shells[si];
            let (o, h) = (shell.bounds, hole.bounds);
            let fits = o[0] <= h[0] && o[1] <= h[1] && h[2] <= o[2] && h[3] <= o[3];
            // A look at the outline scans all of it: that is the work to count.
            if pace.stop(1 + if fits { shell.pts.len() } else { 0 }) {
                return Err(crate::control::Cancelled.into());
            }
            if fits && inside(&shell.pts, probe) {
                holder = Some(si);
            }
        }
        match holder {
            Some(si) => members[si].push(n),
            None => unplaced += 1,
        }
    }
    Ok((members, unplaced))
}

/// The polygons of a band, from the pieces of its boundary.
///
/// The rings are told apart (outer ring or hole, what contains what) in cells, from the first
/// cell's centre, where the numbers stay small whatever the pixel size, and are placed on the
/// ground, with the raster's own direction, only to be written.
fn band_polygons(s: &Surface<'_>, pieces: &[Piece], levels: &[f64]) -> Result<Band, String> {
    let (rings, mut broken) = trace(pieces, &|key| s.place(key, levels))?;
    let (mut shells, mut holes): (Vec<Loop>, Vec<Loop>) = (Vec::new(), Vec::new());
    let mut flat = 0usize;
    let mut pace = crate::control::Pace::default();
    for keys in rings {
        let mut pts = Vec::with_capacity(keys.len());
        for key in &keys {
            if pace.stop(8) {
                return Err(crate::control::Cancelled.into());
            }
            match s.place(*key, levels) {
                Some(at) => pts.push(Coord::new(at.0, at.1)),
                None => {
                    broken += 1;
                    pts.clear();
                    break;
                }
            }
        }
        for lp in simple_rings(pts) {
            let area = signed_area(&lp);
            let bounds = lp.iter().fold([f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY], |b, c| {
                [b[0].min(c.x), b[1].min(c.y), b[2].max(c.x), b[3].max(c.y)]
            });
            // Left out: a ring with no area, or one that the coordinates can't tell from none, or
            // one that is fewer than three places once it is on the ground.
            if lp.len() < 3 || area.abs() <= rounding_area(bounds) || world_ring(s, &lp).len() < 3 {
                flat += 1;
                continue;
            }
            // With the rows going down, an outer ring (the band on its left, anticlockwise as the
            // grid is drawn north up) has a negative area, and a hole a positive one.
            let lp = Loop { pts: lp, area, bounds };
            if area < 0.0 { shells.push(lp) } else { holes.push(lp) }
        }
    }
    let (members, unplaced) = assign_holes(&shells, &holes, &mut pace)?;
    broken += unplaced;
    // On the ground the area is the grid's times the pixel's (negative north up): a ring goes
    // anticlockwise there when the two have the same sign.
    // By the signs, not the product, which a tiny pixel size rounds to zero.
    let ground = if (s.r.transform.pixel_width < 0.0) != (s.r.transform.pixel_height < 0.0) { -1.0 } else { 1.0 };
    let ring = |lp: &Loop, outer: bool| {
        let mut pts = world_ring(s, &lp.pts);
        // Outer rings anticlockwise on the ground, holes clockwise.
        if ((lp.area < 0.0) == (ground < 0.0)) != outer {
            pts.reverse();
        }
        pts.extend(pts.first().copied());
        pts
    };
    let polygons = shells
        .iter()
        .zip(&members)
        .map(|(shell, held)| {
            let mut rings = vec![ring(shell, true)];
            rings.extend(held.iter().filter_map(|n| holes.get(*n)).map(|h| ring(h, false)));
            rings
        })
        .collect();
    Ok(Band { polygons, flat, broken })
}

/// What the bands lost, as losses: rings with no area, and rings that could not be closed or placed.
fn ring_losses(flat: usize, broken: usize) -> Vec<LossMessage> {
    let mut losses = Vec::new();
    if flat > 0 {
        losses.push(LossMessage {
            code: LossCode::DroppedGeometry,
            text: format!(
                "Contour: {flat} ring(s) of the bands with no area (or too little to tell from rounding, or fewer than three places at the raster's precision), as around a cell exactly at a level, were not written"
            ),
        });
    }
    if broken > 0 {
        losses.push(LossMessage {
            code: LossCode::DroppedGeometry,
            text: format!("Contour: {broken} ring(s) of the bands could not be closed or placed and were left out of them"),
        });
    }
    losses
}

pub(super) fn run(inp: &dyn Inputs, p: &Json) -> Result<ToolResult, String> {
    let name = s(p, "input");
    let r = inp.raster(name).ok_or_else(|| format!("no raster layer named '{name}': choose the raster to contour"))?.raster;
    r.require_coordinates()?;
    if !r.transform.is_valid() {
        return Err(format!("'{name}' has no usable placement on the ground"));
    }
    let plan = plan(p, r.band_count())?;
    let (w, h) = (r.width as usize, r.height as usize);
    if w < 2 || h < 2 {
        return Err(format!("'{name}' is {w} × {h} cells: contours need at least 2 × 2 cells, whose centres make a square"));
    }
    // Cells are placed in a line, so the first and last centres are the furthest places there are.
    let (first, last) = (r.transform.to_world(0.5, 0.5), r.transform.to_world(w as f64 - 0.5, h as f64 - 0.5));
    if ![first.x, first.y, last.x, last.y].iter().all(|v| v.is_finite()) {
        return Err(format!(
            "'{name}' has cells too large or too far out for coordinates: the centre of its last cell is not a finite number (its origin and pixel size multiplied by {w} × {h} cells are too big)"
        ));
    }
    let data = r.bands.get(plan.band).map(|b| b.data.as_slice()).filter(|d| d.len() == w * h).ok_or("the band holds no values")?;
    let surface = Surface { r, data, w, h, z_factor: plan.z_factor };
    let Some((lowest, highest, _)) = range(&surface)? else {
        return Err(format!("band {} of '{name}' has no values to contour", plan.band + 1));
    };
    let (levels, outside) = levels_within(&plan.spacing, lowest, highest)?;
    if levels.is_empty() && plan.kind == Kind::Lines {
        return Err(format!(
            "no level falls between the lowest value, {lowest}, and the highest, {highest}, of band {} of '{name}' (values times zFactor {}): use a smaller interval or other levels",
            plan.band + 1,
            plan.z_factor
        ));
    }
    // Planned once, so the memory the march takes doesn't shrink the limit of the steps after it.
    let cap = record_limit(plan.kind);
    let marched = march_within(&surface, &levels, plan.kind == Kind::Polygons, name, cap)?;
    if plan.kind == Kind::Lines {
        lines_within(&marched.segs, cap, name)?;
    }
    let (mut messages, mut losses) = (Vec::new(), Vec::new());
    let how = match &plan.spacing {
        Spacing::Every { interval, base } => format!("every {interval} from {base}"),
        Spacing::List(_) => "at the levels given".to_string(),
    };
    let from_to = match (levels.first(), levels.last()) {
        (Some(a), Some(b)) => format!(", from {a} to {b}"),
        _ => String::new(),
    };
    let mut out;
    match plan.kind {
        Kind::Lines => {
            out =
                Dataset::new(out_name(p, format!("{name}_Contours")), GeometryType::Polyline, vec![Field::new("ELEV", FieldType::Double)]);
            let (mut count, mut left_out) = (0usize, 0usize);
            // The higher side is on the left of a line as the grid is drawn north up: on a raster
            // placed the other way round on one axis (rows going up, say) the line is turned back.
            // By the signs, not the product, which a tiny pixel size rounds to zero.
            let mirrored = (r.transform.pixel_width < 0.0) == (r.transform.pixel_height < 0.0);
            crate::control::begin(levels.len());
            for (at, (level, segs)) in levels.iter().zip(&marched.segs).enumerate() {
                crate::control::check()?;
                crate::control::reached(at);
                let (lines, gone) = polylines(&surface, segs, at, &levels)?;
                left_out += gone;
                count += lines.len();
                for mut line in lines {
                    if mirrored {
                        line.reverse();
                    }
                    out.push_next(Some(Geometry::Line(vec![line])), vec![Value::Float(*level)]);
                }
            }
            crate::control::finish();
            if count == 0 {
                return Err(format!("the levels cut no line through the squares of '{name}' that have four values"));
            }
            messages.push(format!(
                "Contour: {count} line(s) at {} level(s) {how}{from_to}, from band {} of '{name}' (values times {})",
                levels.len(),
                plan.band + 1,
                plan.z_factor
            ));
            if left_out > 0 {
                losses.push(LossMessage {
                    code: LossCode::DroppedFeature,
                    text: format!(
                        "Contour: {left_out} line(s) that shrank to a point, at a cell exactly at a level, or had an end that could not be placed, were not written"
                    ),
                });
            }
        }
        Kind::Polygons => {
            out = Dataset::new(
                out_name(p, format!("{name}_ContourPolygons")),
                GeometryType::Polygon,
                vec![Field::new("ELEV_MIN", FieldType::Double), Field::new("ELEV_MAX", FieldType::Double)],
            );
            // What the march holds (segments and border sides) and the pieces of the borders share one
            // limit: the pieces are charged as the records are.
            let held = marched.borders.len() + marched.segs.iter().map(Vec::len).sum::<usize>();
            let room = cap.saturating_sub(held);
            let by_band = border_pieces(&surface, &marched.borders, &levels, room, cap, name)?;
            let (mut bands, mut parts, mut flat, mut broken) = (0usize, 0usize, 0usize, 0usize);
            let (mut first_written, mut top_written) = (false, false);
            let count = by_band.len();
            crate::control::begin(count);
            for (b, mut pieces) in by_band.into_iter().enumerate() {
                crate::control::check()?;
                crate::control::reached(b);
                let below = b.checked_sub(1).and_then(|low| marched.segs.get(low).map(|segs| (low, segs)));
                let above = marched.segs.get(b);
                // The room for them at once, not by doubling: the band's list is counted as it is.
                pieces.reserve_exact(below.map_or(0, |(_, segs)| segs.len()) + above.map_or(0, Vec::len));
                if let Some((low, segs)) = below {
                    pieces.extend(
                        segs.iter().map(|(a, z)| Piece { from: surface.vertex(*a, low, &levels), to: surface.vertex(*z, low, &levels) }),
                    );
                }
                if let Some(high) = above {
                    pieces.extend(
                        high.iter().map(|(a, z)| Piece { from: surface.vertex(*z, b, &levels), to: surface.vertex(*a, b, &levels) }),
                    );
                }
                cancel_pairs(&mut pieces)?;
                let band = band_polygons(&surface, &pieces, &levels)?;
                (flat, broken) = (flat + band.flat, broken + band.broken);
                if band.polygons.is_empty() {
                    continue;
                }
                let min = if b == 0 { lowest } else { levels.get(b - 1).copied().unwrap_or(lowest) };
                let max = levels.get(b).copied().unwrap_or(highest);
                bands += 1;
                (first_written, top_written) = (first_written || b == 0, top_written || b + 1 == count);
                parts += band.polygons.len();
                out.push_next(Some(Geometry::Polygon(band.polygons)), vec![Value::Float(min), Value::Float(max)]);
            }
            crate::control::finish();
            if bands == 0 {
                return Err(format!("band {} of '{name}' has no square of four values to make a polygon of", plan.band + 1));
            }
            // The rules for the first and last bands only where those bands were written.
            let last = if top_written {
                format!(", except the last, which includes its ELEV_MAX, the highest value, {highest}")
            } else {
                String::new()
            };
            let first = if first_written { format!(" (the first band starts at the lowest value, {lowest})") } else { String::new() };
            messages.push(format!(
                "Contour: {bands} band(s) of {parts} polygon(s) at {} level(s) {how}{from_to}, from band {} of '{name}' (values times {}): each band holds the values from ELEV_MIN up to, not including, ELEV_MAX{last}{first}",
                levels.len(),
                plan.band + 1,
                plan.z_factor
            ));
            messages.push(
                "The bands cover the squares between the centres of the cells that have a value: the area from the first cell centre to the last, half a cell inside the raster's edge, and around the cells with no value".into(),
            );
            losses.extend(ring_losses(flat, broken));
        }
    }
    if marched.unusable > 0 {
        messages.push(format!(
            "{} of the {} squares of four neighbouring cell centres have a cell with no value: no contour passes through them",
            marched.unusable, marched.squares
        ));
    }
    if outside > 0 {
        messages.push(format!(
            "{outside} of the levels given lie outside the values of band {} ({lowest} to {highest}) and make nothing",
            plan.band + 1
        ));
    }
    if let Some((fw, fh)) = r.overview {
        losses.push(LossMessage {
            code: LossCode::ApproximatedOverview,
            text: format!(
                "Contour: '{name}' is held as an overview of its file ({w} × {h} of its {fw} × {fh} cells): the contours follow those cells, not the file's"
            ),
        });
    }
    if r.crs != Crs::LonLat {
        out.held_in = r.crs;
        out.crs = Some(r.crs);
    }
    Ok(ToolResult { output: Output::Layer(out), messages, losses })
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustgis_data::raster::{ColorHint, GeoTransform};

    struct One<'a>(&'a Raster);

    impl Inputs for One<'_> {
        fn dataset(&self, _: &str) -> Option<&Dataset> {
            None
        }
        fn selection(&self, _: &str) -> &[usize] {
            &[]
        }
        fn raster(&self, layer: &str) -> Option<crate::RasterInput<'_>> {
            (layer == "dem").then_some(crate::RasterInput { raster: self.0, path: None, embedded: None, header_only: false })
        }
    }

    const NODATA: f32 = -9999.0;

    /// A grid of `width × height` cells of 10 × 10, its top left corner at (1000, 5000), each
    /// `z(col, row)`, -9999 its no-data, in UTM 23S.
    fn dem(width: u32, height: u32, z: impl Fn(f64, f64) -> f64) -> Raster {
        let values = (0..height).flat_map(|row| (0..width).map(move |col| (col, row))).map(|(c, r)| z(c.into(), r.into()) as f32).collect();
        let transform = GeoTransform { origin_x: 1000., origin_y: 5000., pixel_width: 10., pixel_height: -10. };
        Raster::new("dem", width, height, vec![values], transform, Crs::Epsg(32723), Some(f64::from(NODATA)), ColorHint::Gray, "Float32")
            .unwrap()
    }

    /// Where the centre of cell (`col`, `row`) is.
    fn centre(col: f64, row: f64) -> (f64, f64) {
        (1000. + (col + 0.5) * 10., 5000. - (row + 0.5) * 10.)
    }

    fn contour(r: &Raster, p: Json) -> Result<ToolResult, String> {
        let mut p = p;
        p["input"] = Json::from("dem");
        run(&One(r), &p)
    }

    fn layer(result: &ToolResult) -> &Dataset {
        let Output::Layer(ds) = &result.output else { panic!("a layer") };
        ds
    }

    fn number(ds: &Dataset, row: usize, field: &str) -> f64 {
        match ds.value(row, ds.field_index(field).unwrap()) {
            Value::Float(v) => *v,
            v => panic!("{field}: {v:?}"),
        }
    }

    /// The lines of a layer as (level, points).
    fn lines(result: &ToolResult) -> Vec<(f64, Vec<Coord>)> {
        let ds = layer(result);
        (0..ds.features.len())
            .map(|i| {
                let Some(Geometry::Line(parts)) = ds.features.geometry(i) else { panic!("a line") };
                assert_eq!(parts.len(), 1);
                (number(ds, i, "ELEV"), parts[0].clone())
            })
            .collect()
    }

    /// The bands of a layer as (min, max, polygons).
    fn bands(result: &ToolResult) -> Vec<(f64, f64, Vec<Vec<Vec<Coord>>>)> {
        let ds = layer(result);
        (0..ds.features.len())
            .map(|i| {
                let Some(Geometry::Polygon(polys)) = ds.features.geometry(i) else { panic!("a polygon") };
                (number(ds, i, "ELEV_MIN"), number(ds, i, "ELEV_MAX"), polys.clone())
            })
            .collect()
    }

    /// The area of a polygon layer's feature: its outer rings less its holes.
    fn area(polys: &[Vec<Vec<Coord>>]) -> f64 {
        polys
            .iter()
            .map(|rings| {
                let a: Vec<f64> = rings.iter().map(|r| signed_area(&r[..r.len() - 1])).collect();
                a[0] - a[1..].iter().map(|h| h.abs()).sum::<f64>()
            })
            .sum()
    }

    /// Every feature of the layer is valid (OGC rules), written outer rings anticlockwise and holes
    /// clockwise.
    fn assert_valid(result: &ToolResult) {
        let ds = layer(result);
        for i in 0..ds.features.len() {
            let g = ds.features.geometry(i);
            let checked = crate::validity::check(g, crate::validity::MAX_WORK);
            assert!(checked.problems.is_empty(), "feature {i}: {:?}", checked.problems.iter().map(|p| p.describe()).collect::<Vec<_>>());
            if let Some(Geometry::Polygon(polys)) = g {
                for rings in polys {
                    for (n, ring) in rings.iter().enumerate() {
                        let a = signed_area(&ring[..ring.len() - 1]);
                        assert!((a > 0.0) == (n == 0), "feature {i}: ring {n} goes the wrong way");
                    }
                }
            }
        }
    }

    fn near(a: f64, b: f64) {
        assert!((a - b).abs() < 1e-9, "{a} is not {b}");
    }

    #[test]
    fn a_plane_has_straight_lines_at_the_levels() {
        // z = column × 10: the level 25 is at column 2.5, along a vertical line.
        let r = dem(6, 5, |c, _| c * 10.0);
        let result = contour(&r, serde_json::json!({"interval": 25})).unwrap();
        let got = lines(&result);
        // 25, and 50: the highest value, whose cells are at the level and so above it.
        assert_eq!(got.iter().map(|l| l.0).collect::<Vec<_>>(), [25.0, 50.0]);
        let pts = &got[0].1;
        assert_eq!(pts.len(), 5);
        for p in pts {
            near(p.x, centre(2.5, 0.0).0);
        }
        // From the first row to the last, or the other way round, at every row's centre.
        let ys: Vec<f64> = pts.iter().map(|p| p.y).collect();
        let want: Vec<f64> = (0..5).map(|row| centre(0.0, f64::from(row)).1).collect();
        assert!(ys == want || ys.iter().rev().copied().collect::<Vec<_>>() == want, "{ys:?}");
        // Levels 10, 20, ..., 50: five lines, at columns 1 to 5, each with its ELEV.
        let result = contour(&r, serde_json::json!({"interval": 10})).unwrap();
        let got = lines(&result);
        assert_eq!(got.iter().map(|l| l.0).collect::<Vec<_>>(), [10.0, 20.0, 30.0, 40.0, 50.0]);
        for (level, pts) in &got {
            for p in pts {
                near(p.x, centre(level / 10.0, 0.0).0);
            }
        }
        assert!(result.messages[0].starts_with("Contour: 5 line(s) at 5 level(s) every 10 from 0, from 10 to 50"), "{:?}", result.messages);
        assert_valid(&result);
        let ds = layer(&result);
        assert_eq!((ds.geometry_type, ds.crs, ds.held_in), (GeometryType::Polyline, Some(Crs::Epsg(32723)), Crs::Epsg(32723)));
    }

    #[test]
    fn a_cone_has_closed_circles_around_its_top() {
        // z = 100 - distance from (10, 10), in cells × 10.
        let r = dem(21, 21, |c, row| 100.0 - 10.0 * ((c - 10.0).powi(2) + (row - 10.0).powi(2)).sqrt());
        let result = contour(&r, serde_json::json!({"levels": [20, 40, 60, 80]})).unwrap();
        let got = lines(&result);
        assert_eq!(got.iter().map(|l| l.0).collect::<Vec<_>>(), [20.0, 40.0, 60.0, 80.0]);
        let (cx, cy) = centre(10.0, 10.0);
        for (level, pts) in &got {
            assert_eq!(pts.first(), pts.last(), "closed");
            let radius = (100.0 - level) / 10.0 * 10.0;
            for p in pts {
                let d = ((p.x - cx).powi(2) + (p.y - cy).powi(2)).sqrt();
                // Linear interpolation across a cell is exact along the axes and within a few percent elsewhere.
                assert!((d - radius).abs() < 0.04 * radius + 1e-9, "level {level}: {d} from the top, not {radius}");
            }
        }
        // On the axes the interpolation is exact: the circle of 80 crosses the row through the top at 2 cells.
        let p = got[3].1.iter().find(|p| (p.y - cy).abs() < 1e-9 && p.x > cx).unwrap();
        near(p.x - cx, 20.0);
        assert_valid(&result);
    }

    #[test]
    fn base_levels_and_the_z_factor_move_the_lines() {
        let r = dem(6, 3, |c, _| c * 10.0);
        let at = |p: Json| lines(&contour(&r, p).unwrap()).iter().map(|l| l.0).collect::<Vec<_>>();
        assert_eq!(at(serde_json::json!({"interval": 20, "base": 5})), [5.0, 25.0, 45.0]);
        assert_eq!(at(serde_json::json!({"interval": 20, "base": 12})), [12.0, 32.0]);
        assert_eq!(at(serde_json::json!({"levels": [45, 5, 25, 25]})), [5.0, 25.0, 45.0]);
        assert_eq!(at(serde_json::json!({"levels": "30; 10, 20"})), [10.0, 20.0, 30.0]);
        // Levels are in the values times the z factor: 3.28 turns metres to feet.
        let result = contour(&r, serde_json::json!({"interval": 100, "zFactor": 3.28084})).unwrap();
        let got = lines(&result);
        assert_eq!(got.iter().map(|l| l.0).collect::<Vec<_>>(), [100.0]);
        near(got[0].1[0].x, centre(100.0 / 3.28084 / 10.0, 0.0).0);
        // Levels outside the range make nothing, and it is said.
        let result = contour(&r, serde_json::json!({"levels": [-10, 25, 500]})).unwrap();
        assert!(result.messages.iter().any(|m| m.starts_with("2 of the levels given lie outside the values of band 1 (0 to 50)")));
        // A cell exactly at a level is above it: 0, the lowest value, makes no line, 50 does.
        assert_eq!(at(serde_json::json!({"interval": 50})), [50.0]);
    }

    #[test]
    fn a_saddle_is_cut_one_way_and_never_crosses_itself() {
        // High at two opposite corners, low at the others: the average, 5, is above 4.
        let r = dem(2, 2, |c, row| if (c + row) % 2.0 == 0.0 { 10.0 } else { 0.0 });
        for (level, segments) in [(4.0, 2), (6.0, 2)] {
            let result = contour(&r, serde_json::json!({"levels": [level]})).unwrap();
            let got = lines(&result);
            assert_eq!(got.len(), segments, "{level}: {got:?}");
            assert!(got.iter().all(|l| l.1.len() == 2));
            // The two segments don't meet.
            let (a, b) = (&got[0].1, &got[1].1);
            assert!(a.iter().all(|p| !b.contains(p)), "{got:?}");
            assert_valid(&result);
        }
        // Above the average the higher corners are joined: each lower corner is cut off, so the
        // segments are next to the lower corners (here top right and bottom left).
        let result = contour(&r, serde_json::json!({"levels": [4]})).unwrap();
        let near_corner = |l: &(f64, Vec<Coord>), corner: (f64, f64)| {
            l.1.iter().all(|p| (p.x - corner.0).abs() <= 5.0 + 1e-9 && (p.y - corner.1).abs() <= 5.0 + 1e-9)
        };
        let (tr, bl) = (centre(1.0, 0.0), centre(0.0, 1.0));
        let got = lines(&result);
        assert!(got.iter().any(|l| near_corner(l, tr)) && got.iter().any(|l| near_corner(l, bl)), "{got:?}");
        // A bigger grid of them is never a crossing line.
        let r = dem(9, 9, |c, row| if (c + row) % 2.0 == 0.0 { 10.0 } else { 0.0 });
        for level in [3.0, 5.0, 7.0] {
            assert_valid(&contour(&r, serde_json::json!({"levels": [level]})).unwrap());
            assert_valid(&contour(&r, serde_json::json!({"levels": [level], "outputType": "Polygons"})).unwrap());
        }
    }

    #[test]
    fn polygons_are_bands_between_the_levels() {
        let r = dem(6, 5, |c, _| c * 10.0);
        let result = contour(&r, serde_json::json!({"interval": 20, "outputType": "Polygons"})).unwrap();
        let got = bands(&result);
        // [0, 20), [20, 40), [40, 50]: the first from the lowest value, the last to the highest.
        assert_eq!(got.iter().map(|b| (b.0, b.1)).collect::<Vec<_>>(), [(0.0, 20.0), (20.0, 40.0), (40.0, 50.0)]);
        // The squares between the first and last cell centres: 5 × 4 cells of 10 × 10.
        let cell = 10.0 * 10.0;
        let covered = 5.0 * 4.0 * cell;
        near(got.iter().map(|b| area(&b.2)).sum::<f64>(), covered);
        near(area(&got[0].2), 2.0 * 4.0 * cell);
        near(area(&got[1].2), 2.0 * 4.0 * cell);
        near(area(&got[2].2), 1.0 * 4.0 * cell);
        assert!(got.iter().all(|b| b.2.len() == 1));
        assert_valid(&result);
        // The edges are the lines: the vertices of the band between 20 and 40 on its sides are those of the lines.
        let lines_at = lines(&contour(&r, serde_json::json!({"interval": 20})).unwrap());
        for (level, pts) in &lines_at {
            let band = got.iter().find(|b| b.0 == *level).unwrap();
            let ring = &band.2[0][0];
            for p in pts {
                assert!(ring.contains(p), "{p:?} of the line at {level} is not a vertex of its band");
            }
        }
        let ds = layer(&result);
        assert_eq!((ds.geometry_type, ds.crs), (GeometryType::Polygon, Some(Crs::Epsg(32723))));
        assert!(result.losses.is_empty(), "{:?}", result.losses);
    }

    #[test]
    fn bands_around_a_peak_have_holes_and_cover_all() {
        let r = dem(21, 21, |c, row| 99.0 - 10.0 * ((c - 10.0).powi(2) + (row - 10.0).powi(2)).sqrt());
        let result = contour(&r, serde_json::json!({"levels": [20, 40, 60, 80], "outputType": "Polygons"})).unwrap();
        let got = bands(&result);
        assert_eq!(got.len(), 5);
        // The first band starts at the lowest value, a corner's: 99 less 10 × the half diagonal.
        assert!((got[0].0 - (99.0 - 10.0 * 200f64.sqrt())).abs() < 1e-4, "{}", got[0].0);
        assert_eq!(got.iter().skip(1).map(|b| b.0).collect::<Vec<_>>(), [20.0, 40.0, 60.0, 80.0]);
        assert_eq!(got.iter().map(|b| b.1).collect::<Vec<_>>(), [20.0, 40.0, 60.0, 80.0, 99.0]);
        // Every band but the top one is a ring with a hole where the next one lies.
        for (n, b) in got.iter().enumerate().take(4) {
            assert!(b.2.len() == 1 && b.2[0].len() == 2, "band {n}: {:?}", b.2.iter().map(Vec::len).collect::<Vec<_>>());
        }
        assert_eq!(got[4].2[0].len(), 1);
        near(got.iter().map(|b| area(&b.2)).sum::<f64>(), 20.0 * 20.0 * 100.0);
        assert_valid(&result);
    }

    #[test]
    fn no_data_makes_holes_and_ends_at_the_border() {
        let nodata = f64::from(NODATA);
        // A hole of three cells inside, and a border of no-data on the left and the top.
        let r = dem(12, 10, |c, row| {
            if c == 0.0 || row == 0.0 || ((5.0..=6.0).contains(&c) && (4.0..=5.0).contains(&row)) { nodata } else { c * 10.0 + row }
        });
        // Two bands, the hole (values 50 to 66) inside the first.
        let result = contour(&r, serde_json::json!({"interval": 100, "outputType": "Polygons"})).unwrap();
        assert_valid(&result);
        let got = bands(&result);
        assert_eq!(got.iter().map(|b| (b.0, b.1)).collect::<Vec<_>>(), [(11.0, 100.0), (100.0, 119.0)]);
        // The squares with four values: columns 1-11, rows 1-9 are 10 × 8 squares, less those touching the hole (3 × 3).
        let squares = 10.0 * 8.0 - 9.0;
        near(got.iter().map(|b| area(&b.2)).sum::<f64>(), squares * 100.0);
        assert!(got[0].2.iter().any(|p| p.len() == 2), "the first band has a hole");
        assert!(got[1].2.iter().all(|p| p.len() == 1));
        // The same with the bands cut at 30, 60 and 90: the hole is on two of them.
        let cut = contour(&r, serde_json::json!({"interval": 30, "outputType": "Polygons"})).unwrap();
        assert_valid(&cut);
        near(bands(&cut).iter().map(|b| area(&b.2)).sum::<f64>(), squares * 100.0);
        assert!(
            result.messages.iter().any(|m| m.contains("squares of four neighbouring cell centres have a cell with no value")),
            "{:?}",
            result.messages
        );
        // Lines stop at the squares with no value: none has a vertex there.
        let result = contour(&r, serde_json::json!({"interval": 30})).unwrap();
        let (x0, y0) = centre(1.0, 1.0);
        for (_, pts) in lines(&result) {
            for p in pts {
                assert!(p.x >= x0 - 1e-9 && p.y <= y0 + 1e-9, "{p:?}");
                assert!(
                    !((p.x > centre(4.0, 0.0).0 && p.x < centre(7.0, 0.0).0) && (p.y < centre(0.0, 3.0).1 && p.y > centre(0.0, 6.0).1)),
                    "{p:?}"
                );
            }
        }
        assert_valid(&result);
    }

    #[test]
    fn values_at_the_levels_keep_the_bands_valid() {
        // Whole numbers, with the levels on them, and plateaus, pits and a diagonal ridge.
        let r = dem(24, 24, |c, row| ((c - 11.5).abs() + (row - 11.5).abs()).floor() + if (c + row) % 5.0 == 0.0 { 1.0 } else { 0.0 });
        for interval in [1, 2, 3] {
            let result = contour(&r, serde_json::json!({"interval": interval, "outputType": "Polygons"})).unwrap();
            assert_valid(&result);
            near(bands(&result).iter().map(|b| area(&b.2)).sum::<f64>(), 23.0 * 23.0 * 100.0);
            assert_valid(&contour(&r, serde_json::json!({"interval": interval})).unwrap());
        }
        // A cell alone at a level, in a flat: the loop around it has no length.
        let r = dem(5, 5, |c, row| if c == 2.0 && row == 2.0 { 10.0 } else { 0.0 });
        let result = contour(&r, serde_json::json!({"interval": 10, "outputType": "Polygons"})).unwrap();
        assert_valid(&result);
        near(bands(&result).iter().map(|b| area(&b.2)).sum::<f64>(), 4.0 * 4.0 * 100.0);
    }

    #[test]
    fn a_band_touched_at_two_opposite_places_is_two_polygons() {
        // A ridge across the middle row, at the level on its two ends: the lower band has two
        // separate interiors (above and below the ridge) that meet at the two end cells.
        let r = dem(3, 3, |c, row| if row == 1.0 { if c == 1.0 { 2.0 } else { 1.0 } } else { 0.0 });
        let result = contour(&r, serde_json::json!({"levels": [1], "outputType": "Polygons"})).unwrap();
        assert_valid(&result);
        let got = bands(&result);
        assert_eq!(got.iter().map(|b| (b.0, b.1, b.2.len())).collect::<Vec<_>>(), [(0.0, 1.0, 2), (1.0, 2.0, 1)]);
        assert!(got.iter().all(|b| b.2.iter().all(|p| p.len() == 1)), "no holes: {got:?}");
        near(area(&got[0].2), 3.0 * 100.0);
        near(area(&got[1].2), 100.0);
        assert!(result.losses.is_empty(), "{:?}", result.losses);
        // A hole that touches its shell at one place only is still a hole of one polygon.
        let r = dem(3, 3, |c, row| if row == 1.0 && c > 0.0 { if c == 1.0 { 2.0 } else { 1.0 } } else { 0.0 });
        let result = contour(&r, serde_json::json!({"levels": [1], "outputType": "Polygons"})).unwrap();
        assert_valid(&result);
        let got = bands(&result);
        assert_eq!(got[0].2.len(), 1, "{got:?}");
        assert_eq!(got[0].2[0].len(), 2, "a shell with a hole: {got:?}");
        near(got.iter().map(|b| area(&b.2)).sum::<f64>(), 4.0 * 100.0);
    }

    #[test]
    fn a_south_up_raster_gives_the_same_shapes() {
        let transform = GeoTransform { origin_x: 1000., origin_y: 4000., pixel_width: 10., pixel_height: 10. };
        let values = (0..5).flat_map(|_| (0..6).map(|c| c as f32 * 10.0)).collect();
        let r = Raster::new("dem", 6, 5, vec![values], transform, Crs::Epsg(32723), None, ColorHint::Gray, "Float32").unwrap();
        let result = contour(&r, serde_json::json!({"interval": 20, "outputType": "Polygons"})).unwrap();
        assert_valid(&result);
        near(bands(&result).iter().map(|b| area(&b.2)).sum::<f64>(), 5.0 * 4.0 * 100.0);
    }

    #[test]
    fn a_geographic_raster_is_held_in_longitude_and_latitude() {
        let transform = GeoTransform { origin_x: -44.0, origin_y: -20.0, pixel_width: 0.01, pixel_height: -0.01 };
        let values = (0..25).map(|i| (i % 5) as f32 * 10.0).collect();
        let r = Raster::new("dem", 5, 5, vec![values], transform, Crs::LonLat, None, ColorHint::Gray, "Float32").unwrap();
        let result = contour(&r, serde_json::json!({"interval": 15})).unwrap();
        let ds = layer(&result);
        assert_eq!((ds.crs, ds.held_in), (None, Crs::LonLat));
        near(lines(&result)[0].1[0].x, -44.0 + 1.5 * 0.01 + 0.005);
    }

    #[test]
    fn bad_parameters_are_refused() {
        let r = dem(6, 5, |c, _| c * 10.0);
        let said = |p: Json| contour(&r, p).err().unwrap_or_default();
        assert_eq!(said(serde_json::json!({})), "give an interval (with a base to count from, 0 by default) or a list of levels");
        assert_eq!(said(serde_json::json!({"interval": 5, "levels": [1]})), "give either an interval or a list of levels, not both");
        assert_eq!(said(serde_json::json!({"interval": 0})), "interval must be more than 0");
        assert_eq!(said(serde_json::json!({"interval": -3})), "interval must be more than 0");
        assert_eq!(said(serde_json::json!({"interval": "wide"})), "interval must be a number");
        assert_eq!(said(serde_json::json!({"interval": 5, "base": "x"})), "base must be a number");
        assert_eq!(said(serde_json::json!({"interval": 5, "zFactor": 0})), "zFactor must be a number other than 0");
        assert_eq!(
            said(serde_json::json!({"levels": ["a"]})),
            "levels must be numbers: a list such as [100, 200] or text such as \"100, 200\""
        );
        assert_eq!(said(serde_json::json!({"interval": 5, "outputType": "shells"})), "outputType must be Lines or Polygons (not 'shells')");
        let e = said(serde_json::json!({"interval": 5, "band": 2}));
        assert!(e.contains("band"), "{e}");
        // An interval that would make too many levels is refused, saying how many.
        let e = said(serde_json::json!({"interval": 0.001}));
        assert!(
            e.starts_with("an interval of 0.001 would make 5")
                && e.ends_with(" contour levels between 0 and 50, more than the 10000 allowed: use a larger interval"),
            "{e}"
        );
        assert_eq!(
            said(serde_json::json!({"interval": 1e-300})),
            format!(
                "an interval of {} is too small for values from 0 to 50, counted from 0: its levels would not be distinct numbers",
                1e-300_f64
            )
        );
        // No level in the range.
        assert!(said(serde_json::json!({"levels": [900]})).starts_with("no level falls between the lowest value, 0, and the highest, 50"));
        // Not a raster, or no raster by that name.
        let mut p = serde_json::json!({"input": "roads", "interval": 5});
        assert_eq!(run(&One(&r), &p).err().as_deref(), Some("no raster layer named 'roads': choose the raster to contour"));
        p["input"] = Json::from("dem");
        // A raster with no values.
        let empty = dem(4, 4, |_, _| f64::from(NODATA));
        assert_eq!(contour(&empty, serde_json::json!({"interval": 5})).err().as_deref(), Some("band 1 of 'dem' has no values to contour"));
        // One cell wide.
        let thin = dem(1, 5, |_, row| row);
        assert!(contour(&thin, serde_json::json!({"interval": 1})).unwrap_err().contains("at least 2 × 2"));
    }

    #[test]
    fn a_run_looks_at_cancel_and_counts_rows() {
        use crate::control::Control;
        let r = dem(60, 50, |c, row| 100.0 + 40.0 * (c / 7.0).sin() * (row / 5.0).cos());
        for output in ["Lines", "Polygons"] {
            let p = serde_json::json!({"interval": 10, "outputType": output});
            let counting = Control::cancelled_at_look(u64::MAX);
            crate::run_under("Contour", &counting, || contour(&r, p.clone())).unwrap();
            assert!(counting.looked() > 50, "{output}: looked {} times", counting.looked());
            let cancel = Control::cancelled_at_look(3);
            let err = crate::run_under("Contour", &cancel, || contour(&r, p.clone())).unwrap_err();
            assert!(err.contains("cancelled"), "{err}");
        }
    }

    fn surface(r: &Raster) -> Surface<'_> {
        Surface { r, data: r.bands[0].data.as_slice(), w: r.width as usize, h: r.height as usize, z_factor: 1.0 }
    }

    #[test]
    fn levels_may_be_typed_as_a_bracketed_list() {
        let r = dem(6, 3, |c, _| c * 10.0);
        let at = |p: Json| lines(&contour(&r, p).unwrap()).iter().map(|l| l.0).collect::<Vec<_>>();
        assert_eq!(at(serde_json::json!({"levels": "[10, 25,40]"})), [10.0, 25.0, 40.0]);
        assert_eq!(at(serde_json::json!({"levels": " [ 30 ] "})), [30.0]);
        assert!(contour(&r, serde_json::json!({"levels": "[10, x]"})).is_err());
    }

    #[test]
    fn more_listed_levels_than_allowed_are_refused() {
        let r = dem(2, 2, |c, _| c * 20000.0);
        let list = |n: u32| serde_json::json!({"levels": (1..=n).collect::<Vec<u32>>()});
        let err = contour(&r, list(10_001)).unwrap_err();
        assert!(err.starts_with("levels lists 10001 levels between 0 and 20000, more than the 10000 allowed"), "{err}");
        assert_eq!(lines(&contour(&r, list(10_000)).unwrap()).len(), 10_000);
        // Levels outside the values, and repeats, don't count.
        let mut many: Vec<u32> = (1..=10_000).collect();
        many.extend(30_000..40_000);
        many.extend(1..=500);
        assert_eq!(lines(&contour(&r, serde_json::json!({"levels": many})).unwrap()).len(), 10_000);
    }

    #[test]
    fn a_z_factor_that_overflows_a_value_is_refused() {
        let r = dem(3, 2, |c, _| if c == 2.0 { 2.0 } else { 1.0 });
        for output in ["Lines", "Polygons"] {
            let err = contour(&r, serde_json::json!({"levels": [1.5], "zFactor": 1e308, "outputType": output})).unwrap_err();
            assert!(err.starts_with("zFactor is too large"), "{err}");
        }
        // A value that is no-data stays no-data and is not an overflow.
        let r = dem(3, 2, |c, _| if c == 2.0 { f64::from(NODATA) } else { 1.0 });
        assert!(contour(&r, serde_json::json!({"levels": [1e308], "zFactor": 1e308, "outputType": "Polygons"})).is_ok());
    }

    #[test]
    fn huge_values_are_cut_where_the_same_small_ones_are() {
        // Two columns of -1 and 1: the line at 0 is midway, also when the difference, 2e308, is no number.
        let r = dem(2, 2, |c, _| if c == 0.0 { -1.0 } else { 1.0 });
        let result = contour(&r, serde_json::json!({"levels": [0], "zFactor": 1e308})).unwrap();
        for p in &lines(&result)[0].1 {
            near(p.x, centre(0.5, 0.0).0);
        }
        // A saddle whose four corners add up to more than a number: pairs as it does at a factor of 1.
        let r = dem(2, 2, |c, row| if (c + row) % 2.0 == 0.0 { 1.0 } else { 0.5 });
        let small = lines(&contour(&r, serde_json::json!({"levels": [0.8]})).unwrap());
        let big = lines(&contour(&r, serde_json::json!({"levels": [8e307], "zFactor": 1e308})).unwrap());
        assert_eq!(small.len(), 2);
        assert_eq!(big.len(), 2);
        let key = |l: &(f64, Vec<Coord>)| l.1.iter().map(|p| ((p.x * 1e6).round() as i64, (p.y * 1e6).round() as i64)).collect::<Vec<_>>();
        let (mut a, mut b): (Vec<_>, Vec<_>) = (small.iter().map(key).collect(), big.iter().map(key).collect());
        a.iter_mut().chain(b.iter_mut()).for_each(|k| k.sort());
        a.sort();
        b.sort();
        assert_eq!(a, b);
    }

    #[test]
    fn border_sides_count_in_the_memory_cap() {
        // Two blocks of valid cells with no-data between: no contour crosses them, only borders.
        let r = dem(5, 2, |c, _| if c == 2.0 { f64::from(NODATA) } else { 1.0 });
        let s = surface(&r);
        let found = march_within(&s, &[], true, "dem", 1000).unwrap();
        assert_eq!(found.borders.len(), 8);
        let err = march_within(&s, &[], true, "dem", 7).err().unwrap();
        assert!(err.contains("more than 7 segments and border sides"), "{err}");
        assert!(march_within(&s, &[], true, "dem", 8).is_ok());
        // Without polygons there are no borders to count.
        assert!(march_within(&s, &[], false, "dem", 0).is_ok());
    }

    #[test]
    fn a_side_that_spans_many_levels_counts_its_pieces() {
        let r = dem(2, 2, |c, _| c * 100.0);
        let s = surface(&r);
        let levels = [10.0, 20.0, 30.0];
        let found = march_within(&s, &levels, true, "dem", 1000).unwrap();
        // The two sides along the rows run from 0 to 100: a piece in each of 4 bands, twice.
        let by_band = border_pieces(&s, &found.borders, &levels, 1000, 1000, "dem").unwrap();
        assert!(by_band.iter().all(|b| b.len() >= 2), "{:?}", by_band.iter().map(Vec::len).collect::<Vec<_>>());
        let total: usize = by_band.iter().map(Vec::len).sum();
        let err = border_pieces(&s, &found.borders, &levels, total - 1, 5000, "dem").err().unwrap();
        assert!(err.contains("more than 5000 segments, border sides and pieces of band borders"), "{err}");
        assert!(border_pieces(&s, &found.borders, &levels, total, 5000, "dem").is_ok());
    }

    #[test]
    fn what_is_left_out_is_a_loss_and_what_is_whole_is_not() {
        let lost = |r: &ToolResult| r.losses.iter().map(|l| l.code).collect::<Vec<_>>();
        // A cell alone at a level: its loop shrinks to a point, in the lines.
        let r = dem(5, 5, |c, row| if c == 2.0 && row == 2.0 { 10.0 } else { 0.0 });
        let result = contour(&r, serde_json::json!({"levels": [5, 10]})).unwrap();
        assert_eq!(lines(&result).iter().map(|l| l.0).collect::<Vec<_>>(), [5.0]);
        assert_eq!(lost(&result), [LossCode::DroppedFeature]);
        assert!(result.losses[0].text.starts_with("Contour: 1 line(s) that shrank to a point"), "{:?}", result.losses);
        // In the polygons the same cell makes no ring at all (its loop is cancelled out, not left
        // out), so nothing is lost and the bands cover the whole area.
        let result = contour(&r, serde_json::json!({"levels": [5, 10], "outputType": "Polygons"})).unwrap();
        assert!(result.losses.is_empty(), "{:?}", result.losses);
        assert_valid(&result);
        near(bands(&result).iter().map(|b| area(&b.2)).sum::<f64>(), 4.0 * 4.0 * 100.0);
        // A corner at a level that leaves a triangle of area is whole; one a unit in the last place
        // under it leaves a ring the coordinates can't tell from a point (see
        // `a_ring_that_the_coordinates_cannot_tell_apart_is_left_out_and_said`).
        let corner = dem(2, 2, |c, row| if c == 0.0 && row == 0.0 { 1.0 } else { 0.0 });
        let result = contour(&corner, serde_json::json!({"levels": [0.5], "outputType": "Polygons"})).unwrap();
        assert!(result.losses.is_empty(), "{:?}", result.losses);
        assert_valid(&result);
        // Whole results lose nothing.
        let ramp = dem(6, 5, |c, _| c * 10.0);
        for output in ["Lines", "Polygons"] {
            let result = contour(&ramp, serde_json::json!({"interval": 20, "outputType": output})).unwrap();
            assert!(result.losses.is_empty(), "{output}: {:?}", result.losses);
        }
        // An overview of a file is said to be one.
        let mut coarse = dem(6, 5, |c, _| c * 10.0);
        coarse.overview = Some((600, 500));
        let result = contour(&coarse, serde_json::json!({"interval": 20})).unwrap();
        assert_eq!(lost(&result), [LossCode::ApproximatedOverview]);
        assert!(result.losses[0].text.contains("6 × 5 of its 600 × 500 cells"), "{:?}", result.losses);
    }

    #[test]
    fn levels_that_overflow_on_the_way_are_still_made() {
        // Two columns of -1 and 1 times 1e308, every 1e308 from -1e308: 0 and 1e308 are levels,
        // though the difference of the highest and the base, and 2 × 1e308 from it, are no numbers.
        let r = dem(2, 2, |c, _| if c == 0.0 { -1.0 } else { 1.0 });
        let result = contour(&r, serde_json::json!({"interval": 1e308, "base": -1e308, "zFactor": 1e308})).unwrap();
        assert_eq!(lines(&result).iter().map(|l| l.0).collect::<Vec<_>>(), [0.0, 1e308]);
        // The levels as numbers: those within the values, and none that overflowed.
        let (levels, outside) = levels_within(&Spacing::Every { interval: 1e308, base: -1e308 }, -1e308, 1e308).unwrap();
        assert_eq!((levels, outside), (vec![0.0, 1e308], 0));
        // An interval too small to tell the levels apart is still refused.
        let err = levels_within(&Spacing::Every { interval: 1e-300, base: -1e308 }, -1e308, 1e308).unwrap_err();
        assert!(err.contains("too small"), "{err}");
    }

    #[test]
    fn cancel_is_looked_at_inside_a_row_of_many_segments() {
        use crate::control::Control;
        // One row of squares, each cut by 1,000 levels: 2 million segments in all.
        let r = dem(2001, 2, |c, _| if c % 2.0 == 0.0 { 0.0 } else { 10_001.0 });
        let s = surface(&r);
        let levels: Vec<f64> = (1..=1000).map(f64::from).collect();
        let counting = Control::cancelled_at_look(u64::MAX);
        crate::run_under("Contour", &counting, || march_within(&s, &levels, false, "dem", usize::MAX).map(|m| m.squares)).unwrap();
        // The row's own look is one: the rest are inside it.
        assert!(counting.looked() > 4, "looked {} times", counting.looked());
        // Cancelled at the second look, which comes inside the only row.
        let cancel = Control::cancelled_at_look(2);
        let err =
            crate::run_under("Contour", &cancel, || march_within(&s, &levels, false, "dem", usize::MAX).map(|m| m.squares)).unwrap_err();
        assert!(err.contains("cancelled"), "{err}");
    }

    #[test]
    fn cells_that_cannot_be_placed_are_refused() {
        // The left edge is a number, the right end of the row, 1.5 pixels of 1.7e308 on, is not.
        let place = |width: f64| {
            let transform = GeoTransform { origin_x: 0., origin_y: 0., pixel_width: width, pixel_height: -1. };
            let r = Raster::new("dem", 2, 2, vec![vec![0.0, 0.0, 1.0, 1.0]], transform, Crs::Epsg(3857), None, ColorHint::Gray, "Float32")
                .unwrap();
            contour(&r, serde_json::json!({"levels": [0.5]}))
        };
        let err = place(1.7e308).unwrap_err();
        assert!(err.starts_with("'dem' has cells too large or too far out for coordinates"), "{err}");
        assert_eq!(lines(&place(1.0).unwrap()).len(), 1);
    }

    #[test]
    fn the_last_band_says_it_includes_its_top() {
        let r = dem(6, 5, |c, _| c * 10.0);
        let result = contour(&r, serde_json::json!({"interval": 20, "outputType": "Polygons"})).unwrap();
        assert!(
            result.messages[0].contains("except the last, which includes its ELEV_MAX, the highest value, 50"),
            "{:?}",
            result.messages
        );
    }
    #[test]
    fn a_base_goes_with_an_interval_not_a_list() {
        let r = dem(6, 5, |c, _| c * 10.0);
        let said = |p: Json| contour(&r, p).err().unwrap_or_default();
        let refused = "base counts the levels of an interval from a starting level, and a list of levels has none: give an interval, or leave the base out";
        assert_eq!(said(serde_json::json!({"levels": [20], "base": 5})), refused);
        assert_eq!(said(serde_json::json!({"levels": "20, 30", "base": "5"})), refused);
        // The default base, 0, the form always sends, and an empty one, are not a base asked for.
        for base in [serde_json::json!(0), serde_json::json!("0"), serde_json::json!(""), Json::Null] {
            assert_eq!(lines(&contour(&r, serde_json::json!({"levels": [20], "base": base})).unwrap()).len(), 1);
        }
        // With an interval it still counts from the base.
        assert!(contour(&r, serde_json::json!({"interval": 20, "base": 5})).is_ok());
    }

    #[test]
    fn a_ridge_one_cell_wide_is_one_line_not_two() {
        // A column of cells at the level between two columns below it: each square of the ridge
        // cuts it, one the way up and one the way down, along the same cells.
        let r = dem(3, 4, |c, _| if c == 1.0 { 10.0 } else { 0.0 });
        let got = lines(&contour(&r, serde_json::json!({"levels": [10]})).unwrap());
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].1.len(), 4);
        assert!(got[0].1.iter().all(|p| (p.x - centre(1.0, 0.0).0).abs() < 1e-9), "{got:?}");
        // Contours on the two sides of it, at another level, are two lines.
        let got = lines(&contour(&r, serde_json::json!({"levels": [5]})).unwrap());
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got.iter().all(|l| l.1.len() == 4));
        // The bands still cover the squares: the ridge has no width.
        let result = contour(&r, serde_json::json!({"levels": [10], "outputType": "Polygons"})).unwrap();
        near(bands(&result).iter().map(|b| area(&b.2)).sum::<f64>(), 2.0 * 3.0 * 100.0);
    }

    #[test]
    fn a_band_of_small_but_real_area_is_kept() {
        // A corner a millionth under the level: a triangle of 5e-13 cells, which is a shape.
        let corner = dem(2, 2, |c, row| if c == 0.0 && row == 0.0 { 1.0 } else { 0.0 });
        let result = contour(&corner, serde_json::json!({"levels": [0.999999], "outputType": "Polygons"})).unwrap();
        assert!(result.losses.is_empty(), "{:?}", result.losses);
        let got = bands(&result);
        assert_eq!(got.len(), 2, "{got:?}");
        // 5e-13 cells of 100 square metres.
        assert!((area(&got[1].2) - 5e-11).abs() < 1e-12, "{}", area(&got[1].2));
        // Together with the band below, the whole square: no gap.
        near(got.iter().map(|b| area(&b.2)).sum::<f64>(), 100.0);
    }

    #[test]
    fn a_ring_that_the_coordinates_cannot_tell_apart_is_left_out_and_said() {
        let lost = |r: &ToolResult| r.losses.iter().map(|l| l.code).collect::<Vec<_>>();
        // A corner a unit in the last place under the level: a triangle of 1e-16 cells on a side,
        // which the coordinates of the ground (10 metres a cell, at 1005) can't tell from a point.
        let corner = dem(2, 2, |c, row| if c == 0.0 && row == 0.0 { 1.0 } else { 0.0 });
        let level = 1.0 - f64::EPSILON / 2.0;
        let result = contour(&corner, serde_json::json!({"levels": [level], "outputType": "Polygons"})).unwrap();
        assert_eq!(lost(&result), [LossCode::DroppedGeometry]);
        assert!(result.losses[0].text.starts_with("Contour: 1 ring(s) of the bands with no area"), "{:?}", result.losses);
        // The band below still covers the square, with the corner gone from it.
        let got = bands(&result);
        assert_eq!(got.len(), 1);
        near(area(&got[0].2), 100.0);
        // A corner under a level that leaves a triangle of area loses nothing.
        let result = contour(&corner, serde_json::json!({"levels": [0.5], "outputType": "Polygons"})).unwrap();
        assert!(result.losses.is_empty(), "{:?}", result.losses);
        assert_eq!(bands(&result).len(), 2);
    }

    #[test]
    fn rings_that_do_not_close_or_cannot_be_placed_are_a_loss() {
        let r = dem(3, 3, |c, _| c);
        let s = surface(&r);
        // Pieces that go from one cell to the next and no further: nothing to close.
        let open = [Piece { from: cell_key(0), to: cell_key(1) }];
        let band = band_polygons(&s, &open, &[]).unwrap();
        assert_eq!((band.polygons.len(), band.broken, band.flat), (0, 1, 0));
        // A ring through a crossing of a level there is none of: it can't be placed.
        let lost = crossing_key(0, 7);
        let ring =
            [Piece { from: cell_key(0), to: cell_key(1) }, Piece { from: cell_key(1), to: lost }, Piece { from: lost, to: cell_key(0) }];
        let band = band_polygons(&s, &ring, &[]).unwrap();
        assert_eq!((band.polygons.len(), band.broken), (0, 1));
        // Said once, with its code; nothing is said when nothing was left out.
        let losses = ring_losses(0, 2);
        assert_eq!(losses.len(), 1);
        assert_eq!(losses[0].code, LossCode::DroppedGeometry);
        assert_eq!(losses[0].text, "Contour: 2 ring(s) of the bands could not be closed or placed and were left out of them");
        assert!(ring_losses(0, 0).is_empty());
        assert_eq!(ring_losses(3, 1).iter().map(|l| l.code).collect::<Vec<_>>(), [LossCode::DroppedGeometry; 2]);
    }

    #[test]
    fn an_overview_is_said_for_polygons_too() {
        let mut coarse = dem(6, 5, |c, _| c * 10.0);
        coarse.overview = Some((600, 500));
        let result = contour(&coarse, serde_json::json!({"interval": 20, "outputType": "Polygons"})).unwrap();
        assert_eq!(result.losses.iter().map(|l| l.code).collect::<Vec<_>>(), [LossCode::ApproximatedOverview]);
        assert_eq!(
            result.losses[0].text,
            "Contour: 'dem' is held as an overview of its file (6 × 5 of its 600 × 500 cells): the contours follow those cells, not the file's"
        );
    }

    #[test]
    fn interval_levels_are_not_rounded_before_the_base_is_added() {
        // From 1e16, 11 apart: 1, 12 and 23 are within 0 to 25, and 11 × the step is no number of
        // doubles at that size until the base is added.
        let (levels, outside) = levels_within(&Spacing::Every { interval: 11.0, base: 1e16 }, 0.0, 25.0).unwrap();
        assert_eq!((levels, outside), (vec![1.0, 12.0, 23.0], 0));
        let r = dem(2, 2, |c, _| c * 25.0);
        let result = contour(&r, serde_json::json!({"interval": 11, "base": 1e16})).unwrap();
        assert_eq!(lines(&result).iter().map(|l| l.0).collect::<Vec<_>>(), [1.0, 12.0, 23.0]);
    }

    #[test]
    fn lines_keep_the_higher_side_on_the_left_whatever_the_placement() {
        // A line along the rows with the high values to the north: east has the north on its left.
        let go = |pixel_width: f64, pixel_height: f64, rows: [f32; 4]| {
            let transform = GeoTransform { origin_x: 1000., origin_y: 5000., pixel_width, pixel_height };
            let r = Raster::new("dem", 2, 2, vec![rows.to_vec()], transform, Crs::Epsg(32723), None, ColorHint::Gray, "Float32").unwrap();
            let line = lines(&contour(&r, serde_json::json!({"levels": [5]})).unwrap()).remove(0).1;
            (line[0], line[line.len() - 1])
        };
        // North up: the first row is the north.
        let (from, to) = go(10., -10., [10., 10., 0., 0.]);
        assert!(from.x < to.x, "{from:?} {to:?}");
        // South up: the first row is the south, so the north is the second.
        let (from, to) = go(10., 10., [0., 0., 10., 10.]);
        assert!(from.x < to.x, "{from:?} {to:?}");
        // East to west (negative pixel width), north up: the first row is still the north.
        let (from, to) = go(-10., -10., [10., 10., 0., 0.]);
        assert!(from.x < to.x, "{from:?} {to:?}");
        // Columns going west and rows going up: a turn half way round, not a mirror.
        let (from, to) = go(-10., 10., [0., 0., 10., 10.]);
        assert!(from.x < to.x, "{from:?} {to:?}");
        // Cells so small that the product of their sides rounds to zero: the signs still decide.
        let tiny = |pixel_height: f64, rows: [f32; 4]| {
            let transform = GeoTransform { origin_x: 0., origin_y: 0., pixel_width: 1e-170, pixel_height };
            let r = Raster::new("dem", 2, 2, vec![rows.to_vec()], transform, Crs::Epsg(32723), None, ColorHint::Gray, "Float32").unwrap();
            let line = lines(&contour(&r, serde_json::json!({"levels": [5]})).unwrap()).remove(0).1;
            (line[0], line[line.len() - 1])
        };
        let (from, to) = tiny(-1e-170, [10., 10., 0., 0.]);
        assert!(from.x < to.x, "{from:?} {to:?}");
        let (from, to) = tiny(1e-170, [0., 0., 10., 10.]);
        assert!(from.x < to.x, "{from:?} {to:?}");
    }

    #[test]
    fn the_top_band_is_described_only_when_it_is_written() {
        let nodata = f64::from(NODATA);
        // The highest value, 10, has no square of four values: no band holds it.
        let r = dem(4, 2, |c, row| match (c as u32, row as u32) {
            (2, _) | (3, 1) => nodata,
            (3, _) => 10.0,
            (c, _) => f64::from(c),
        });
        let result = contour(&r, serde_json::json!({"levels": [0.5, 5], "outputType": "Polygons"})).unwrap();
        let got = bands(&result);
        assert_eq!(got.iter().map(|b| (b.0, b.1)).collect::<Vec<_>>(), [(0.0, 0.5), (0.5, 5.0)], "{got:?}");
        assert!(!result.messages[0].contains("except the last"), "{:?}", result.messages);
        assert!(!result.messages[0].contains("ELEV_MAX, the highest value"), "{:?}", result.messages);
        assert!(result.messages[0].contains("(the first band starts at the lowest value, 0)"), "{:?}", result.messages);
        // Written, it is described.
        let r = dem(6, 5, |c, _| c * 10.0);
        let result = contour(&r, serde_json::json!({"levels": [20], "outputType": "Polygons"})).unwrap();
        assert!(
            result.messages[0].contains("except the last, which includes its ELEV_MAX, the highest value, 50"),
            "{:?}",
            result.messages
        );
    }

    #[test]
    fn lines_left_out_say_what_may_have_left_them_out() {
        let r = dem(5, 5, |c, row| if c == 2.0 && row == 2.0 { 10.0 } else { 0.0 });
        let result = contour(&r, serde_json::json!({"levels": [5, 10]})).unwrap();
        assert_eq!(
            result.losses[0].text,
            "Contour: 1 line(s) that shrank to a point, at a cell exactly at a level, or had an end that could not be placed, were not written"
        );
    }

    #[test]
    fn rings_are_told_apart_in_cells_whatever_the_pixel_size() {
        // Pixels of 1e155: the area of a ring on the ground is no number, in cells it is 1.
        let place = |size: f64| {
            let transform = GeoTransform { origin_x: 0., origin_y: 0., pixel_width: size, pixel_height: -size };
            let r = Raster::new("dem", 2, 2, vec![vec![0.0, 1.0, 0.0, 1.0]], transform, Crs::Epsg(3857), None, ColorHint::Gray, "Float32")
                .unwrap();
            contour(&r, serde_json::json!({"levels": [2], "outputType": "Polygons"}))
        };
        for size in [1e155, 1.0, 1e-100] {
            let result = place(size).unwrap();
            assert!(result.losses.is_empty(), "{size}: {:?}", result.losses);
            let got = bands(&result);
            assert_eq!(got.len(), 1, "{size}");
            let ring = &got[0].2[0][0];
            assert_eq!((got[0].2.len(), got[0].2[0].len(), ring.len(), ring[0] == ring[4]), (1, 1, 5, true), "{size}: {got:?}");
        }
    }

    #[test]
    fn border_sides_count_in_the_cap_as_they_are_added() {
        // Two squares at the bottom, cut by the level once each, and the squares' eight outer sides.
        let r = dem(3, 3, |_, row| if row == 2.0 { 1.0 } else { 0.0 });
        let s = surface(&r);
        let found = march_within(&s, &[0.5], true, "dem", 10).unwrap();
        assert_eq!((found.segs[0].len(), found.borders.len()), (2, 8));
        for cap in 0..10 {
            let err = march_within(&s, &[0.5], true, "dem", cap).err().unwrap();
            assert!(err.contains(&format!("more than {cap} segments and border sides")), "{cap}: {err}");
        }
        // Lines have no border sides: only their segments count.
        assert!(march_within(&s, &[0.5], false, "dem", 2).is_ok());
        assert!(march_within(&s, &[0.5], false, "dem", 1).err().unwrap().contains("more than 1 segments,"));
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn what_a_record_holds_is_worked_out_from_the_types() {
        assert_eq!((size_of::<Piece>(), size_of::<Border>(), size_of::<Coord>()), (16, 24, 16));
        assert_eq!(LINE_ASSEMBLY_BYTES, 109);
        assert_eq!(POLYGON_RECORD_BYTES, 154);
        // The limits keep the bytes of the floor: 8 million records of 32 bytes, 1.66 million of 154.
        assert!(record_limit(Kind::Lines) >= 8_000_000 && record_limit(Kind::Polygons) >= 1_662_337);
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn the_index_that_joins_lines_is_charged_before_it_is_built() {
        let level = |n: usize| vec![(0u64, 1u64); n];
        // 100 segments, and their index at 109 bytes each in records of 32: 100 + 341.
        assert!(lines_within(&[level(100)], 441, "dem").is_ok());
        let err = lines_within(&[level(100)], 440, "dem").unwrap_err();
        assert!(err.contains("index that joins them into lines") && err.contains("more than 440"), "{err}");
        // The same segments in ten levels join one level at a time: 100 + 35.
        let many = vec![level(10); 10];
        assert!(lines_within(&many, 135, "dem").is_ok());
        assert!(lines_within(&many, 134, "dem").is_err());
        assert!(lines_within(&[], 0, "dem").is_ok());
    }

    #[test]
    fn cancel_is_looked_at_around_the_steps_that_have_no_look_inside() {
        use crate::control::Control;
        // The look before the sort of `trace` and the one after it: cancelled at the second.
        let cancel = Control::cancelled_at_look(2);
        let err = crate::run_under("Contour", &cancel, || trace(&[Piece { from: 0, to: 2 }], &|_| None).map(|_| ())).unwrap_err();
        assert!(err.contains("cancelled"), "{err}");
        let counting = Control::cancelled_at_look(u64::MAX);
        crate::run_under("Contour", &counting, || trace(&[Piece { from: 0, to: 2 }], &|_| None).map(|_| ())).unwrap();
        assert!(counting.looked() >= 2, "{}", counting.looked());
        // `cancel_pairs` looks before it builds its tables, and says so by stopping.
        let cancel = Control::cancelled_at_look(1);
        let mut pieces = vec![Piece { from: 0, to: 2 }, Piece { from: 2, to: 0 }];
        let err = crate::run_under("Contour", &cancel, || cancel_pairs(&mut pieces)).unwrap_err();
        assert!(err.contains("cancelled"), "{err}");
        // Not cancelled, it drops the pair and keeps the rest.
        let mut pieces = vec![Piece { from: 0, to: 2 }, Piece { from: 2, to: 0 }, Piece { from: 2, to: 4 }, Piece { from: 6, to: 6 }];
        cancel_pairs(&mut pieces).unwrap();
        assert_eq!(pieces.iter().map(|p| (p.from, p.to)).collect::<Vec<_>>(), [(2, 4)]);
    }

    /// An outer ring that is the rectangle `b`.
    fn rect(b: [f64; 4]) -> Loop {
        let pts = vec![Coord::new(b[0], b[1]), Coord::new(b[2], b[1]), Coord::new(b[2], b[3]), Coord::new(b[0], b[3])];
        Loop { pts, area: -(b[2] - b[0]) * (b[3] - b[1]), bounds: b }
    }

    /// What `assign_holes` came to by looking through every outer ring from the smallest.
    fn by_scanning(shells: &[Loop], holes: &[Loop]) -> (Vec<Vec<usize>>, usize) {
        let mut by_size: Vec<usize> = (0..shells.len()).collect();
        by_size.sort_by(|a, b| shells[*a].area.abs().total_cmp(&shells[*b].area.abs()));
        let mut members = vec![Vec::new(); shells.len()];
        let mut unplaced = 0;
        for (n, hole) in holes.iter().enumerate() {
            let probe = Coord::new((hole.pts[0].x + hole.pts[1].x) / 2.0, (hole.pts[0].y + hole.pts[1].y) / 2.0);
            let fits = |shell: &Loop| {
                let (o, h) = (shell.bounds, hole.bounds);
                o[0] <= h[0] && o[1] <= h[1] && h[2] <= o[2] && h[3] <= o[3] && inside(&shell.pts, probe)
            };
            match by_size.iter().copied().find(|si| fits(&shells[*si])) {
                Some(si) => members[si].push(n),
                None => unplaced += 1,
            }
        }
        (members, unplaced)
    }

    #[test]
    fn holes_find_their_outer_ring_through_the_grid_as_by_scanning_all_of_them() {
        // 40 × 40 islands, each with an island inside it for some, and rings around many of them
        // (too big for the grid's cells), nested one in another.
        let mut shells = Vec::new();
        for i in 0..40 {
            for j in 0..40 {
                let (x, y) = (f64::from(i) * 10.0, f64::from(j) * 10.0);
                shells.push(rect([x, y, x + 8.0, y + 8.0]));
                if (i + j) % 4 == 0 {
                    shells.push(rect([x + 1.0, y + 1.0, x + 7.0, y + 7.0]));
                }
            }
        }
        shells.push(rect([-5.0, -5.0, 405.0, 405.0]));
        shells.push(rect([95.0, 95.0, 205.0, 205.0]));
        shells.push(rect([100.0, 100.0, 200.0, 150.0]));
        let mut holes = Vec::new();
        for i in 0..40 {
            for j in 0..40 {
                let (x, y) = (f64::from(i) * 10.0, f64::from(j) * 10.0);
                // In the island (and the one in it, where there is one), in the gap between islands
                // (in the big rings only), and with no ring at all around it.
                holes.push(rect([x + 2.0, y + 2.0, x + 4.0, y + 4.0]));
                holes.push(rect([x + 8.2, y + 8.2, x + 9.4, y + 9.4]));
                holes.push(rect([x + 2.0 - 1000.0, y + 2.0, x + 4.0 - 1000.0, y + 4.0]));
            }
        }
        let mut pace = crate::control::Pace::default();
        let (members, unplaced) = assign_holes(&shells, &holes, &mut pace).unwrap();
        assert_eq!((members.clone(), unplaced), by_scanning(&shells, &holes));
        assert_eq!(unplaced, 1600);
        assert_eq!(members.iter().map(Vec::len).sum::<usize>(), 3200);
    }

    #[test]
    fn many_islands_and_holes_come_out_whole() {
        // 64 plateaus of 5 × 5 cells at 10, each with a pit in the middle at 0, in a plain at 0:
        // at 5 the lower band is the plain with a hole for each plateau, and a pit of its own in
        // each, and the upper band is the plateaus, each with a hole where its pit is.
        let r = dem(49, 49, |c, row| {
            let (tc, tr) = ((c as u32 + 5) % 6, (row as u32 + 5) % 6);
            if c as u32 > 47 || row as u32 > 47 || tc > 4 || tr > 4 || (tc == 2 && tr == 2) { 0.0 } else { 10.0 }
        });
        let result = contour(&r, serde_json::json!({"levels": [5], "outputType": "Polygons"})).unwrap();
        assert_valid(&result);
        assert!(result.losses.is_empty(), "{:?}", result.losses);
        let got = bands(&result);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].2.len(), 1 + 64, "the plain and the 64 pits");
        assert_eq!(got[0].2.iter().map(|p| p.len() - 1).sum::<usize>(), 64, "a hole for each plateau");
        assert!(got[1].2.iter().all(|p| p.len() == 2), "a plateau with the hole of its pit");
        assert_eq!(got[1].2.len(), 64);
        near(got.iter().map(|b| area(&b.2)).sum::<f64>(), 48.0 * 48.0 * 100.0);
    }
}
