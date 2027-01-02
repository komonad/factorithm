//! An extraction arm at the chute blocks automatic discharge. A second
//! arm can return co-products to the same belt that supplies the recycler.
use super::*;

pub(super) struct Contract<'a> {
    pub choice: Choice,
    op: &'a Process,
    hands: i32,
    capture: f64,
    peak: f64,
    supply: f64,
    output: &'a str,
    downstream: Sorter,
}

pub(super) fn contract<'a>(
    name: &str,
    role: &Role,
    row: &Outlet,
    net: &Network<'a>,
    branches: &[Branch],
    banks: usize,
) -> Option<Contract<'a>> {
    let (&(_, op), branch) = net
        .branches
        .iter()
        .zip(branches)
        .find(|(pair, _)| pair.0 == name)?;
    let Role::Tap {
        arrivals_s: peak,
        draw_s: draw,
        hands: prior,
        ..
    } = *role
    else {
        return None;
    };
    if banks == 0
        || !crate::inserters::allowed(BULK)
        || op.outputs.len() < 2
        || branch.sides != 1
        || branch.rate + EPS < draw
        || (op.runs_s - draw).abs() > EPS
    {
        return None;
    }
    let demand = &net.factory.inputs_s;
    let (item, &yield_per_craft) = op
        .outputs
        .iter()
        .filter(|(k, q)| {
            demand
                .get(*k)
                .is_some_and(|v| (*v - draw * **q).abs() <= EPS)
        })
        .max_by(|a, b| a.1.total_cmp(b.1))?;
    let returns = op.outputs.values().sum::<f64>() - yield_per_craft;
    let mut downstream = Sorter::default();
    for (k, &rate) in &op.outputs {
        if k == item {
            continue;
        }
        if let Some(&flow) = demand.get(k) {
            // Only the limiting product has a dedicated outlet. Slower
            // consumers draw from the returned stream after the recycler.
            downstream.add(Mode::Parallel, k, rate * draw, flow, false);
        }
    }
    for (_, kind, _) in &mut downstream.0 {
        *kind = match *kind {
            Tap::Pickup => Tap::Reclaim(1),
            Tap::Group(n) => Tap::Reclaim(n),
            _ => return None,
        }
    }
    let supply = net.root.runs_s * net.root.outputs[name] / banks as f64;
    let swing = hand_capacity(BULK) as f64 / throughput(BULK, "direct");
    let lane = crate::salvage::production::lane_rate();
    let transfer = throughput(BULK, "extract").min(lane);
    let (hands, capture) = parallel(supply, draw, swing, throughput(BULK, "feed-filtered"))?;
    let hands = hands.max(branch.contacts);
    let size = crate::board::dimensions(&op.machine, E);
    if hands >= size.0
        || draw * yield_per_craft.max(returns) > transfer + EPS
        || draw
            * op.outputs
                .iter()
                .filter(|(k, _)| *k != item)
                .map(|(_, n)| n.min(1.))
                .sum::<f64>()
            * swing
            > 1. + EPS
    {
        return None;
    }
    let available = &row.residue.available;
    let stream = available.values().sum::<f64>() - available.get(name).copied().unwrap_or_default();
    let spare = supply - draw;
    let load = (stream + spare) * 0.5 + returns * draw;
    if load > lane + EPS {
        return None;
    }
    Some(Contract {
        op,
        hands,
        capture,
        peak,
        supply,
        output: item,
        downstream,
        choice: Choice {
            item: name.to_owned(),
            path: Path::Extract,
            origins: 1,
            displaced: prior as usize,
            draw,
            spare,
            lane_load: load / lane,
            transfer,
        },
    })
}

/// Return arms can only fill vacant slots. Interpolate between the
/// continuous draw and the simultaneous source bursts up to saturation.
/// A saturated burst may wait. A sustained overload has no steady state.
pub(super) fn fit_burst(peak: &mut Rates, steady: &Rates, capacity: f64) -> Answer<()> {
    let base = steady.values().sum::<f64>();
    if base > capacity + EPS {
        return Err("连续回送料超过混料带容量".into());
    }
    let high = peak.values().sum::<f64>();
    if high > capacity + EPS {
        let scale = (capacity - base).max(0.) / (high - base);
        for (k, q) in peak {
            let flow = steady.get(k).copied().unwrap_or_default();
            *q = flow + (*q - flow) * scale;
        }
    }
    Ok(())
}

