//! Independent cold start from ammoniacal solution and crude oil.
//! Direct feed keeps the heating tower supplied when the delivery belt backs up.
use super::self_fueled;
use crate::{
    board::*,
    geometry::fluid_sockets,
    plan::{Answer, Job},
};
use serde_json::{json, Value};

const FUEL: &str = "solid-fuel";
const SOLUTION: &str = "ammoniacal-solution";
const OIL: &str = "crude-oil";

fn loadout(job: &Job, machine: &str, recipe: &str, automatic: usize) -> Answer<Value> {
    let speed = job.speed_override(recipe).unwrap_or(automatic);
    if speed > job.rules().machines[machine].slots {
        return Err(format!(
            "点火单元 {machine} 的插槽不足，{recipe} 指定了 {speed} 个速度插件"
        ));
    }
    Ok(if speed == 0 {
        json!({})
    } else {
        json!({"items":modules(0,speed,4)})
    })
}

fn plant(b: &mut Board, pos: P, recipe: &str, speed: usize, job: &Job) -> Answer<()> {
    let id = b.add(
        "chemical-plant",
        pos,
        W,
        loadout(job, "chemical-plant", recipe, speed)?,
    )?;
    b.entities[id].recipe = recipe.into();
    for port in fluid_sockets("chemical-plant", recipe, W)? {
        b.openings.insert(pos + P(port.dx, port.dy), port.fluid);
    }
    Ok(())
}

/// The pin is the last occupied belt tile. The enclosing layout supplies
/// electricity, a delivery route and clearance around the heat network.
/// Opposed recyclers close the ice loop even if downstream machines are frozen.
#[cfg(test)]
pub(crate) fn cell(seed: u32) -> Answer<(Board, Pin)> {
    build(seed, false, &Job::parse("{}")?)
}

/// Both inlet pipes have a tee one tile inside the interface. The return
/// coordinates are ready for placement with the interface at x = 0.
pub(crate) fn shared(seed: u32, job: &Job) -> Answer<(Board, Pin)> {
    let (inner, out) = build(seed, true, job)?;
    let mut b = Board::default();
    b.append(&inner, P(1, 0))?;
    for e in &b.entities {
        match e.name.as_str() {
            HEAT => b.heat_clearance.extend(e.pos.neighbors()),
            TOWER => b
                .heat_clearance
                .extend(crate::geometry::heating_sockets().map(|(x, y, _)| e.pos + P(x, y))),
            _ => {}
        }
    }
    Ok((b, out.shift(P(1, 0))))
}

fn build(seed: u32, tees: bool, job: &Job) -> Answer<(Board, Pin)> {
    let mut b = Board::default();
    self_fueled::install(&mut b, P(9, -2), W, 1, FUEL, seed)?;
    plant(&mut b, P(5, -3), "solid-fuel-from-ammonia", 3, job)?;
    plant(&mut b, P(2, -1), "ammoniacal-solution-separation", 2, job)?;
    let edge = -i32::from(tees);
    b.port(P(edge, -2), SOLUTION, false)?;
    b.port(P(edge, -4), OIL, false)?;
    if tees {
        b.pipe(P(0, -2), SOLUTION)?;
        b.pipe(P(0, -4), OIL)?;
        b.underground(P(1, -4), P(3, -4), E, 3)?;
        for p in [P(1, -4), P(3, -4)] {
            b.tag(p, OIL);
        }
        for p in [P(2, -4), P(2, -3), P(1, -3)] {
            b.add(HEAT, p, N, json!({}))?;
        }
    } else {
        for x in 1..=3 {
            b.pipe(P(x, -4), OIL)?;
        }
    }

    // One pair of facing ports transfers ammonia without a pipe segment.
    // Ice crosses the lower edge directly into a pair of opposing recyclers.
    b.add(BULK, P(3, 1), N, json!({}))?;
    b.tag(P(3, 1), "ice");
    b.add(
        "recycler",
        P(3, 3),
        E,
        loadout(job, "recycler", "ice-recycling", 1)?,
    )?;
    b.add(
        "recycler",
        P(7, 3),
        W,
        loadout(job, "recycler", "ice-recycling", 0)?,
    )?;
    b.add(STACK, P(5, -1), N, json!({}))?;
    b.tag(P(5, -1), FUEL);
    b.underground(P(5, 0), P(8, 0), E, 1)?;
    for x in 9..=11 {
        b.belt(P(x, 0), E)?;
    }
    for x in [5, 8, 9, 10, 11] {
        b.tag(P(x, 0), FUEL);
    }

    // The upper branch heats the crude feed. The lower one passes through
    // the underground belt to the ice inserter and both recyclers.
    let top = (2..=9).map(|x| P(x, -5));
    let bottom = [
        P(7, -2),
        P(7, -1),
        P(6, -1),
        P(6, 0),
        P(6, 1),
        P(5, 1),
        P(4, 1),
    ];
    for p in top.chain([P(9, -4)]).chain(bottom) {
        b.add(HEAT, p, N, json!({}))?;
    }
    self_fueled::finish(&mut b)?;
    Ok((b, Pin::new(P(11, 0), E)))
}

