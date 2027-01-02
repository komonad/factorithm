use super::rows::{Distribution, Frame};
use super::*;
use crate::fabric::Link;
use crate::heat::regulator::{self, Mode};

pub(super) fn attach(
    b: &mut Board,
    op: &Process,
    p: P,
    d: u8,
    overflow: Option<&str>,
    manual: Option<&str>,
) -> Answer<()> {
    b.machine(op, p, d)?;
    for socket in crate::geometry::fluid_sockets(&op.machine, &op.recipe, d)? {
        let mut q = p + P(socket.dx, socket.dy);
        let k = socket.fluid;
        b.openings.insert(q, k.clone());
        if !socket.primary || Some(k.as_str()) == manual {
            continue;
        }
        let d = socket.direction;
        if Some(k.as_str()) == overflow {
            let center = q.step(d, 3).step(d + 3, 1);
            let (inlet, outlet) =
                regulator::install(b, center, (d + 2) % 4, -1, &k, Mode::Overflow, 4500)?;
            if q.step(d, -1) != outlet {
                return Err("溢流泵未对准机器".into());
            }
            q = inlet;
        }
        b.pipe(q, &k)?;
        b.faces.push((q, d, k));
    }
    Ok(())
}

pub(super) enum Tap {
    First,
    Through,
    Last,
}

pub(super) fn half(
    b: &mut Board,
    c: &Cycle<'_>,
    f: &Frame,
    s: i32,
    taps: &mut Vec<Pin>,
    trial: usize,
    tap: Tap,
) -> Answer<()> {
    let p = |x, y| f.at(x, s, y);
    let out = forward(s);
    let inside = forward(-s);
    let (burn, separator, refine) = (
        start::WIDTH + if s < 0 { 15 } else { 10 },
        f.separator,
        f.supply - 10,
    );
    let energy = solid(c.fuel)?;
    let solid_feed = feed(c.refining)?;
    let center = f.offset;
    let line = center - 4;
    // Opposite donors place the separated solid and the smelted plates on
    // different lanes without a side loader.
    attach(b, c.fuel, p(burn, 4), E, Some(c.exhaust), None)?;
    for dx in [-2, 2] {
        hand(b, p(burn + dx, 1), out, energy, true, false)?;
    }
    attach(b, c.split, p(separator, line - 4), W, None, None)?;
    for dx in [-2, 0, 2] {
        hand(
            b,
            p(separator + dx, line - 1),
            inside,
            solid(c.split)?,
            stack_drop(c.split, solid(c.split)?, 3),
            false,
        )?;
    }
    if c.split.beacons {
        b.beacon(p(separator - 5, line - 2))?;
    }
    attach(b, c.makeup, p(refine, 4), E, None, Some(c.back))?;
    hand(b, p(refine + 2 * s, 1), inside, energy, false, false)?;
    hand(b, p(refine, 7), out, solid(c.refining)?, false, false)?;
    if c.makeup.beacons {
        b.beacon(p(refine + 6, (f.offset - 13).clamp(2, 3)))?;
    }
    let lithium = f.offset + 1;
    attach(b, c.refining, p(refine, lithium), W, None, None)?;
    hand(
        b,
        p(refine, lithium - 3),
        out,
        solid(c.refining)?,
        false,
        false,
    )?;
    let from = p(refine, lithium - 4);
    let to = p(refine, 8);
    if from.distance(to) < 2 {
        for j in 0..=from.distance(to) {
            b.belt(from.step(inside, j), inside)?;
        }
    } else {
        b.underground(from, to, inside, 1)?;
    }
    hand(b, p(refine - 3, lithium), W, solid_feed, false, false)?;
    b.belt(
        p(refine - 4, lithium),
        if matches!(tap, Tap::Last) { E } else { S },
    )?;
    if c.refining.beacons {
        for dx in [-5, 5] {
            b.beacon(p(refine + dx, lithium + 6))?;
        }
    }
    if matches!(tap, Tap::First) {
        b.port(P(0, f.mid - 13), solid_feed, false)?;
    }
    taps.push(Pin::new(p(refine - 4, lithium), E));
    let track = f.offset + 2;
    let bend = f.supply - 4;
    hand(
        b,
        p(refine, lithium + 3),
        inside,
        solid(c.refining)?,
        stack_drop(c.refining, solid(c.refining)?, 1),
        false,
    )?;
    for x in refine..bend {
        b.belt(p(x, lithium + 4), E)?;
    }
    for row in track + 1..=lithium + 4 {
        b.belt(p(bend, row), inside)?;
    }
    for x in bend..f.supply {
        b.belt(p(x, track), E)?;
    }
    for j in 0..f.furnaces {
        let x = f.supply + 4 * j;
        b.machine(c.smelt, p(x, center - 1), N)?;
        hand(b, p(x, center + 1), out, solid(c.refining)?, false, false)?;
        let plate = solid(c.smelt)?;
        hand(
            b,
            p(x, center - 3),
            out,
            plate,
            stack_drop(c.smelt, plate, 1),
            false,
        )?;
        if c.smelt.beacons {
            b.beacon(p(x, center + 4))?;
        }
        if j > 0 {
            b.underground(p(x - 3, track), p(x, track), E, 1)?;
        } else {
            b.belt(p(x, track), E)?;
        }
        if j == f.furnaces - 1 {
            b.belt(p(x + 1, track), E)?;
        }
    }
    let mut arms = vec![separator - 2, separator, separator + 2];
    arms.extend((0..f.furnaces).map(|j| f.supply + 4 * j));
    arms.push(f.first + 6);
    span(b, p(0, line), &arms, trial)?;
    Ok(())
}

