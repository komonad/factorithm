//! Route a production graph at a fractional rate, then synthesize the two
//! external trunks for independent copies. Process choices stay fixed.
use super::{banks, Answer, Job, Plan};
use crate::{
    board::*,
    catalog::data,
    fabric, pipeline, power,
    report::{self, Candidate},
    synthesis::{Block, Endpoint, Graph},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
mod axis;
mod collect;
mod feed;
mod intake;
#[cfg(test)]
mod tests;

// Dense routing grids exist only for one panel and the input bank. The
// assembled board still needs occupancy, power coverage and preview storage.
const BOARD_TILES: i64 = 4 * fabric::GRID_TILES;
const BOARD_ENTITIES: usize = fabric::GRID_TILES as usize;
const MAX_REGIONS: i32 = 256;
const TARGET_ASPECT: f64 = 2.5;

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Proposal {
    count: i32,
    span: i32,
    aisle: i32,
    trial: usize,
    utilization: f64,
    guide: Option<i32>,
    #[serde(default,skip_serializing_if="Option::is_none")]
    columns: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    transverse: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    independent: bool,
}

fn envelope(job: &Job, plan: &Plan) -> f64 {
    let db = data();
    plan.processes
        .iter()
        .map(|op| {
            let n =
                (op.runs_s / op.capacity(job.towers) / job.utilization - crate::plan::EPS).ceil();
            let s = f64::from(db.machines[&op.machine].size);
            n * (s + 1.) * (s + 7.)
        })
        .sum::<f64>()
        * 1.5
}

pub(crate) fn large(job: &Job, plan: &Plan) -> bool {
    job.floor.contains_key("regions")
        || (job.floor.is_empty()
            && job.design.is_empty()
            && job.allocation.is_empty()
            && supported(plan)
            && envelope(job, plan) >= fabric::GRID_TILES as f64 / 2.)
}

pub(crate) fn repeatable(plan:&Plan)->bool{
    !plan.nodes.is_empty() && plan.power.is_none() && plan.outputs_s.is_empty()
        && plan.nodes.iter().all(|n|n.role=="sink" && !n.details["tile"].is_string())
}

fn repeatable_recovery(job: &Job, plan: &Plan) -> bool {
    job.recycle_overflow && repeatable(plan) && plan.fluid_void_s.is_empty()
        && !data().heating.contains(&plan.surface)
        && !plan.inputs_s.is_empty()
        && !plan.processes.iter().flat_map(|op| op.inputs.keys().chain(op.outputs.keys()))
            .any(|k| data().spoil_ticks.contains_key(k))
}

fn supported(plan: &Plan) -> bool {
    let db = data();
    !plan.inputs_s.is_empty()
        && (!plan.outputs_s.is_empty() || repeatable(plan))
        && (plan.nodes.is_empty() || repeatable(plan))
        && (plan.recycle_s.is_empty() || repeatable(plan) && crate::synthesis::stone_loop(plan))
        && plan.fluid_void_s.is_empty()
        && !db.heating.contains(&plan.surface)
        && !db.lightning.contains_key(&plan.surface)
        && !plan.outputs_s.keys().any(|k| db.is_fluid(k))
        && !plan
            .processes
            .iter()
            .flat_map(|p| p.inputs.keys().chain(p.outputs.keys()))
            .any(|k| db.spoil_ticks.contains_key(k))
}

pub(crate) fn use_regions(job: &Job, plan: &Plan, trial: usize) -> bool {
    if job.floor.contains_key("regions") {
        return true;
    }
    if !job.design.is_empty()
        || !job.floor.is_empty()
        || !job.allocation.is_empty()
        || !supported(plan)
    {
        return false;
    }
    let area = envelope(job, plan);
    if area < fabric::GRID_TILES as f64 && (trial % 5 != 4 || area < fabric::GRID_TILES as f64 / 2.)
    {
        return false;
    }
    let suggested = propose(job, plan, trial);
    job.max_interface
        .is_none_or(|cap| suggested.count.saturating_mul(proximity(plan)) <= cap)
}

fn proximity(plan: &Plan) -> i32 {
    plan.processes
        .iter()
        .map(|p| data().machines[&p.machine].size + 2)
        .max()
        .unwrap_or(3)
        .max(plan.outputs_s.len() as i32)
}

fn propose(job: &Job, plan: &Plan, trial: usize) -> Proposal {
    let area = envelope(job, plan);
    let db = data();
    let target = 0.9 * f64::from(pipeline::LIMIT);
    let cell_area = target * target / TARGET_ASPECT;
    let min = plan
        .outputs_s
        .iter()
        .map(|(k, q)| (2. * q / db.belt_rate(k) - crate::plan::EPS).ceil() as i32)
        .max()
        .unwrap_or(2)
        .max(2);
    // Long serial pick-up rows hold work in progress in every belt tile.
    // Their unrolled length complements the area estimate for deep panels.
    let row = plan
        .processes
        .iter()
        .map(|p| {
            let pitch = f64::from(db.machines[&p.machine].size);
            let copies = p.runs_s / (p.capacity(job.towers) * job.utilization);
            pitch * (copies - crate::plan::EPS).ceil()
        })
        .fold(0., f64::max);
    let center = (area / cell_area).max(row / target).ceil() as i32;
    let center = center.max(min).saturating_add(1) / 2 * 2;
    let shift = [0, 2, -2, 4, -4, 6, 8][trial % 7];
    let count = center.saturating_add(shift).max(min).max(2);
    let count = count.saturating_add(1) / 2 * 2;
    let span = panel_span(area, count);
    let span = job
        .max_interface
        .map_or(span, |h| span.min(h.saturating_add(1) / count - 1));
    Proposal {
        count,
        span,
        aisle: 1,
        trial: trial / 7,
        utilization: job.utilization,
        guide: None,
        columns: None,
        transverse: None,
        independent: false,
    }
}

/// Repeated panels need one outlet lane per product and sufficient room for the
/// final collector. Keep full-rate calculations on the original process graph.
pub(crate) fn initial_panels(job: &Job, plan: &Plan, round: usize) -> Vec<Job> {
    if !(supported(plan) || repeatable_recovery(job, plan)) || !job.best_effort || !job.layout_search.is_empty()
        || !job.floor.is_empty() || !job.design.is_empty() || !job.allocation.is_empty()
    {
        return Vec::new();
    }
    let area = envelope(job, plan);
    let min = plan.outputs_s.iter().map(|(k, &q)| {
        (2. * q / plan.belts.output.rate(data(), k) - crate::plan::EPS).ceil() as i32
    }).max().unwrap_or(2).max(2);
    let target = (area / (fabric::GRID_TILES as f64 / 16.)).ceil() as i32;
    let mut counts = (2..=MAX_REGIONS).filter(|&n| n >= min
        && (plan.outputs_s.is_empty() || n % 2 == 0)
        && plan.nodes.iter().all(|node|node.count.is_multiple_of(n as u32)
            && (!job.recycle_overflow || node.count / n as u32 >= 2)))
        .collect::<Vec<_>>();
    counts.sort_by_key(|n| (n.abs_diff(target), *n));
    let mut trials = Vec::new();
    // A service aisle separates the two loading faces of adjacent rows.
    // Wider process blocks need additional turn clearance at the boundary.
    let border = plan.processes.iter().map(|p| data().machines[&p.machine].size)
        .max().unwrap_or(3).max(3);
    let lanes = (border - 1).max(4);
    for count in counts.into_iter().take(3) {
        let mut split = job.clone();
        let shape = Proposal {
            count,
            span: panel_span(area, count).clamp(3, pipeline::LIMIT),
            aisle: 1,
            trial: round,
            utilization: job.utilization,
            guide: None,
            columns: None,
            transverse: Some(false),
            independent: true,
        };
        split.floor.insert("regions".into(), json!(shape));
        if !job.beacons && plan.nodes.is_empty() && plan.outputs_s.len() > 1 {
            // A repeat count can bring a mixed or paired supply lane below
            // its capacity even when the full demand needs multiple feeds.
            let panel = divide(plan, count);
            for (_, mut shape) in crate::synthesis::parallel::opening(job, &panel, round)
                .into_iter().take(3)
            {
                shape.floor.insert("regions".into(), split.floor["regions"].clone());
                trials.push(shape);
            }
            // Separate rows allow each product to reach the collector without
            // imposing direct-transfer adjacencies on the placement graph.
            for shared in [false, true] {
                let mut rows = split.clone();
                rows.design.insert("shared".into(), json!(shared));
                if shared {
                    rows.design.insert("direct".into(), json!(false));
                    rows.design.insert("fold".into(), json!(false));
                }
                let width = if shared { lanes + 2 } else { lanes };
                for key in ["gap", "aisle"] {
                    rows.floor.insert(key.into(), json!(width));
                }
                rows.floor.insert("border".into(), json!(border));
                rows.floor.insert("crop".into(), json!([0, 0, 0, 0]));
                rows.floor.insert("restarts".into(), json!(1));
                rows.floor.insert("anneal".into(), json!(8000));
                trials.push(rows);
            }
        }
        trials.push(split);
    }
    trials
}

fn panel_span(area: f64, count: i32) -> i32 {
    ((area / f64::from(count) / TARGET_ASPECT).sqrt().ceil() as i32).saturating_add(12)
}

fn failure(job: &Job, plan: &Plan, cfg: &Proposal, reason: &str) -> String {
    if let Some(limit) = job.max_interface {
        let natural = panel_span(envelope(job, plan), cfg.count);
        if cfg.span < natural {
            return format!("最大宽度 {limit} 格，本轮分 {} 区，每区最多 {} 格。可清空或调大“最大宽度”。{reason}",cfg.count,cfg.span.max(0));
        }
    }
    format!("本轮 {} 区，局部求解失败。{reason}", cfg.count)
}

pub(super) struct Tile {
    body: Board,
    size: P,
    pins: Vec<(P, String, bool)>,
    feeder_load: BTreeMap<P, f64>,
}

fn tile(mut b: Board) -> Answer<Tile> {
    let (lo, hi) = b.bounds();
    let pins = b
        .ports
        .iter()
        .map(|(p, k, out)| {
            let key=b.get(*p).and_then(Entity::lane_items)
                .filter(|lanes|lanes[0]!=lanes[1])
                .map_or_else(||k.clone(),|[a,z]|format!("{a}|{z}"));
            (*p-lo,key,*out)
        })
        .collect::<Vec<_>>();
    let strip = b
        .entities
        .iter()
        .filter(|e| e.external() || matches!(e.name.as_str(), POWER | "roboport"))
        .map(|e| e.pos)
        .collect::<BTreeSet<_>>();
    if b.wires.iter().any(|&[i, k, j, _]| {
        k != 5 && (strip.contains(&b.entities[i - 1].pos) || strip.contains(&b.entities[j - 1].pos))
    }) {
        return Err("分区入口参与电路，无法独立合并".into());
    }
    b.wires.retain(|[_, k, _, _]| *k != 5);
    b.remove_unwired(&strip);
    if b.occ.is_empty() {
        return Err("分区中缺少生产设备".into());
    }
    b.ports.clear();
    let feeder_load = std::mem::take(&mut b.feeder_load)
        .into_iter()
        .map(|(p, q)| (p - lo, q))
        .collect();
    b.reserved.clear();
    b.terminals.clear();
    for pts in b.pipes.values_mut() {
        pts.retain(|p| !strip.contains(p));
    }
    let mut body = Board::default();
    body.append(&b, P(0, 0) - lo)?;
    Ok(Tile {
        body,
        size: hi - lo,
        pins,
        feeder_load,
    })
}

pub(crate) fn divide(plan: &Plan, count: i32) -> Plan {
    let mut panel = plan.clone();
    let n = f64::from(count);
    for value in panel
        .inputs_s
        .values_mut()
        .chain(panel.outputs_s.values_mut())
        .chain(panel.recycle_s.values_mut())
    {
        *value /= n;
    }
    for op in &mut panel.processes {
        op.runs_s /= n;
    }
    for node in &mut panel.nodes{
        node.count/=count as u32;
        node.rate_s/=n;
        node.load_mw/=n;
        for q in node.inputs_s.values_mut().chain(node.outputs_s.values_mut()){*q/=n;}
    }
    panel
}

/// Keep the commissioned internal routes. Rebuild the external bends, robot
/// coverage and power connections in the final coordinate system.
pub(crate) fn transverse(
    job: &Job,
    plan: &Plan,
    mut candidate: Candidate,
) -> Answer<Vec<Candidate>> {
    if !supported(plan) || job.platform() || job.recycle_overflow {
        return Err("横向布置需要无回流的常温产线和固体出口".into());
    }
    let src = std::mem::take(&mut candidate.b);
    let mut terminals = BTreeMap::new();
    for (p, k, out) in &src.ports {
        if !data().is_fluid(k) {
            let e = src.get(*p).ok_or("缺少传送带接口")?;
            terminals.insert(
                (*out, p.1),
                (e.attrs.clone(), src.feeder_load.get(p).copied()),
            );
        }
    }
    let Tile {
        mut body,
        size,
        pins,
        ..
    } = tile(src)?;
    if pins
        .iter()
        .any(|(p, _, out)| p.0 != if *out { size.0 - 1 } else { 0 })
    {
        return Err("横向布置需要两侧对齐的接口".into());
    }
    body.ports = pins;
    let build = |src: Board, reverse: bool| -> Answer<Candidate> {
        let (mut b, size) = axis::layout(src, size, plan, &candidate.loads, 1, size.1, reverse)?;
        // Bends preserve the order of repeated inputs. Each loader can carry a
        // different demand and stacking limit even when the item names match.
        let mut ports = b
            .ports
            .iter()
            .filter(|(_, k, _)| !data().is_fluid(k))
            .collect::<Vec<_>>();
        ports.sort_by_key(|(p, _, out)| (*out, p.1));
        if terminals.len() != ports.len() {
            return Err("横向布置未接通全部传送带接口".into());
        }
        for ((p, _, out), ((side, _), (attrs, load))) in ports.into_iter().zip(&terminals) {
            if out != side {
                return Err("横向布置的传送带接口不匹配".into());
            }
            b.entities[b.occ[p]].attrs = attrs.clone();
            if let Some(q) = load {
                b.feeder_load.insert(*p, *q);
            }
        }
        b.open_spans()?;
        pipeline::check(&b, pipeline::LIMIT)?;
        power::construction(&mut b, size, job)?;
        power::install(&mut b, size, job, &plan.surface)?;
        b.check_belt_spans()?;
        let metrics = report::estimate(&b, job, plan, &candidate.heating);
        let mut replay = candidate.replay.clone();
        if replay.is_null() {
            replay = json!({"floor":{},"design":{},"allocation":{},"attempts":1,"keep":1});
        }
        replay["floor"]["transverse"] = json!(if reverse {
            "counterclockwise"
        } else {
            "clockwise"
        });
        Ok(Candidate {
            compaction_sites: None,
            dispatch: None,
            b,
            metrics,
            replay,
            ..candidate.clone()
        })
    };
    let turn = &job.floor["transverse"];
    if turn == "clockwise" {
        return build(body, false).map(|c| vec![c]);
    }
    let mut results = Vec::new();
    if turn == true {
        if let Ok(c) = build(body.clone(), false) {
            results.push(c);
        }
    }
    // A half-turn before projection gives a counterclockwise pose. Keep
    // the supply face at the bottom and the outlet face at the top.
    body.rotate_cw();
    body.rotate_cw();
    let mut reverse = Board::default();
    match reverse
        .append(&body, size)
        .and_then(|_| build(reverse, true))
    {
        Ok(c) => results.push(c),
        Err(e) if results.is_empty() => return Err(e),
        Err(_) => (),
    }
    Ok(results)
}

pub(crate) fn build(
    job: &Job,
    plan: &Plan,
    trial: usize,
    solve: impl Fn(&Job, &Plan, usize) -> Answer<Candidate>,
) -> Answer<Candidate> {
    if !supported(plan) && !(job.floor.get("regions").is_some_and(|r|r["independent"]==true)
        && repeatable_recovery(job, plan)) {
        return Err("分区需要固体成品和可独立运行的常温生产线".into());
    }
    let mut local = job.clone();
    let mut cfg = if let Some(v) = local.floor.remove("regions") {
        serde_json::from_value(v).map_err(|e| format!("分区参数无效 {e}"))?
    } else {
        propose(job, plan, trial)
    };
    if cfg.independent && (cfg.guide.is_some() || cfg.columns.is_some() || cfg.transverse == Some(true))
        || !(2..=MAX_REGIONS).contains(&cfg.count)
        || !plan.outputs_s.is_empty() && cfg.count % 2 != 0
        || plan.nodes.iter().any(|n| !n.count.is_multiple_of(cfg.count as u32))
        || cfg.columns.is_some_and(|cols|!(1..=2).contains(&cols) || cfg.count%cols!=0 || !repeatable(plan))
        || cfg.trial > u32::MAX as usize
        || !(3..=pipeline::GAME_LIMIT).contains(&cfg.span)
        || !(1..=10).contains(&cfg.aisle)
        || cfg.utilization <= 0.
        || cfg.utilization > 1.
        || cfg
            .guide
            .is_some_and(|w| !((if repeatable(plan){2}else{7})..=pipeline::GAME_LIMIT).contains(&w))
    {
        return Err("分区数或边界尺寸超出可用范围".into());
    }
    let n = f64::from(cfg.count);
    let panel = divide(plan, cfg.count);
    if let Some(count) = local.design.get_mut("sink_population") {
        *count = json!(panel.nodes.first().ok_or("分区缺少消费设备")?.count);
    }
    local.max_interface = Some(cfg.span);
    local.utilization = cfg.utilization;
    local
        .constraints
        .insert("max_interface_width".into(), json!(cfg.span));
    local.constraints.remove("max_area");
    if cfg.independent && local.first_route.is_some()
        && (!local.beacons || local.design.contains_key("sink_population"))
    {
        local.max_interface = None;
        local.constraints.remove("max_interface_width");
    }
    for q in local.per_min.values_mut() {
        *q /= n;
    }
    if let Some(q) = local.spm.as_mut() {
        *q /= n;
    }
    let Candidate {
        b,
        rounds,
        mut loads,
        mut replay,
        ..
    } = solve(&local, &panel, cfg.trial).map_err(|e| failure(job, plan, &cfg, &e))?;
    let independent_supply = if cfg.independent {
        // Identical independent branches retain their individual supply bound
        // even when the full plant exceeds the flow model's column budget.
        crate::placement::adaptive::supply::coverage(&b, &panel)
    } else { None };
    if independent_supply.is_some_and(|q| q + crate::plan::EPS < 1.) {
        return Err("分区内的支路供料不足".into());
    }
    let part = tile(b)?;
    let pitch = part.size.1 + cfg.aisle;
    let rows=cfg.count/cfg.columns.unwrap_or(1);
    let h = rows * pitch - cfg.aisle;
    let copied = part.body.entities.len().saturating_mul(cfg.count as usize);
    if copied > BOARD_ENTITIES {
        return Err(format!(
            "{} 个分区至少有 {copied} 个实体，超过合并预算 {BOARD_ENTITIES}",
            cfg.count
        ));
    }
    let (inner_lo, inner_hi) = part.body.bounds();
    let occupied = (inner_hi.1 - inner_lo.1) + pitch * (rows - 1);
    if cfg.columns!=Some(2) && job.max_interface.is_some_and(|cap| occupied > cap) {
        return Err(format!(
            "本轮 {} 区的设备至少占用 {occupied} 格接口边长",
            cfg.count
        ));
    }
    let (mut b,size,moves)=if repeatable(plan) && cfg.columns==Some(2){
        intake::assemble(job,plan,&part,&mut cfg,pitch,rows,h)?
    }else{
    let collection = collect::Runs::new(&part, plan, cfg.count)?;
    let mut last = String::new();
    let width = if repeatable(plan) {
        3
    }else{feed::estimate(plan,&part,cfg.count)};
    let start = if cfg.independent { 0 } else { cfg.guide.unwrap_or(width) };
    let end = if cfg.independent { 0 } else {
        cfg.guide.unwrap_or((start + if repeatable(plan){22}else{8}).min(pipeline::GAME_LIMIT))
    };
    if start > end {
        return Err("本轮分区入口需要的走线宽度超出预算".into());
    }
    let mut result=None;
    for prefix in (start..=end).step_by(2) {
        let size = P(prefix + part.size.0 + collection.room(), h);
        let across = !cfg.independent && cfg
            .transverse
            .unwrap_or_else(|| size.1 > size.0 && job.max_depth.is_none_or(|cap| size.1 <= cap));
        if !across && job.max_depth.is_some_and(|cap| size.0 - 2 > cap) {
            return Err(format!("{} 区需要主体进深 {} 格", cfg.count, size.0 - 2));
        }
        let bound = i64::from(size.0 - 2) * i64::from(occupied);
        if let Some(cap) = job.constraints.get("max_area").and_then(Value::as_f64) {
            if bound as f64 > cap {
                return Err(format!(
                    "本轮分区主体至少占用 {bound} 格，超过面积上限 {cap} 格"
                ));
            }
        }
        if i64::from(size.0) * i64::from(size.1) > BOARD_TILES {
            return Err(format!(
                "本轮合并尺寸 {}×{} 超出分区内存预算 {BOARD_TILES} 格",
                size.0, size.1
            ));
        }
        if !cfg.independent { fabric::check_grid(P(prefix + 1, h))?; }
        let inlet = if cfg.independent {
            feed::independent
        } else if repeatable(plan) {
            feed::parallel
        } else {
            feed::build
        };
        let (mut b, moves) = match inlet(job, plan, &part, size, cfg.count, pitch, prefix) {
            Ok(v) => v,
            Err(e) => {
                last = e;
                continue;
            }
        };
        if copied + b.entities.len() > BOARD_ENTITIES {
            return Err(format!(
                "分区和入口超过本轮合并预算 {BOARD_ENTITIES} 个实体"
            ));
        }
        for i in 0..cfg.count {
            b.append(&part.body, P(prefix, i * pitch))?;
        }
        collection.build(&mut b, &part, size, pitch, prefix)?;
        if b.entities.len() > BOARD_ENTITIES {
            return Err(format!(
                "分区和集流带超过本轮合并预算 {BOARD_ENTITIES} 个实体"
            ));
        }
        let (b, size) = if across {
            axis::layout(b, size, plan, &loads, cfg.count, pitch, false)?
        } else {
            (b, size)
        };
        cfg.transverse = Some(across);
        cfg.guide = (!cfg.independent).then_some(prefix);
        result=Some((b,size,moves));
        break
    }
    result.ok_or_else(||format!("{} 区，联合入口未连通。{last}", cfg.count))?
    };
        b.open_spans()?;
        pipeline::check_assembly(&b, pipeline::LIMIT)?;
        power::construction(&mut b, size, job)?;
        power::install(&mut b, size, job, &plan.surface)?;
        for record in loads.as_array_mut().ok_or("缺少分区生产信息")? {
            record["machines"] =
                json!(record["machines"].as_u64().ok_or("缺少设备数")? * cfg.count as u64);
            for k in ["capacity_s", "runs_s"] {
                record[k] = json!(record[k].as_f64().ok_or("缺少设备产能")? * n);
            }
        }
        let mut metrics = report::estimate(&b, job, plan, &Value::Null);
        if let Some(ratio) = independent_supply {
            metrics["connected_supply"] = json!(ratio);
        }
        if replay.is_object() {
            cfg.trial = 0;
        } else {
            // Some row builders use their input settings verbatim. A later
            // worker must reconstruct the same panel before replication.
            replay = json!({"design":local.design,"floor":local.floor,
                "allocation":local.allocation,"attempts":1,"keep":1});
        }
        if let Some(count) = job.design.get("sink_population") {
            replay["design"]["sink_population"] = count.clone();
        }
        replay["floor"]["regions"] = json!(cfg);
        Ok(Candidate {
            compaction_sites: None,
            dispatch: None,
            b,
            metrics,
            trial,
            rounds: rounds + moves,
            heating: Value::Null,
            loads,
            replay,
        })

}
