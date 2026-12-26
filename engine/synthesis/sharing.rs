//! Partition a producer's available edges into independently driven outlets.
use super::clusters::{
    arm, belt, direct, discharge_count, pickup, single, solid_inputs, unit, HAND_USE,
};
use super::{needs, provider, Block};
use crate::board::*;
use crate::catalog::data;
use crate::geometry::fluid_sockets;
use crate::plan::{Plan, EPS};
use serde_json::json;

pub(super) fn centered(start: i32, end: i32, center: i32) -> Vec<i32> {
    let mut xs = (start..end).collect::<Vec<_>>();
    xs.sort_by_key(|x| ((*x - center).abs(), *x));
    xs
}

fn outlets(block: &mut Block, item: &str, rates: &[f64], side: i32, top: i32) -> Option<()> {
    let center = side / 2;
    let kind = crate::inserters::output(item);
    for (i, &q) in rates.iter().enumerate() {
        if q <= 0. || q > data().belt_rate(item) / 2. + EPS {
            return None;
        }
        let north = i % 2 == 0;
        let travel = if north { N } else { S };
        let y = if north { top - 2 } else { top + side + 1 };
        let rail = if i >= 4 {
            travel
        } else if i >= 2 {
            W
        } else {
            E
        };
        // A third outlet on one face leaves the strip between the two edge
        // outlets at right angles. Its single discharge tile must stay clear.
        let xs = if rates.len() == 2 {
            centered(0, side, center)
        } else if i >= 4 {
            if side < 4 {
                return None;
            }
            vec![center - 1]
        } else if i >= 2 {
            let end = center - i32::from(rates.len() > 4 + i % 2);
            (0..end).collect()
        } else {
            (center..side).rev().collect()
        };
        let count = if kind == STACK {
            discharge_count(item, q)
        } else {
            (q / (crate::inserters::drop_limit(item) * HAND_USE)).ceil() as usize
        };
        let points = xs.get(..count)?;
        if count < xs.len() {
            let slots = xs
                .iter()
                .map(|&x| P(x, y).step(travel, -1))
                .collect::<Vec<_>>();
            block
                .cell
                .board
                .hands
                .push((slots[..count].to_vec(), slots));
        }
        for &x in points {
            let drop = P(x, y);
            let b = &mut block.cell.board;
            arm(b, drop.step(travel, -1), travel, kind, &[item])?;
            belt(b, drop, rail, item)?;
        }
        let end = if rail == W {
            points.iter().min()?
        } else {
            points.iter().max()?
        };
        block.outlet(item, q, Pin::new(P(*end, y), rail));
    }
    Some(())
}

