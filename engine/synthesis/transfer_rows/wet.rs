//! Direct transfer across a shared fluid header. Both processes face the
//! header. The hand occupies an open contact beside the receiver's socket.
use super::*;

struct Pair<'a> {
    plan: &'a Plan,
    policy: &'a Policy,
    source: usize,
    sink: usize,
    raw: &'a str,
    item: &'a str,
    liquid: &'a str,
    rates: [f64; 2],
    runs: [f64; 2],
    side: i32,
    count: usize,
}

impl Pair<'_> {
    fn install(&self, dirs: [u8; 2]) -> Option<Block> {
        let mut block = Block::new("transfer", self.sink);
        let b = &mut block.cell.board;
        let n = self.count as f64;
        let mid = self.side / 2;
        let top = self.side;
        let bottom = top + 1;
        let hand_y = bottom + 1 + self.side;
        let mut drops = Vec::new();
        let arms = long_transfers(self.policy, self.raw, self.rates[0] / n);
        if arms >= self.side as usize {
            return None;
        }
        for (i, step) in [self.source, self.sink].into_iter().enumerate() {
            let y = if i == 0 { mid } else { bottom + 1 + mid };
            let face = if i == 0 { top } else { bottom };
            let mut centers = Vec::new();
            for j in 0..self.count as i32 {
                let p = P(j * self.side + mid, y);
                let start = b.faces.len();
                rows::fluid_machine(b, self.plan, step, p, dirs[i], false)?;
                let sockets = &b.faces[start..];
                if sockets.is_empty()
                    || sockets
                        .iter()
                        .any(|(point, _, name)| point.1 != face || name != self.liquid)
                {
                    return None;
                }
                centers.push(p);
            }
            block.cell.services.push(Service {
                step,
                required: self.runs[i],
                centers,
            });
        }
        let start = b.faces.iter().map(|(p, _, _)| p.0).min()?;
        let end = b.faces.iter().map(|(p, _, _)| p.0).max()?;
        for x in start..=end {
            b.pipe(P(x, top), self.liquid).ok()?;
        }
        for j in 0..self.count as i32 {
            let west = j * self.side;
            let range = west..west + self.side;
            let mut pads = crate::weave::pads(b, range.clone(), west + mid, bottom);
            // A header already has a lateral outlet. Use its occupied
            // approach for the hand and leave the other slot for power.
            pads.sort_by_key(|p| !b.faces.iter().any(|(q, d, _)| q.step(*d, 1) == *p));
            for &p in pads.get(..arms)? {
                b.add(LONG, p, N, json!({})).ok()?;
                b.tag(p, self.raw);
            }
            let pads = crate::weave::pads(b, range, west + mid, hand_y);
            let used = hands::transfer(
                b,
                &pads,
                S,
                self.item,
                self.rates[1] / n,
                self.policy,
                Some(self.plan),
            )?;
            drops.extend(pads[..used].iter().map(|p| p.0));
        }
        let end = crate::weave::collect(b, hand_y + 1, self.item, drops).ok()?;
        block.outlet(self.item, self.rates[1], Pin::new(end, E));
        block.details = json!({"item":self.item,"transfers":[self.raw],"fluid":self.liquid,"count":self.count,"rate":self.rates[1]});
        block.finish().ok()
    }
}

pub(super) fn select(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    item: &str,
    qty: f64,
) -> Option<Block> {
    let z = &plan.processes[step];
    if z.beacons || z.outputs.len() != 1 || z.inputs.len() != 2 {
        return None;
    }
    let (raw, q) = z.inputs.iter().find(|(k, _)| !data().is_fluid(k))?;
    let liquid = z.inputs.keys().find(|k| data().is_fluid(k))?;
    let source = provider(plan, raw)?;
    let a = &plan.processes[source];
    let side = data().machines[&a.machine].size;
    if a.beacons
        || a.inputs.len() != 1
        || !a.inputs.contains_key(liquid)
        || a.outputs.len() != 1
        || side < 3
        || data().machines[&z.machine].size != side
    {
        return None;
    }
    let work = needs(plan, step, item, qty);
    let rate = q * work;
    let runs = needs(plan, source, raw, rate);
    let counts = [runs / a.capacity(0), work / z.capacity(0)]
        .map(|x| ((x * policy.margin - EPS).ceil() as usize).max(1));
    let count = counts[0].max(counts[1]);
    // Discard a one-to-one matching when the smaller bank cannot pay for
    // the extra machines even after removing its output and the next feed.
    if (2 * count - counts.iter().sum::<usize>()) * side as usize > counts.iter().sum::<usize>()
        || count > 64
    {
        return None;
    }
    let pair = Pair {
        plan,
        policy,
        source,
        sink: step,
        raw,
        item,
        liquid,
        rates: [rate, qty],
        runs: [runs, work],
        side,
        count,
    };
    [S, N, W, E]
        .into_iter()
        .find_map(|a| [N, S, E, W].into_iter().find_map(|z| pair.install([a, z])))
}
