//! Surplus consumers for co-products of lava smelting.
use super::*;
use crate::plan::Job;

const FLUID: &str = "molten-copper";
const PRIMARY: &str = "metallurgic-science-pack";
const ALTERNATE: &str = "casting-low-density-structure";

/// Both selected recipes lack their solid ingredients. Only the melt
/// above the pressure threshold can reach the switching foundry.
fn cell(job: &Job) -> Answer<Block> {
    let mut unit = Block::new("overflow", 0);
    let b = &mut unit.cell.board;
    let machine = b.add(
        "foundry",
        P(0, 0),
        N,
        json!({"control_behavior":{"set_recipe":true}}),
    )?;
    b.entities[machine].recipe = PRIMARY.into();
    let filters=[PRIMARY,ALTERNATE].into_iter().enumerate().map(|(i,name)|
        json!({"index":i+1,"type":"recipe","name":name,"quality":"normal","comparator":"=","count":1})).collect::<Vec<_>>();
    let signals = b.add(
        "constant-combinator",
        P(-3, -1),
        N,
        json!({"control_behavior":{
            "sections":{"sections":[{"index":1,"filters":filters}]}
        }}),
    )?;
    let selector = b.add(
        "selector-combinator",
        P(-3, 1),
        N,
        json!({"control_behavior":{
            "operation":"random","random_update_interval":1
        }}),
    )?;
    b.wire(signals, selector, 1);
    b.wires.push([selector + 1, 3, machine + 1, 1]);
    for x in -1..=1 {
        let q = P(x, 5);
        b.pipe(q, FLUID)?;
        if x == 0 {
            continue;
        }
        let pump=b.add("pump",P(x,4),N,json!({"quality":job.quality.machines,"control_behavior":{
            "circuit_enabled":true,"circuit_condition":{"first_signal":{"type":"fluid","name":FLUID},
            "constant":job.overflow_threshold(),"comparator":">"}
        }}))?;
        b.tag(P(x, 4), FLUID);
        let pipe = b.occ[&q];
        b.wire(pipe, pump, 1);
        b.openings.insert(P(x, 3), FLUID.to_owned());
    }
    b.faces.push((P(0, 5), S, FLUID.to_owned()));
    unit.finish()
}

pub(super) fn sinks(job: &Job, plan: &Plan) -> Answer<Vec<Block>> {
    let rate = plan.fluid_void_s[FLUID];
    // Two normal pumps deliver about 1,800/s under full supply. Leave room
    // for selector variance and for less than full header pressure.
    let capacity = if job.overflow_threshold() > 80 {
        1000.
    } else {
        1450.
    } * job.quality.machines.multiplier(data());
    let n = (rate / capacity).ceil() as usize;
    if n > 1024 {
        return Err("熔融铜溢流规模超出单张布局上限".into());
    }
    Ok(vec![cell(job)?; n])
}

pub(crate) fn stone_loop(plan: &Plan) -> bool {
    plan.surface == "vulcanus"
        && plan.recycle_s.len() == 1
        && (plan.recycle_s.contains_key("stone") || plan.recycle_s.contains_key("landfill"))
        && plan.inputs_s.contains_key("lava")
}

fn recycle_at_foundry(job: &Job, plan: &Plan, step: usize, runs: f64, side: u8) -> Answer<Block> {
    let op = &plan.processes[step];
    let mut block = Block::new("melt", step);
    let b = &mut block.cell.board;
    let p = P(0, 0);
    rows::fluid_machine(b, plan, step, p, N, false).ok_or("岩浆铸造机缺少管道接口")?;
    block.cell.services.push(Service {
        step,
        required: runs,
        centers: vec![p],
    });
    let arm = P(0, 3);
    let pin = P(0, 4);
    b.add(BULK, arm, S, json!({}))?;
    b.tag(arm, "calcite");
    b.belt(pin, side)?;
    let rate = op.outputs["stone"] * runs;
    let mut fits = crate::recovery::direct(b, p, side, S, "stone", rate, job)?;
    let before = pin.step(side ^ 2, 1);
    let mut unit = fits
        .drain(..)
        .find(|board| board.get(before).is_none())
        .ok_or("方解石入口与回收机冲突")?;
    unit.reserved.insert(before);
    block.cell.board = unit;
    block.inlet(
        "calcite",
        op.inputs["calcite"] * runs,
        Pin::new(pin, side),
        false,
    );
    block.finish()
}

