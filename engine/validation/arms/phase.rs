//! Each family uses the same machines, beacon sites, demand and initial inputs.
use super::{integer, near, num, rows, Result, Window};
use crate::board::*;
use crate::cell::Cell;
use crate::plan::{Job, Plan};
use crate::{power, report, synthesis, towers, validation};
use serde_json::{json, Value};
use std::collections::BTreeSet;

const BRANCH: &str = "production-science-pack";

struct Fixture {
    id: String,
    b: Board,
    edits: Vec<i32>,
    pitch: Option<i32>,
    split: Option<bool>,
}

fn job(product: &str, raw: &[&str], buffered: bool) -> Result<Job> {
    let towers = if product == BRANCH { 8 } else { 4 };
    Job::parse(&json!({
     "per_min":{(product):14400},"raw":raw,
     "design":{"towers":towers,"reserve":0.01,"fold":true,"seed":0,"pair":false,"max_taps":1},
     "discharge":if buffered{"adaptive"}else{"straight"}
 }).to_string())
}

// The destination tile belongs to the following segment or an existing mouth.
fn line(b: &mut Board, start: P, end: P, d: u8) -> Result<()> {
    let span = start.distance(end);
    if start.step(d, span) != end {
        return Err(format!("机械臂实验带段方向不符 {start:?} → {end:?}"));
    }
    for t in 0..span {
        b.belt(start.step(d, t), d)?;
    }
    Ok(())
}

fn mixed(b: &mut Board, cell: &Cell, p: P, shift: P, cross: bool) -> Result<()> {
    let mut items = cell
        .inputs
        .iter()
        .filter(|f| f.pin.p == p)
        .collect::<Vec<_>>();
    items.sort_by_key(|f| f.pin.d);
    let [a, z] = items.as_slice() else {
        return Err("机械臂实验应有两种混带原料".into());
    };
    let inlet = p + shift;
    let i = b.port(P(0, inlet.1), &a.name, false)?;
    b.entities[i].attrs["filters"][1]["name"] = json!(z.name);
    if cross {
        b.underground(P(1, inlet.1), inlet.step(W, 1), E, 1)?;
    } else {
        line(b, P(1, inlet.1), inlet, E)?;
    }
    Ok(())
}

fn mount(
    job: &Job,
    plan: &Plan,
    cells: &[Cell],
    offsets: &[P],
    size: P,
    variants: Vec<Fixture>,
) -> Result<Vec<Value>> {
    let Some(base) = variants.first() else {
        return Err("缺少机械臂实验基线".into());
    };
    let mut common = base.b.clone();
    // Every variant has to admit exactly the same set of speed bonuses.
    let union = variants
        .iter()
        .flat_map(|v| v.b.occ.keys().copied())
        .collect::<BTreeSet<_>>();
    common.reserved.extend(union.iter().copied());
    towers::assign_compact(&mut common, size, &[], plan, cells, offsets, 0)?;
    towers::capacity(&common, plan, cells, offsets)?;
    let mut layouts = Vec::new();
    for f in variants {
        let mut b = f.b;
        for e in &common.entities {
            if e.name == BEACON {
                b.beacon(e.pos)?;
            }
        }
        b.reserved.extend(union.iter().copied());
        power::install(&mut b, size, job, "nauvis")?;
        let metrics = report::metrics(&b);
        let mut doc = report::Candidate {
            compaction_sites: None,
            dispatch: None,
            b,
            metrics,
            trial: 0,
            rounds: 0,
            heating: Value::Null,
            loads: json!([]),
            replay: Value::Null,
        }
        .report(plan, 1, 1);
        doc["id"] = json!(f.id);
        doc["phase"] = json!({
            "buffered_rows":f.edits,"pitch":f.pitch,"split_feeds":f.split,
            "serial_feeds":f.pitch.map(|_|true)
        });
        layouts.push(doc);
    }
    Ok(layouts)
}