pub(super) fn span(b: &mut Board, line: P, stops: &[i32], _trial: usize) -> Answer<()> {
    let mut x = stops[0];
    for (i, &target) in stops.iter().enumerate().skip(1) {
        while x < target {
            let room = target - x;
            // Only an intermediate mouth may be reused as a contact.
            if room <= 4 && x == stops[0] {
                b.underground(line + P(x, 0), line + P(target, 0), E, 1)?;
                x = target + 1;
            } else if room < 4 {
                b.belt(line + P(x, 0), E)?;
                x += 1;
            } else {
                let gap = room.min(10);
                b.underground(line + P(x, 0), line + P(x + gap - 1, 0), E, 1)?;
                x += gap;
            }
        }
        if i + 1 == stops.len() {
            break;
        }
    }
    Ok(())
}

/// A moving return header and its producer need not sit on the same row.
/// Reserve the actual output tile and the whole lead to the pump before
/// other fluids can use those tiles for perpendicular underground mouths.
fn join_output(b: &mut Board, inlet: P, recipe: &str, fluid: &str) -> Answer<()> {
    let mut sockets = Vec::new();
    for machine in b.entities.iter().filter(|e| e.recipe == recipe) {
        for s in crate::geometry::oriented_sockets(
            &machine.name,
            recipe,
            machine.d,
            machine.attrs["mirror"] == true,
        )? {
            if !s.inlet && s.fluid == fluid && s.direction == E {
                let p = machine.pos + P(s.dx, s.dy);
                if p.0 == inlet.0 {
                    sockets.push(p);
                }
            }
        }
    }
    let source = sockets
        .into_iter()
        .min_by_key(|p| p.distance(inlet))
        .ok_or("补液泵与产液口不在同一列")?;
    let direction = if source.1 < inlet.1 { N } else { S };
    for n in 0..=source.distance(inlet) {
        let q = inlet.step(direction, n);
        if b.openings.get(&q).is_some_and(|k| k != fluid) {
            return Err("补液泵连接线与其他流体相冲突".into());
        }
        b.pipe(q, fluid)?;
    }
    Ok(())
}

pub(super) fn top_up(b: &mut Board, anchor: P, s: i32, fluid: &str) -> Answer<(P, P)> {
    let center = anchor
        .step(W, dimensions("storage-tank", N).0)
        .step(forward(-s), 1);
    regulator::install(b, center, E, s, fluid, Mode::TopUp, 5000)
}

pub(super) fn header(b: &mut Board, c: &Cycle<'_>, f: &Frame, s: i32) -> Answer<()> {
    header_at(b, c, f, s, f.offset - f.inner_header, None)
}

/// Two spans can cross on different layers without exchanging fluid.
/// Each branch therefore splits the buried run at a surface junction.
fn connect_header(b: &mut Board, mut p: P, end: P, tap: Option<i32>, fluid: &str) -> Answer<()> {
    if p.1 != end.1 || end.0 < p.0 || tap.is_some_and(|x| x < p.0 || x > end.0) {
        return Err("回流支管位于总管范围外".into());
    }
    b.pipe(p, fluid)?;
    for x in tap.into_iter().chain([end.0]) {
        while p.0 < x {
            let distance = x - p.0;
            if distance > 4 {
                let n = (distance - 2).min(10);
                tube(b, p.step(E, 1), p.step(E, n + 1), E, fluid)?;
                p = p.step(E, n + 2);
            } else {
                p = p.step(E, 1);
            }
            b.pipe(p, fluid)?;
        }
    }
    Ok(())
}