fn export_condition() -> serde_json::Value {
    json!({"circuit_enabled":true,"circuit_condition":{
        "first_signal":{"type":"item","name":FUEL},"constant":1,"comparator":"<"
    }})
}

fn pulse() -> serde_json::Value {
    json!({"circuit_read_hand_contents":true,"circuit_hand_read_mode":0})
}

fn hold() -> serde_json::Value {
    json!({"circuit_read_hand_contents":true,"circuit_contents_read_mode":1})
}

const WIRE_REACH: i32 = 9;

struct Delivery {
    gate: usize,
    arm: usize,
    last: P,
}

impl Delivery {
    fn locate(b: &Board, line: i32) -> Answer<Self> {
        let first_pick = b
            .entities
            .iter()
            .filter(|e| e.name == "burner-inserter")
            .map(|e| e.pos.step(e.d, 1))
            .filter(|p| p.1 == line)
            .min()
            .ok_or("点火单元缺少接力塔取料点")?;
        let mut donors = b
            .entities
            .iter()
            .enumerate()
            .filter(|(_, e)| e.name.ends_with("inserter"))
            .filter_map(|(id, e)| {
                let drop = e.pos.step(e.d, -1);
                if drop.1 != line || drop.0 <= first_pick.0 {
                    return None;
                }
                let maker = b.get(e.pos.step(e.d, 1))?;
                (maker.recipe == "solid-fuel-from-ammonia").then_some((drop, id))
            })
            .collect::<Vec<_>>();
        let before = donors
            .iter()
            .min()
            .ok_or("供热主线缺少主燃料投放点")?
            .0
            .step(W, 1);
        // Only the first donor bank senses the starter handover. A later
        // bank may replenish the same trunk after a recycling branch.
        donors.retain(|(p, _)| p.0 - before.0 <= WIRE_REACH + 1);
        let last = donors.iter().max().unwrap().0;
        let &gate = b
            .occ
            .get(&before)
            .filter(|&&id| {
                let e = &b.entities[id];
                before.0 > first_pick.0 && e.name.ends_with("transport-belt") && e.d == E
            })
            .ok_or("接力塔与主燃料投放点之间缺少地面带")?;
        let (_, arm) = donors
            .into_iter()
            .min_by_key(|&(_, i)| {
                let p = b.entities[i].pos;
                (before.distance(p).max(last.distance(p)), p)
            })
            .unwrap();
        if before.distance(b.entities[arm].pos) > WIRE_REACH {
            return Err("主燃料设备超出交接信号范围".into());
        }
        Ok(Self { gate, arm, last })
    }