fn two_rows(product: &str, raw: [&str; 2]) -> Result<Vec<Value>> {
    let cfg = job(product, &raw, true)?;
    let plan = crate::plan::for_layout(&cfg)?;
    let mut g = synthesis::lower(&cfg, &plan, 0)?;
    let mut straight = g
        .blocks
        .iter()
        .filter(|b| b.kind == "row")
        .map(|b| b.cell.clone())
        .collect::<Vec<_>>();
    crate::discharge::stage(&mut g, &cfg, &plan)?;
    let buffered = g
        .blocks
        .iter()
        .filter(|b| b.kind == "row" && !b.details["buffer"].is_null())
        .map(|b| b.cell.clone())
        .collect::<Vec<_>>();
    if straight.len() != 2 || buffered.len() != 2 {
        return Err(format!("机械臂实验需要两条单臂出货行 {product}"));
    }
    for (a, z) in straight.iter_mut().zip(&buffered) {
        let start = a.outputs[0].pin.p.step(E, 1);
        let end = z.outputs[0].pin.p;
        line(&mut a.board, start, P(end.0, start.1), E)?;
        if end.1 != start.1 {
            a.board.belt(P(end.0, start.1), N)?;
        }
        a.board.belt(end, E)?;
        a.outputs[0].pin = z.outputs[0].pin;
    }
    let offsets = [P(7, 8), P(7, 20)];
    let exits = [0, 1].map(|i| buffered[i].outputs[0].pin.p + offsets[i]);
    let join = P(
        exits[0].0.max(exits[1].0) + 5,
        (exits[0].1 + exits[1].1) / 2,
    );
    let size = P(join.0 + 6, 30);
    let mut fixtures = Vec::new();
    for mask in 0..4 {
        let mut b = Board::default();
        let mut edits = Vec::new();
        for i in 0..2 {
            let row = if mask & (1 << i) == 0 {
                &straight[i]
            } else {
                edits.push(i as i32 + 1);
                &buffered[i]
            };
            b.append(&row.board, offsets[i])?;
            mixed(&mut b, row, row.inputs[0].pin.p, offsets[i], false)?;
            let turn = P(join.0, exits[i].1);
            line(&mut b, exits[i].step(E, 1), turn, E)?;
            line(&mut b, turn, join, [S, N][i])?;
        }
        let out = P(size.0 - 1, join.1);
        line(&mut b, join, out, E)?;
        b.port(out, product, true)?;
        let id = format!("{}-{}", &product[..3], ["0", "1", "2", "12"][mask]);
        fixtures.push(Fixture {
            id,
            b,
            edits,
            pitch: None,
            split: None,
        });
    }
    mount(&cfg, &plan, &buffered, &offsets, size, fixtures)
}

// Reuse the generated fan on both sides of a shared fluid manifold. A
// terminal bypass changes the weave on that side, including pickup slots.
fn wing(direct: &Cell, buffer: &Cell, edits: &[i32]) -> Result<Board> {
    let mut board = direct.board.clone();
    board.entities.clear();
    board.occ.clear();
    board.tunnels.clear();
    for (active, c) in [(false, direct), (true, buffer)] {
        let keep = |p: P| edits.contains(&p.1.signum()) == active;
        for e in &c.board.entities {
            if e.name != BEACON && keep(e.pos) {
                board.insert(e.clone())?;
            }
        }
        board
            .tunnels
            .extend(c.board.tunnels.iter().filter(|u| keep(u.a)).cloned());
    }
    Ok(board)
}

