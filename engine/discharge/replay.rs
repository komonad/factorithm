use super::priority::{self, Priority};
use super::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(Deserialize, Serialize)]
#[serde(untagged)]
enum Change {
    Priority(Priority),
    Pickup(stall::Pickup),
    Feed {
        product: String,
        drop: [i32; 2],
        lane: Option<usize>,
        outlet: [i32; 2],
        #[serde(default)]
        replicas: Vec<usize>,
    },
}

impl Change {
    fn apply(&self, b: &mut Board) -> Answer<()> {
        match self {
            Self::Priority(p) => p.apply(b),
            Self::Pickup(p) => p.apply(b),
            Self::Feed {
                product,
                drop,
                outlet: target,
                lane,
                ..
            } => {
                let [x, y] = *drop;
                let t = b
                    .tails
                    .iter()
                    .copied()
                    .find(|t| t.drop == P(x, y))
                    .ok_or("缺少落料点")?;
                let exit = P(target[0], target[1]);
                if outlet(b, t) != Some((exit, *lane))
                    || !b
                        .ports
                        .iter()
                        .any(|(p, k, out)| *out && *p == exit && k == product)
                {
                    return Err("落料点与出口不吻合".into());
                }
                insert(b, t, product)
            }
        }
    }
}

fn outlet(b: &Board, t: Tail) -> Option<(P, Option<usize>)> {
    let mut p = t.point(2, 1);
    let mut lane = None;
    for _ in 0..b.entities.len() {
        let e = b.get(p)?;
        if e.name == LOAD && e.attrs["type"] == "input" {
            return Some((p, lane));
        }
        if !e.name.ends_with("belt") {
            return None;
        }
        if e.attrs["type"] == "input" {
            p = b.tunnels.iter().find(|u| u.a == p)?.b;
            continue;
        }
        let q = p.step(e.d, 1);
        let receiver = b.get(q)?;
        if receiver.name.ends_with("transport-belt") && e.d % 2 != receiver.d % 2 {
            let feeds = |dir| {
                b.get(q.step(dir, -1)).is_some_and(|v| {
                    v.d == dir && v.name.ends_with("belt") && v.attrs["type"] != "input"
                })
            };
            if feeds(receiver.d) || feeds((e.d + 2) % 4) {
                lane = Some(usize::from((e.d + 4 - receiver.d) % 4 != 1));
            }
        }
        p = q;
    }
    None
}

fn supplied(case: &Value, tail: Tail) -> bool {
    let hand = tail.point(0, 1);
    let Some(records) = case["hands"].as_array() else {
        return true;
    };
    let at = records.iter().find(|row| {
        row["position"]["x"] == hand.0 as f64 + 0.5 && row["position"]["y"] == hand.1 as f64 + 0.5
    });
    // A completely idle arm cannot have lost capacity at the drop tile.
    at.is_none_or(|row| row["moved"].as_u64() != Some(0))
}

fn missed(out: &Value, lane: Option<usize>) -> bool {
    out["passed"] == false
        && lane.is_none_or(|i| {
            let active = out["lanes"]
                .get(i)
                .and_then(Value::as_u64)
                .is_some_and(|n| n > 0);
            let single = active
                && out["lanes"].get(1 - i).and_then(Value::as_u64) == Some(0)
                && out["target"]
                    .as_f64()
                    .zip(out["name"].as_str())
                    .is_some_and(|(q, item)| q <= data().belt_rate(item) / 2. + EPS);
            if single {
                return true;
            }
            out["lane_short"]
                .get(i)
                .and_then(Value::as_u64)
                .is_some_and(|n| n > 0)
        })
}

fn insert(b: &mut Board, t: Tail, k: &str) -> Answer<()> {
    for x in [-2, -1, 1] {
        if b.get(t.point(x, 1)).is_some() {
            return Err("落料支带预留位置被占用".into());
        }
    }
    let turn = *b.occ.get(&t.point(-2, 0)).ok_or("落料转角缺失")?;
    b.entities[turn].d = t.toward;
    let moved = b.occ.remove(&t.point(-1, 0)).ok_or("落料主带缺失")?;
    b.entities[moved].pos = t.point(-2, 1);
    b.occ.insert(t.point(-2, 1), moved);
    b.underground(t.point(-1, 1), t.point(1, 1), t.forward, 1)?;
    for x in [-1, 1] {
        b.tag(t.point(x, 1), k);
    }
    Ok(())
}