pub(super) fn prepare(
    row: &mut Outlet,
    name: &str,
    net: &Network<'_>,
    branches: &[Branch],
    banks: usize,
) -> Answer<f64> {
    let Some((_, _, role)) = row
        .sorter
        .as_ref()
        .and_then(|sorter| sorter.0.iter().find(|(k, _, _)| k == name))
    else {
        return Ok(0.);
    };
    let spec = contract(name, role, row, net, branches, banks)
        .ok_or("原料与回送产物超过回收机面宽或车道容量")?;
    let draw = spec.choice.draw;
    let mix = &mut row.residue;
    mix.available.insert(name.into(), spec.supply - draw);
    mix.peak.insert(name.into(), spec.peak);
    let mut surcharge = 0.;
    for (k, &rate) in &spec.op.outputs {
        if k == spec.output {
            continue;
        }
        let gross = rate * draw;
        let direct = net.factory.inputs_s.get(k).copied().unwrap_or_default();
        // All co-products enter the same lane before any later pickup.
        surcharge += (gross + direct) * 0.5;
        *mix.available.entry(k.clone()).or_default() += gross - direct;
        *mix.peak.entry(k.clone()).or_default() += gross;
    }

    let sorter = row.sorter.as_mut().unwrap();
    let (_, kind, role) = sorter.0.iter_mut().find(|(k, _, _)| k == name).unwrap();
    *kind = Tap::Split(Path::Extract);
    *role = std::sync::Arc::new(Role::Tap {
        item: name.to_owned(),
        kind: "extract",
        arrivals_s: spec.supply,
        draw_s: draw,
        capture_s: spec.capture,
        hands: spec.hands,
    });
    sorter.0.extend(spec.downstream.0);
    sorter.1.insert(
        name.into(),
        Station {
            op: spec.op.clone(),
            hands: spec.hands,
            output: spec.output.to_owned(),
        },
    );
    Ok(surcharge)
}

fn filter(item: &str, exclude: bool) -> serde_json::Value {
    json!({"use_filters":true,"filter_mode":if exclude {"blacklist"}else{"whitelist"},
        "filters":[{"index":1,"name":item,"quality":"normal","comparator":"="}]})
}

