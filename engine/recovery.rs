//! Belt-fed recycling cells. A closed pair ejects directly into the opposite
//! recycler. A single pass returns the product to an explicit output belt.

use crate::board::{dimensions, Board, Pin, BULK, P};
#[cfg(test)]
use crate::board::{modules, Flow};
use crate::board::{E, N, S, W};
use crate::catalog::data;
use crate::plan::{Answer, Job, EPS};
use serde_json::{json, Value};

const RECYCLER: &str = "recycler";
const SPLITTER: &str = "turbo-splitter";

pub(crate) mod pairs;
mod return_path;
pub(crate) use return_path::attach;

#[cfg(test)]
pub(crate) fn ejection(center: P, direction: u8, mirrored: bool) -> P {
    pairs::Machine {
        pos: center,
        direction,
        mirrored,
    }
    .drop_tile()
}

/// Either transfer arm may occupy the chute. A free tile here can spill
/// the first product even with a working side arm.
pub(crate) fn pickup_receiver<'a>(
    b: &'a Board,
    source: &crate::board::Entity,
) -> Option<(&'a crate::board::Entity, &'a crate::board::Entity)> {
    let drop = source.recycler_drop();
    if b.get(drop)?.name != BULK {
        return None;
    }
    let mut found = None;
    for p in source.tiles() {
        for d in [N, E, S, W] {
            let Some(arm) = b.get(p.step(d, 1)) else {
                continue;
            };
            if arm.name != BULK || arm.d != d ^ 2 {
                continue;
            }
            let dest = b.get(p.step(d, 2))?;
            if dest.name != RECYCLER || dest.pos == source.pos || found.is_some() {
                return None;
            }
            found = Some((arm, dest));
        }
    }
    found
}

struct Conversion {
    product: &'static str,
    yield_each: f64,
    seconds: f64,
    speed: Option<usize>,
}

impl Conversion {
    fn read(item: &str, job: &Job) -> Answer<Self> {
        let db = data();
        let name = format!("{item}-recycling");
        let recipe = db
            .recipes
            .get(&name)
            .ok_or_else(|| format!("没有可用的回收配方 · {item}"))?;
        let ([(feed, amount)], [(product, quantity)]) = (&recipe.inputs[..], &recipe.outputs[..])
        else {
            return Err("回收单元要求单一原料和单一固体返回物".into());
        };
        if feed != item
            || *amount != 1.
            || db.is_fluid(item)
            || db.is_fluid(product)
            || recipe.shared_probability.is_some()
            || db.spoil_ticks.contains_key(item)
        {
            return Err("回收配方的进出料形式不适用".into());
        }
        let chance = recipe
            .independent_probability
            .as_ref()
            .and_then(|p| p.get(product))
            .copied()
            .unwrap_or(1.);
        let extra = recipe
            .extra_count_fraction
            .as_ref()
            .and_then(|p| p.get(product))
            .and_then(Value::as_f64)
            .unwrap_or(0.);
        let yield_each = (quantity + extra) * chance;
        if !(yield_each > 0. && recipe.time > 0.) {
            return Err("缺少有效的回收产出或耗时".into());
        }
        Ok(Self {
            product,
            yield_each,
            seconds: recipe.time,
            speed: job.speed_override(&name),
        })
    }

    fn slots(&self, crafts_s: f64) -> Answer<usize> {
        let db = data();
        let machine = &db.machines[RECYCLER];
        let quality = crate::quality::active();
        let base = quality.machines.multiplier(db) * machine.speed / self.seconds;
        let bonus = crate::quality::active_modules().speed_bonus(db);
        (0..=machine.slots)
            .filter(|&n| self.speed.is_none_or(|s| n == s))
            .find(|&n| base * (1. + n as f64 * bonus) + EPS >= crafts_s)
            .ok_or_else(|| format!("回收机需求超出机内插件容量 · {crafts_s:.2} 次/秒"))
    }

    fn loop_slots(&self, rate: f64) -> Answer<(usize, usize)> {
        let p = self.yield_each;
        if p >= 1. {
            return Err("回收环路无法净消纳物品".into());
        }
        // Only the first recycler receives fresh feed. Its load also includes
        // material that survives both loss events and enters the loop again.
        let first = rate / (1. - p * p);
        let second = first * p;
        let size =
            |mean: f64, variance: f64| self.slots((mean * 1.15).max(mean + 2. * variance.sqrt()));
        Ok((
            size(first, first * p * p)?,
            size(second, first * p * (1. - p))?,
        ))
    }
}

