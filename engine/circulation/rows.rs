use super::*;

/// Partition complete process balances. The two opposed banks in a panel
/// have one lane each for every solid ingredient and the finished product.
pub(super) fn partitions(c: &Cycle<'_>) -> Answer<usize> {
    let db = data();
    let mut needed = 1.;
    let p = c.product;
    for (k, v) in p.inputs.iter().chain(&p.outputs) {
        if !db.is_fluid(k) {
            needed = f64::max(needed, v * p.runs_s / db.belt_rate(k));
        }
    }
    let fuel = c.combustible;
    needed = needed.max(c.fuel.runs_s * c.fuel.outputs[fuel] / db.belt_rate(fuel));
    needed = needed.max(c.cooling.runs_s / (4. * c.cooling.capacity(4)));
    // Each independent bank has one refinery and two adjacent beacon sites.
    // A paired panel can also pool its inner beacon row.
    if needed <= 1. + EPS {
        needed = needed.max(c.refining.runs_s / (2. * c.refining.capacity(2)));
    }
    let raw = feed(c.refining)?;
    if c.refining.runs_s * c.refining.inputs[raw] > db.belt_rate(raw) / 2. + EPS {
        return Err(format!("{raw} 超出贯通进料车道能力"));
    }
    Ok((needed - EPS).ceil().max(1.) as usize)
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Distribution {
    Common,
    LocalReturn,
    LocalFeed,
}

/// Coordinates are relative to the fuel conveyor. Opposing output arms put
/// the two banks of machines on different lanes of the delivery belt.
#[derive(Clone)]
pub(super) struct Frame {
    pub mid: i32,
    pub offset: i32,
    pub separator: i32,
    pub first: i32,
    pub last: i32,
    pub furnaces: i32,
    pub supply: i32,
    pub count: i32,
    pub buffered: bool,
    pub spread_headers: bool,
    pub inlet_cooling: bool,
    pub panels: usize,
    pub pitch: i32,
    pub distribution: Distribution,
}

impl Frame {
    pub fn new(c: &Cycle<'_>, trial: usize, job: &Job, panels: usize) -> Answer<Self> {
        let p = c.product;
        let ratio = p.runs_s / 2.;
        let product = solid(p)?;
        for (k, v) in p.inputs.iter().chain(p.outputs.iter()) {
            if !data().is_fluid(k) && v * ratio > data().belt_rate(k) / 2. + EPS {
                return Err(format!("{k} 超出单车道能力"));
            }
        }
        if ratio * p.outputs[product] < EPS {
            return Err("出口负载为空".into());
        }
        let margin = [1.03, 1.08, 1.1, 1.15][(trial / 6) % 4];
        let count = (ratio * margin / p.capacity(6)).ceil().max(2.) as i32;
        let count = count + (count % 2);
        if c.cooling.runs_s > 4. * c.cooling.capacity(4) + EPS {
            return Err("双端换热能力不足".into());
        }
        let reserve = [1.05, 1.14, 1.2][(trial / 9) % 3];
        let furnaces =
            ((c.smelt.runs_s / 2. * reserve / c.smelt.capacity(2) - EPS).ceil() as i32).max(2);
        let side = data().machines[&c.split.machine].size;
        // Lateral and transverse clearances compete for the same fluid socket.
        let offset = 3 * side + (trial / 3 % 3) as i32;
        let separator = start::WIDTH + 4 * side + i32::from(offset < 3 * side + 2);
        // The outer header occupies the ninth tile from the machine center.
        // Adjacent headers can touch, leave a thermal aisle or route apart.
        let mid = offset + 10;
        let (distribution, clearance) = if panels == 1 || (trial / 6) % 3 == 2 {
            (Distribution::Common, 2)
        } else {
            match trial % 3 {
                0 => (Distribution::LocalReturn, 2),
                1 => (Distribution::LocalFeed, 0),
                _ => (Distribution::LocalFeed, 1),
            }
        };
        let pitch = 2 * (offset + 9) + 1 + clearance;
        let supply = separator + 3 * side + 3 + (trial / 9 % 3) as i32 - i32::from(clearance == 0);
        let buffered = job.discharge != "straight"
            && p.outputs[product] * p.runs_s + EPS >= data().belt_rate(product);
        let first = supply + 4 * furnaces + 1;
        let last = first + (count + 1) * 6;

        Ok(Self {
            mid,
            panels,
            pitch,
            distribution,
            offset,
            separator,
            first,
            last,
            furnaces,
            supply,
            count,
            buffered,
            spread_headers: false,
            inlet_cooling: false,
        })
    }
    pub fn extent(&self) -> Answer<P> {
        let size = self.size();
        if self.panels > 120_000 / size.area() as usize {
            return Err("区域超过可用网格".into());
        }
        Ok(P(size.0, size.1 + (self.panels as i32 - 1) * self.pitch))
    }
    pub fn at(&self, x: i32, s: i32, y: i32) -> P {
        P(x, self.mid + s * y)
    }
    pub fn size(&self) -> P {
        P(self.last + 8, 2 * self.mid + 1)
    }
}

fn header(b: &mut Board, xs: &[i32], y: i32, s: i32, item: &str, reach: i32) -> Answer<()> {
    let d = forward(s);
    for &x in xs {
        b.pipe(P(x, y + 2 * s), item)?;
        tube(b, P(x, y + 3 * s), P(x, y + (reach - 1) * s), d, item)?;
        b.pipe(P(x, y + reach * s), item)?;
    }
    for pair in xs.windows(2) {
        let (x, z) = (pair[0], pair[1]);
        let row = y + reach * s;
        // The open interval carries heat into the gaps between two beacons.
        tube(b, P(x + 1, row), P(z - 1, row), E, item)?;
    }
    Ok(())
}

pub(super) fn bank(b: &mut Board, c: &Cycle<'_>, f: &Frame, s: i32) -> Answer<()> {
    aligned(b, c, f, s, f.mid + s * f.offset, Bank::Single)
}

mod paired;

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Bank {
    Single,
    Inner,
    Outer,
}

pub(super) fn aligned(
    b: &mut Board,
    c: &Cycle<'_>,
    f: &Frame,
    s: i32,
    y: i32,
    bank: Bank,
) -> Answer<()> {
    let paired = bank != Bank::Single;
    let machine_dir = |j: i32| if j % 2 == 0 { W } else { E };
    let mut supply = vec![];
    let mut returns = vec![];
    for j in 0..f.count + 2 - i32::from(f.inlet_cooling) {
        let x = f.first + 6 * j;
        let end = j == 0 || j == f.count + 1;
        let op = if end { c.cooling } else { c.product };
        let d = if end {
            (machine_dir(j) + 2) % 4
        } else {
            machine_dir(j)
        };
        b.machine(op, P(x, y), d)?;
        if op.beacons && paired {
            paired::beacons(b, f, P(x, y), j, s, bank)?;
        } else if op.beacons {
            for sign in [-1, 1] {
                b.beacon(P(x, y + 6 * sign))?;
            }
        }
        if !end {
            let item = solid(op)?;
            let a = solid(c.split)?;
            let raw = solid(c.smelt)?;
            let outside = forward(s);
            let inside = forward(-s);
            let arm = if paired {
                paired::release(f, x, j)
            } else if f.buffered && j == f.count {
                x + 2
            } else {
                x
            };
            hand(b, P(arm, y + 3 * s), inside, item, true, false)?;
            hand(b, P(x, y - 3 * s), inside, a, false, true)?;
            hand(b, P(x + 1, y - 3 * s), inside, raw, false, true)?;
            for sign in [-1, 1] {
                let line = y + 4 * sign;
                if paired && sign == s {
                    paired::discharge(b, f, P(x, line), j, s)?;
                    continue;
                }
                if f.buffered && j == f.count && sign == s {
                    // Feed only the last producer through the gap between beacons.
                    // The main lane retains priority over the short side buffer.
                    b.underground(P(x - 5, line), P(x + 3, line), E, 1)?;
                    b.belt(P(x + 2, line), outside)?;
                    for dx in 2..4 {
                        b.belt(P(x + dx, line + s), E)?;
                    }
                    b.belt(P(x + 4, line + s), inside)?;
                    continue;
                }
                if j > 1 {
                    b.underground(P(x - 5, line), P(x, line), E, 1)?;
                } else {
                    b.belt(P(x, line), E)?;
                }
                if j == f.count {
                    b.belt(P(x + 1, line), E)?;
                }
            }
        }
        let left = x - 3;
        if j % 2 == 0 {
            returns.push(left)
        } else {
            supply.push(left)
        }
    }
    // The terminal product takes cold fluid on its east face. With a
    // second cooler in that position the same header carries hot return.
    if f.inlet_cooling {
        supply.push(f.last + 3);
    } else {
        returns.push(f.last + 3);
    }
    if paired {
        paired::return_line(b, f, &returns, y, -s, c.back)?;
        if bank == Bank::Inner {
            paired::common(b, f, &supply, y, s, c.flow)?;
        }
    } else {
        header(b, &returns, y, -s, c.back, 9)?;
        header(b, &supply, y, s, c.flow, 9)?;
    }
    Ok(())
}

pub(super) fn delivery(b: &mut Board, f: &Frame, item: &str) -> Answer<()> {
    let merge = f.last + 5;
    for s in [-1, 1] {
        let y = f.mid + s * (f.offset + 4);
        let start = if f.buffered { f.last - 2 } else { f.last - 4 };
        for x in start..merge {
            b.belt(P(x, y), E)?;
        }
        let d = forward(-s);
        for t in 1..=f.offset + 4 {
            b.belt(f.at(merge, s, t), d)?;
        }
    }
    for x in merge..f.size().0 - 1 {
        b.belt(P(x, f.mid), E)?;
    }
    b.port(P(f.size().0 - 1, f.mid), item, true)?;
    Ok(())
}

pub(super) fn place(b: &mut Board, c: &Cycle<'_>, f: &Frame, _trial: usize) -> Answer<()> {
    for s in [-1, 1] {
        bank(b, c, f, s)?;
    }
    delivery(b, f, solid(c.product)?)
}