pub(super) fn place(
    sorter: &Sorter,
    b: &mut Board,
    p: P,
    d: u8,
    item: &str,
    role: &std::sync::Arc<Role>,
) -> Answer<(P, String, P)> {
    let Station { op, hands, output } = sorter.1.get(item).ok_or("分拣带没有对应的回收机")?;
    let P(w, h) = crate::board::dimensions(&op.machine, E);
    let near = p.step(d, 2);
    let center = near + P(w / 2, if d == N { h / 2 - h + 1 } else { h / 2 });
    let pose = Machine::outlets(center, E)
        .find(|m| m.drop_tile().1 == near.1)
        .ok_or("回收机出料口无法与取料臂对齐")?;
    let chute = pose.process(b, op)?;
    let port = chute.step(E, 1);
    for x in p.0..=port.0 {
        b.belt(P(x, p.1), E)?;
    }
    for i in 0..*hands {
        let arm = p.step(E, i).step(d, 1);
        let id = b.add(BULK, arm, d ^ 2, filter(item, false))?;
        if i == 0 {
            b.entities[id].recovery = Some(role.clone());
        }
        b.tag(arm, item);
    }
    let back = p.step(E, w - 1).step(d, 1);
    let sender = b.add(BULK, back, d, filter(output, true))?;
    // A return hand has no insertion priority over items already in motion.
    // Keep its drop tile moving while holding the preceding feed tile.
    let gate = b.occ[&p.step(E, w - 2)];
    b.entities[sender].attrs["control_behavior"] =
        json!({"circuit_read_hand_contents":true,"circuit_hand_read_mode":1});
    b.entities[gate].attrs["control_behavior"] = json!({
        "circuit_enabled":true,
        "circuit_condition":{"first_signal":{"type":"virtual","name":"signal-everything"},
            "comparator":"<","constant":1}
    });
    b.wire(sender, gate, 1);
    for k in op.outputs.keys().filter(|k| *k != output) {
        b.tag(back, k);
    }
    b.add(BULK, chute, E ^ 2, filter(output, false))?;
    b.tag(chute, output);
    b.belt(port, d)?;
    b.tag(port, output);
    Ok((P(port.0 + 1, p.1), output.to_owned(), port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::for_layout;

    #[test]
    fn a_rejoin_preserves_the_steady_draw_under_burst_saturation() -> Answer<()> {
        let mut peak = Rates::from([("one".into(), 15.), ("two".into(), 20.)]);
        let normal = Rates::from([("one".into(), 10.), ("two".into(), 15.)]);
        fit_burst(&mut peak, &normal, 30.)?;
        assert_eq!(peak["one"], 12.5);
        assert_eq!(peak["two"], 17.5);
        assert!(fit_burst(&mut peak, &normal, 24.).is_err());
        Ok(())
    }

    #[test]
    fn the_chute_and_return_hand_partition_all_products_on_both_faces() -> Answer<()> {
        let job = Job::parse(include_str!("../../../../examples/fulgora-recovery-1.json"))?;
        let plan = for_layout(&job)?;
        let net = Network::new(&plan)?;
        let (name, op) = net
            .branches
            .iter()
            .copied()
            .find(|(_, op)| {
                op.outputs.len() > 1
                    && op
                        .outputs
                        .keys()
                        .filter(|k| net.factory.inputs_s.contains_key(*k))
                        .count()
                        == 1
            })
            .unwrap();
        let required = op
            .outputs
            .keys()
            .find(|k| net.factory.inputs_s.contains_key(*k))
            .unwrap();
        let facts = net
            .branches
            .iter()
            .map(|(_, p)| Branch::size(p, p.runs_s))
            .collect::<Vec<_>>();
        let banks = (net.root.runs_s * net.root.outputs[name] / (op.runs_s * 1.5)).floor() as usize;
        let available = net.root.runs_s / banks as f64;
        let supply = net
            .root
            .outputs
            .iter()
            .map(|(k, q)| (k.clone(), q * available))
            .collect::<Rates>();
        let peak = supply
            .iter()
            .map(|(k, r)| (k.clone(), r * 1.25))
            .collect::<Rates>();
        let mut row = Outlet::new(peak, supply.clone(), true);
        row.divert(Mode::Parallel, name, op.runs_s, true);
        let mut rows = std::collections::BTreeMap::from([(vec![0], row)]);
        apply(
            &mut rows,
            &net,
            &facts,
            &Map::from([(name.into(), Path::Extract)]),
            banks,
        )?;
        let row = &rows[&vec![0]];
        assert!((row.residue.available[name] + op.runs_s - supply[name]).abs() < EPS);
        for k in op.outputs.keys().filter(|k| *k != required) {
            assert!((row.residue.available[k] - supply[k] - op.runs_s * op.outputs[k]).abs() < EPS);
        }
        for d in [N, S] {
            let mut b = Board::default();
            let mut exits = Map::new();
            let end = row
                .sorter
                .as_ref()
                .unwrap()
                .place(&mut b, P::default(), d, &mut exits)?;
            let machine = b.entities.iter().find(|m| m.recipe == op.recipe).unwrap();
            let chute = b.get(machine.recycler_drop()).unwrap();
            assert_eq!(chute.stroke().unwrap().drop.tile, exits[required]);
            assert_eq!(chute.attrs["filters"][0]["name"], *required);
            let returned = b
                .entities
                .iter()
                .find(|m| m.attrs["filter_mode"] == "blacklist")
                .unwrap();
            let arm = returned.stroke().unwrap();
            assert_eq!(b.get(arm.pickup.tile).unwrap().recipe, op.recipe);
            assert_eq!(arm.drop.tile.1, 0);
            assert_eq!(returned.attrs["filters"], chute.attrs["filters"]);
            let sensor = &returned.attrs["control_behavior"];
            assert_eq!(sensor["circuit_read_hand_contents"], true);
            assert_eq!(sensor["circuit_hand_read_mode"], 1);
            let drop = b.get(arm.drop.tile).unwrap();
            assert!(drop.attrs.get("control_behavior").is_none());
            let upstream = arm.drop.tile.step(drop.d, -1);
            let belt = b.get(upstream).unwrap();
            assert_eq!(belt.d, drop.d);
            let gate = &belt.attrs["control_behavior"];
            assert_eq!(gate["circuit_enabled"], true);
            assert_eq!(gate["circuit_condition"]["first_signal"]["name"], "signal-everything");
            assert_eq!(gate["circuit_condition"]["constant"], 1);
            assert_eq!(gate["circuit_condition"]["comparator"], "<");
            let signal = [b.occ[&returned.pos] + 1, 1, b.occ[&upstream] + 1, 1];
            assert!(b.wires.contains(&signal));
            for x in 0..end.0 {
                assert_eq!(b.get(P(x, 0)).unwrap().d, E);
            }
            assert_eq!(exits.len(), 1);
            assert!(b.get(end).is_none());
        }
        Ok(())
    }
}