/// Conservative net input after the expected returns of both recyclers.
pub(crate) fn pair_capacity(item: &str, job: &Job) -> Answer<f64> {
    let c = Conversion::read(item, job)?;
    let mut lo = 0.;
    let mut hi = 4. * crate::inserters::throughput(BULK, "direct");
    for _ in 0..28 {
        let q = (lo + hi) / 2.;
        if c.loop_slots(q).is_ok() {
            lo = q;
        } else {
            hi = q;
        }
    }
    if lo <= EPS {
        return Err(format!("回收机没有可用的余料消纳能力 · {item}"));
    }
    Ok(lo)
}

#[derive(Clone, Copy)]
struct Frame {
    start: P,
    d: u8,
    across: u8,
}

impl Frame {
    fn new(start: P, d: u8, side: i32) -> Answer<Self> {
        if d > 3 || !matches!(side, -1 | 1) {
            return Err("回收单元方向或侧向无效".into());
        }
        Ok(Self {
            start,
            d,
            across: (d as i32 + side).rem_euclid(4) as u8,
        })
    }
    fn at(self, x: i32, y: i32) -> P {
        self.start.step(self.d, x).step(self.across, y)
    }
    fn right(self) -> bool {
        self.across == (self.d + 1) % 4
    }
    #[cfg(test)]
    fn machine(self, b: &mut Board, offset: i32, slots: usize) -> Answer<()> {
        let a = self.at(offset, 2);
        let z = self.at(offset + 3, 3);
        let d = if offset == 0 {
            self.d
        } else {
            (self.d + 2) % 4
        };
        let P(w, h) = dimensions(RECYCLER, d);
        let center = P(a.0.min(z.0) + w / 2, a.1.min(z.1) + h / 2);
        // The furnace selects its hidden recipe from the inserted item.
        let attrs = if slots == 0 {
            json!({})
        } else {
            json!({"items":modules(0,slots,4)})
        };
        b.add(RECYCLER, center, d, attrs)?;
        Ok(())
    }
    fn inlet(self, b: &mut Board, item: &str, rate: f64) -> Answer<i32> {
        if !(rate > 0. && rate.is_finite()) {
            return Err("回收流量必须是有限正数".into());
        }
        let hand_rate = data().stack(item).min(12) as f64 * 6.;
        let hands = (rate / hand_rate).ceil() as i32;
        if hands > 2 || rate > data().belt_rate(item) / 2. + EPS {
            return Err("回收支路需要拆分为多条带".into());
        }
        for x in 0..hands {
            let belt = self.at(x, 0);
            let arm = self.at(x, 1);
            b.belt(belt, self.d)?;
            b.add(BULK, arm, (self.across + 2) % 4, json!({}))?;
            b.tag(belt, item);
            b.tag(arm, item);
        }
        Ok(hands)
    }
}

/// Align every reachable section of the first recycler with the feed.
/// Even-sized centers rotate about tile corners, while hands rotate about
/// tile centers. Translating opposite footprint corners handles both.
fn loop_options(
    b: &Board,
    feeds: impl IntoIterator<Item = (Frame, Board)>,
    hands: i32,
    slots: (usize, usize),
) -> Answer<Vec<Board>> {
    let (lo, hi) = b.bounds();
    let mut fits = Vec::new();
    for (frame, feed) in feeds {
        let sign = if frame.right() { 1 } else { -1 };
        let rotation = frame.across ^ 2;
        for pair in pairs::catalog()
            .iter()
            .filter(|p| p.transfer == [pairs::Link::Eject; 2])
        {
            for offset in 0..=pair.face - hands {
                let first = pair.left + offset + if sign < 0 { hands - 1 } else { 0 };
                let at = |x, y| frame.at((x - first) * sign, y);
                let mut unit = feed.clone();
                for (pose, n) in pair.machines.into_iter().zip([slots.0, slots.1]) {
                    let P(x, y) = pose.pos;
                    let d = pose.direction;
                    let P(w, h) = dimensions(RECYCLER, d);
                    let a = at(x - w / 2, y - h / 2);
                    let z = at(x + w / 2 - 1, y + h / 2 - 1);
                    let center = P((a.0 + z.0 + 1) / 2, (a.1 + z.1 + 1) / 2);
                    pairs::Machine {
                        pos: center,
                        direction: (d + rotation) % 4,
                        ..pose
                    }
                    .install(&mut unit, n)?;
                }
                if unit
                    .occ
                    .keys()
                    .any(|p| b.occ.contains_key(p) || b.reserved.contains(p))
                {
                    continue;
                }
                let (a, z) = unit.bounds();
                let w = z.0.max(hi.0) - a.0.min(lo.0);
                let h = z.1.max(hi.1) - a.1.min(lo.1);
                let score = (i64::from(w) * i64::from(h), (z - a).area(), offset);
                fits.push((score, unit));
            }
        }
    }
    if fits.is_empty() {
        return Err("回收单元缺少无冲突的双向直送位置".into());
    }
    fits.sort_by_key(|v| v.0);
    Ok(fits.into_iter().map(|(_, unit)| unit).collect())
}

