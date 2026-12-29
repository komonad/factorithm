//! A long pickup can keep its anchor and discharge one tile deeper into the
//! same machine. Shorten only the final straight section of a private feed.
use super::{long_feed, LONG};
use crate::{
    board::{BeltTier, Board, Entity, BULK, LOAD, P},
    catalog::data,
    plan::{Job, Plan},
    towers,
};
use std::collections::{BTreeMap, BTreeSet};

fn accepts(arm: &Entity, item: &str) -> bool {
    let Some(settings) = arm.attrs.as_object() else {
        return false;
    };
    if settings.keys().all(|k| k == "quality") {
        return true;
    }
    // Keep a dedicated single-item whitelist verbatim.
    settings.keys().all(|k| {
        matches!(
            k.as_str(),
            "quality" | "use_filters" | "filter_mode" | "filters"
        )
    }) && arm.attrs["use_filters"] == true
        && arm.attrs["filter_mode"] == "whitelist"
        && arm.attrs["filters"].as_array().is_some_and(|filters| {
            matches!(filters.as_slice(), [f] if f["index"] == 1 && f["name"] == item
                && f["quality"] == "normal" && f["comparator"] == "=")
        })
}

fn side_input(b: &Board, p: P, d: u8) -> bool {
    [(d + 1) % 4, (d + 3) % 4].into_iter().any(|side| {
        b.get(p.step(side, -1)).is_some_and(|e| {
            e.d == side
                && (e.name.ends_with("-belt") || e.name.ends_with("splitter") || e.name == LOAD)
        })
    })
}

fn candidates(b: &Board, plan: &Plan, utilization: f64) -> Vec<(usize, P)> {
    let db = data();
    if db.heating.contains(&plan.surface) || !db.allowed(LONG, &plan.surface) {
        return vec![];
    }
    let mut contacts = BTreeMap::<P, usize>::new();
    for s in b.entities.iter().filter_map(Entity::stroke) {
        for p in [s.pickup.tile, s.drop.tile] {
            *contacts.entry(p).or_default() += 1;
        }
    }
    let wired: BTreeSet<_> = b
        .wires
        .iter()
        .flat_map(|[a, _, z, _]| [a - 1, z - 1])
        .collect();
    // A wired reader can observe a whole belt beyond the sensor itself.
    let observed: BTreeSet<_> = wired
        .iter()
        .map(|&id| &b.entities[id])
        .filter(|e| e.name.ends_with("-belt"))
        .flat_map(|e| e.cargo.iter())
        .collect();
    let mut protected: BTreeSet<_> = b.tunnels.iter().flat_map(|t| t.inside()).collect();
    protected.extend(b.ports.iter().map(|&(p, _, _)| p));
    for t in &b.tails {
        protected.insert(t.drop);
        protected.extend(t.channel());
    }
    let mut changes = Vec::new();
    for (id, arm) in b.entities.iter().enumerate() {
        if arm.name != BULK || wired.contains(&id) {
            continue;
        }
        let [item] = arm.cargo.as_slice() else {
            continue;
        };
        if !accepts(arm, item)
            || observed.contains(item)
            || db.spoil_ticks.contains_key(item)
            || plan.recycle_s.contains_key(item)
        {
            continue;
        }
        let tail = arm.pos.step(arm.d, 1);
        let source = arm.pos.step(arm.d, 2);
        if contacts.get(&tail) != Some(&1)
            || contacts.contains_key(&source)
            || protected.contains(&tail)
            || b.reserved.contains(&tail)
        {
            continue;
        }
        let d = (arm.d + 2) % 4;
        if ![tail, source].iter().all(|&p| {
            b.get(p).is_some_and(|e| {
                BeltTier::by_name(&e.name).is_some_and(|t| e.name == t.ground)
                    && e.d == d
                    && e.cargo == arm.cargo
                    && e.attrs.as_object().is_some_and(|a| a.is_empty())
                    && !wired.contains(&b.occ[&p])
                    && !side_input(b, p, d)
            })
        }) {
            continue;
        }
        let Some(&target) = b.occ.get(&arm.pos.step(d, 1)) else {
            continue;
        };
        let machine = &b.entities[target];
        if b.occ.get(&arm.pos.step(d, 2)) != Some(&target)
            || wired.contains(&target)
            || machine.attrs.get("control_behavior").is_some()
        {
            continue;
        }
        let Some(op) = plan
            .processes
            .iter()
            .find(|op| op.recipe == machine.recipe && op.machine == machine.name)
        else {
            continue;
        };
        let Some(qty) = op.inputs.get(item) else {
            continue;
        };
        // A busy machine can draw more than its share of a row. Charge this
        // hand for its entire draw, bounded by total demand for the process.
        let towers = towers::coverage_at(b, machine.pos, machine.size.0);
        let required = qty * op.capacity(towers).min(op.runs_s / utilization);
        if long_feed(required, db.stack(item)) {
            changes.push((id, tail));
        }
    }
    changes
}

