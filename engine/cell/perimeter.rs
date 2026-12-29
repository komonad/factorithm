//! Allocate contiguous inserter positions on all four faces of a machine.
//! Every solid stream has an independent approach. A single belt can feed
//! several adjacent pickups without a junction on the perimeter.

use super::*;

#[derive(Clone, Copy)]
struct Slot {
    face: u8,
    start: i32,
    length: i32,
}

impl Slot {
    fn arm(self, side: i32, offset: i32) -> P {
        let i = self.start + offset;
        match self.face {
            N => P(i, -1),
            E => P(side, i),
            S => P(i, side),
            _ => P(-1, i),
        }
    }
    fn mask(self, side: i32) -> u32 {
        ((1 << self.length) - 1) << (self.start + side * self.face as i32)
    }
}

struct Transfer {
    item: String,
    rate: f64,
    output: bool,
    hands: i32,
}

fn transfers(row: Row<'_>) -> Vec<Transfer> {
    let db = data();
    let mut tasks = row
        .op
        .inputs
        .iter()
        .filter(|(k, _)| !db.is_fluid(k))
        .map(|(k, q)| {
            let rate = q * row.runs;
            let speed = crate::inserters::pickup_limit(db.stack(k));
            Transfer {
                item: k.clone(),
                rate,
                output: false,
                hands: (rate * row.margin / speed).ceil().max(1.) as i32,
            }
        })
        .collect::<Vec<_>>();
    if let Some((k, q)) = row.op.solid_output() {
        let rate = q * row.runs;
        let speed = crate::inserters::drop_limit(k);
        tasks.push(Transfer {
            item: k.into(),
            rate,
            output: true,
            hands: (rate * row.margin / speed).ceil().max(1.) as i32,
        });
    }
    tasks.sort_by(|a, b| {
        b.hands
            .cmp(&a.hands)
            .then(b.output.cmp(&a.output))
            .then(b.rate.total_cmp(&a.rate))
            .then(a.item.cmp(&b.item))
    });
    tasks
}

fn order(side: i32, task: &Transfer, phase: usize, index: usize) -> Vec<Slot> {
    let mirror = !(phase / 2).is_multiple_of(2);
    let faces = if task.output {
        if task.hands == 1 && phase % 4 < 2 {
            [E, S, N, W]
        } else if mirror {
            [N, S, E, W]
        } else {
            [S, N, E, W]
        }
    } else if mirror {
        [W, S, N, E]
    } else {
        [W, N, S, E]
    };
    let mut slots = Vec::new();
    for (rank, face) in faces.into_iter().enumerate() {
        for start in 0..=side - task.hands {
            let offset = start * 2 + task.hands - side;
            let extra = if task.output {
                if face == W || face == E && task.hands > 1 {
                    continue;
                }
                if face == E {
                    offset.abs()
                } else {
                    -offset
                }
            } else {
                match face {
                    W => offset.abs(),
                    E => offset.abs() + 10,
                    _ => offset,
                }
            };
            let spread = if (phase / 4).is_multiple_of(2) {
                0
            } else {
                ((rank + index) % 3) as i32 * 8
            };
            let cost = rank as i32 * 5 + extra + spread;
            slots.push((
                cost,
                Slot {
                    face,
                    start,
                    length: task.hands,
                },
            ));
        }
    }
    slots.sort_by_key(|v| v.0);
    slots.into_iter().map(|v| v.1).collect()
}

fn assign(side: i32, options: &[Vec<Slot>], used: u32, cold: bool, result: &mut Vec<Slot>) -> bool {
    let Some((choices, remaining)) = options.split_first() else {
        return true;
    };
    for &slot in choices {
        let added = slot.mask(side);
        if used & added != 0 {
            continue;
        }
        let occupied = used | added;
        if cold {
            // Three consecutive arms, backed by belts, isolate the middle
            // pickup from every one-tile heat contact.
            let face = (occupied >> (slot.face as i32 * side)) & ((1 << side) - 1);
            if face & (face >> 1) & (face >> 2) != 0 {
                continue;
            }
        }
        result.push(slot);
        if assign(side, remaining, occupied, cold, result) {
            return true;
        }
        result.pop();
    }
    false
}

