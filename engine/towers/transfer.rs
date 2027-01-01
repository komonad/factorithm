//! A machine can use its beacon speed only while its own contacts keep up.
//! Work on a shared pickup competes for the same swings across ingredients.

use crate::board::{tiles, Board, Entity, P, STACK};
use crate::catalog::{data, Rates};
use crate::inserters::{belt_service, hand_capacity, throughput};
use crate::plan::{Process, EPS};

struct Contact<'a> {
    arm: &'a Entity,
    end: Option<&'a Entity>,
    feed: bool,
}

impl Contact<'_> {
    fn rate(&self, item: &str, adjustable: bool) -> f64 {
        if !crate::inserters::accepts(self.arm, item) {
            return 0.;
        }
        let name = self.arm.name.as_str();
        let max = hand_capacity(name);
        let mut batch = data().stack(item).min(max);
        let belt = self.end.is_some_and(|e| e.name.ends_with("belt"));
        // Commissioning raises discharge batches after actual coverage is known.
        let extract = belt && !self.feed && name == STACK;
        if !extract || !adjustable || self.arm.attrs.get("control_behavior").is_some() {
            if let Some(n) = self.arm.attrs["override_stack_size"].as_u64() {
                batch = batch.min(n as usize);
            }
        }
        if belt {
            return belt_service(name, item, self.feed, batch);
        }
        let direct = throughput(name, "direct") * batch as f64 / max as f64;
        if self.feed {
            if let Some(crate::salvage::Role::Outlet { outputs_s, .. }) =
                self.end.and_then(|e| e.recovery.as_deref())
            {
                return direct.min(outputs_s.get(item).copied().unwrap_or_default());
            }
        }
        direct
    }
}

