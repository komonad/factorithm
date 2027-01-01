//! Recovery inlets advance across occupied rows. Each turn stays on a
//! surface belt to keep both lanes available to the next pair.

mod order;
use super::{
    junction::{draw, east, path},
    packing::Block,
};
use crate::{
    board::{Board, E, N, P, S},
    catalog::Map,
    plan::Answer,
};

/// The source of a drain is relative to the rack. Its receiver is
/// relative to the freely placed processor.
#[derive(Clone)]
pub(super) struct Drain {
    pub board:Board,
    pub transfer:crate::fabric::Link,
}

#[derive(Clone,Default)]
pub(super) struct Rack {
    pub drains:Vec<Drain>,
    pub board: Board,
    pub transfers: Vec<crate::fabric::Link>,
    pub shared: bool,
    pub vacancy: Option<(P,P)>,
    pub ports: Map<Vec<P>>,
    pub slots: Vec<i32>,
    pub width: i32,
    pub above: i32,
    pub bypass: std::collections::BTreeSet<i32>,
}

struct Approach {
    x: i32,
    y: i32,
    across: Vec<(P, P)>,
    turn: Vec<(P, P)>,
}

fn approach(b: &Board, lane: P, at: P, start: i32) -> Option<Approach> {
    let mut best = None;
    let mut fewest = usize::MAX;
    for x in (start..=at.0).rev() {
        let Some(turn) = path(
            b,
            P(x, lane.1),
            (lane.1 - at.1).abs(),
            if lane.1 < at.1 { S } else { N },
        ) else {
            continue;
        };
        // A side load into a tunnel mouth accepts only one lane.
        if turn.first().is_none_or(|(a, z)| a != z)
            || (x..at.0).any(|u| b.get(P(u, at.1)).is_some() || b.reserved.contains(&P(u, at.1)))
        {
            continue;
        }
        if let Some(across) = path(b, lane, x - lane.0, E) {
            let count = turn.iter().filter(|(a, z)| a != z).count();
            if count >= fewest {
                continue;
            }
            fewest = count;
            best = Some(Approach {
                x,
                y: lane.1,
                across,
                turn,
            });
            if count == 0 {
                break;
            }
        }
    }
    best
}

impl Rack {
    pub fn pack(
        blocks: &[Block],
        order: &[usize],
        rows: i32,
        pitch: i32,
        k: &str,
    ) -> Answer<(Self, Vec<i32>)> {
        let mut error = String::new();
        let mut best = None;
        let mut ranked = Vec::new();
        let middle = (pitch - 1) / 2;
        let bands = std::iter::once(middle)
            .chain([0, pitch - 1].into_iter().filter(|&side| side != middle));
        // Turns in an asymmetric block may fit entirely within the processor
        // overhang on one side. Compare the occupied spans of routed inlets.
        for above in bands {
            match Self::in_band(blocks, order, rows, pitch, k, above) {
                Ok(rack) => {
                    let (lo, hi) = rack.board.bounds();
                    let area = i64::from(hi.1 - lo.1) * i64::from(rack.width);
                    if best.as_ref().is_none_or(|&(cost, _)| area < cost) {
                        best = Some((area, rack));
                    }
                    ranked.push((area, above));
                }
                Err(reason) => error = reason,
            }
            if order.len() == 1 {
                break;
            }
        }
        let (_, rack) = best.ok_or(error)?;
        ranked.sort_by_key(|&(area, _)| area);
        let retry = ranked
            .into_iter()
            .skip(1)
            .rev()
            .map(|(_, side)| side)
            .collect();
        Ok((rack, retry))
    }

