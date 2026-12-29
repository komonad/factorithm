//! Recovery, sorting and manufacturing use a single placement graph.
//! Only the supply locations are bound after the cell poses are known.
use super::*;
use crate::placement::{joint, Placement, Sources};
use crate::synthesis::{forms, Graph};

/// Independent banks may choose different return paths. A substitution
/// retains all fixed upstream recipes and every external flow contract.
fn expose(
    job: &Job,
    plant: &Plant<'_>,
    graph: &mut Graph,
    placed: &mut Plan,
    trial: usize,
    probing: bool,
) -> Answer<()> {
    let offset = graph.blocks.len();
    let ids = forms::selected(job);
    let requested = probing || ids.iter().any(|&id| id >= forms::RECOVERY);
    let proto = (requested && !job.floor.contains_key("recovery_links")).then(|| graph.clone());
    plant.expose(graph, placed)?;
    if probing || ids.iter().copied().any(forms::local) {
        forms::shared(graph, job, placed);
    }
    let Some(proto) = proto else { return Ok(()) };
    if probing && !joint::independent(graph, placed)?.global_window() {
        return Ok(());
    }
    let offset_form = forms::SORTER_FACES;
    let orient = |block: &mut crate::synthesis::Block, cell: &crate::cell::Cell, group: u8| {
        for pattern in 0..3 {
            let id = offset_form + 3 * group + pattern;
            if probing || ids.contains(&id) {
                if let Some(candidate) = super::super::sorting::orient(cell, pattern) {
                    block.offer(id, candidate);
                }
            }
        }
    };
    if super::super::production::unstacked() {
        for block in &mut graph.blocks[offset..] {
            let base = block.cell.clone();
            orient(block, &base, 0);
        }
    }
    for (index, mode) in ["shallow", "narrow", "return", "pickup"].into_iter().enumerate() {
        let pickup=mode=="pickup";
        let code = if pickup { forms::RECOVERY_PICKUP } else { forms::RECOVERY + index as u8 };
        let start = offset_form + 3 * (index as u8 + 1);
        if !probing && !ids.contains(&code) && !(start..start + 3).any(|i| ids.contains(&i)) {
            continue;
        }
        let mut config = job.clone();
        config.floor.insert("recovery_links".into(), json!(mode));
        let mut variant = proto.clone();
        let Ok(other) = Plant::create(&config, plant.net.clone(), &variant, trial, true) else {
            continue;
        };
        let mut demand = plant.net.factory.clone();
        if other.expose(&mut variant, &mut demand).is_err()
            || variant.blocks.len() != graph.blocks.len()
        {
            continue;
        }
        for (block, next) in graph.blocks.iter_mut().zip(variant.blocks).skip(offset) {
            if block.kind != next.kind || block.full != next.full {
                continue;
            }
            let fixed = |b: &Board| {
                let mut roles = b
                    .entities
                    .iter()
                    .filter(|e| !e.recipe.is_empty())
                    .map(|e| (e.name.clone(), e.recipe.clone()))
                    .collect::<Vec<_>>();
                roles.sort_unstable();
                roles
            };
            if fixed(&block.cell.board) == fixed(&next.cell.board) {
                if super::super::production::unstacked() {
                    orient(block, &next.cell, index as u8 + 1);
                }
                block.offer(code, next.cell);
            }
        }
    }
    Ok(())
}

pub(crate) fn independent(
    job: &Job,
    plan: &Plan,
    trial: usize,
) -> Answer<crate::solver::floor::Floor> {
    let (_, mut graph, plant) = assembly(job, plan, trial, true)?;
    let mut placed = plant.net.factory.clone();
    expose(job, &plant, &mut graph, &mut placed, trial, true)?;
    joint::independent(&graph, &placed)
}