fn join(b: &mut Board, unit: &Board) -> Answer<()> {
    if let Some(p) = unit
        .occ
        .keys()
        .find(|p| b.occ.contains_key(p) || b.reserved.contains(p))
    {
        return Err(format!("回收单元与已用地块重叠 · {p:?}"));
    }
    b.append(unit, P(0, 0))
}

/// Feed an opposed recycler pair directly across a producer's edge.
/// Only the first recycler receives fresh items, so its four intake tiles
/// bound the number of parallel hands even on a wider producer.
pub(crate) fn direct(
    b: &Board,
    producer: P,
    face: u8,
    along: u8,
    item: &str,
    rate: f64,
    job: &Job,
) -> Answer<Vec<Board>> {
    if face >= 4 || along >= 4 || (along + face).is_multiple_of(2) {
        return Err("直插回收机必须与供料方向垂直".into());
    }
    let conversion = Conversion::read(item, job)?;
    if conversion.product != item {
        return Err("直插回收必须闭合在同一物料上".into());
    }
    let arm_capacity =
        crate::inserters::throughput(BULK, "direct") * data().stack(item).min(12) as f64 / 12.;
    if !rate.is_finite() || rate <= 0. || arm_capacity <= 0. {
        return Err("直插回收流量或机械臂运力无效".into());
    }
    let arms = (rate / arm_capacity).ceil() as i32;
    let donor = b
        .get(producer)
        .filter(|e| e.pos == producer)
        .ok_or("缺少直插回收的生产设备")?;
    let width = if along.is_multiple_of(2) {
        donor.size.1
    } else {
        donor.size.0
    };
    if arms > 4.min(width) {
        return Err("直插回收机缺少送料臂位置".into());
    }
    let side = if (along + 1) % 4 == face { 1 } else { -1 };
    let mut feeds = Vec::new();
    for start in donor.tiles() {
        let frame = Frame::new(start, along, side)?;
        if !(0..arms).all(|x| {
            b.get(frame.at(x, 0)).is_some_and(|e| e.pos == producer)
                && b.get(frame.at(x, 1)).is_none()
        }) {
            continue;
        }
        let mut local = Board::default();
        for x in 0..arms {
            let arm = frame.at(x, 1);
            local.add(BULK, arm, face ^ 2, json!({}))?;
            local.tag(arm, item);
        }
        feeds.push((frame, local));
    }
    loop_options(b, feeds, arms, conversion.loop_slots(rate)?)?
        .into_iter()
        .map(|unit| {
            let mut full = b.clone();
            join(&mut full, &unit)?;
            Ok(full)
        })
        .collect()
}

/// Repeated returns form a geometric series. Ejected items occupy one
/// unstacked lane even when the fresh feed arrives in stacks.
fn return_load(item: &str, rate: f64, job: &Job) -> Option<(usize, f64)> {
    let c = Conversion::read(item, job).ok()?;
    if c.product != item || c.yield_each >= 1. || !rate.is_finite() || rate <= 0. {
        return None;
    }
    let gross = rate / (1. - c.yield_each);
    let returns = gross - rate;
    let slots = c
        .slots((gross * 1.15).max(gross + 2. * returns.sqrt()))
        .ok()?;
    let side = crate::inserters::belt(item);
    (returns <= 0.45 * side.speed(data())).then_some((slots, returns))
}

