//! Fold two lane-paired feeds into mirrored runs. A bend carries what the
//! previous run did not consume; it is neither a splitter nor a new inlet.
use super::{sections, Section};
use crate::board::*;
use crate::catalog::{data, Rates};
use crate::plan::{Answer, Job, Plan, EPS};
use std::ops::Range;

/// The two branches serve equal, consecutive groups of facing machines.
/// Each can start at either end of its interval. A left return needs a
/// column between the machines and the vertical inlet trunks.
#[derive(Clone, Copy)]
pub(super) struct Shape {
    pub runs: usize,
    pub heads: [usize; 2],
    pub cycle: usize,
    inset: bool,
}

impl Shape {
    pub fn left_gap(self) -> i32 {
        i32::from(self.runs > 2)
    }

    fn branches(self) -> [(usize, u8); 2] {
        self.heads
            .map(|head| (head, if head.is_multiple_of(self.runs) { S } else { N }))
    }
}

/// Enumerate a bounded strip family, not individual tiles. Trial numbers
/// index realizable outlines; the normal search ranks the finished boards.
/// Keep the straight search unchanged if a two-band strip already fits.
pub(super) fn proposal(
    job: &Job,
    plan: &Plan,
    side: i32,
    nominal: f64,
    trial: usize,
) -> Option<Shape> {
    let depth = job.max_depth?;
    if plan.inputs_s.len() != 2
        || plan
            .outputs_s
            .values()
            .any(|q| *q > plan.belts.output.speed(data()) + EPS)
    {
        return None;
    }
    // Two columns for the inlet cross, two for the outlet and its meter.
    let adapter = i32::from(plan.belts.input.tier != plan.belts.allowed.primary().key);
    let available = depth - 4 - adapter;
    let columns = |runs: usize| (nominal / (4 * runs) as f64 - EPS).ceil();
    let fixed = job.floor.get("row_counts").and_then(|v| v[0].as_f64());
    if columns(1) * f64::from(side) <= f64::from(available) && fixed.unwrap_or(64.) >= columns(1) {
        return None;
    }
    let mut options = Vec::new();
    // At most 32 double-sided sections per panel. Do not add runs once
    // each machine position has its own section.
    for runs in 2..=(columns(1) as usize).min(16) {
        let cols = columns(runs);
        if cols > 64. || cols == columns(runs - 1) {
            continue;
        }
        for a in [runs - 1, 0] {
            for z in [runs, 2 * runs - 1] {
                for inset in [true, false] {
                    let s = Shape {
                        runs,
                        heads: [a, z],
                        cycle: 0,
                        inset,
                    };
                    let room = available - s.left_gap() - i32::from(!inset);
                    if cols * f64::from(side) <= f64::from(room) {
                        options.push(s);
                    }
                }
            }
        }
    }
    if options.is_empty() {
        return None;
    }
    // Do not renumber variants on replay when a resolved row count is
    // supplied. If the requested count does not fit, try the next shape.
    let start = trial % options.len();
    let shape = options[start..].iter().chain(&options[..start]).find(|s| {
        fixed.is_none_or(|count| {
            count >= columns(s.runs)
                && count * f64::from(side)
                    <= f64::from(available - s.left_gap() - i32::from(!s.inset))
        })
    })?;
    Some(Shape {
        cycle: trial / options.len(),
        ..*shape
    })
}

/// On each right turn the two feeds must face one another: no product
/// belt may cross the turn. Keep the returning pickup inset so the last
/// belt cannot side-load back into the inlet.
pub(super) fn select(side: i32, shape: Shape) -> Answer<Vec<Section>> {
    let options = sections(side);
    let facing = |down| {
        let choices = options
            .iter()
            .copied()
            .filter(|s| (s.input > s.output) == down && s.hands[0].pos.0 > 0)
            .collect::<Vec<_>>();
        choices
            .get(shape.cycle % choices.len().max(1))
            .copied()
            .ok_or("折返带缺少相容的取放面")
    };
    let (a, z) = (facing(true)?, facing(false)?);
    let mut selected = vec![a; 2 * shape.runs];
    for (head, d) in shape.branches() {
        for (i, index) in path(head, d, shape.runs).enumerate() {
            selected[index] = if i.is_multiple_of(2) == (d == S) {
                a
            } else {
                z
            };
        }
    }
    Ok(selected)
}

fn path(head: usize, d: u8, n: usize) -> impl Iterator<Item = usize> {
    (0..n).map(move |i| if d == S { head + i } else { head - i })
}

fn belt(b: &mut Board, p: P, d: u8, cargo: &Rates) -> Answer<()> {
    b.belt(p, d)?;
    for item in cargo.keys() {
        b.tag(p, item);
    }
    Ok(())
}

/// Each turn is outside the pickups and has exactly one predecessor.
pub(super) fn route(
    b: &mut Board,
    shape: Shape,
    tracks: &[[i32; 2]],
    span: Range<i32>,
    feed: &Rates,
    product: &str,
) -> Answer<i32> {
    let n = shape.runs;
    for (head, dir) in shape.branches() {
        let mut rows = path(head, dir, n)
            .map(|j| tracks[j][0])
            .enumerate()
            .peekable();
        while let Some((i, y)) = rows.next() {
            let forward = i.is_multiple_of(2);
            let first = if i == 0 {
                span.start - shape.left_gap()
            } else {
                span.start + i32::from(!forward && rows.peek().is_none())
            };
            for x in first..span.end {
                belt(b, P(x, y), if forward { E } else { W }, feed)?;
            }
            if let Some(&(_, next)) = rows.peek() {
                let x = if forward { span.end } else { span.start - 1 };
                for step in 0..(next - y).abs() {
                    belt(b, P(x, y).step(dir, step), dir, feed)?;
                }
                belt(b, P(x, next), if forward { W } else { E }, feed)?;
            }
        }
    }

    // Place the junction between the two groups. When inset, keep both
    // the product tracks and the ends of any eastbound feeds out of the gap.
    let column = span.end + 1;
    let lo = tracks[0][1];
    let hi = tracks[tracks.len() - 1][1];
    let upper = tracks[n - 1][0].max(tracks[n - 1][1]);
    let lower = tracks[n][0].min(tracks[n][1]);
    let mid = (upper + lower) / 2;
    let gap = upper + 1..=lower - 1;
    let inset = shape.inset;
    if inset && lower - upper < 4 {
        return Err("收集带缺少回转间隔".into());
    }
    let draw = |b: &mut Board, p, d| -> Answer<()> {
        b.belt(p, d)?;
        b.tag(p, product);
        Ok(())
    };
    for y in lo..=hi {
        let turn = inset && gap.contains(&y);
        if turn && (y == *gap.start() || y == *gap.end()) {
            draw(b, P(column, y), W)?;
        }
        let d = if y < mid {
            S
        } else if y > mid {
            N
        } else {
            E
        };
        draw(b, P(column - i32::from(turn), y), d)?;
    }
    let meter = P(column + i32::from(!inset), mid);
    draw(b, meter, E)?;
    b.port(meter.step(E, 1), product, true)?;
    Ok(meter.0 + 2)
}