pub(super) fn stone_sinks(job: &Job, plan: &Plan, trial: usize) -> Answer<Vec<Block>> {
    let mut blocks = Vec::new();
    let (item, &surplus) = plan.recycle_s.first_key_value().ok_or("缺少回收目标")?;
    let limit = crate::recovery::pair_capacity(item, job)?;
    let producers = providers(plan, "stone").collect::<Vec<_>>();
    let total = producers
        .iter()
        .map(|&i| plan.processes[i].runs_s * plan.processes[i].outputs["stone"])
        .sum::<f64>();
    // Direct insertion is safe only when no other consumer needs the solid.
    if item == "stone"
        && (total - surplus).abs() < EPS
        && producers.iter().all(|&i| {
            let op = &plan.processes[i];
            op.machine == "foundry"
                && op.inputs.contains_key("calcite")
                && op.inputs.contains_key("lava")
        })
    {
        for step in producers {
            let op = &plan.processes[step];
            let q = op.outputs["stone"];
            let load = op.runs_s * q;
            let capacity = limit
                .min(op.capacity(if job.beacons { 1 + trial % 3 } else { 0 }) * q)
                .min(2. * crate::inserters::throughput(BULK, "direct"));
            let count = (load / capacity).ceil().max(1.) as usize;
            if count > crate::fabric::GRID_TILES as usize / 25 {
                return Err("石矿回收超出布局范围".into());
            }
            let unit = recycle_at_foundry(
                job,
                plan,
                step,
                op.runs_s / count as f64,
                if trial.is_multiple_of(2) { E } else { W },
            )?;
            blocks.extend(std::iter::repeat_n(unit, count));
        }
    } else {
        let limit = limit.min(data().belt_rate(item) / 2.);
        let count = (surplus / limit).ceil().max(1.) as usize;
        if count > crate::fabric::GRID_TILES as usize / 16 {
            return Err("石矿回收超出布局范围".into());
        }
        let rate = surplus / count as f64;
        let mut b = Block::new("recycle", 0);
        let start = P(0, 0);
        if let Some(unit) = crate::recovery::single_sink(item, rate, job) {
            b.cell.board = unit;
        } else {
            crate::recovery::absorb(&mut b.cell.board, start, E, 1, item, rate, job)?;
        }
        b.inlet(item, rate, Pin::new(start, E), false);
        blocks.extend(std::iter::repeat_n(b.finish()?, count));
    }
    Ok(blocks)
}