fn ports(
    b: &mut Board,
    side: i32,
    tasks: &[Transfer],
    slots: &[Slot],
    margin: f64,
) -> Answer<(Vec<Flow>, Option<Flow>)> {
    let mut inputs = Vec::new();
    let mut output = None;
    for (t, &s) in tasks.iter().zip(slots) {
        let inward = (s.face + 2) % 4;
        let tangent = if s.face % 2 == 0 { E } else { S };
        let mut end = P(0, 0);
        for i in 0..s.length {
            let arm = s.arm(side, i);
            let belt = arm.step(s.face, 1);
            let d = if t.output {
                E
            } else if i + 1 == s.length {
                inward
            } else {
                tangent
            };
            b.belt(belt, d)?;
            b.tag(belt, &t.item);
            if t.output {
                let attrs = product_slots(
                    &t.item,
                    t.rate * margin / s.length as f64,
                    data().stack(&t.item),
                );
                b.add(crate::inserters::output(&t.item), arm, inward, attrs)?;
            } else {
                b.add(crate::inserters::pickup(), arm, s.face, json!({}))?;
            }
            b.tag(arm, &t.item);
            end = belt;
        }
        let pin = if t.output {
            output = Some(Flow::new(&t.item, t.rate, end, E));
            end.step(E, 1)
        } else {
            let head = s.arm(side, 0).step(s.face, 1);
            inputs.push(Flow::new(&t.item, t.rate, head, inward));
            head.step(s.face, 1)
        };
        if b.occ.contains_key(&pin) || !b.reserved.insert(pin) {
            return Err("侧面接点冲突".into());
        }
    }
    if b.reserved.iter().any(|p| b.occ.contains_key(p)) {
        return Err("接点被相邻带占用".into());
    }
    Ok((inputs, output))
}

fn surround(b: &mut Board, side: i32, needed: usize, phase: usize) -> Answer<()> {
    if needed == 0 {
        return Ok(());
    }
    let mut choices = Vec::new();
    let contacts = b
        .faces
        .iter()
        .filter_map(|&(p, d, _)| {
            b.get(p)
                .is_some_and(|e| e.name == "pipe")
                .then_some(p.step(d, 1))
        })
        .collect::<Vec<_>>();
    for face in [S, N, E, W] {
        for i in -3..side + 3 {
            let p = Slot {
                face,
                start: i,
                length: 1,
            }
            .arm(side, 0)
            .step(face, 3);
            if square(p, 3).any(|q| b.reserved.contains(&q)) {
                continue;
            }
            let gap = (2 * i - side + 1).abs();
            let penalty = i32::from(face == W || face == E) * 5;
            // Leave an escape path around a live fluid opening, especially
            // where the perimeter also carries several converging belts.
            let pressure = if contacts.is_empty() {
                0
            } else {
                contacts
                    .iter()
                    .chain(&b.reserved)
                    .map(|&q| {
                        let P(x, y) = q - p;
                        match x.abs().max(y.abs()) {
                            0 | 1 => 50,
                            2 => 8,
                            _ => 0,
                        }
                    })
                    .sum::<i32>()
            };
            choices.push((gap + penalty + pressure, face as usize ^ (phase % 4), p));
        }
    }
    choices.sort();
    let mut n = 0;
    for (_, _, p) in choices {
        if square(p, 3).any(|q| b.occ.contains_key(&q)) {
            continue;
        }
        b.beacon(p)?;
        n += 1;
        if n == needed {
            return Ok(());
        }
    }
    Err("侧面进料缺少插件塔接触位置".into())
}

pub(super) fn preferred(op: &Process, solids: usize, phase: usize) -> bool {
    solids >= 3 && phase % 2 == 1 || orient(op, solids > 0).is_err()
}

fn through(group: &[crate::geometry::Socket]) -> bool {
    group.iter().filter(|s| s.bidirectional).nth(1).is_some()
}

fn choices(group: &[crate::geometry::Socket]) -> usize {
    group.len() + usize::from(through(group))
}

/// An intake and a return can occupy different axes of a four-sided cell.
/// Each fluid box contributes its own single taps and at most one shared path.
pub(super) fn combinations(op: &Process, phase: usize) -> Option<usize> {
    let db = data();
    if db.machines[&op.machine].bidirectional_ports.is_empty() {
        return None;
    }
    let solids = op.inputs.keys().filter(|k| !db.is_fluid(k)).count();
    if !preferred(op, solids, phase) {
        return None;
    }
    let ports = crate::geometry::fluid_sockets(&op.machine, &op.recipe, N).ok()?;
    let total = ports.chunk_by(|_, next| !next.primary)
        .try_fold(1usize, |n, group| n.checked_mul(choices(group)))?;
    (total > 1).then_some(total)
}

