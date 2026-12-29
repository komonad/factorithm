//! Residue service is divisible across consecutive pickup banks. A local
//! pickup sees the mixture first. What passes it can be processed by the
//! same downstream pair as the adjacent collectors.

use super::*;
use crate::catalog::Rates;
use crate::salvage::{distribution::Blend, overflow::Schedule, production::lane_rate};

fn fraction(rates: &Rates, share: f64) -> Rates {
    rates
        .iter()
        .map(|(name, v)| (name.clone(), v * share))
        .collect()
}

fn accumulate(total: &mut Rates, mix: &Rates, share: f64) {
    for (item, rate) in mix {
        *total.entry(item.clone()).or_default() += rate * share;
    }
}

/// Both lateral approaches load the near lane of the outgoing belt.
/// The straight input may already be using either lane.
fn quota(peak: &[f64], common: usize, lane: f64) -> f64 {
    let from_top = peak[..common].iter().sum::<f64>();
    let from_bottom = peak[common + 1..].iter().sum::<f64>();
    let occupied = (peak[common] / 2.).min(lane);
    (lane / (from_top.max(from_bottom) + occupied)).min(1.)
}

struct Service {
    locals: Vec<Board>,
    variants: Vec<Vec<Board>>,
    terminal: Board,
    center: usize,
}

impl Service {
    fn size(mixes: &[&Blend], center: usize, share: f64, pitch: i32, job: &Job) -> Answer<Self> {
        let mut peak = Rates::new();
        let mut usual = Rates::new();
        let mut locals = Vec::new();
        let mut variants = Vec::new();
        for mix in mixes {
            accumulate(&mut peak, &mix.peak, share);
            accumulate(&mut usual, &mix.available, share);
            if share >= 1. - EPS {
                let mut pass = Board::default();
                pass.belt(P::default(), E)?;
                locals.push(pass);
                variants.push(Vec::new());
                continue;
            }
            let head = fraction(&mix.peak, 1. - share);
            let available = fraction(&mix.available, 1. - share);
            let local = Schedule::plan(&head, &available, job, pitch)?;
            let mut choices = local.flanks(&head, job);
            choices.push(local.install(&head, job)?.0);
            for b in &mut choices {
                let end = b
                    .occ
                    .keys()
                    .filter(|p| p.1 == 0)
                    .map(|p| p.0)
                    .max()
                    .ok_or("余料接入点不在输送带上")?;
                east(b, 0, end + 1, b.bounds().1 .0, "")?;
            }
            locals.push(choices.pop().unwrap());
            variants.push(choices);
        }
        let terminal = Schedule::plan(&peak, &usual, job, pitch)?
            .install(&peak, job)?
            .0;
        Ok(Self {
            locals,
            variants,
            terminal,
            center,
        })
    }

    fn fit(&self, rack: &Rack, queues: &[P], pitch: i32) -> Option<Board> {
        let mut board = shelves::solve(rack, queues, &self.locals, &self.variants, pitch)?;
        let x = board.bounds().1 .0;
        for &start in queues {
            let tail = board
                .occ
                .keys()
                .filter(|p| p.1 == start.1 && p.0 >= start.0)
                .map(|p| p.0)
                .max()?;
            let edge = board.get(P(tail, start.1))?;
            if edge.d != E || !edge.name.ends_with("transport-belt") {
                return None;
            }
            east(&mut board, start.1, tail + 1, x, "").ok()?;
        }
        let row = queues[self.center].1;
        down(&mut board, x, queues.first()?.1, row, "").ok()?;
        down(&mut board, x, queues.last()?.1, row, "").ok()?;
        board.belt(P(x, row), E).ok()?;
        board.append(&self.terminal, P(x + 1, row)).ok()?;
        Some(board)
    }
}

pub(super) fn pack(
    base: &Rack,
    ends: &[P],
    sorters: &[&Sorter],
    mixes: &[&Blend],
    height: i32,
    spec: &Columns,
    job: &Job,
) -> Answer<(Rack, Vec<Block>)> {
    if ends.len() < 2 {
        return Err("共用余料处理需要多条混料带".into());
    }
    let lane = lane_rate();
    let peaks = mixes
        .iter()
        .map(|m| m.peak.values().sum())
        .collect::<Vec<f64>>();
    let center = (0..ends.len())
        .max_by(|&a, &z| quota(&peaks, a, lane).total_cmp(&quota(&peaks, z, lane)))
        .unwrap();
    let limit = quota(&peaks, center, lane);
    let normal = spec.pitch().max(7);
    let mut best = None;
    let mut spans = std::collections::BTreeSet::new();
    let branch = super::super::super::overflow::pitch_for_branch(normal, 0);
    let levels = (ends.len() as i32 - 1).max(1);
    let ideal = ((height - normal) / levels).max(4);
    for pitch in [
        spec.spacing.unwrap_or(ideal),
        normal,
        branch,
        (normal + 1) / 2,
        normal - 1,
    ] {
        if pitch < 4 || !spans.insert(pitch) || spec.spacing.is_some_and(|n| n != pitch) {
            continue;
        }
        let top = ((height - 1 - pitch * levels) / 2).max(3);
        let Ok((rack, blocks, queues)) = route(base, ends, sorters, top, pitch, spec.trunks) else {
            continue;
        };
        for fraction in [1., 0.75, 0.5] {
            let Ok(service) = Service::size(mixes, center, limit * fraction, pitch, job) else {
                continue;
            };
            let Some(board) = service.fit(&rack, &queues, pitch) else {
                continue;
            };
            let (lo, hi) = board.bounds();
            let size = hi - lo;
            let excess = (size.0 - job.max_depth.unwrap_or(i32::MAX)).max(0)
                + (size.1 - job.max_interface.unwrap_or(i32::MAX)).max(0);
            let key = (excess, size.area(), board.entities.len(), size.0);
            if best.as_ref().is_none_or(|(k, _, _)| key < *k) {
                let mut placed = rack.clone();
                placed.width = hi.0;
                placed.board = board;
                best = Some((key, placed, blocks.clone()));
            }
        }
    }
    best.map(|(_, rack, blocks)| (rack, blocks))
        .ok_or_else(|| "余料共用末端缺少合流空间".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn residual_transfers_fit_both_lanes() {
        for rates in [
            vec![20., 21.],
            vec![30., 28., 29.],
            vec![4., 5., 8., 11., 10.],
        ] {
            for i in 0..rates.len() {
                let q = quota(&rates, i, 15.);
                let main = rates[i] * q / 2.;
                assert!(rates[..i].iter().sum::<f64>() * q + main <= 15. + EPS);
                assert!(rates[i + 1..].iter().sum::<f64>() * q + main <= 15. + EPS);
            }
        }
    }
}