/// Two foundries can serve the opposite edges of the same assembler.
/// Only the compressed product uses a shared transport line.
pub(super) fn compact_landfill(job: &Job, plan: &Plan, trial: usize) -> Option<Vec<Block>> {
    let flow = *plan.recycle_s.get("landfill")?;
    let assembler = provider(plan, "landfill")?;
    let press = &plan.processes[assembler];
    if press.inputs.len() != 1
        || press.outputs.len() != 1
        || data().machines[&press.machine].size != 3
        || plan.inputs_s.contains_key("stone")
        || (flow - press.runs_s * press.outputs["landfill"]).abs() > EPS
    {
        return None;
    }
    let feed = *press.inputs.get("stone")?;
    let hand = crate::inserters::throughput(BULK, "direct") * 0.93;
    let mut jobs = vec![];
    let mut total = 0.;
    for step in providers(plan, "stone") {
        let op = &plan.processes[step];
        if op.machine != "foundry"
            || !op.inputs.contains_key("calcite")
            || !op.inputs.contains_key("lava")
        {
            return None;
        }
        let q = op.outputs["stone"];
        let limit = (3. * hand)
            .min(op.capacity(if job.beacons { 1 + trial % 3 } else { 0 }) * q)
            .min(press.capacity(0) * feed / 2.);
        let n = (op.runs_s * q / limit).ceil().max(1.) as usize;
        if n > crate::fabric::GRID_TILES as usize / 25 {
            return None;
        }
        total += op.runs_s * q;
        jobs.extend(std::iter::repeat_n((step, op.runs_s / n as f64), n));
    }
    if jobs.is_empty() || (total - press.runs_s * feed).abs() > EPS {
        return None;
    }
    let mut result = vec![];
    for group in jobs.chunks(2) {
        let mut b = Block::new("press", assembler);
        let mut stone = 0.;
        let mut calcite = 0.;
        for (idx, &(step, runs)) in group.iter().enumerate() {
            let sign = if idx == 0 { -1 } else { 1 };
            let center = P(5 * sign, 0);
            let op = &plan.processes[step];
            let volume = op.outputs["stone"] * runs;
            stone += volume;
            calcite += op.inputs["calcite"] * runs;
            let board = &mut b.cell.board;
            rows::fluid_machine(board, plan, step, center, N, false)?;
            b.cell.services.push(Service {
                step,
                required: runs,
                centers: vec![center],
            });
            let count = (volume / hand).ceil() as i32;
            for i in 0..count {
                let at = P(2 * sign, i - count / 2);
                board
                    .add(BULK, at, if sign < 0 { W } else { E }, json!({}))
                    .ok()?;
                board.tag(at, "stone");
            }
            let arm = P(center.0, 3);
            board.add(BULK, arm, S, json!({})).ok()?;
            board.tag(arm, "calcite");
        }
        let runs = stone / feed;
        let rate = runs * press.outputs["landfill"];
        b.machine(plan, assembler, P(0, 0), N, runs).ok()?;
        let board = &mut b.cell.board;
        for x in -5..=if group.len() == 2 { 5 } else { -5 } {
            board.belt(P(x, 4), E).ok()?;
            board.tag(P(x, 4), "calcite");
        }
        let arm = P(0, -2);
        let out = P(0, -3);
        board
            .add(crate::inserters::output("landfill"), arm, S, json!({}))
            .ok()?;
        board.tag(arm, "landfill");
        board.belt(out, N).ok()?;
        b.inlet("calcite", calcite, Pin::new(P(-5, 4), E), false);
        b.outlet("landfill", rate, Pin::new(out, N));
        result.push(b.finish().ok()?);
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn landfill_merges_two_melt_streams_without_a_stone_output() -> Answer<()> {
        let job = Job::parse(include_str!("../../examples/metallurgy-lava.json"))?;
        let plan = crate::plan::for_layout(&job)?;
        job.inserters.scope(|| {
            job.quality.build(job.modules, || {
                crate::inserters::supply(&plan, || {
                    let graph = super::super::lower(&job, &plan, 0)?;
                    graph.audit(&plan)?;
                    let mut count = 0;
                    let mut packed = 0.;
                    for block in &graph.blocks {
                        count += block
                            .cell
                            .board
                            .entities
                            .iter()
                            .filter(|e| e.name == "recycler")
                            .count();
                        if block.kind == "press" {
                            assert!(block.cell.inputs.iter().all(|f| f.name == "calcite"));
                            packed += block
                                .cell
                                .outputs
                                .iter()
                                .filter(|f| f.name == "landfill")
                                .map(|f| f.rate)
                                .sum::<f64>();
                        }
                    }
                    assert_eq!(count, 1);
                    assert!((packed - plan.recycle_s["landfill"]).abs() < EPS);
                    assert!(graph
                        .edges
                        .iter()
                        .all(|(a, _)| graph.source(*a).name != "stone"));
                    Ok(())
                })
            })
        })
    }
}