pub(crate) fn single_sink(item: &str, rate: f64, job: &Job) -> Option<Board> {
    let (slots, returns) = return_load(item, rate, job)?;
    let batch = data().stack(item).min(12);
    let feed = crate::inserters::belt_service(BULK, item, true, batch);
    let loose = crate::inserters::throughput(BULK, "feed-running-single") * batch as f64 / 12.;
    if returns > loose * 0.9 || rate > feed * 0.9 {
        return None;
    }
    let shared = rate / feed + returns / loose <= 0.85;
    let mut b = Board::default();
    let (center, dir) = if shared { (P(2, -3), S) } else { (P(2, 3), E) };
    let arm = if shared { P(1, -1) } else { P(3, 1) };
    let pose = pairs::Machine::outlets(center, dir)
        .filter(|m| m.drop_tile() != arm)
        .min_by_key(|m| m.drop_tile().distance(arm))?;
    pose.install(&mut b, slots).ok()?;
    let output = pose.drop_tile();
    b.belt(P(0, 0), E).ok()?;
    if shared {
        // Both side feeds terminate at the pickup with a lane each.
        b.belt(output, S).ok()?;
        b.belt(P(1, 0), N).ok()?;
        b.belt(P(2, 0), W).ok()?;
        b.add(BULK, P(1, -1), S, json!({})).ok()?;
    } else {
        for y in 1..=output.1 {
            b.belt(P(output.0, y), N).ok()?;
        }
        b.belt(P(4, 0), W).ok()?;
        b.belt(P(3, 0), W).ok()?;
        b.add(BULK, P(0, 1), N, json!({})).ok()?;
        b.add(BULK, P(3, 1), N, json!({})).ok()?;
    }
    for e in &mut b.entities {
        e.cargo.push(item.to_owned());
    }
    Some(b)
}

/// Start at the first free belt tile. Offset +1 extends to the right of
/// travel, -1 to the left.
pub(crate) fn absorb(
    b: &mut Board,
    start: P,
    d: u8,
    side: i32,
    item: &str,
    rate: f64,
    job: &Job,
) -> Answer<()> {
    belt_loop(
        b,
        Board::default(),
        Frame::new(start, d, side)?,
        item,
        rate,
        job,
    )
}

fn belt_options(
    b: &Board,
    mut local: Board,
    frame: Frame,
    item: &str,
    rate: f64,
    job: &Job,
) -> Answer<Vec<Board>> {
    let c = Conversion::read(item, job)?;
    if c.product != item {
        return Err(format!("回收 {item} 会返回 {}，需要独立出口", c.product));
    }
    let hands = frame.inlet(&mut local, item, rate)?;
    loop_options(b, [(frame, local)], hands, c.loop_slots(rate)?)
}

fn belt_loop(
    b: &mut Board,
    local: Board,
    frame: Frame,
    item: &str,
    rate: f64,
    job: &Job,
) -> Answer<()> {
    let options = belt_options(b, local, frame, item, rate, job)?;
    join(b, &options[0])
}

/// Identical terminal sinks can draw from opposite edges of one belt.
/// Only the pickup tiles coincide. Each side still closes its own loop.
pub(crate) fn opposed(
    b: &Board,
    start: P,
    d: u8,
    item: &str,
    rate: f64,
    job: &Job,
) -> Answer<Vec<Board>> {
    let sides = |sign, offset| {
        let frame = Frame::new(start.step(d, offset), d, sign)?;
        let mut seen = std::collections::BTreeSet::new();
        Ok::<_, String>(
            belt_options(b, Board::default(), frame, item, rate, job)?
                .into_iter()
                .filter(|v| seen.insert(v.bounds()))
                .collect::<Vec<_>>(),
        )
    };
    let mut options = Vec::new();
    let mut hands = Board::default();
    let count = Frame::new(start, d, 1)?.inlet(&mut hands, item, rate)?;
    for phase in -count..=count {
        let Some(forward) = sides(1, phase.max(0)).ok() else {
            continue;
        };
        for reverse in sides(-1, (-phase).max(0)).unwrap_or_default() {
            for unit in &forward {
                let mut other = reverse.clone();
                let common = other
                    .entities
                    .iter()
                    .filter(|e| e.name.ends_with("-belt") && unit.occ.contains_key(&e.pos))
                    .map(|e| e.pos)
                    .collect();
                other.remove_unwired(&common);
                let mut pair = unit.clone();
                join(&mut pair, &other)?;
                options.push(pair);
            }
        }
    }
    options.sort_by_key(|u| {
        let (lo, hi) = u.bounds();
        ((hi - lo).area(), u.entities.len())
    });
    Ok(options)
}

