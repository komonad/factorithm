//! Pack processing steps against the occupied rows of a recovery bank.
//! Every candidate includes the feed path and a free exit for each product.

use super::junction::{rise, track};
use crate::{board::*, catalog::Map, plan::Answer};
use std::collections::BTreeSet;

#[derive(Default, Clone)]
pub(super) struct Block {
    pub board: Board,
    pub exits: Map<P>,
}

impl Block {
    /// An unconnected output is a stop for a pickup or the closed side of
    /// a priority splitter. A belt across its face would accept a side load.
    pub fn seal(&mut self) {
        let b = &mut self.board;
        let live = self.exits.values().copied().collect::<BTreeSet<_>>();
        for e in &b.entities {
            if !(e.name.ends_with("splitter")
                || e.name.ends_with("belt") && e.attrs["type"] != "input")
            {
                continue;
            }
            for p in e.tiles() {
                let next = p.step(e.d, 1);
                if !live.contains(&p) && !b.occ.contains_key(&next) {
                    b.reserved.insert(next);
                }
            }
        }
    }
    pub fn reverse(&mut self) {
        self.board.clockwise();
        self.board.clockwise();
        for p in self.exits.values_mut() {
            *p = P(-1 - p.0, -1 - p.1);
        }
    }
    pub fn depth(&self, d: u8) -> i32 {
        let (lo, hi) = self.board.bounds();
        if d == N {
            -lo.1
        } else {
            hi.1 - 1
        }
    }
}

/// Move the exposed end of the collector into the occupied span. The cell
/// above it may need a different orientation or a longer supply branch.
pub(super) fn compact(
    body: &Board,
    header: &Board,
    join: P,
    d: u8,
    mut complete: impl FnMut(Board, P) -> Answer<Block>,
) -> Answer<Block> {
    let (lo, hi) = body.bounds();
    let (start, end) = header.bounds();
    let overhang = (end.0 - hi.0).max(0).min((start.0 - lo.0).max(0));
    let mut best = None;
    let mut cost = (i64::MAX, i32::MAX);
    let mut reason = String::new();
    for slide in 0..=overhang {
        let mut trial = body.clone();
        let result = stack(&mut trial, header, join, d, slide).and_then(|by| complete(trial, by));
        let unit = match result {
            Ok(v) => v,
            Err(e) => {
                reason = e;
                continue;
            }
        };
        let (a, z) = unit.board.bounds();
        let size = z - a;
        let key = (i64::from(size.0) * i64::from(size.1), slide);
        if key < cost {
            cost = key;
            best = Some(unit);
        }
    }
    best.ok_or(reason)
}

/// The incoming strip starts at y = 0. Its nearest disjoint translation is
/// determined by the two silhouettes in columns occupied by both strips.
fn stack(b: &mut Board, header: &Board, join: P, d: u8, slide: i32) -> Answer<P> {
    let sign = if d == N { -1 } else { 1 };
    let mut edge = std::collections::BTreeMap::<i32, i32>::new();
    for &P(x, y) in b.occ.keys().chain(&b.reserved) {
        let v = y * sign;
        edge.entry(x)
            .and_modify(|old| *old = (*old).max(v))
            .or_insert(v);
    }
    let delta = header
        .occ
        .keys()
        .chain(&header.reserved)
        .filter_map(|&P(x, y)| edge.get(&(x - slide)).map(|v| v - y * sign + 1))
        .fold(join.1 * sign + 1 + i32::from(slide != 0), i32::max);
    let by = P(-slide, delta * sign);
    b.append(header, by)?;
    if slide == 0 {
        rise(b, join.step(d, 1), by.1 - sign, "", d)?;
    } else {
        connect(b, join, P(join.0 - slide, by.1), d, "")?;
    }
    Ok(by)
}

/// Endpoints are the last existing feed tile and the first existing pickup tile.
/// Turns need ground belts, so only the open intervals can contain a tunnel.
fn connect(b: &mut Board, p: P, q: P, d: u8, k: &str) -> Answer<()> {
    let length = (p.1 - q.1).abs();
    let dx = (q.0 - p.0).abs();
    if dx == 0 {
        return track(b, p.step(d, 1), length - 1, k, d);
    }
    let hd = if p.0 < q.0 { E } else { W };
    for j in (1..length).rev() {
        let first = p.step(d, j);
        let last = P(q.0, first.1);
        if [first, last]
            .iter()
            .any(|p| b.get(*p).is_some() || b.reserved.contains(p))
        {
            continue;
        }
        let mut trial = b.clone();
        if track(&mut trial, p.step(d, 1), j - 1, k, d).is_err()
            || track(&mut trial, first.step(hd, 1), dx - 1, k, hd).is_err()
            || track(&mut trial, last.step(d, 1), length - j - 1, k, d).is_err()
        {
            continue;
        }
        for (at, dir) in [(first, hd), (last, d)] {
            trial.belt(at, dir)?;
            trial.tag(at, k)
        }
        *b = trial;
        return Ok(());
    }
    Err(format!("回收支路入口无法连接 · {k}"))
}