    // Wait for thermal crossings to settle before choosing sensor positions.
    // The three-tile buffer absorbs small gaps between successive stacks.
    fn readers(&self, b: &Board) -> Answer<Vec<usize>> {
        let start = b.entities[self.arm].pos;
        let readers = (0..=WIRE_REACH)
            .map(|n| self.last.step(E, n))
            .take_while(|&p| p.distance(start) <= WIRE_REACH)
            .filter_map(|p| b.occ.get(&p).copied())
            .filter(|&i| b.entities[i].name.ends_with("transport-belt") && b.entities[i].d == E)
            .collect::<Vec<_>>();
        if readers.is_empty() {
            return Err("主燃料线上缺少可读余量的地面带".into());
        }
        Ok(readers)
    }
}

/// Preserve the reading at a fuel drop when the next unloader is too
/// far away to guarantee another surface segment within circuit reach.
pub(crate) fn reserve_reader(b: &mut Board, at: P) -> Answer<()> {
    let id = *b.occ.get(&at).ok_or("主燃料线上缺少读数点")?;
    let e = &mut b.entities[id];
    if !e.name.ends_with("transport-belt") || e.d != E {
        return Err("燃料读数需要同向的地面传送带".into());
    }
    e.attrs["control_behavior"] = hold();
    Ok(())
}

/// A burst from a downstream donor can replenish the monitored belt.
/// The starter restarts when this buffer empties, including during a
/// production stall with unused ingredients still inside the machine.
pub(crate) fn handover(b: &mut Board, line: i32) -> Answer<()> {
    let feed = Delivery::locate(b, line)?;
    // Pulse mode relays the network through a donor without treating a
    // partly filled, stationary inserter hand as a permanent supply.
    b.entities[feed.arm].attrs["control_behavior"] = pulse();
    b.entities[feed.gate].attrs["control_behavior"] = export_condition();
    b.wire(feed.gate, feed.arm, 2);
    Ok(())
}

pub(super) fn export_gates(b: &Board) -> Vec<Pin> {
    let condition = export_condition();
    b.entities
        .iter()
        .filter(|e| e.name.ends_with("transport-belt") && e.attrs["control_behavior"] == condition)
        .map(|e| Pin::new(e.pos, e.d))
        .collect()
}

pub(super) fn monitor(b: &mut Board) -> Answer<()> {
    for gate in export_gates(b) {
        let feed = Delivery::locate(b, gate.p.1)?;
        let mut prev = feed.arm;
        for reader in feed.readers(b)?.into_iter().take(3) {
            b.entities[reader].attrs["control_behavior"] = hold();
            b.wire(prev, reader, 2);
            prev = reader;
        }
    }
    Ok(())
}