pub(super) fn combine(plan: &Plan, item: &str, rates: &[f64], trial: usize) -> Option<Block> {
    if !(2..=6).contains(&rates.len()) || rates.iter().any(|q| !q.is_finite() || *q <= 0.) {
        return None;
    }
    let step = provider(plan, item)?;
    let op = &plan.processes[step];
    let side = data().machines[&op.machine].size;
    if side < 3 || op.outputs.len() != 1 || data().is_fluid(item) {
        return None;
    }
    let qty = rates.iter().sum();
    let work = needs(plan, step, item, qty);
    if work * 1.06 > op.capacity(8) + EPS {
        return None;
    }
    let mut solids = solid_inputs(op).collect::<Vec<_>>();
    let liquid = solids.len() < op.inputs.len();
    if (!liquid && solids.len() != 2) || (liquid && solids.len() > 1) {
        return None;
    }
    let mut block = Block::new("row", step);
    let center = P(side / 2, 2);
    let top = center.1 - side / 2;
    let low = top + side - 1;
    let mut chain = Vec::new();
    if liquid {
        let rotation = if solids.is_empty() { E } else { W };
        if fluid_sockets(&op.machine, &op.recipe, rotation)
            .ok()?
            .iter()
            .any(|p| !matches!(p.direction, E | W))
        {
            return None;
        }
        unit(&mut block, plan, step, center, rotation, work)?;
        if let Some(&k) = solids.first() {
            let rate = work * op.inputs[k];
            if rate > 80. {
                return None;
            }
            let pin = P(-2, center.1);
            let b = &mut block.cell.board;
            pickup(b, pin.step(E, 1), E, k, rate)?;
            belt(b, pin, S, k)?;
            b.reserved.insert(pin.step(S, 1));
            block.inlet(k, rate, Pin::new(pin, E), false);
        }
    } else {
        unit(&mut block, plan, step, center, N, work)?;
        let ingredients = &data().recipes[&op.recipe].inputs;
        solids.sort_by_key(|&k| ingredients.iter().position(|(name, _)| name == k));
        // A saturated face can be supplemented from a belt at the free
        // corner of the opposite face. Debit just that fraction externally.
        let extra = (work * op.inputs[solids[0]].max(op.inputs[solids[1]])
            - crate::inserters::throughput(STACK, "direct") * HAND_USE * side as f64)
            .max(0.);
        if extra > EPS {
            if side != 4 || extra > 75. {
                return None;
            }
            solids.sort_by(|a, b| op.inputs[*a].total_cmp(&op.inputs[*b]));
            let k = solids[1];
            let pin = P(-2, top);
            belt(&mut block.cell.board, pin, E, k)?;
            pickup(&mut block.cell.board, pin.step(E, 1), E, k, extra)?;
            block.inlet(k, extra, Pin::new(pin, E), false);
            block.details["supplement"] = json!({"item":k,"rate":extra});
        } else if trial % 2 == 1 {
            solids.reverse();
        }
        for (i, k) in solids.into_iter().enumerate() {
            let j = single(plan, k, 5)?;
            let upstream = &plan.processes[j];
            if upstream.machine != "foundry"
                || upstream.inputs.is_empty()
                || solid_inputs(upstream).next().is_some()
            {
                return None;
            }
            let load = work * op.inputs[k] - if i == 1 { extra } else { 0. };
            let needed = needs(plan, j, k, load);
            if needed * 1.06 > upstream.capacity(8) + EPS {
                return None;
            }
            let (x, hand, travel) = if i == 0 {
                (-4, -1, E)
            } else {
                (side + 3, side, W)
            };
            let dy = i32::from(i == 0 && extra > EPS);
            unit(&mut block, plan, j, P(x, center.1 + dy), travel, needed)?;
            let ys = centered(top + dy, low + 1, center.1)
                .into_iter()
                .map(|y| P(hand, y))
                .collect::<Vec<_>>();
            direct(&mut block.cell.board, &ys, travel, k, load)?;
            chain.push(k);
        }
    }
    outlets(&mut block, item, rates, side, top)?;
    block.details["recipe"] = json!(op.recipe);
    block.details["item"] = json!(item);
    block.details["count"] = json!(1);
    block.details["rate"] = json!(qty);
    block.details["branches"] = json!(rates);
    block.details["chain"] = json!(chain);
    block.finish().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{for_layout, Answer, Job};

    #[test]
    fn every_outlet_of_a_shared_producer_obeys_the_local_layer_budget() -> Answer<()> {
        let job = Job::parse(
            r#"{"raw":["iron-plate","copper-plate"],"per_min":{"electronic-circuit":60},"placement":"adaptive"}"#,
        )?;
        let plan = for_layout(&job)?;
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::dispatch(&job, &plan, || {
                    for (k, expected) in [("copper-cable", BULK), ("electronic-circuit", STACK)] {
                        let mut block = Block::new("row", 0);
                        outlets(&mut block, k, &[0.2, 0.6], 3, 0).unwrap();
                        let arms = block
                            .cell
                            .board
                            .entities
                            .iter()
                            .filter(|e| e.name.ends_with("inserter"))
                            .collect::<Vec<_>>();
                        assert_eq!(arms.len(), 2);
                        assert!(arms.iter().all(|a| a.name == expected && a.cargo == [k]));
                    }
                    Ok(())
                })
            })
        })
    }
}
