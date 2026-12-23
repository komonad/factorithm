//! Reorder a bank of fluid-only processes without moving its surrounding
//! cells. Every ordering preserves each machine and its local connections.
use super::*;
use crate::board::{Board, P};
use crate::cell::Cell;

fn assemble(banks: &[Cell], order: &[usize], c: &mut Cell) -> Answer<()> {
    let mut board = Board::default();
    let mut services = vec![];
    let mut x = 0;
    for &i in order {
        let cell = &banks[i];
        let delta = P(x, 0) - cell.origin;
        board.append(&cell.board, delta)?;
        for mut service in cell.services.iter().cloned() {
            for p in &mut service.centers {
                *p = *p + delta;
            }
            services.push(service);
        }
        x += cell.size.0 + 1;
    }
    if board.bounds() != (c.origin, c.origin + c.size) {
        return Err("流体工序重排越界".into());
    }
    crate::fabric::check_fluids(&board, c.size)?;
    c.board = board;
    c.services = services;
    Ok(())
}

fn permutations(ids: &mut [usize], matched: usize, price: &mut impl FnMut(&[usize])) {
    if matched == ids.len() {
        price(ids);
        return;
    }
    for i in matched..ids.len() {
        ids.swap(i, matched);
        permutations(ids, matched + 1, price);
        ids.swap(i, matched);
    }
}

// Each bank translates only along X. The vertical part of each net's
// bounding box is invariant, including the supply edge of imported fluids.
fn orders(
    g: &Graph,
    plan: &Plan,
    offsets: &[P],
    id: usize,
    banks: &[Cell],
) -> Vec<(i32, Vec<usize>)> {
    let mut fixed = BTreeMap::new();
    for (i, block) in g.blocks.iter().enumerate() {
        if i == id {
            continue;
        }
        for (key, points) in &block.cell.board.terminals {
            for p in points {
                let x = p.0 + offsets[i].0;
                let nodes = fixed.entry(key.as_str()).or_insert((x, x));
                nodes.0 = nodes.0.min(x);
                nodes.1 = nodes.1.max(x);
            }
        }
    }
    let mut out = Vec::new();
    permutations(&mut (0..banks.len()).collect::<Vec<_>>(), 0, &mut |order| {
        let mut intervals = fixed.clone();
        let mut line = offsets[id].0;
        for &i in order {
            let cell = &banks[i];
            for (key, points) in &cell.board.terminals {
                for p in points {
                    let x = line + p.0 - cell.origin.0;
                    let nodes = intervals.entry(key.as_str()).or_insert((x, x));
                    nodes.0 = nodes.0.min(x);
                    nodes.1 = nodes.1.max(x);
                }
            }
            line += cell.size.0 + 1;
        }
        let cost = intervals
            .into_iter()
            .map(|(k, (lo, hi))| hi - if plan.inputs_s.contains_key(k) { 0 } else { lo })
            .sum();
        out.push((cost, order.to_vec()));
    });
    out.sort_unstable();
    out
}

pub(in crate::placement) fn optimize(
    g: &mut Graph,
    plan: &Plan,
    offsets: &[P],
    rank: usize,
) -> Answer<()> {
    for id in 0..g.blocks.len() {
        let block = &g.blocks[id];
        let Some(banks) = block.banks.clone().filter(|_| block.quarter_turns == 0) else {
            continue;
        };
        let candidates = orders(g, plan, offsets, id, &banks);
        let (_, order) = &candidates[rank.min(candidates.len() - 1)];
        assemble(&banks, order, &mut g.blocks[id].cell)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn permutations_preserve_each_machine_and_service() {
        let mut job = Job::parse(include_str!("../../../research/lowtech/plates.json")).unwrap();
        job.design.insert("shared".into(), json!(true));
        job.design.insert("seed".into(), json!(2));
        let plan = crate::plan::for_layout(&job).unwrap();
        job.inserters
            .scope(|| {
                job.quality.build(job.modules, || {
                    crate::inserters::supply(&plan, || {
                        let g = crate::synthesis::lower(&job, &plan, 2)?;
                        let id = g.blocks.iter().position(|b| b.banks.is_some()).unwrap();
                        let banks = g.blocks[id].banks.as_ref().unwrap();
                        let offsets = vec![P::default(); g.blocks.len()];
                        let choices = orders(&g, &plan, &offsets, id, banks);
                        assert!(choices.len() >= 2);
                        assert_eq!(choices.len(), (1..=banks.len()).product::<usize>());
                        let mut c = g.blocks[id].cell.clone();
                        let bounds = c.board.bounds();
                        let n = c.board.entities.len();
                        for (_, order) in choices {
                            assemble(banks, &order, &mut c)?;
                            assert_eq!(c.board.bounds(), bounds);
                            assert_eq!(c.board.entities.len(), n);
                            for s in &c.services {
                                for &p in &s.centers {
                                    assert_eq!(
                                        c.board.get(p).unwrap().recipe,
                                        plan.processes[s.step].recipe
                                    );
                                }
                            }
                        }
                        Ok(())
                    })
                })
            })
            .unwrap();
    }
}