fn replica_misses(feedback: &Value, index: usize, item: &str) -> Vec<usize> {
    let proof = &feedback["replicas"];
    let Some(defects) = proof["validation"]["defects"].as_array() else {
        return vec![];
    };
    // Outlets are sorted by their world-space y coordinate in every plot.
    // Several outlets can carry the same item with different targets.
    let mut result = BTreeSet::new();
    for defect in defects.iter().filter(|d| d["item"] == item) {
        let Some(plot) = defect["plot"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .filter(|&i| i > 0)
        else {
            continue;
        };
        let row = &proof["plots"][plot - 1]["outputs"][index];
        if row["item"] != item {
            continue;
        }
        let Some(target) = row["target"].as_f64() else {
            continue;
        };
        let Some(series) = row["samples"].as_array() else {
            continue;
        };
        let samples = series.iter().filter_map(Value::as_f64);
        let failed = if (target - data().belt_rate(item)).abs() < EPS {
            samples.clone().any(|q| q != target)
        } else if feedback["strict"] == true {
            samples.clone().any(|q| q < target)
        } else {
            samples.sum::<f64>() + 1e-8 < target * series.len() as f64
        };
        if failed {
            result.insert(plot);
        }
    }
    result.into_iter().collect()
}

pub(crate) fn repair(b: &mut Board, previous: &Value, feedback: &Value) -> Answer<Option<Value>> {
    let case = &feedback["cases"][0];
    let Some(outputs) = case["outputs"].as_array() else {
        return Ok(None);
    };
    let mut changes: Vec<Change> = match previous.get("changes") {
        Some(v) => serde_json::from_value(v.clone()).map_err(|e| e.to_string())?,
        None => Vec::new(),
    };
    for change in &changes {
        change.apply(b)?;
    }
    let old = changes.len();
    let mut failures = BTreeSet::new();
    let mut feeds = Vec::new();
    for t in b.tails.clone() {
        if changes
            .iter()
            .any(|v| matches!(v,Change::Feed{drop,..} if *drop==[t.drop.0,t.drop.1]))
        {
            continue;
        }
        let Some((exit, lane)) = outlet(b, t) else {
            continue;
        };
        let Some((_, item, _)) = b.ports.iter().find(|(p, _, out)| *out && *p == exit) else {
            continue;
        };
        let Some((i, out)) = outputs.iter().enumerate().find(|(_, o)| {
            o["name"] == *item
                && o["position"]["x"] == exit.0 as f64 + 0.5
                && o["position"]["y"] == exit.1 as f64 + 0.5
        }) else {
            continue;
        };
        let replica = replica_misses(feedback, i, item);
        if !missed(out, lane) && replica.is_empty() {
            continue;
        }
        failures.insert(item.clone());
        if !supplied(case, t) {
            continue;
        }
        feeds.push(Change::Feed {
            product: item.clone(),
            drop: [t.drop.0, t.drop.1],
            lane,
            outlet: [exit.0, exit.1],
            replicas: replica,
        });
    }
    for out in outputs.iter().filter(|o| o["passed"] == false) {
        if let Some(name) = out["name"].as_str() {
            failures.insert(name.into());
        }
    }
    if let Some(change) = stall::choose(b, case, feedback["seconds"].as_u64().unwrap_or(0))
        .filter(|_| !failures.is_empty())
    {
        changes.push(Change::Pickup(change));
    } else if let Some(change) = priority::choose(b, case, &failures) {
        changes.push(Change::Priority(change));
    } else {
        changes.extend(feeds);
    }
    if changes.len() == old {
        return Ok(None);
    }
    for change in &changes[old..] {
        change.apply(b)?;
    }
    let kind = if changes.iter().all(|v| matches!(v, Change::Feed { .. })) {
        "side-feed"
    } else if changes.iter().all(|v| matches!(v, Change::Priority(_))) {
        "priority"
    } else if changes.iter().all(|v| matches!(v, Change::Pickup(_))) {
        "terminal-pickup"
    } else {
        "combined"
    };
    Ok(Some(json!({"kind":kind,"changes":changes})))
}

#[test]
fn only_the_deficient_lane_is_eligible() {
    let out = json!({"passed":false,"lane_short":[0,2]});
    assert!(missed(&out, None));
    assert!(missed(&out, Some(1)));
    assert!(!missed(&out, Some(0)));
    assert!(!missed(&json!({"passed":true,"lane_short":[3,1]}), Some(1)));
}
