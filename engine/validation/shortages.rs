//! Join receiver deficits to the machines that can supply the corresponding outlet.
//! Temporal overlap is evidence of a wait, not proof of a unique cause.

use super::{integer, num, rows, text, Result, Spec};
use crate::board::P;
use crate::catalog::data;
use crate::flow::origin::Supply;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, VecDeque};

fn position(v: &Value) -> Result<P> {
    Ok(P(
        num(&v["position"]["x"])?.floor() as i32,
        num(&v["position"]["y"])?.floor() as i32,
    ))
}

fn check(sample: &Value, ticks: u64, outlets: &[Value]) -> Result<()> {
    let Some(log) = sample["shortages"].as_object() else {
        return if sample["shortages"].is_null() {
            Ok(())
        } else {
            Err("缺料观察格式错误".into())
        };
    };
    for (k, v) in log {
        let start = integer(&v["first"])?;
        let end = integer(&v["last"])?;
        let waiting = integer(&v["ticks"])?;
        let longest = integer(&v["longest"])?;
        let run = integer(&v["run"])?;
        let fluid = data().is_fluid(k);
        let status = if fluid {
            "fluid_ingredient_shortage"
        } else {
            "item_ingredient_shortage"
        };
        let observed = sample["states"][status].as_u64().unwrap_or_default();
        if start == 0
            || start > end
            || end > ticks
            || waiting > end - start + 1
            || waiting > observed
            || run == 0
            || run > longest
            || longest > waiting
            || (!fluid && sample["lacking"][k].as_u64() != Some(waiting))
        {
            return Err(format!("设备缺料区间与状态不符 · {k}"));
        }
        let overlap = v["overlap"].as_object().ok_or("出口等待记录错误")?;
        for (id, value) in overlap {
            let number = id
                .parse::<usize>()
                .ok()
                .and_then(|i| i.checked_sub(1))
                .ok_or("无效出口序号")?;
            let Some(outlet) = outlets.get(number) else {
                return Err("出口序号超出范围".into());
            };
            if integer(value)? > waiting.min(integer(&outlet["demand"]["late_ticks"])?) {
                return Err(format!("欠货和缺料重叠时长异常 · {k}"));
            }
        }
    }
    Ok(())
}

// Machine fluid boxes can have no network ID even when the adjacent
// pipe is live. Match socket orientation to the measured pipe tile.
fn pipe_ids(c: &Value, s: &Spec) -> Result<BTreeMap<P, u64>> {
    let points = s.raw["pipes"].as_array().map_or(&[][..], Vec::as_slice);
    let ids = c["pipe_segments"].as_array().map_or(&[][..], Vec::as_slice);
    if points.len() != ids.len() {
        return Err("流体段读数缺失".into());
    }
    let mut pipes = BTreeMap::new();
    for (p, v) in points.iter().zip(ids) {
        let id = integer(v)?;
        if id == 0 {
            continue;
        }
        if c["fluid_segments"][id.to_string()] != p[2] {
            return Err("流体段归属不符".into());
        }
        pipes.insert(P(num(&p[0])? as i32, num(&p[1])? as i32), id);
    }
    Ok(pipes)
}

fn segments(
    b: &crate::board::Board,
    pipes: &BTreeMap<P, u64>,
    machine: P,
    k: &str,
    inlet: bool,
) -> BTreeSet<u64> {
    let Some(e) = b.get(machine) else {
        return BTreeSet::new();
    };
    if let Some(id) = pipes.get(&machine) {
        return BTreeSet::from([*id]);
    }
    e.sockets()
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.fluid == k && s.inlet == inlet)
        .filter_map(|s| {
            let p = machine + P(s.dx, s.dy);
            let pipe = b.get(p)?;
            if pipe.name == "pipe-to-ground" && pipe.d != s.direction ^ 2 {
                return None;
            }
            pipes.get(&p).copied()
        })
        .collect()
}