pub(super) fn header_at(
    b: &mut Board,
    c: &Cycle<'_>,
    f: &Frame,
    s: i32,
    y: i32,
    tap: Option<i32>,
) -> Answer<()> {
    let at = |x| f.at(x, s, y);
    let target = at(f.first - 3);
    let Some(tee) = tap else {
        let (inlet, outlet) = top_up(b, at(f.supply), s, c.back)?;
        join_output(b, inlet, &c.makeup.recipe, c.back)?;
        return connect_header(b, outlet, target, None, c.back);
    };
    // The pump and the bank can enter a shared riser at different
    // heights. The pump's upstream line must still face the maker.
    let place = |b: &mut Board, offset: i32| -> Answer<()> {
        let anchor = f.at(f.supply, s, y + offset);
        let (inlet, outlet) = top_up(b, anchor, s, c.back)?;
        join_output(b, inlet, &c.makeup.recipe, c.back)?;
        let bend = P(tee, outlet.1);
        connect_header(b, outlet, bend, None, c.back)?;
        let stop = at(tee);
        for k in bend.1.min(stop.1)..=bend.1.max(stop.1) {
            b.pipe(P(tee, k), c.back)?;
        }
        connect_header(b, stop, target, None, c.back)
    };
    let limit = dimensions("storage-tank", N).1;
    let original = b.clone();
    let mut error = None;
    for offset in std::iter::once(0).chain((1..=limit).flat_map(|j| [j, -j])) {
        if offset != 0 {
            *b = original.clone();
        }
        match place(b, offset) {
            Ok(()) => return Ok(()),
            Err(reason) => {
                error.get_or_insert(reason);
            }
        }
    }
    Err(error.unwrap())
}

fn fuel(b: &mut Board, c: &Cycle<'_>, f: &Frame, trial: usize) -> Answer<()> {
    let k = c.combustible;
    let limit = f.last - 11;
    let mut stops = vec![8, 12, 13, 17]
        .into_iter()
        .map(|x| x + start::WIDTH)
        .collect::<Vec<_>>();
    let last_donor = *stops.last().unwrap();
    stops.extend([f.supply - 12, f.supply - 8]);
    for s in [-1, 1] {
        let origin = start::WIDTH + if s > 0 { 19 } else { 20 };
        let pitch = 28 + 4 * ((trial % 3) as i32);
        let mut x = origin;
        while x < limit - 3 {
            // A tighter donor bank may occupy the nominal burner bay.
            // Search the free interval of this fuel segment on the same face.
            let center = |at| f.at(at, s, 3);
            let available = |&at: &i32| {
                let p = center(at);
                square(p, 3).chain([p.step(forward(-s), 2)]).all(|q| {
                    b.get(q).is_none()
                        && !b.openings.contains_key(&q)
                        && !b.heat_clearance.contains(&q)
                })
            };
            let anchor = if f.inner_header < 9 {
                let lo = (x - pitch / 2).max(start::WIDTH + 8);
                let hi = (x + pitch / 2).min(limit - 3);
                let Some(at) = (lo..=hi)
                    .filter(available)
                    .min_by_key(|at| (at.abs_diff(x), *at))
                else {
                    // An obstructed bay can draw heat from the adjacent banks.
                    // Commissioning checks capacity and the cold-start path.
                    x += pitch;
                    continue;
                };
                at
            } else {
                x
            };
            crate::heat::self_fueled::install(b, center(anchor), forward(-s), 0, k, 0)?;
            stops.push(anchor);
            x += pitch;
        }
    }
    // The starter reads inventory on surface belts following the last
    // donor. Keep taps when a relocated burner leaves a long buried run.
    let exposed = !stops.iter().any(|&x| x > last_donor && x - last_donor <= 3);
    if exposed {
        stops.extend((1..=3).map(|dx| last_donor + dx));
    }
    stops.sort_unstable();
    stops.dedup();
    stops.push(limit);
    span(b, P(0, f.mid), &stops, trial)?;
    if exposed {
        crate::heat::ignition::reserve_reader(b, P(last_donor, f.mid))?;
    }
    let rate = c.fuel.runs_s * c.fuel.outputs[k];
    if rate > data().belt_rate(k) * 0.5 {
        crate::recovery::install(b, P(limit, f.mid), E, -1, k, rate / 2. * 1.25, c.job)?;
        crate::recovery::absorb(b, P(limit + 1, f.mid), E, 1, k, rate / 2. * 1.25, c.job)?;
    } else {
        crate::recovery::absorb(b, P(limit, f.mid), E, 1, k, rate, c.job)?;
    }
    Ok(())
}