pub(super) fn place(here: &mut Block, choices: &[(Block, P)], k: &str, d: u8) -> Answer<()> {
    let p = here
        .exits
        .remove(k)
        .ok_or_else(|| format!("缺少回收原料 {k}"))?;
    let sign = if d == N { -1 } else { 1 };
    let old = here.depth(d);
    let body = here.depth(d ^ 2) + 1;
    let (_, upper) = here.board.bounds();
    let width = upper.0;
    let occupied = here.exits.values().map(|v| v.0).collect::<BTreeSet<_>>();
    let mut candidates = Vec::new();
    for (rotation, (branch, inlet)) in choices.iter().enumerate() {
        let (lo, hi) = branch.board.bounds();
        let extra = branch.depth(d);
        let rear = branch.depth(d ^ 2);
        // A branch placed just beyond the current envelope supplies a finite
        // fallback bound for the search over interlocking placements.
        for left in 0..=width {
            let x = left - lo.0;
            let side = width.max(x + hi.0);
            if branch
                .exits
                .values()
                .any(|pin| occupied.contains(&(x + pin.0)))
            {
                continue;
            }
            for depth in (p.1 * sign + 1)..=(old + rear + 3) {
                let at = P(x, depth * sign);
                let start = at + *inlet;
                if (start.1 - p.1) * sign < 1 {
                    continue;
                }
                let reach = old.max(depth + extra);
                let wire = p.distance(start);
                let area = i64::from(side) * i64::from(reach + body);
                candidates.push(((area, wire, side, reach, rotation), at, start))
            }
        }
    }
    candidates.sort_unstable();
    for ((_, _, _, far, rotation), shift, start) in candidates {
        let unit = &choices[rotation].0;
        if unit
            .board
            .occ
            .keys()
            .any(|t| here.board.occ.contains_key(&(*t + shift)))
            || unit.board.reserved.iter().any(|t| {
                here.board
                    .get(*t + shift)
                    .is_some_and(|e| e.name.ends_with("belt") || e.name.ends_with("splitter"))
            })
            || here.board.reserved.iter().any(|t| {
                unit.board
                    .get(*t - shift)
                    .is_some_and(|e| e.name.ends_with("belt") || e.name.ends_with("splitter"))
            })
        {
            continue;
        }
        let mut board = here.board.clone();
        if board.append(&unit.board, shift).is_err() || connect(&mut board, p, start, d, k).is_err()
        {
            continue;
        }
        let mut exits = here.exits.clone();
        exits.extend(unit.exits.iter().map(|(k, p)| (k.clone(), *p + shift)));
        let mut look = board.clone();
        if exits
            .iter()
            .any(|(item, &pin)| rise(&mut look, pin.step(d, 1), sign * (far + 2), item, d).is_err())
            || look.check_belt_spans().is_err()
        {
            continue;
        }
        here.board = board;
        here.exits = exits;
        return Ok(());
    }
    Err(format!("二次回收支路没有可连接的放置位置 · {k}"))
}

#[test]
fn strips_interlock_until_their_facing_columns_touch() -> Answer<()> {
    for (d, sign) in [(N, -1), (S, 1)] {
        let mut body = Board::default();
        body.belt(P(0, 0), d)?;
        body.add("steel-chest", P(1, 4 * sign), N, serde_json::json!({}))?;
        let mut header = Board::default();
        header.belt(P(0, 0), E)?;
        header.add("steel-chest", P(1, -sign), N, serde_json::json!({}))?;
        header.add("steel-chest", P(2, -3 * sign), N, serde_json::json!({}))?;
        let by = stack(&mut body, &header, P(0, 0), d, 0)?;
        assert_eq!(by, P(0, 6 * sign));
        assert!(body.get(P(1, 5 * sign)).is_some());
        assert!(body.get(P(2, 3 * sign)).is_some());
        for i in 1..6 {
            assert_eq!(body.get(P(0, i * sign)).unwrap().d, d);
        }
    }
    Ok(())
}

#[test]
fn collector_position_accounts_for_all_return_equipment() -> Answer<()> {
    for d in [N, S] {
        let mut body = Board::default();
        body.belt(P(3, 0), d)?;
        body.add("steel-chest", P(4, 0), N, serde_json::json!({}))?;
        for x in 0..=4 {
            body.add(
                "steel-chest",
                P(x, 0).step(d ^ 2, 8),
                N,
                serde_json::json!({}),
            )?;
        }
        let mut header = Board::default();
        for x in 3..7 {
            header.belt(P(x, 0), E)?;
        }
        let unit = compact(&body, &header, P(3, 0), d, |mut board, by| {
            let end = by + P(6, 0);
            board.add("steel-chest", end.step(d ^ 2, 2), N, serde_json::json!({}))?;
            Ok(Block {
                board,
                exits: Map::from([("plate".to_owned(), end)]),
            })
        })?;
        assert_eq!(unit.exits["plate"].0, 5);
        unit.board.check_belt_spans()?;
    }
    Ok(())
}