pub(super) fn inspect(c: &Value, s: &Spec, ticks: u64) -> Result<Value> {
    let pipes = pipe_ids(c, s)?;
    let outlets = rows(&c["outputs"])?;
    let mut machines = BTreeMap::new();
    for machine in rows(&c["machines"])? {
        check(machine, ticks, outlets)?;
        machines.insert(position(machine)?, machine);
    }
    let deficits = outlets.iter().enumerate().filter(|(_, o)| {
        o["passed"] == false || o["demand"]["late_ticks"].as_u64().is_some_and(|n| n > 0)
    });
    let mut reports = Vec::new();
    if deficits.clone().next().is_none() {
        return Ok(json!([]));
    }
    let doc = crate::exchange::decode(text(&s.raw["text"])?)?;
    let mut board = crate::import::read_board(&doc["blueprint"], None)?;
    crate::import::annotate(&mut board);
    for e in &mut board.entities {
        if let Some(machine) = machines.get(&e.pos) {
            if e.recipe.is_empty() && machine["changes"].as_u64().unwrap_or(0) == 0 {
                if let Some(key) = machine["recipe"].as_str() {
                    e.recipe = key.to_owned();
                }
            }
        }
    }
    let supply = Supply::new(&board);
    let db = data();
    for (i, o) in deficits {
        let key = (i + 1).to_string();
        let item = text(&o["name"])?;
        let mut trail = Vec::new();
        let mut frontier = VecDeque::from([(position(o)?, item.to_string(), 0)]);
        let mut seen = BTreeSet::new();
        let mut visited = BTreeSet::new();
        while let Some((consumer, k, depth)) = frontier.pop_front() {
            if !seen.insert((consumer, k.clone())) {
                continue;
            }
            let providers = if db.is_fluid(&k) {
                let linked = segments(&board, &pipes, consumer, &k, true);
                machines
                    .iter()
                    .filter_map(|(&pos, m)| {
                        let op = db.recipes.get(m["recipe"].as_str()?)?;
                        (op.outputs.iter().any(|(out, _)| out == &k)
                            && !linked.is_disjoint(&segments(&board, &pipes, pos, &k, false)))
                        .then_some(pos)
                    })
                    .collect()
            } else if let Some(&id) = board.occ.get(&consumer) {
                supply.producers(&k, id)
            } else {
                continue;
            };
            for p in providers {
                let Some(m) = machines.get(&p) else { continue };
                if !visited.insert((p, k.clone())) {
                    continue;
                }
                for (ingredient, w) in m["shortages"].as_object().into_iter().flatten() {
                    let coincident = w["overlap"][&key].as_u64().unwrap_or_default();
                    trail.push(json!({"depth":depth,"product":k,"machine":m["position"],"recipe":m["recipe"],
                        "ingredient":ingredient,"waiting_ticks":w["ticks"],"during_debt_ticks":coincident,
                        "longest_ticks":w["longest"],"first_tick":w["first"],"last_tick":w["last"]}));
                    frontier.push_back((p, ingredient.clone(), depth + 1));
                }
            }
        }
        trail.sort_by_key(|r| {
            (
                r["depth"].as_u64(),
                std::cmp::Reverse(r["during_debt_ticks"].as_u64()),
                std::cmp::Reverse(r["waiting_ticks"].as_u64()),
            )
        });
        let d = &o["demand"];
        reports.push(json!({"outlet":i+1,"name":item,"position":o["position"],
            "opening":d["stock"][0],"first_tick":d["first_debt"],"peak_debt":d["max_debt"],
            "end_debt":o["delivery"]["end_debt"],"passed":o["passed"],"lanes":o["lanes"],"observations":trail}));
    }
    Ok(Value::Array(reports))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn waits_are_bounded_by_the_observed_status_and_the_individual_receiver() {
        let out = [
            json!({"demand":{"late_ticks":3}}),
            json!({"demand":{"late_ticks":8}}),
        ];
        let mut row = json!({"states":{"fluid_ingredient_shortage":8},"shortages":{"water":{
            "ticks":7,"first":1,"last":14,"run":2,"longest":3,"overlap":{"1":3,"2":7}}}});
        assert!(check(&row, 20, &out).is_ok());
        row["shortages"]["water"]["overlap"]["1"] = json!(4);
        assert!(check(&row, 20, &out).is_err());
        row["shortages"]["water"]["overlap"]["1"] = json!(3);
        assert!(check(&row, 12, &out).is_err());
        row["shortages"]["water"]["longest"] = json!(8);
        assert!(check(&row, 20, &out).is_err());
    }
}