pub(super) fn fluids(b: &mut Board, plan: &Plan, height: i32, shift: i32) -> Answer<()> {
    let fluids = plan
        .inputs_s
        .keys()
        .filter(|k| data().is_fluid(k))
        .collect::<Vec<_>>();
    for (i, k) in fluids.iter().enumerate() {
        let y = 2 + (i as i32 * 2 + 1) * (height - 4) / (fluids.len() as i32 * 2);
        if !b.ports.iter().any(|(_, name, out)| !out && name == *k) {
            let slot = (1..height - 1)
                .filter(|&r| b.get(P(0, r + shift)).is_none())
                .min_by_key(|r| (r.abs_diff(y), *r))
                .ok_or("供料侧没有空余流体接口")?;
            b.port(P(0, slot + shift), k, false)?;
        }
    }
    Ok(())
}

pub(super) fn raw_links(b: &Board, c: &Cycle<'_>, taps: Vec<Pin>) -> Answer<Vec<Link>> {
    let raw = feed(c.refining)?;
    let per_tap = c.refining.runs_s * c.refining.inputs[raw] / 2.;
    let mut links = Vec::new();
    let mut from = Pin::new(
        b.ports
            .iter()
            .find(|(_, k, out)| !out && k == raw)
            .ok_or("缺少贯通进料入口")?
            .0,
        E,
    );
    let count = taps.len();
    for (i, to) in taps.into_iter().enumerate() {
        links.push(Link {
            from,
            to,
            item: raw.into(),
            rate: per_tap * (count - i) as f64,
        });
        from = Pin::new(to.p, S);
    }
    Ok(links)
}

fn panel(
    b: &mut Board,
    c: &Cycle<'_>,
    f: &Frame,
    plan: &Plan,
    trial: usize,
    first: bool,
    last: bool,
) -> Answer<Vec<Pin>> {
    start::reserve(b, f.mid, c.job)?;
    let mut taps = vec![];
    for s in [-1, 1] {
        let tap = if first && s < 0 {
            Tap::First
        } else if last && s > 0 {
            Tap::Last
        } else {
            Tap::Through
        };
        half(b, c, f, s, &mut taps, trial, tap)?;
    }
    if first {
        fluids(b, plan, f.size().1, 0)?;
    }
    for s in [-1, 1] {
        for x in f.supply - 7..f.first - 2 {
            for t in (if x <= f.supply - 2 {
                6
            } else {
                f.offset - f.inner_header
            })..=f.offset - f.inner_header
            {
                b.reserved.insert(f.at(x, s, t));
            }
        }
    }
    for s in [-1, 1] {
        header(b, c, f, s)?;
    }
    rows::place(b, c, f, trial)?;
    // Recycler orientations depend on the occupied inner edge of each bank.
    fuel(b, c, f, trial)?;
    start::bridge(b, f.mid)?;
    let size = f.size();
    b.reserved
        .extend(rect(P(f.first - 4, 0), P(size.0, size.1)));
    Ok(taps)
}

/// The router connects all terminals carrying a particular key. Give
/// independent loops distinct keys until the physical pipes are installed.
#[derive(Default)]
struct Circuits(std::collections::BTreeMap<String, String>);

impl Circuits {
    fn isolate(&mut self, part: &mut Board, c: &Cycle<'_>, f: &Frame, index: usize) {
        if index == 0 || f.distribution == Distribution::Common {
            return;
        }
        let mut names = vec![c.exhaust.to_owned()];
        if f.distribution == Distribution::LocalFeed {
            names.extend(
                part.ports
                    .iter()
                    .filter(|(_, k, out)| !out && data().is_fluid(k))
                    .map(|(_, k, _)| k.clone()),
            );
        }
        for name in names {
            let Some(sites) = part.pipes.remove(&name) else {
                continue;
            };
            let key = format!("{name}#{index}");
            part.pipes.insert(key.clone(), sites);
            for f in part
                .openings
                .values_mut()
                .chain(part.faces.iter_mut().map(|v| &mut v.2))
            {
                if *f == name {
                    *f = key.clone();
                }
            }
            self.0.insert(key, name);
        }
    }
    fn restore(&self, b: &mut Board) {
        for (key, name) in &self.0 {
            for map in [&mut b.pipes, &mut b.terminals] {
                if let Some(cells) = map.remove(key) {
                    map.entry(name.clone()).or_default().extend(cells);
                }
            }
        }
        for v in b
            .openings
            .values_mut()
            .chain(b.faces.iter_mut().map(|v| &mut v.2))
            .chain(b.entities.iter_mut().flat_map(|e| e.cargo.iter_mut()))
        {
            if let Some(name) = self.0.get(v) {
                v.clone_from(name);
            }
        }
    }
}

