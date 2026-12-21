//! Collapse two small ingredient paths into a shared pickup line. A root
//! may have two predecessors. Other stations need one face for their child.
use super::*;
use crate::catalog::Rates;

struct Station<'a> {
    step: usize,
    runs: f64,
    product: &'a str,
    rate: f64,
    raw: Vec<(&'a str, f64)>,
}

struct Branch<'a> {
    left: Vec<Station<'a>>,
    root: Station<'a>,
    right: Vec<Station<'a>>,
}
impl<'a> Branch<'a> {
    fn grow(
        plan: &'a Plan,
        policy: &Policy,
        k: &'a str,
        rate: f64,
        path: &mut Vec<usize>,
    ) -> Option<Self> {
        let step = provider(plan, k)?;
        let op = &plan.processes[step];
        let runs = needs(plan, step, k, rate);
        if path.len() >= 5
            || path.contains(&step)
            || op.outputs.len() != 1
            || op.beacons
            || data().machines[&op.machine].size != 3
            || runs * policy.margin > op.capacity(0) + EPS
        {
            return None;
        }
        let mut raw = vec![];
        let mut arms = Vec::new();
        path.push(step);
        for (name, q) in &op.inputs {
            if data().is_fluid(name) {
                return None;
            }
            if plan.inputs_s.contains_key(name) {
                raw.push((name.as_str(), q * runs));
            } else {
                let branch = Self::grow(plan, policy, name, q * runs, path)?;
                arms.push(branch.into_path());
            }
        }
        path.pop();
        if arms.len() > 1 + usize::from(path.is_empty()) || raw.len() > 2 {
            return None;
        }
        arms.sort_by_key(Vec::len);
        let right = arms.pop().unwrap_or_default();
        let mut left = arms.pop().unwrap_or_default();
        left.reverse();
        Some(Self {
            left,
            root: Station {
                step,
                runs,
                product: k,
                rate,
                raw,
            },
            right,
        })
    }
    fn into_path(self) -> Vec<Station<'a>> {
        self.left
            .into_iter()
            .chain([self.root])
            .chain(self.right)
            .collect()
    }
    fn len(&self) -> usize {
        1 + self.left.len() + self.right.len()
    }
}

pub(super) fn select(
    plan: &Plan,
    policy: &Policy,
    step: usize,
    item: &str,
    qty: f64,
) -> Option<Block> {
    let work = needs(plan, step, item, qty);
    let final_line = Line::new(plan, policy, step, work, "")?;
    if !(3..=24).contains(&final_line.count) || final_line.side != 3 || final_line.feeds.len() != 2
    {
        return None;
    }
    let mut roots = Vec::new();
    for &(k, q) in &final_line.feeds {
        roots.push(Branch::grow(plan, policy, k, q, &mut vec![])?);
    }
    roots.sort_by_key(|r| (r.left.len(), r.len()));
    let n: usize = roots.iter().map(Branch::len).sum();
    let width = (n * 4 - 1) as i32;
    if n < 3 || width > 3 * final_line.count as i32 + 7 {
        return None;
    }
    let mut block = Block::new("transfer", step);
    let mut cargo = Rates::new();
    let mut drops = Vec::new();
    let mut next = 0;
    let b = &mut block.cell.board;
    for branch in roots {
        let root = branch.left.len();
        for (j, s) in branch.into_path().into_iter().enumerate() {
            let x = next + 1;
            let p = P(x, 1);
            b.machine(&plan.processes[s.step], p, N).ok()?;
            block.cell.services.push(Service {
                step: s.step,
                required: s.runs,
                centers: vec![p],
            });
            if !s.raw.is_empty() {
                for &(k, q) in &s.raw {
                    *cargo.entry(k.into()).or_default() += q;
                }
                let keys = s.raw.iter().map(|t| t.0).collect::<Vec<_>>();
                let load = s
                    .raw
                    .iter()
                    .map(|&(k, q)| (k, q / 0.76))
                    .collect::<Vec<_>>();
                let group = hands::pickup(&load, 3, policy)?;
                hands::place(b, &[P(x, -1), P(x - 1, -1), P(x + 1, -1)], S, &group, &keys)?;
            }
            if j == root {
                drops.push((x, s.product));
                hands::transfer(b, &[P(x, 3)], S, s.product, s.rate, policy, Some(plan))?;
            } else {
                let d = if j < root { E } else { W };
                let pads = [1, 0, 2].map(|y| P(x, y).step(d, 2));
                hands::transfer(b, &pads, d, s.product, s.rate, policy, None)?;
            }
            next += 4;
        }
    }
    if !(1..=2).contains(&cargo.len()) {
        return None;
    }
    let lane = data().belts[plan.belts.allowed.primary().key].speed * 240.;
    let mut inputs = Vec::new();
    let first = if cargo.len() > 1 { -1 } else { 0 };
    for (i, (k, &q)) in cargo.iter().enumerate() {
        if q > lane.min(data().belt_rate(k)) + EPS {
            return None;
        }
        inputs.push((
            k,
            q,
            Pin::new(P(first, -2), if cargo.len() == 1 { E } else { [S, N][i] }),
        ));
    }
    for x in first..width {
        b.belt(P(x, -2), E).ok()?;
        for k in cargo.keys() {
            b.tag(P(x, -2), k);
        }
    }
    b.reserved.insert(P(width, -2));
    let [(a, ak), (z, zk)] = drops[..] else {
        return None;
    };
    let join = a + 1;
    for x in a..=z {
        let p = P(x, 4);
        b.belt(
            p,
            if x < join {
                E
            } else if x > join {
                W
            } else {
                S
            },
        )
        .ok()?;
        if x <= join {
            b.tag(p, ak);
        }
        if x >= join {
            b.tag(p, zk);
        }
    }
    let count = final_line.count as i32;
    let loads = final_line
        .feeds
        .iter()
        .map(|&(k, q)| (k, q / f64::from(count)))
        .collect::<Vec<_>>();
    let pick = hands::pickup(&loads, 2, policy)?;
    let mut centers = vec![];
    let mut outlets = vec![];
    for i in 0..count {
        let x = join + 3 * i + 1;
        let p = P(x, 8);
        b.machine(&plan.processes[step], p, N).ok()?;
        centers.push(p);
        hands::place(b, &[P(x, 6), P(x - 1, 6)], S, &pick, &[ak, zk])?;
        let n = hands::transfer(
            b,
            &[P(x, 10), P(x + 1, 10)],
            S,
            item,
            qty / f64::from(count),
            policy,
            Some(plan),
        )?;
        outlets.extend(x..x + n as i32);
    }
    for x in join..join + count * 3 - 1 {
        b.belt(P(x, 5), E).ok()?;
        b.tag(P(x, 5), ak);
        b.tag(P(x, 5), zk);
    }
    b.reserved.insert(P(join + count * 3 - 1, 5));
    let end = crate::weave::collect(b, 11, item, outlets).ok()?;
    for (k, q, pin) in inputs {
        block.inlet(k, q, pin, false);
    }
    block.outlet(item, qty, Pin::new(end, E));
    block.cell.services.push(Service {
        step,
        required: work,
        centers,
    });
    block.details = json!({"item":item,"rate":qty,"branches":[ak,zk]});
    block.finish().ok()
}