    pub fn in_band(
        blocks: &[Block],
        order: &[usize],
        rows: i32,
        pitch: i32,
        k: &str,
        above: i32,
    ) -> Answer<Self> {
        let mut rack = Self {
            above,
            ..Self::default()
        };
        let mut offsets: Vec<i32> = (-above..pitch - above).filter(|y| *y != 0).collect();
        offsets.sort_by_key(|y| (y.abs(), *y < 0));
        let mut last = vec![0; rows as usize];
        let mut free = 0;
        for (index, &id) in order.iter().enumerate() {
            let block = &blocks[id];
            let (lo, hi) = block.board.bounds();
            let extent = hi.0;
            let x = if index == 0 {
                rack.board.append(&block.board, P(0, 0))?;
                0
            } else {
                // Beyond the last reserved edge, a tunnel exit and a
                // ground turn give the same access as any wider gap.
                let mut selected = None;
                let mut best = (usize::MAX, i32::MAX, i64::MAX, usize::MAX);
                let mut conflict = 0;
                // Towers and branch equipment can overhang the feed anchor.
                // Price the interlocking positions through full separation.
                for next in free..=free + 2 - lo.0.min(0) {
                    let by = P(next, 0);
                    let feeds = |b: &Board, p: P| {
                        b.get(p).is_some_and(|e| {
                            e.name.ends_with("belt") || e.name.ends_with("splitter")
                        })
                    };
                    if rack.board.reserved.iter().any(|p| feeds(&block.board, *p - by))
                        || block.board.reserved.iter().any(|p| feeds(&rack.board, *p + by))
                    {
                        continue;
                    }
                    let mut trial = rack.board.clone();
                    if trial.append(&block.board, by).is_err() {
                        continue;
                    }
                    let mut paths = Vec::with_capacity(last.len());
                    for (i, &used) in last.iter().enumerate() {
                        let y = i as i32 * pitch;
                        let Some(a) =
                            offsets.iter().enumerate().skip(used).find_map(|(j, &off)| {
                                let lane = P(-1, y + off);
                                let at = P(next, y);
                                approach(&trial, lane, at, rack.width).map(|path| (j + 1, path))
                            })
                        else {
                            conflict = i;
                            break;
                        };
                        paths.push(a);
                    }
                    if paths.len() != last.len() {
                        continue;
                    }
                    // A later feed may need two free tiles between obstacles
                    // to exit one tunnel and enter the next. Count reachable
                    // crossings before committing the current turn.
                    let mut score = (0, 0, 0, 0);
                    let remaining = order.len() - index - 1;
                    for (i, &(at, ref p)) in paths.iter().enumerate() {
                        let n = (at - last[i] - 1) as i32;
                        let available = offsets[at..]
                            .iter()
                            .map(|off| i as i32 * pitch + off)
                            .filter(|&y| path(&trial, P(-1, y), next + extent + 2, E).is_some())
                            .take(remaining)
                            .count();
                        score.0 += remaining - available;
                        score.1 = score.1.max(n);
                        score.2 += i64::from(n);
                        score.3 += p.turn.iter().filter(|(a, b)| a != b).count();
                    }
                    if score < best {
                        best = score;
                        selected = Some((next, trial, paths));
                    }
                    if best == (0, 0, 0, 0) {
                        break;
                    }
                }
                let (next, trial, paths) = selected.ok_or_else(|| {
                    format!("第 {} 行无法接至第 {} 组回收机", conflict + 1, index + 1)
                })?;
                rack.board = trial;
                for (i, (at, a)) in paths.into_iter().enumerate() {
                    let y = i as i32 * pitch;
                    draw(&mut rack.board, &a.across, k, E)?;
                    draw(&mut rack.board, &a.turn, k, if a.y < y { S } else { N })?;
                    east(&mut rack.board, y, a.x, next, k)?;
                    last[i] = at;
                    rack.slots.push(a.y)
                }
                next
            };
            for (k, &p) in &block.exits {
                rack.ports.entry(k.clone()).or_default().push(p + P(x, 0))
            }
            if index == 0 {
                for row in 0..rows {
                    let y = row * pitch;
                    east(&mut rack.board, y, -1, 0, k)?;
                    rack.slots.push(y);
                }
            }
            rack.width = x + extent;
            free = rack.width + i32::from(block.board.reserved.contains(&P(extent, 0)));
        }
        rack.slots.sort_unstable();
        Ok(rack)
    }
}