/// Each copy receives the same fraction of the total demand. Commission
/// the combined electricity and heat networks in the final coordinate frame.
pub(super) fn separate(
    b: &mut Board,
    c: &Cycle<'_>,
    f: &Frame,
    job: &Job,
    plan: &Plan,
    trial: usize,
) -> Answer<(P, usize)> {
    let mut frame = f.clone();
    frame.panels = 1;
    frame.distribution = Distribution::Common;
    let mut unit = Board::default();
    let size = frame.extent()?;
    let full = P(size.0, size.1 * f.panels as i32);
    crate::fabric::check_grid(full)?;
    let rounds = place(&mut unit, c, &frame, job, plan, trial)?;
    for i in 0..f.panels {
        b.append(&unit, P(0, size.1 * i as i32))?;
    }
    Ok((full, rounds))
}

pub(super) fn place(
    b: &mut Board,
    c: &Cycle<'_>,
    f: &Frame,
    job: &Job,
    plan: &Plan,
    trial: usize,
) -> Answer<usize> {
    let size = f.extent()?;
    let mut circuits = Circuits::default();
    let n = f.panels;
    let mut taps = Vec::new();
    for i in 0..n {
        let mut part = Board::default();
        let ys = P(0, i as i32 * f.pitch);
        let row = panel(&mut part, c, f, plan, trial, i == 0, i + 1 == n)?;
        circuits.isolate(&mut part, c, f, i);
        b.append(&part, ys)?;
        taps.extend(row.into_iter().map(|p| p.shift(ys)));
    }
    let links = raw_links(b, c, taps)?;
    let manual = [c.back, c.flow].map(|k| (k, b.pipes.remove(k).unwrap()));
    let rounds = crate::heat::negotiate(b, size, &links, job, trial, false).map_err(|message| {
        circuits
            .0
            .iter()
            .rev()
            .fold(message, |text, (key, name)| text.replace(key, name))
    })?;
    for (k, v) in manual {
        b.pipes.insert(k.into(), v);
    }
    circuits.restore(b);
    b.reserved.clear();
    Ok(rounds)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branches_land_on_the_surface_between_buried_runs() -> Answer<()> {
        let start = P(1, 3);
        for distance in 1..=40 {
            let end = start.step(E, distance);
            for x in start.0..=end.0 {
                let mut b = Board::default();
                connect_header(&mut b, start, end, Some(x), "water")?;
                let tap = P(x, start.1);
                for p in [start, tap, end] {
                    assert_eq!(b.get(p).unwrap().name, "pipe");
                }
                assert!(b.tunnels.iter().all(|t| t.a.0 > x || t.b.0 < x));
                let mut cursor = start;
                while cursor != end {
                    let next = cursor.step(E, 1);
                    let pipe = b.get(next).unwrap();
                    if pipe.name == "pipe" {
                        cursor = next;
                    } else {
                        assert_eq!(pipe.d, W);
                        let tunnel = b.tunnels.iter().find(|t| t.a == next).unwrap();
                        assert_eq!(b.get(tunnel.b).unwrap().d, E);
                        cursor = tunnel.b;
                    }
                }
            }
        }
        Ok(())
    }

    #[test]
    fn moving_either_header_keeps_the_makeup_port_connected() -> Answer<()> {
        let recipe = "fluoroketone";
        let fluid = "fluoroketone-hot";
        for delta in -3..=3 {
            let mut b = Board::default();
            let id = b.add("cryogenic-plant", P(7, 8), E, json!({}))?;
            b.entities[id].recipe = recipe.into();
            let inlet = P(10, 8 + delta);
            join_output(&mut b, inlet, recipe, fluid)?;
            let ports = [P(10, 6), P(10, 8), P(10, 10)];
            assert!(ports
                .iter()
                .any(|&p| b.get(p).is_some_and(|e| e.name == "pipe")));
            assert_eq!(b.pipes[fluid].len(), 1 + usize::from(delta % 2 != 0));
            assert!(b.get(inlet).is_some_and(|e| e.name == "pipe"));
        }
        Ok(())
    }
}