pub(crate) fn shorten(b: &Board, plan: &Plan, job: &Job) -> Option<Board> {
    let changes = candidates(b, plan, job.utilization);
    if changes.is_empty() {
        return None;
    }
    let mut next = b.clone();
    let mut removed = BTreeSet::new();
    for (id, p) in changes {
        next.entities[id].name = LONG.into();
        removed.insert(p);
    }
    next.remove_unwired(&removed);
    Some(next)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        board::{E, N, S, W},
        plan,
        quality::{Grade, Modules, Quality},
    };
    use serde_json::{json, Value};

    fn config(rate: u32) -> Value {
        json!({
            "per_min":{"inserter": rate},
            "raw":["iron-plate", "iron-gear-wheel", "electronic-circuit"],
            "buildings":{"inserter":"assembling-machine-3"},
            "objective":"cost",
            "joint_search_steps":0,
            "attempts":1,
            "seed":1
        })
    }

    fn generate(config: &Value) -> Value {
        serde_json::from_str(&crate::generate(&config.to_string()).unwrap()).unwrap()
    }

    #[test]
    fn slower_items_and_grades_have_lower_service_limits() {
        assert!(long_feed(10., 50));
        assert!(!long_feed(11., 50));
        assert!(long_feed(2.5, 1));
        assert!(!long_feed(3., 1));
        assert!(!long_feed(0., 50));
        assert!(!long_feed(1., 0));
        Quality::uniform(Grade::Normal).build(Modules::default(), || {
            assert!(long_feed(4., 50));
            assert!(!long_feed(5., 50));
        });
    }

    #[test]
    fn the_routed_layout_uses_only_hands_with_sufficient_capacity() {
        let low = generate(&config(480));
        let high = generate(&config(720));
        assert_eq!(low["metrics"]["counts"][LONG], 3);
        assert_eq!(high["metrics"]["counts"][BULK], 3);
        assert!(high["metrics"]["counts"].get(LONG).is_none());
        assert!(low["metrics"]["cost_index"].as_f64() < high["metrics"]["cost_index"].as_f64());
        let mut small = config(480);
        small["objective"] = json!("area");
        let compact = generate(&small);
        assert_eq!(compact["metrics"]["counts"][BULK], 3);
        assert_eq!(compact["metrics"]["area"], high["metrics"]["area"]);
        assert!(compact["metrics"]["area"].as_u64() < low["metrics"]["area"].as_u64());
        let mut normal = config(480);
        normal["quality"] = json!({"inserters":"normal"});
        assert_eq!(generate(&normal)["metrics"]["counts"][BULK], 3);
    }

    #[test]
    fn unequal_ingredients_are_assessed_per_hand() {
        let mut job = config(120);
        job["per_min"] = json!({"assembling-machine-1":120});
        job["buildings"] = json!({"assembling-machine-1":"assembling-machine-3"});
        let layout = generate(&job);
        let inputs = &layout["inputs_s"];
        let hands = layout["layout"]["entities"].as_array().unwrap();
        for (item, rate, hand) in [
            ("electronic-circuit", 6., LONG),
            ("iron-gear-wheel", 10., LONG),
            ("iron-plate", 18., BULK),
        ] {
            assert_eq!(inputs[item], rate);
            assert!(hands.iter().any(|e| e[5] == hand && e[10][0] == item));
        }
    }

    #[test]
    fn floor_constraints_and_custom_prices_keep_the_original_feeds() {
        let mut constrained = config(480);
        constrained["constraints"] = json!({"min_occupancy":0.65});
        let mut priced = config(480);
        priced["build_prices"] = json!({LONG:1000});
        for job in [constrained, priced] {
            let layout = generate(&job);
            assert_eq!(layout["metrics"]["counts"][BULK], 3);
            assert!(layout["metrics"]["counts"].get(LONG).is_none());
        }
    }

    #[test]
    fn shorten_only_private_uncoupled_contacts() {
        let job = Job::parse(&config(480).to_string()).unwrap();
        let plan = plan::for_layout(&job).unwrap();
        let mut b = Board::default();
        let item = "iron-plate";
        let machine = b.machine(&plan.processes[0], P(5, 0), N).unwrap();
        let source = b.belt(P(1, 0), E).unwrap();
        let end = b.belt(P(2, 0), E).unwrap();
        let hand = b
            .add(
                BULK,
                P(3, 0),
                W,
                json!({
                    "use_filters": true, "filter_mode":"whitelist",
                    "filters":[{"index":1, "quality":"normal", "comparator":"=", "name":item}]
                }),
            )
            .unwrap();
        for x in 1..=3 {
            b.tag(P(x, 0), item);
        }
        assert_eq!(candidates(&b, &plan, 1.), vec![(hand, P(2, 0))]);
        let reject = |modify: &dyn Fn(&mut Board)| {
            let mut copy = b.clone();
            modify(&mut copy);
            assert!(candidates(&copy, &plan, 1.).is_empty());
        };
        reject(&|b| b.entities[hand].attrs["filters"][0]["name"] = json!("coal"));
        reject(&|b| b.entities[hand].attrs["override_stack_size"] = json!(1));
        reject(&|b| b.entities[machine].attrs["control_behavior"] = json!({"set_recipe":true}));
        reject(&|b| b.wire(end, machine, 1));
        reject(&|b| b.entities[source].cargo.push("coal".into()));
        for x in [1, 2] {
            reject(&|b| {
                b.belt(P(x, -1), S).unwrap();
            });
            reject(&|b| {
                b.add(BULK, P(x, -1), S, json!({})).unwrap();
            });
        }
        b.wire(source, hand, 1);
        b.remove_unwired(&BTreeSet::from([P(2, 0)]));
        assert_eq!(b.wires, vec![[2, 1, 3, 1]]);
        assert_eq!(b.get(P(3, 0)).unwrap().name, BULK);
        assert!(b.get(P(2, 0)).is_none());
    }
}