fn feed(b: &mut Board, c: &Cell, at: P, split: bool) -> Result<()> {
    let (&head, _) = c
        .board
        .terminals
        .values()
        .next()
        .and_then(|p| p.split_first())
        .ok_or("实验铸造行缺少流体入口")?;
    let header = head + at;
    let fluid = c.board.terminals.keys().next().ok_or("缺少实验流体")?;
    b.port(P(0, header.1), fluid, false)?;
    b.underground(P(1, header.1), header.step(W, 1), E, 3)?;
    for sign in [-1, 1] {
        let inward = if sign < 0 { S } else { N };
        let outer = (inward + 2) % 4;
        let mut raw = Vec::new();
        let mut mixed_points = BTreeSet::new();
        for (i, f) in c
            .inputs
            .iter()
            .enumerate()
            .filter(|(_, f)| f.pin.p.1.signum() == sign)
        {
            if c.inputs
                .iter()
                .enumerate()
                .any(|(j, x)| i != j && f.pin.p == x.pin.p)
            {
                mixed_points.insert(f.pin.p);
            } else {
                raw.push(f);
            }
        }
        for p in mixed_points {
            mixed(b, c, p, at, true)?;
        }
        raw.sort_by_key(|f| f.pin.p.0);
        if raw.len() != 2 {
            return Err(format!("实验分支应有两个连续进料口，实际 {}", raw.len()));
        }
        // The split variant brings the second branch onto the first track
        // after its last pickup. The full variant keeps both tracks separate.
        for (i, f) in raw.iter().enumerate() {
            let mouth = f.pin.p + at;
            let rank = i as i32;
            let start = P(0, at.1 + sign * (rank + i32::from(sign < 0)));
            let mut corner = P(4 - rank, start.1);
            b.port(start, &f.name, false)?;
            line(b, start.step(E, 1), corner, E)?;
            let y = at.1 + sign * (if split { 17 } else { 18 } + rank);
            line(b, corner, P(corner.0, y), outer)?;
            corner.1 = y;
            if split && i == 1 {
                let step = P(mouth.0 - 2, y);
                line(b, corner, step, E)?;
                b.belt(step, inward)?;
                corner = step.step(inward, 1);
            }
            let turn = P(mouth.0, corner.1);
            line(b, corner, turn, E)?;
            line(b, turn, mouth, inward)?;
        }
    }
    Ok(())
}

fn fan(pitch: i32) -> Result<Vec<Value>> {
    let raw = [
        "stone",
        "molten-iron",
        "electric-furnace",
        "productivity-module",
    ];
    let mut cfg = job(BRANCH, &raw, false)?;
    cfg.design.insert("fan_pitch".into(), json!(pitch));
    cfg.design.insert("serial_feeds".into(), json!(true));
    cfg.design.insert("split_feeds".into(), json!(true));
    cfg.design.insert("recessed_feeds".into(), json!(true));
    let plan = crate::plan::for_layout(&cfg)?;
    let get = |job: &Job| -> Result<Cell> {
        synthesis::lower(job, &plan, 0)?
            .blocks
            .into_iter()
            .find(|b| b.kind == "fan" && b.details["pitch"] == pitch)
            .map(|b| b.cell)
            .ok_or_else(|| format!("无法建立节距 {pitch} 的实验分支"))
    };
    let direct = get(&cfg)?;
    cfg.discharge = "adaptive".into();
    let buffered = get(&cfg)?;
    let shift = P(14, 22);
    let start = direct.outputs[0].pin.p + shift;
    let out = start.step(E, 5);
    let size = P(out.0 + 1, 2 * shift.1 + 1);
    let mut fixtures = Vec::new();
    for split in [true, false] {
        for edits in [vec![], vec![-1], vec![-1, 1]] {
            let mut b = Board::default();
            b.append(&wing(&direct, &buffered, &edits)?, shift)?;
            feed(&mut b, &direct, shift, split)?;
            line(&mut b, start.step(E, 1), out, E)?;
            b.port(out, BRANCH, true)?;
            let id = format!(
                "{pitch}-{}-{}",
                if split { "split" } else { "full" },
                edits.len()
            );
            fixtures.push(Fixture {
                id,
                b,
                edits,
                pitch: Some(pitch),
                split: Some(split),
            });
        }
    }
    mount(&cfg, &plan, &[direct], &[shift], size, fixtures)
}

pub(super) fn samples() -> Result<Vec<Value>> {
    let mut all = two_rows(
        "automation-science-pack",
        ["copper-plate", "iron-gear-wheel"],
    )?;
    all.extend(two_rows(
        "logistic-science-pack",
        ["transport-belt", "inserter"],
    )?);
    for pitch in [12, 14] {
        all.extend(fan(pitch)?);
    }
    Ok(all)
}

