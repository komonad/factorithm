//! Each column of the integer program describes one realizable collector:
//! its primary material draws, the assignment of all other items to
//! discharge belts, and the complete return schedules for those belts.
//! A draw can occur on several collectors but its multiplicity is fixed.
use super::{Job, Network, Rates, Sinks, Split};
use crate::linear::{scalar, whole, Program, Terms};
use crate::plan::EPS;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Default)]
struct Cost {
    width: i32,
    height: i32,
    devices: usize,
    work: f64,
}

impl Cost {
    fn prices(self, area: bool) -> (usize, f64) {
        let (primary, secondary) = if area {
            (self.width as usize, self.devices)
        } else {
            (self.devices, self.width as usize)
        };
        (primary, secondary as f64 + self.work / (1. + self.work))
    }
}

#[derive(Clone)]
struct Column {
    members: Vec<usize>,
    branches: Vec<usize>,
    split: Split,
    cost: Cost,
}

struct Context<'a> {
    job: &'a Job,
    net: &'a Network<'a>,
    rows: i32,
    first: &'a Rates,
    fresh: &'a Rates,
    utilization: f64,
    demand: Vec<(&'a str, usize, f64)>,
}

impl Context<'_> {
    fn columns(
        &self,
        members: Vec<usize>,
        sinks: &mut Sinks,
        options: &mut Vec<Column>,
    ) -> Option<()> {
        let mut draw = Rates::new();
        for &id in &members {
            let (key, _, rate) = self.demand[id];
            draw.insert(key.into(), rate);
        }
        let mut branches = Vec::new();
        for (i, (feed, _)) in self.net.branches.iter().enumerate() {
            if draw.contains_key(*feed) {
                branches.push(i);
            }
        }
        let base = Split::plan(
            self.net,
            self.first,
            &branches,
            self.rows,
            &draw,
            self.utilization,
        )?;
        for &i in &branches {
            let (feed, op) = self.net.branches[i];
            let n = self.demand.iter().find(|t| t.0 == feed)?.1;
            draw.insert(feed.into(), op.runs_s / n as f64);
        }
        let high = self.net.branches[base.target].0;
        // A collector head may slide back above the input zone. A row
        // discharge always begins at the end of the sorting section.
        for mut v in base.routes(self.job, self.rows, self.first) {
            v.streams(self.rows, self.fresh, high, &draw);
            let mut cost = Cost::default();
            let mut ok = true;
            for (offset, stream) in v
                .discharges
                .iter()
                .map(|r| (super::super::stacks::SPLIT_END, r))
                .chain(v.collector.iter().map(|r| (0, r)))
            {
                let Ok(program) = sinks.schedule(&stream.peak, &stream.available, self.job) else {
                    ok = false;
                    break;
                };
                let charge = program.charge(self.job);
                cost.width = cost.width.max(offset + charge.size.0);
                cost.height = cost.height.max(charge.size.1);
                cost.devices += charge.devices;
                cost.work += charge.work;
            }
            if ok {
                options.push(Column {
                    members: members.clone(),
                    branches: branches.clone(),
                    split: v,
                    cost,
                });
            }
        }
        Some(())
    }
}

fn multiplicities(
    n: usize,
    counts: &[usize],
    prices: &[(Vec<usize>, Cost)],
    area: bool,
) -> Option<Vec<usize>> {
    let mut p = Program::default();
    let mut required = vec![Terms::new(); counts.len()];
    let mut all = Terms::new();
    let mut primary = Terms::new();
    for (members, cost) in prices {
        let (price, tie) = cost.prices(area);
        let id = p.variable(tie, Some(whole(n)), true);
        primary.insert(id, whole(price));
        all.insert(id, whole(1));
        for &i in members {
            required[i].insert(id, whole(1));
        }
    }
    p.equal(all, whole(n));
    for (row, &count) in required.into_iter().zip(counts) {
        p.equal(row, whole(count));
    }
    let solution = p.minimize(&[], primary).ok()?;
    let mut use_count = vec![0; counts.len()];
    let mut output = Vec::with_capacity(n);
    for (i, q) in solution.rates.iter().enumerate() {
        let copies = scalar(q).round() as usize;
        if copies > n - output.len() || whole(copies) != *q {
            return None;
        }
        for &member in &prices[i].0 {
            use_count[member] += copies;
        }
        output.extend(std::iter::repeat_n(i, copies));
    }
    (output.len() == n && use_count == counts).then_some(output)
}

pub(in crate::salvage) struct Selection {
    columns: Vec<Column>,
    counts: Vec<usize>,
    original: Vec<Vec<usize>>,
    area: bool,
}

impl Selection {
    pub fn max_height(&self) -> i32 {
        self.columns
            .iter()
            .map(|c| c.cost.height)
            .max()
            .unwrap_or_default()
    }