pub(super) fn place(
    job: &Job,
    plant: &Plant<'_>,
    mut graph: Graph,
    trial: usize,
) -> Answer<(Graph, Placement, P)> {
    let mut placed = plant.net.factory.clone();
    expose(job, plant, &mut graph, &mut placed, trial, false)?;
    let mut supplies = Sources {
        lateral: true,
        ..Default::default()
    };
    let feed = plant.net.feed;
    supplies
        .ports
        .insert(feed.to_owned(), vec![Pin::new(P(0, 0), E)]);
    let mut p = crate::placement::open(job, &placed, &mut graph, trial, supplies)?;
    let mut bus = Bus {
        draw_limits: plant.draw_limits.clone(),
        separate_draws: job
            .floor
            .get("recovery_supply")
            .is_some_and(|v| v == "separate" || v == "pooled"),
        ..Bus::default()
    };
    for &z in &graph.external {
        bus.add(graph.sink(z).clone(), p.offsets[z.owner], false);
    }
    for &a in &graph.supply {
        bus.add(graph.source(a).clone(), p.offsets[a.owner], true);
    }
    let mut reserved = p
        .links
        .iter()
        .flat_map(|l| [l.from.next(), l.to.before()])
        .chain(bus.sinks.values().flatten().map(|v| v.pin.before()))
        .chain(bus.sources.values().flatten().map(|v| v.pin.next()))
        .collect::<std::collections::BTreeSet<_>>();
    let n = plant.inlets;
    let amount = plant.net.root.runs_s / f64::from(n);
    let mut sinks = bus
        .sinks
        .get(feed)
        .ok_or("缺少回收进料口")?
        .iter()
        .map(|s| s.pin.p)
        .collect::<Vec<_>>();
    sinks.sort_by_key(|q| q.1);
    let targets = (0..n as usize)
        .map(|i| {
            let end = (i * 2 + 1) * sinks.len();
            let (lo, hi) = ((end - 1) / (2 * n as usize), end / (2 * n as usize));
            (
                (sinks[lo].1 + sinks[hi].1) / 2,
                (sinks.len() == n as usize).then(|| sinks[i]),
            )
        })
        .collect::<Vec<_>>();
    // Inputs of the same material form a continuous bank on the interface.
    let top = (0..=p.size.1 - n)
        .filter(|&first| {
            targets.iter().enumerate().all(|(i, &(_, direct))| {
                let at = P(0, first + i as i32);
                free_inlet(&p, at, false, &reserved, direct)
            })
        })
        .min_by_key(|&first| {
            targets
                .iter()
                .enumerate()
                .map(|(i, (y, _))| (first + i as i32 - y).abs())
                .sum::<i32>()
        })
        .ok_or("入口边界没有连续的回收进料段")?;
    for y in top..top + n {
        let at = P(0, y);
        reserved.insert(at.step(E, 1));
        p.b.port(at, feed, false)?;
        p.b.feeder_load.insert(at, amount);
        bus.add(Flow::new(feed, amount, at, E), P::default(), true);
    }
    for item in placed.inputs_s.keys().filter(|k| data().is_fluid(k)) {
        let target =
            p.b.terminals
                .get(item)
                .and_then(|ps| ps.iter().min_by_key(|q| q.0))
                .map_or(p.size.1 / 2, |q| q.1);
        let at = (0..p.size.1)
            .map(|y| P(0, y))
            .filter(|&at| free_inlet(&p, at, true, &reserved, None))
            .min_by_key(|at| ((at.1 - target).abs(), at.1))
            .ok_or("入口边界没有空闲管道")?;
        p.b.port(at, item, false)?;
        p.b.pipe(at.step(E, 1), item)?;
    }
    p.links
        .extend(flow::distributed(bus, &mut p.b, p.size, &p.links)?);
    Ok((graph, p, P::default()))
}

fn free_inlet(
    p: &Placement,
    at: P,
    liquid: bool,
    reserved: &std::collections::BTreeSet<P>,
    direct: Option<P>,
) -> bool {
    let free = |q| p.b.get(q).is_none() && !p.b.reserved.contains(&q);
    let mouth = at.step(E, 1);
    free(at)
        && free(mouth)
        && (!reserved.contains(&mouth) || direct == Some(mouth.step(E, 1)))
        && (!liquid
            || mouth
                .neighbors()
                .iter()
                .all(|q| !p.b.pipes.values().any(|ps| ps.contains(q))))
}