fn summarize(layouts: &[Value], report: &Value) -> Result<Value> {
    let cases = rows(&report["cases"])?;
    if cases.len() != layouts.len() {
        return Err("卸货相位样本数不符".into());
    }
    let mut measurements = Vec::new();
    for (layout, c) in layouts.iter().zip(cases) {
        let [o] = rows(&c["outputs"])? else {
            return Err("卸货相位实验只允许单个出口".into());
        };
        let m = &layout["metrics"];
        let details = &layout["phase"];
        if c["id"] != layout["id"] || !near(num(&o["target"])?, 240.) || integer(&m["arms"])? == 0 {
            return Err("卸货相位样本和测量条件不一致".into());
        }
        measurements.push(json!({
            "id":c["id"], "product":o["name"], "buffered_rows":details["buffered_rows"],
            "machines":m["machines"],"beacons":m["beacons"],"arms":m["arms"],"area":m["area"],
            "rate":o["rate"],"minimum":o["minimum"],"misses":o["misses"],
            "passed":c["passed"],"errors":c["errors"],"lane_short":o["lane_short"],
            "pitch":details["pitch"],"split_feeds":details["split_feeds"],
            "serial_feeds":details["serial_feeds"],"blueprint_sha256":c["blueprint_sha256"]
        }));
    }
    Ok(json!({
        "seconds":report["seconds"],"warmup":report["warmup"],"measurements":measurements,
        "version":report["version"],"levels":report["levels"],
        "control_sha256":report["control_sha256"],"dependencies":report["dependencies"]
    }))
}

pub(super) fn run(w: Window<'_>) -> Result<Value> {
    let layouts = samples()?;
    let options = json!({
        "warmup":w.warmup,"seconds":w.seconds,"job":w.job,"fresh":w.fresh,
        "strict":true,"activity":false,"arm_activity":false,"surface_activity":false
    });
    let report = validation::measure(&layouts, &options)?;
    summarize(&layouts, &report)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    // The bounding box can move when the second inlet changes rows.
    // Compare machine and beacon centers relative to the single outlet.
    fn equipment(v: &Value) -> BTreeSet<(String, String, i32, i32)> {
        let out = rows(&v["ports"])
            .unwrap()
            .iter()
            .find(|p| p["role"] == "output")
            .unwrap();
        let x = num(&out["x"]).unwrap();
        let y = num(&out["y"]).unwrap();
        rows(&v["layout"]["entities"])
            .unwrap()
            .iter()
            .filter(|e| e[5] == BEACON || e[6] != "")
            .map(|e| {
                (
                    e[5].to_string(),
                    e[6].to_string(),
                    (num(&e[0]).unwrap() - x) as i32,
                    (num(&e[1]).unwrap() - y) as i32,
                )
            })
            .collect()
    }

    #[test]
    fn families_share_equipment_and_deliver_to_one_full_belt() {
        let layouts = samples().unwrap();
        assert_eq!(layouts.len(), 20);
        let mut arms = BTreeMap::new();
        let mut blueprints = BTreeSet::new();
        let mut ids = BTreeSet::new();
        for v in &layouts {
            let id = v["id"].as_str().unwrap();
            assert!(ids.insert(id));
            assert!(blueprints.insert(v["blueprint"].as_str().unwrap()));
            let s = validation::specimen(v, id).unwrap_or_else(|e| panic!("{id}: {e}"));
            let sinks = rows(&s["sinks"]).unwrap();
            assert_eq!(sinks.len(), 1);
            assert!(near(num(&sinks[0]["rate"]).unwrap(), 240.));
            let key = (sinks[0]["name"].to_string(), v["phase"]["pitch"].as_i64());
            let signature = (
                equipment(v),
                v["metrics"]["arms"].clone(),
                v["inputs_s"].clone(),
            );
            if let Some(same) = arms.insert(key, signature.clone()) {
                assert_eq!(same, signature, "{id}");
            }
        }
        assert_eq!(arms.len(), 4);
    }

    #[test]
    fn summary_keeps_shortfalls_with_their_variant() {
        let layouts = vec![json!({"id":"case","metrics":{"arms":1},"phase":{"buffered_rows":[1]}})];
        let mut report = json!({"cases":[{"id":"case","passed":false,"outputs":[{
            "target":240,"name":"gear","rate":238,"minimum":236,"misses":1,"lane_short":[1,0]
        }]}]});
        let v = summarize(&layouts, &report).unwrap();
        let row = &v["measurements"][0];
        assert_eq!(row["passed"], false);
        assert_eq!(row["minimum"], 236);
        assert_eq!(row["lane_short"], json!([1, 0]));
        assert_eq!(row["buffered_rows"], json!([1]));
        report["cases"][0]["id"] = json!("other");
        assert!(summarize(&layouts, &report).is_err());
    }
}