    /// Pattern widths are lower bounds until the storage, beacon and
    /// processing cells are placed. Reprice a wider column or remove a
    /// failed one at this pitch, then solve the draw equations again.
    pub fn realize<T: Clone>(
        &self,
        pitch: i32,
        mut place: impl FnMut(&[usize], &Split) -> Option<(i32, T)>,
    ) -> Option<Vec<T>> {
        let mut costs = self
            .columns
            .iter()
            .map(|c| (c.cost.height <= pitch).then_some(c.cost))
            .collect::<Vec<_>>();
        let mut finished = BTreeMap::new();
        loop {
            let mut best = BTreeMap::<&[usize], (usize, (usize, f64))>::new();
            for (i, col) in self.columns.iter().enumerate() {
                let Some(cost) = costs[i] else {
                    continue;
                };
                let price = cost.prices(self.area);
                let selected = best.entry(&col.members).or_insert((i, price));
                if price < selected.1 {
                    *selected = (i, price);
                }
            }
            if best.is_empty() {
                return None;
            }
            let ids = best.values().map(|v| v.0).collect::<Vec<_>>();
            let prices = ids
                .iter()
                .map(|&i| (self.columns[i].members.clone(), costs[i].unwrap()))
                .collect::<Vec<_>>();
            let mut chosen = multiplicities(self.original.len(), &self.counts, &prices, self.area)?
                .into_iter()
                .map(|i| ids[i])
                .collect::<Vec<_>>();
            let mut retry = false;
            for &i in &chosen {
                if finished.contains_key(&i) || costs[i].is_none() {
                    continue;
                }
                let col = &self.columns[i];
                match place(&col.branches, &col.split) {
                    Some((width, block)) => {
                        let cost = costs[i].as_mut().unwrap();
                        retry |= cost.width != width;
                        cost.width = width;
                        finished.insert(i, block);
                    }
                    None => {
                        costs[i] = None;
                        retry = true;
                    }
                }
            }
            if retry {
                continue;
            }
            let mut cells = Vec::with_capacity(chosen.len());
            for incident in &self.original {
                let (index, _) = chosen.iter().enumerate().min_by_key(|&(_, &i)| {
                    let row = &self.columns[i].members;
                    let shared = row.iter().filter(|id| incident.contains(id)).count();
                    row.len() + incident.len() - 2 * shared
                })?;
                cells.push(finished[&chosen.remove(index)].clone());
            }
            return Some(cells);
        }
    }
}

pub(in crate::salvage) fn allocate(
    job: &Job,
    net: &Network<'_>,
    targets: &[Rates],
    first: &Rates,
    rows: i32,
    utilization: f64,
    sinks: &mut Sinks,
) -> Option<Selection> {
    let fresh = net
        .root
        .outputs
        .iter()
        .map(|(k, q)| {
            (
                k.clone(),
                q * net.root.runs_s / f64::from(rows * targets.len() as i32),
            )
        })
        .collect();
    let mut amounts = std::collections::BTreeMap::<&str, (usize, f64)>::new();
    for draw in targets {
        for (item, &q) in draw {
            let t = amounts.entry(item).or_insert((0, q));
            if (t.1 - q).abs() > EPS {
                return None;
            }
            t.0 += 1;
        }
    }
    let n = targets.len();
    let demand = amounts
        .into_iter()
        .map(|(k, (m, q))| (k, m, q))
        .collect::<Vec<_>>();
    let (mandatory, optional): (Vec<_>, Vec<_>) =
        (0..demand.len()).partition(|&i| demand[i].1 == n);
    let ctx = Context {
        job,
        net,
        rows,
        first,
        fresh: &fresh,
        utilization,
        demand,
    };
    // Always include the incumbent patterns. Bound only the construction
    // of additional columns in large custom recipe catalogs.
    let original = targets
        .iter()
        .map(|target| {
            ctx.demand
                .iter()
                .enumerate()
                .filter_map(|(i, t)| target.contains_key(t.0).then_some(i))
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut patterns = original
        .iter()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();
    if optional.len() <= 9 {
        for bits in 0..(1 << optional.len()) {
            let mut row = mandatory.clone();
            row.extend(
                optional
                    .iter()
                    .enumerate()
                    .filter_map(|(j, &k)| (bits & (1 << j) != 0).then_some(k)),
            );
            row.sort_unstable();
            patterns.insert(row);
        }
    }
    let mut columns = Vec::new();
    for row in patterns {
        ctx.columns(row, sinks, &mut columns);
    }
    let counts = ctx.demand.iter().map(|v| v.1).collect::<Vec<_>>();
    (!columns.is_empty()).then_some(Selection {
        columns,
        counts,
        original,
        area: job.objective == "area",
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn schedule_preserves_all_draw_counts_and_uses_the_requested_primary_cost() {
        let offer = |members: Vec<usize>, width, devices| {
            (
                members,
                Cost {
                    width,
                    height: 1,
                    devices,
                    work: 0.,
                },
            )
        };
        let prices = [
            offer(vec![0], 8, 3),
            offer(vec![0, 1, 2], 8, 9),
            offer(vec![0, 1], 10, 4),
            offer(vec![0, 2], 10, 5),
        ];
        assert_eq!(
            multiplicities(2, &[2, 1, 1], &prices, true).unwrap(),
            [0, 1]
        );
        assert_eq!(
            multiplicities(2, &[2, 1, 1], &prices, false).unwrap(),
            [2, 3]
        );
        assert!(multiplicities(2, &[2, 1, 1], &prices[..1], false).is_none());
    }
}