/// Return one representative per nondominated footprint at a contact.
/// Width follows the material track, depth is normal to its working face.
pub(crate) fn track_pairs(
    item: &str,
    rate: f64,
    job: &Job,
    dir: u8,
    side: i32,
) -> Answer<Vec<Board>> {
    let b = Board::default();
    let frame = Frame::new(P::default(), dir, side)?;
    let options = belt_options(&b, Board::default(), frame, item, rate, job)?;
    let mut best = i32::MAX;
    let mut sorted = options
        .into_iter()
        .map(|board| {
            let (lo, hi) = board.bounds();
            (hi - lo, board)
        })
        .collect::<Vec<_>>();
    sorted.sort_by_key(|(p, _)| (p.1, p.0));
    Ok(sorted
        .into_iter()
        .filter_map(|(p, b)| {
            if p.0 >= best {
                return None;
            }
            best = p.0;
            Some(b)
        })
        .collect())
}

/// Put the original route on the priority output. The returned pin is the
/// splitter tile on this route, so its next tile is available to the caller.
pub(crate) fn install(
    b: &mut Board,
    start: P,
    d: u8,
    side: i32,
    item: &str,
    rate: f64,
    job: &Job,
) -> Answer<Pin> {
    let frame = Frame::new(start, d, side)?;
    let mut local = Board::default();
    let branch = frame.at(0, 1);
    let anchor = P(start.0.max(branch.0), start.1.max(branch.1));
    let priority = if frame.right() { "left" } else { "right" };
    local.add(SPLITTER, anchor, d, json!({"output_priority":priority}))?;
    local.tag(anchor, item);
    belt_loop(
        b,
        local,
        Frame::new(frame.at(1, 1), d, side)?,
        item,
        rate,
        job,
    )?;
    Ok(Pin::new(start, d))
}

/// Perform a single conversion. The return rate is the expectation after
/// fractional item counts. The caller routes the belt from the returned pin.
#[cfg(test)]
pub(crate) fn recover(
    b: &mut Board,
    start: P,
    d: u8,
    side: i32,
    item: &str,
    rate: f64,
) -> Answer<Flow> {
    let frame = Frame::new(start, d, side)?;
    let c = Conversion::read(item, &Job::parse("{}")?)?;
    if c.product == item {
        return Err("返回同一物品时需要闭合回收环路".into());
    }
    let mut local = Board::default();
    frame.inlet(&mut local, item, rate)?;
    let flow = rate * c.yield_each;
    if flow > data().belt_rate(c.product) / 2. + EPS {
        return Err("回收产量超出单车道容量".into());
    }
    frame.machine(&mut local, 0, c.slots(rate)?)?;
    // The recycler ejects just left of its center line, including after rotation.
    let p = frame.at(4, if frame.right() { 2 } else { 3 });
    local.belt(p, d)?;
    local.tag(p, c.product);
    join(b, &local)?;
    Ok(Flow::new(c.product, flow, p, d))
}

/// The game reports completions and active ticks for furnaces at these
/// coordinates. Both machines of a pair have independent heat demand.
pub(crate) fn probes(b: &Board) -> Vec<Value> {
    b.entities.iter().filter(|e|e.name==RECYCLER).map(|machine|{
        let arms = b.entities.iter().filter(|e| e.name.ends_with("inserter")
            && machine.tiles().any(|p| p == e.pos.step(e.d,-1))).map(|e|e.center()).collect::<Vec<_>>();
        let target = machine.recycler_drop();
        json!({"machine":machine.center(),"arms":arms,"drop":[target.0,target.1],"heat_w":data().heat_watts[RECYCLER]})
    }).collect()
}

#[cfg(test)]
mod tests;