fn taps(ports: &[crate::geometry::Socket], mut code: usize) -> Vec<bool> {
    let mut selected = Vec::with_capacity(ports.len());
    for group in ports.chunk_by(|_, next| !next.primary) {
        let count = choices(group);
        let index = code % count;
        code /= count;
        selected.extend(group.iter().enumerate().map(|(i, s)| {
            i == index || index == group.len() && s.bidirectional
        }));
    }
    selected
}

pub(super) fn build(row: Row<'_>, access: usize) -> Answer<Cell> {
    let op = row.op;
    let m = &data().machines[&op.machine];
    let side = m.size;
    let center = P(side / 2, side / 2);
    let tasks = transfers(row);
    if side > 8
        || tasks
            .iter()
            .any(|t| t.hands > side || row.cold && t.hands > 2)
        || tasks.iter().map(|t| t.hands).sum::<i32>() > 4 * side
    {
        return Err("侧面进料容量不足".into());
    }
    let required = row.runs * row.margin;
    let towers = row_coverage(op)
        .find(|&n| op.capacity(n) >= required)
        .ok_or("单机容量不足")?;
    let options = tasks
        .iter()
        .enumerate()
        .map(|(i, t)| order(side, t, row.phase, i))
        .collect::<Vec<_>>();
    for i in 0..4 {
        let rotation = ((row.phase / 2 + i) % 4) as u8;
        let mut b = Board::default();
        b.machine(op, center, rotation)?;
        let mut used = 0u32;
        let sockets = crate::geometry::fluid_sockets(&op.machine, &op.recipe, rotation)?;
        for (socket, selected) in sockets.iter().zip(taps(&sockets, access)) {
            let p = center + P(socket.dx, socket.dy);
            b.openings.insert(p, socket.fluid.clone());
            b.faces.push((p, socket.direction, socket.fluid.clone()));
            if selected {
                b.pipe(p, &socket.fluid)?;
                let pos = if socket.direction % 2 == 0 { p.0 } else { p.1 };
                if !(0..side).contains(&pos) {
                    return Err("流体口位置偏离接触面".into());
                }
                used |= 1u32 << (socket.direction as i32 * side + pos);
            }
        }
        let mut assignment = Vec::new();
        if !assign(side, &options, used, row.cold, &mut assignment) {
            continue;
        }
        let Ok((inputs, output)) = ports(&mut b, side, &tasks, &assignment, row.margin) else {
            continue;
        };
        if surround(&mut b, side, towers, row.phase).is_err() {
            continue;
        }
        if row.cold && !crate::heat::prepare(&mut b, towers) {
            continue;
        }
        let (origin, end) = b.bounds();
        return Ok(Cell {
            board: b,
            inputs,
            outputs: output.into_iter().collect(),
            services: Vec::new(),
            origin,
            size: end - origin,
            step: row.index,
            count: 1,
            required,
        });
    }
    Err("侧面进料与流体或供热接口冲突".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geometry::fluid_sockets;

    #[test]
    fn taps_apply_independently_to_intake_and_return() -> Answer<()> {
        for direction in [N, E, S, W] {
            let ports = fluid_sockets("electromagnetic-plant", "quantum-processor", direction)?;
            let selections = (0..9).map(|n| taps(&ports, n)).collect::<BTreeSet<_>>();
            assert_eq!(selections.len(), 9);
            for mask in selections {
                assert!(mask[0] || mask[1]);
                assert!(mask[2] || mask[3]);
            }
            assert_eq!(taps(&ports, 0), [true, false, true, false]);
            assert!(taps(&ports, 8).iter().all(|&used| used));
            let iron = fluid_sockets("foundry", "tungsten-plate", direction)?;
            assert_eq!(choices(&iron), iron.len());
            for k in 0..iron.len() {
                assert_eq!(taps(&iron, k).into_iter().filter(|&used| used).count(), 1);
            }
        }
        Ok(())
    }
}