/// A subset of ingredients may have fewer eligible hands than the entire
/// recipe. Each eligible arm contributes at most its fastest rate in the set.
fn service(contacts: &[Contact<'_>], rates: &Rates, adjustable: bool) -> f64 {
    with_supply(contacts, rates, adjustable, &Rates::new())
}

// Automatic drops do not consume arm swings. Each co-product has a separate
// supply bound derived from the same upstream crafting rate.
fn with_supply(contacts: &[Contact<'_>], rates: &Rates, adjustable: bool, drops: &Rates) -> f64 {
    let items = rates
        .iter()
        .filter(|(k, &q)| q > EPS && !data().is_fluid(k))
        .collect::<Vec<_>>();
    if (contacts.is_empty() && drops.is_empty()) || items.is_empty() {
        return f64::INFINITY;
    }
    if let &[(name, &q)] = items.as_slice() {
        let available = contacts
            .iter()
            .map(|h| h.rate(name, adjustable))
            .sum::<f64>();
        return (available + drops.get(name).copied().unwrap_or_default()) / q;
    }
    let hands = contacts
        .iter()
        .map(|c| {
            items
                .iter()
                .map(|(k, _)| c.rate(k, adjustable))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    // Disjoint filter assignments have a closed-form bound. A shared
    // selector spends the sum of its item-specific service times.
    if drops.is_empty() {
        let mut utilization=vec![0.;hands.len()];
        let mut partition=true;
        for (i,(_,qty)) in items.iter().enumerate(){
            let mut owners=hands.iter().enumerate().filter(|(_,values)|values[i]>0.);
            let Some((hand,values))=owners.next() else {return 0.};
            if owners.next().is_some(){partition=false;break;}
            utilization[hand]+=**qty/values[i];
        }
        if partition {return 1./utilization.into_iter().fold(0.,f64::max);}
    }
    let mut bound = f64::INFINITY;
    for subset in 1..1usize << items.len() {
        let mut demand = 0.;
        let mut available = 0.;
        for (j, (name, &q)) in items.iter().enumerate() {
            if subset & (1 << j) != 0 {
                demand += q;
                available += drops.get(*name).copied().unwrap_or_default();
            }
        }
        for speeds in &hands {
            let mut best = 0f64;
            for (j, &speed) in speeds.iter().enumerate() {
                if subset & (1 << j) != 0 {
                    best = best.max(speed);
                }
            }
            available += best;
        }
        bound = bound.min(available / demand);
    }
    bound
}

pub(super) fn limit(b: &Board, pos: P, op: &Process, commissioned: bool) -> f64 {
    let Some(machine) = b.get(pos) else {
        return f64::INFINITY;
    };
    let mut input = Vec::new();
    let mut output = Vec::new();
    let mut drops = Rates::new();
    for p in tiles(pos, machine.size + P(4, 4)) {
        let Some(arm) = b.get(p) else { continue };
        if let Some(drop)=arm.ejection().filter(|_|data().drills.contains_key(&arm.name)){
            if p==drop.tile.step(arm.d ^ 2,1) && b.get(drop.tile).is_some_and(|e|e.pos==pos){
                let meta=&arm.attrs["tags"];
                if let (Some(k),Some(rate))=(meta["product"].as_str(),meta["output_per_second"].as_f64()){
                    if op.inputs.contains_key(k){*drops.entry(k.into()).or_default()+=rate;}
                }
            }
            continue;
        }
        if arm.name == "recycler" {
            // Count the outlet once, at the edge tile behind the chute.
            let drop = arm.recycler_drop();
            if p == drop.step(arm.d ^ 2, 1) && b.get(drop).is_some_and(|e| e.pos == pos) {
                if let Some(crate::salvage::Role::Outlet { outputs_s, .. }) =
                    arm.recovery.as_deref()
                {
                    for (k, q) in outputs_s {
                        if op.inputs.contains_key(k) {
                            *drops.entry(k.clone()).or_default() += q;
                        }
                    }
                }
            }
            continue;
        }
        if !arm.name.ends_with("inserter") {
            continue;
        }
        let Some(stroke) = arm.stroke() else { continue };
        let a = b.get(stroke.pickup.tile);
        let z = b.get(stroke.drop.tile);
        if a.is_some_and(|e| e.pos == pos) {
            output.push(Contact {
                arm,
                end: z,
                feed: false,
            });
        } else if z.is_some_and(|e| e.pos == pos) {
            input.push(Contact {
                arm,
                end: a,
                feed: true,
            });
        }
    }
    let inbound = with_supply(&input, &op.inputs, false, &drops);
    if machine.name == "recycler" {
        if output.is_empty() {
            return inbound;
        }
        let sink = b
            .get(machine.recycler_drop())
            .and_then(|e| data().recipes.get(&e.recipe));
        let manual = op
            .outputs
            .iter()
            .filter(|(k, _)| !sink.is_some_and(|r| r.inputs.iter().any(|(item, _)| item == *k)))
            .map(|(k, &v)| (k.clone(), v))
            .collect();
        return inbound.min(service(&output, &manual, false));
    }
    let adjustable = !commissioned && op.outputs.len() == 1;
    inbound.min(service(&output, &op.outputs, adjustable))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E, N};
    use crate::cell::Cell;
    use crate::inserters::extract_capacity;
    use crate::plan::{self, Job};
    use crate::towers;
    use serde_json::json;

    #[test]
    fn a_covered_machine_cannot_supply_its_neighbors_hands() {
        let job = Job::parse(
            r#"{"per_min":{"iron-gear-wheel":1800},"raw":["iron-plate"],"inserters":["inserter"]}"#,
        )
        .unwrap();
        let plan = plan::for_layout(&job).unwrap();
        let op = &plan.processes[0];
        let mut board = Board::default();
        for p in [P(5, 6), P(8, 6)] {
            board.machine(op, p, N).unwrap();
            for x in p.0 - 1..=p.0 + 1 {
                board.add("inserter", P(x, 8), N, json!({})).unwrap();
                board.belt(P(x, 9), E).unwrap();
                board.add("inserter", P(x, 4), N, json!({})).unwrap();
                board.belt(P(x, 3), E).unwrap();
            }
        }
        board.beacon(P(2, 6)).unwrap();
        let size = P(16, 12);
        let centers = [P(0, 0)];
        let cells = [Cell {
            board: board.clone(),
            inputs: vec![],
            outputs: vec![],
            services: vec![],
            origin: P(0, 0),
            size,
            step: 0,
            count: 2,
            required: op.runs_s,
        }];
        let capacity =
            |b: &Board| towers::capacity(b, &plan, &cells, &centers).unwrap().0[&op.recipe];
        let cap = 3. * throughput("inserter", "extract") / op.outputs["iron-gear-wheel"];
        assert!(op.capacity(0) + op.capacity(1) > op.runs_s);
        assert_eq!(capacity(&board), cap + op.capacity(0));
        assert!(capacity(&board) < op.runs_s);
        // The rerouter can reserve a different footprint for a movable arm.
        let mut space = board.clone();
        for x in 4..=6 {
            space.occ.remove(&P(x, 8));
        }
        let model = towers::Model::from_groups(
            &board,
            &space,
            size,
            &[],
            &plan,
            towers::groups(&cells, &centers),
        );
        assert_eq!(model.rate(0, 1), cap);

        for assign in [towers::assign, towers::assign_compact] {
            let mut b = board.clone();
            assign(&mut b, size, &[], &plan, &cells, &centers, 0).unwrap();
            assert_eq!(capacity(&b), 2. * cap);
        }
        let sites = towers::local(
            &board,
            size,
            &plan,
            &cells[0],
            centers[0],
            0.,
            0,
            &Default::default(),
            &Default::default(),
        )
        .unwrap();
        assert!(!sites.is_empty());
        for p in sites {
            board.beacon(p).unwrap();
        }
        assert_eq!(capacity(&board), 2. * cap);
    }

    #[test]
    fn shared_pickup_is_charged_once_and_respects_filters() {
        let mut picker = Entity::new("inserter", P(1, 1), N, json!({}));
        let rates = Rates::from([
            ("iron-plate".to_string(), 2.),
            ("copper-plate".to_string(), 1.),
        ]);
        let shared = Contact {
            arm: &picker,
            end: None,
            feed: true,
        };
        let speed = throughput("inserter", "direct");
        assert!((service(&[shared], &rates, false) - speed / 3.).abs() < EPS);
        picker.attrs = json!({"use_filters":true,"filters":[{"name":"iron-plate"}]});
        let reserved = Contact {
            arm: &picker,
            end: None,
            feed: true,
        };
        assert_eq!(service(&[reserved], &rates, false), 0.);
    }

    #[test]
    fn automatic_input_has_a_separate_product_budget() {
        let job = Job::parse(
            r#"{"surface":"fulgora","per_min":{"accumulator":60},"raw":["battery","iron-plate"]}"#,
        )
        .unwrap();
        let plan = plan::for_layout(&job).unwrap();
        let op = plan
            .processes
            .iter()
            .find(|p| p.recipe == "accumulator")
            .unwrap();
        let mut b = Board::default();
        let center = P(4, 0);
        b.machine(op, center, N).unwrap();
        let x = center.0 - b.get(center).unwrap().size.0 / 2 - 2;
        let source = b.add("recycler", P(x, 0), E, json!({})).unwrap();
        b.entities[source].recipe = "iron-gear-wheel-recycling".into();
        let face = center.step(N, b.get(center).unwrap().size.1 / 2 + 1);
        let arm = b.add(crate::board::BULK, face, N, json!({})).unwrap();
        b.entities[arm].cargo.push("battery".into());
        assert_eq!(limit(&b, center, op, false), 0.);
        b.entities[source].recovery = Some(std::sync::Arc::new(crate::salvage::Role::Outlet {
            capacity_s: 0.4,
            outputs_s: Rates::from([("iron-plate".into(), 0.2)]),
        }));
        assert_eq!(limit(&b, center, op, false), 0.1);
        b.entities[source].d = crate::board::W;
        assert_eq!(limit(&b, center, op, false), 0.);
    }

    #[test]
    fn commissioning_can_raise_a_belt_batch_only_without_circuit_control() {
        let mut arm = Entity::new(STACK, P(1, 1), N, json!({"override_stack_size":4}));
        let belt = Entity::new(crate::board::TURBO, P(1, 2), E, json!({}));
        let rate = |arm: &Entity, adjustable| {
            Contact {
                arm,
                end: Some(&belt),
                feed: false,
            }
            .rate("iron-plate", adjustable)
        };
        assert_eq!(rate(&arm, true), extract_capacity(16));
        assert_eq!(rate(&arm, false), extract_capacity(4));
        arm.attrs["control_behavior"] = json!({});
        assert_eq!(rate(&arm, true), extract_capacity(4));
    }
}