#[test]
fn turns_keep_both_lanes_before_a_crossing() -> Answer<()> {
    let mut b = Board::default();
    b.belt(P(2, 3), E)?;
    let a = approach(&b, P(-1, 4), P(2, 0), 1).unwrap();
    assert_eq!(a.x, 1);
    let a = approach(&b, P(-1, 5), P(2, 0), 1).unwrap();
    assert_eq!(a.x, 1);
    let a = approach(&b, P(-1, 5), P(2, 0), 2).unwrap();
    assert_eq!(a.x, 2);
    assert_eq!(a.turn[0], (P(2, 5), P(2, 5)));
    assert_ne!(a.turn[1].0, a.turn[1].1);
    Ok(())
}

#[test]
fn an_early_turn_leaves_room_for_later_inlets() -> Answer<()> {
    let mut blocks = [Block::default(), Block::default(), Block::default()];
    for block in &mut blocks {
        block.board.belt(P(0, 0), E)?;
    }
    blocks[0]
        .board
        .add("steel-chest", P(1, 1), N, serde_json::json!({}))?;
    blocks[1]
        .board
        .add("steel-chest", P(0, 2), N, serde_json::json!({}))?;
    let (rack, _) = Rack::pack(&blocks, &[0, 1, 2], 1, 5, "scrap")?;
    assert_eq!(rack.slots.len(), 3);
    assert!(rack.slots.windows(2).all(|p| p[0] < p[1]));
    assert!(rack.slots[2] < 5);
    rack.board.check_belt_spans()
}

#[test]
fn later_feeds_can_resurface_between_wide_obstacles() -> Answer<()> {
    let mut blocks = [Block::default(), Block::default(), Block::default()];
    for block in &mut blocks {
        block.board.belt(P(0, 0), E)?;
    }
    for block in &mut blocks[..2] {
        for x in 0..6 {
            block
                .board
                .add("steel-chest", P(x, 2), N, serde_json::json!({}))?;
        }
    }
    let rack = Rack::in_band(&blocks, &[0, 1, 2], 1, 3, "scrap", 0)?;
    assert_eq!(rack.slots, vec![0, 1, 2]);
    assert_eq!(rack.board.get(P(6, 2)).unwrap().attrs["type"], "output");
    assert_eq!(rack.board.get(P(7, 2)).unwrap().attrs["type"], "input");
    rack.board.check_belt_spans()
}

#[test]
fn opposing_turns_share_the_space_between_pickups() -> Answer<()> {
    let mut blocks = [Block::default(), Block::default(), Block::default()];
    for block in &mut blocks {
        for y in [0, 3] {
            block.board.belt(P(0, y), E)?;
        }
    }
    let (rack, _) = Rack::pack(&blocks, &[0, 1, 2], 2, 3, "scrap")?;
    assert_eq!(rack.slots, [-1, 0, 1, 2, 3, 4]);
    assert!(rack.board.entities.iter().any(|e| e.d == S));
    assert!(rack.board.entities.iter().any(|e| e.d == N));
    rack.board.check_belt_spans()
}

#[test]
fn inlet_turns_fit_under_an_existing_overhang() -> Answer<()> {
    let mut blocks = [Block::default(), Block::default()];
    for block in &mut blocks {
        block.board.belt(P(0, 0), E)?;
    }
    blocks[1]
        .board
        .add("steel-chest", P(1, -1), N, serde_json::json!({}))?;
    let (rack, retry) = Rack::pack(&blocks, &[0, 1], 1, 5, "scrap")?;
    assert_eq!(rack.slots, [-1, 0]);
    assert!(!retry.contains(&rack.above));
    assert!(retry.contains(&0));
    rack.board.check_belt_spans()
}

#[test]
fn a_projecting_tower_moves_the_next_inlet_past_a_collision() -> Answer<()> {
    let mut blocks = [Block::default(), Block::default()];
    for block in &mut blocks {
        block.board.belt(P(0, 0), E)?;
    }
    blocks[0].board.add("steel-chest", P(5, 3), N, serde_json::json!({}))?;
    blocks[1].board.beacon(P(0, 3))?;
    let rack = Rack::in_band(&blocks, &[0, 1], 1, 5, "scrap", 0)?;
    assert_eq!(rack.board.get(P(5, 3)).unwrap().name, "steel-chest");
    assert_eq!(rack.board.get(P(6, 3)).unwrap().name, "beacon");
    assert_eq!(rack.width, 9);
    rack.board.check_belt_spans()
}