/// Reconstruct the circuit from physical pickup, drop and belt positions.
/// Decoded blueprints retain their own entity numbers.
pub(super) fn inspect(b: &Board) -> Answer<Vec<Pin>> {
    let gates = export_gates(b);
    for gate in &gates {
        let feed = Delivery::locate(b, gate.p.1)?;
        if b.entities[feed.gate].pos != gate.p {
            return Err("燃料接力闸门位置与生产行不符".into());
        }
        let mut ids = vec![feed.gate, feed.arm];
        // Opening a redundant crossing can expose new ground belts between
        // existing sensors. Sensor identity comes from the hold controls.
        let controls = hold();
        ids.extend(
            feed.readers(b)?
                .into_iter()
                .filter(|&i| b.entities[i].attrs["control_behavior"] == controls),
        );
        if !(3..=5).contains(&ids.len()) {
            return Err("燃料接力回路缺少有效读数点".into());
        }
        let number = |i: usize| {
            b.entities[i].attrs["entity_number"]
                .as_u64()
                .map_or(i + 1, |n| n as usize)
        };
        for (index, &id) in ids.iter().enumerate() {
            let control = match index {
                0 => export_condition(),
                1 => pulse(),
                _ => hold(),
            };
            if b.entities[id].attrs["control_behavior"] != control {
                return Err("燃料接力回路读数模式不匹配".into());
            }
            let n = number(id);
            let connected = b.wires.iter().filter(|w| w[0] == n || w[2] == n).count();
            let expected = usize::from(index > 0) + usize::from(index + 1 < ids.len());
            if connected != expected
                || (index > 0 && {
                    let p = number(ids[index - 1]);
                    !b.wires
                        .iter()
                        .any(|&w| w == [n, 2, p, 2] || w == [p, 2, n, 2])
                })
            {
                return Err("燃料接力回路接线不匹配".into());
            }
        }
    }
    Ok(gates)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_heated_contacts_and_fluid_feeds_fit_the_cell() -> Answer<()> {
        let (mut b, exit) = cell(16)?;
        let (lo, hi) = b.bounds();
        assert_eq!((lo, hi), (P(0, -5), P(12, 4)));
        assert_eq!(exit.next(), P(12, 0));
        assert!(b.get(exit.p).is_some_and(|e| e.name == TURBO && e.d == E));
        assert_eq!(b.ports.len(), 2);
        assert!(b
            .ports
            .iter()
            .all(|(p, k, out)| p.0 == 0 && !out && [SOLUTION, OIL].contains(&k.as_str())));
        b.open_spans()?;
        assert_eq!(b.tunnels.len(), 1);
        let heat = self_fueled::finish(&mut b)?;
        assert_eq!(heat["seed"], 16);
        assert_eq!(heat["sources"], 1);
        assert_eq!(heat["pipes"], 16);
        assert_eq!(heat["setpoint_c"], 70);
        assert_eq!(
            b.get(P(3, -2)).unwrap().recipe,
            "ammoniacal-solution-separation"
        );
        assert_eq!(b.get(P(4, -2)).unwrap().recipe, "solid-fuel-from-ammonia");
        Ok(())
    }
    #[test]
    fn starter_machines_can_run_without_speed_modules() -> Answer<()> {
        let job = Job::parse(r#"{"machine_modules":false}"#)?;
        let (b, _) = shared(22, &job)?;
        let machines = b
            .entities
            .iter()
            .filter(|e| matches!(e.name.as_str(), "chemical-plant" | "recycler"))
            .collect::<Vec<_>>();
        assert_eq!(machines.len(), 4);
        assert!(machines.iter().all(|e| e.attrs.get("items").is_none()));
        let full = Job::parse(r#"{"speed_modules":{"solid-fuel-from-ammonia":4}}"#)?;
        assert!(shared(22, &full).is_err());
        Ok(())
    }

    #[test]
    fn export_uses_the_main_drop_and_surface_inventory() -> Answer<()> {
        let (mut b, last) = shared(22, &Job::parse("{}")?)?;
        let line = last.p.1;
        self_fueled::install(&mut b, last.p + P(1, 3), N, -1, FUEL, 0)?;
        let p = last.p + P(8, 0);
        let maker = b.add("cryogenic-plant", p + P(2, 4), E, json!({}))?;
        b.entities[maker].recipe = "solid-fuel-from-ammonia".into();
        let arm = b.add(STACK, p + P(0, 1), S, json!({}))?;
        for x in last.p.0 + 1..=p.0 + 2 {
            b.belt(P(x, line), E)?;
        }
        handover(&mut b, line)?;
        let gate = b.occ[&p.step(W, 1)];
        assert_eq!(b.wires.last(), Some(&[gate + 1, 2, arm + 1, 2]));
        assert_eq!(b.entities[arm].attrs["control_behavior"], pulse());
        assert!(b.get(last.p).unwrap().attrs["control_behavior"].is_null());
        monitor(&mut b)?;
        assert_eq!(inspect(&b)?[0].p, p.step(W, 1));
        for n in 0..3 {
            assert_eq!(
                b.get(p.step(E, n)).unwrap().attrs["control_behavior"],
                hold()
            );
        }
        let mut both = Board::default();
        both.append(&b, P(0, 0))?;
        both.append(&b, P(0, 20))?;
        assert_eq!(inspect(&both)?.len(), 2);
        both.wires.pop();
        assert!(inspect(&both).is_err());
        b.wires.pop();
        assert!(inspect(&b).is_err());
        Ok(())
    }

    #[test]
    fn no_fuel_no_start() {
        assert!(cell(0).is_err());
    }
}
