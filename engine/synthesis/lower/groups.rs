//! Select producer faces and allocate requests without erasing their consumers.
use super::*;

#[derive(Clone)]
pub(super) struct Group {
    pub rate: f64,
    pub endpoints: Vec<Endpoint>,
}

fn by_rate(a: f64, b: f64) -> std::cmp::Ordering {
    let key = |x: f64| (x * 1e8).round() as i64;
    key(b).cmp(&key(a))
}

fn pack(
    b: &Builder,
    mut ports: Vec<Endpoint>,
    limit: f64,
    taps: usize,
    mut fits: impl FnMut(f64) -> bool,
) -> VecDeque<Group> {
    ports.sort_by(|&x, &y| by_rate(b.g.sink(x).rate, b.g.sink(y).rate));
    let mut groups: VecDeque<Group> = VecDeque::new();
    for port in ports {
        let q = b.g.sink(port).rate;
        let mut best = None;
        let mut held = -1.;
        for (i, g) in groups.iter().enumerate() {
            let combined = g.rate + q;
            if g.rate > held + EPS
                && g.endpoints.len() < taps
                && combined <= limit + EPS
                && fits(combined)
            {
                best = Some(i);
                held = g.rate;
            }
        }
        if let Some(i) = best {
            groups[i].endpoints.push(port);
            groups[i].rate += q;
        } else {
            groups.push_back(Group {
                rate: q,
                endpoints: vec![port],
            });
        }
    }
    groups
}

fn arms(row: &Block) -> usize {
    row.cell
        .board
        .entities
        .iter()
        .filter(|e| e.name.ends_with("inserter"))
        .count()
}

impl Builder {
    fn downstream(&self) -> impl Fn(Endpoint) -> BTreeSet<usize> + use<> {
        let mut exits = vec![Vec::new(); self.g.blocks.len()];
        for &(a, z) in &self.g.edges {
            exits[a.owner].push(z.owner);
        }
        move |port: Endpoint| {
            let mut found = BTreeSet::new();
            let mut pending = vec![port.owner];
            while let Some(id) = pending.pop() {
                if found.insert(id) {
                    pending.extend(exits[id].iter().copied());
                }
            }
            found
        }
    }

    pub(super) fn external(&mut self, policy: &Policy,plan:&Plan) -> Answer<()> {
        // Keep both lanes attached to the same contact until the manifold
        // allocates its physical branches. A fork cannot take just one lane.
        let paired=crate::placement::lanes::Pair::from_endpoints(
            &self.g,plan,self.pending.values().flatten().copied(),None
        );
        self.g.external.extend(paired.keys().copied());
        for endpoints in self.pending.values_mut() {
            endpoints.retain(|p|!paired.contains_key(p));
        }
        let mut requests = std::mem::take(&mut self.pending)
            .into_iter()
            .collect::<Vec<_>>();
        requests.sort_by_key(|(_, ports)| ports.iter().min().copied());
        for (item, ports) in requests {
            let limit = policy.lane.min(data().belt_rate(&item) * 0.5);
            let groups = pack(self, ports, limit, policy.taps, |_| true);
            for g in groups {
                let ts = g.endpoints;
                if ts.len() == 1 {
                    self.g.external.push(ts[0]);
                    continue;
                }
                let mid = ts.len() / 2;
                let parts = [&ts[..mid], &ts[mid..]];
                let owner = self.add(fork(&item, parts.map(|part| self.sum(part)))?, false);
                self.g.external.push(Endpoint { owner, port: 0 });
                for (port, part) in parts.into_iter().enumerate() {
                    self.split_to(Endpoint { owner, port }, part)?;
                }
            }
        }
        Ok(())
    }
}

impl Supply<'_> {
    fn attach(
        &self,
        b: &mut Builder,
        row: Block,
        groups: impl IntoIterator<Item = Group>,
    ) -> Answer<()> {
        // Compare producer faces before installing the optional buffers.
        // Switching replaces only direct suppliers and preserves every pin.
        let row = if self.policy.switches {
            batch::coalesce(self.plan, &row).unwrap_or(row)
        } else {
            row
        };
        let owner = b.add(row, true);
        for (port, group) in groups.into_iter().enumerate() {
            b.split_to(Endpoint { owner, port }, &group.endpoints)?;
        }
        Ok(())
    }

    // Balance long product rows by actual throughput. The widest strip
    // otherwise creates a complete transverse barrier for a short tunnel.
    fn separate(&mut self, b: &Builder, ports: &[Endpoint]) -> Option<VecDeque<Group>> {
        if !(2..=8).contains(&ports.len())
            || self.policy.towers != 0
            || self.plan.belts.input.stacked
            || crate::inserters::allowed(STACK)
            || self.policy.contact.is_some()
            || self.plan.outputs_s.contains_key(self.item)
        {
            return None;
        }
        let op = &self.plan.processes[self.step];
        if op.inputs.keys().any(|k| data().is_fluid(k)) || op.outputs.len() != 1 {
            return None;
        }
        let total = b.sum(ports);
        let side = data().machines[&op.machine].size;
        let count = |rate: f64| {
            (rate * self.policy.margin / op.outputs[self.item] / op.capacity(0) - EPS).ceil() as i32
        };
        let length = count(total) * side;
        let area = self
            .plan
            .processes
            .iter()
            .map(|o| {
                let s = data().machines[&o.machine].size;
                (o.runs_s / o.capacity(0) - EPS).ceil() * f64::from((s + 2) * (s + 2))
            })
            .sum::<f64>();
        let bound = (area.sqrt() * 0.78).max(6. * f64::from(side)) as i32;
        let eligible = length > bound || total > self.limit + EPS;
        // Consumers in the same downstream cone can draw from a common
        // outlet without crossing a second production region.
        let cone = b.downstream();
        let cones = ports.iter().copied().map(cone).collect::<Vec<_>>();
        let mut orders = Vec::new();
        for mask in (1..(1 << ports.len()) - 1).step_by(2) {
            let mut sides = [vec![], vec![]];
            for (i, &p) in ports.iter().enumerate() {
                sides[(mask >> i) & 1].push(p);
            }
            let [left, right] = sides;
            if left.len().max(right.len()) > self.policy.taps {
                continue;
            }
            let a = b.sum(&left);
            let z = b.sum(&right);
            if a.max(z) > self.limit + EPS {
                continue;
            }
            let mut split = 0;
            for (i, group) in cones.iter().enumerate() {
                for (j, other) in cones[..i].iter().enumerate() {
                    if (mask >> i ^ mask >> j) & 1 != 0 && !group.is_disjoint(other) {
                        split += 1;
                    }
                }
            }
            let cross = if op.inputs.len() == 3 && self.policy.variant.is_multiple_of(2) {
                0
            } else {
                2 * split
            };
            let score = (
                count(a).max(count(z)) + cross,
                count(a) + count(z),
                ((a - z).abs() * 10000.).round() as i64,
            );
            orders.push((
                score,
                [
                    Group {
                        rate: a,
                        endpoints: left,
                    },
                    Group {
                        rate: z,
                        endpoints: right,
                    },
                ],
            ))
        }
        orders.sort_by_key(|v| v.0);
        let split_direct =
            !eligible && count(total) >= 4 && self.row(total).is_none_or(|q| q.kind != "transfer");
        if !eligible && !split_direct {
            return None;
        }
        for (_, parts) in orders {
            if parts.iter().all(|p| {
                self.row(p.rate)
                    .is_some_and(|r| eligible || r.kind == "transfer")
            }) {
                return Some(parts.into_iter().collect());
            }
        }
        None
    }

    pub(super) fn group(&mut self, b: &Builder, ports: Vec<Endpoint>) -> VecDeque<Group> {
        if let Some(balanced) = self.separate(b, &ports) {
            return balanced;
        }
        if self.independent() && self.policy.individual {
            return ports
                .into_iter()
                .map(|port| Group {
                    rate: b.g.sink(port).rate,
                    endpoints: vec![port],
                })
                .collect();
        }
        pack(b, ports, self.limit, self.policy.taps, |q| {
            self.row(q).is_some()
        })
    }

    /// A short direct-insertion line can be repeated at the point of use.
    /// Keep taps that converge downstream on the same branch.
    pub(super) fn satellites(&mut self, b: &Builder, groups: VecDeque<Group>) -> VecDeque<Group> {
        if self.policy.variant.is_multiple_of(2)
            || self.policy.towers != 0
            || !self.policy.direct
            || self.policy.contact.is_some()
            || self.plan.belts.input.stacked
            || crate::inserters::allowed(STACK)
            || self.plan.outputs_s.contains_key(self.item)
            || !groups.iter().any(|g| (2..=8).contains(&g.endpoints.len()))
        {
            return groups;
        }
        let cone = b.downstream();
        let mut result = VecDeque::new();
        for g in groups {
            if !(2..=8).contains(&g.endpoints.len())
                || self
                    .row(g.rate)
                    .is_none_or(|r| r.kind != "transfer" || r.cell.size.0 > 16)
            {
                result.push_back(g);
                continue;
            }
            let mut parts: Vec<(BTreeSet<usize>, Vec<Endpoint>)> = Vec::new();
            for &p in &g.endpoints {
                let mut set = cone(p);
                let mut taps = vec![p];
                for i in (0..parts.len()).rev() {
                    if !set.is_disjoint(&parts[i].0) {
                        let (found, ports) = parts.remove(i);
                        set.extend(found);
                        taps.extend(ports);
                    }
                }
                parts.push((set, taps));
            }
            if parts.len() == 2
                && parts
                    .iter()
                    .all(|(_, ports)| self.row(b.sum(ports)).is_some_and(|r| r.kind == "transfer"))
            {
                for (_, endpoints) in parts {
                    result.push_back(Group {
                        rate: b.sum(&endpoints),
                        endpoints,
                    });
                }
            } else {
                result.push_back(g);
            }
        }
        result
    }

    /// Adjacent requests are balanced across the minimum number of faces.
    /// For a pair, keep separate rows if fusion saves no machines or adds arms.
    pub(super) fn share(
        &mut self,
        b: &mut Builder,
        mut bins: VecDeque<Group>,
    ) -> Answer<VecDeque<Group>> {
        if self.policy.contact.is_some() || !self.independent() || bins.len() < 2 {
            return Ok(bins);
        }
        let op = &self.plan.processes[self.step];
        let outlets = if op.inputs.keys().any(|k| data().is_fluid(k)) {
            self.policy.bulk_outlets
        } else {
            self.policy.outlets
        };
        let mut remaining = VecDeque::new();
        if outlets > 2 {
            bins.make_contiguous()
                .sort_by_key(|g| g.endpoints.iter().map(|v| v.owner).min());
            'again: while bins.len() > 2 {
                let target = bins.len().div_ceil(bins.len().div_ceil(outlets));
                for width in (3..=target).rev() {
                    let mut group = bins.iter().take(width).cloned().collect::<Vec<_>>();
                    group.sort_by(|a, b| by_rate(a.rate, b.rate));
                    let rates = group.iter().map(|g| g.rate).collect::<Vec<_>>();
                    if let Some(row) = sharing::combine(self.plan, self.item, &rates, self.trial) {
                        self.attach(b, row, group)?;
                        bins.drain(..width);
                        continue 'again;
                    }
                }
                remaining.push_back(bins.pop_front().unwrap());
            }
        }
        remaining.append(&mut bins);
        remaining
            .make_contiguous()
            .sort_by(|a, b| by_rate(a.rate, b.rate));
        let mut leftover = VecDeque::new();
        'pair: while let Some(first) = remaining.pop_front() {
            for i in (0..remaining.len()).rev() {
                let rates = [first.rate, remaining[i].rate];
                if let Some(row) = sharing::combine(self.plan, self.item, &rates, self.trial) {
                    let Some(left) = self.row(rates[0]).map(|v| (arms(v), v.cell.count)) else {
                        continue;
                    };
                    let Some(right) = self.row(rates[1]) else {
                        continue;
                    };
                    if arms(&row) > left.0 + arms(right)
                        || row.cell.count >= left.1 + right.cell.count
                    {
                        continue;
                    }
                    self.attach(b, row, [first, remaining.remove(i).unwrap()])?;
                    continue 'pair;
                }
            }
            leftover.push_back(first);
        }
        Ok(leftover)
    }

    /// Output lanes constrain the discharge cut, not the length of a fluid
    /// circuit. Feed both parts as one row and keep the two withdrawals.
    pub(super) fn through_row(&mut self, groups: &VecDeque<Group>) -> Option<Block> {
        let policy = self.policy;
        if self.trial == 0
            || groups.len() < 2
            || !policy.grouped
            || !policy.shared
            || policy.opposed == 0
            || self.plan.outputs_s.contains_key(self.item)
        {
            return None;
        }
        let op = &self.plan.processes[self.step];
        if !data().recipes[&op.recipe]
            .shared_sockets
            .contains_key(&op.machine)
        {
            return None;
        }
        let rates = [groups[0].rate, groups[1].rate];
        let mut parts = [0; 2];
        let mut hands = 0;
        let mut taps = 0;
        for (i, rate) in rates.into_iter().enumerate() {
            let part = self.row(rate)?;
            if part.kind != "row" || part.cell.services.len() != 1 {
                return None;
            }
            parts[i] = part.cell.count;
            hands += arms(part);
            taps += rows::taps(&part.cell.board);
        }
        let row = rows::through(
            self.plan,
            policy,
            self.step,
            self.item,
            rates.iter().sum(),
            parts,
        )?;
        if row.cell.count > parts.iter().sum::<usize>()
            || arms(&row) > hands
            || rows::taps(&row.cell.board) >= taps
        {
            return None;
        }
        let split = branches::distribute(self.plan, &row, &rates, 1)?;
        let [left, right] = split.cell.services.as_slice() else {
            return None;
        };
        // The row sizes every pickup for its mean station load. The cut
        // must preserve that bound independently on both sides.
        let unit = row.cell.required / row.cell.count as f64;
        if [left, right]
            .iter()
            .any(|s| s.required > unit * s.centers.len() as f64 + EPS)
        {
            return None;
        }
        crate::geometry::circuits(&split.cell.board.entities)
            .ok()?
            .iter()
            .any(|c| {
                c.machines.iter().any(|p| left.centers.contains(p))
                    && c.machines.iter().any(|p| right.centers.contains(p))
            })
            .then_some(split)
    }

    /// Equal withdrawals from a row of mixed inputs can share a single
    /// discharge belt. Cutting that row in two gives the first pickups on an input
    /// lane priority over the other output until the first belt backs up.
    pub(super) fn balance_mixed(&self, b: &Builder, row: &Block, ports: &[Endpoint]) -> bool {
        let [a, z] = ports else { return false };
        if self.trial & 2 == 0
            || !self.policy.independent_feeds
            || row.kind != "row"
            || row.cell.count < 2
            || row.cell.services.len() != 1
            || (b.g.sink(*a).rate - b.g.sink(*z).rate).abs() > EPS
        {
            return false;
        }
        let inputs = &row.cell.inputs;
        inputs.iter().any(|first| {
            !self.plan.inputs_s.contains_key(&first.name)
                && inputs
                    .iter()
                    .any(|other| first.name != other.name && first.pin.p == other.pin.p)
        })
    }

    pub(super) fn independent_rows(
        &mut self,
        b: &Builder,
        row: &Block,
        ports: &[Endpoint],
    ) -> Option<Vec<Block>> {
        let joined = row
            .full
            .iter()
            .filter(|&&i| !self.plan.inputs_s.contains_key(&row.cell.inputs[i].name))
            .count();
        if !self.policy.independent_feeds
            || ports.len() < 2
            || row.kind != "row"
            || row.cell.services.len() != 1
            || self.plan.outputs_s.contains_key(self.item)
            || joined == 0
        {
            return None;
        }
        let mut cells = ports
            .iter()
            .map(|&q| self.row(b.g.sink(q).rate).cloned())
            .collect::<Option<Vec<_>>>()?;
        let contacts = |r: &Block| {
            r.cell
                .inputs
                .iter()
                .map(|p| p.pin.p)
                .collect::<BTreeSet<_>>()
                .len()
        };
        // A locally produced two-lane feed already consumes two routed
        // supply lines before they meet at the consumer's contact.
        let extra = if self.trial & 1 == 0 { 0 } else { joined };
        let budget = row.cell.inputs.len() + extra.max(ports.len() - 1);
        if cells.iter().any(|r| !r.full.is_empty())
            || cells.iter().map(|r| r.cell.count).sum::<usize>() > row.cell.count
            || cells.iter().map(arms).sum::<usize>() > arms(row)
            || cells.iter().map(contacts).sum::<usize>() > budget
        {
            return None;
        }
        for cell in &mut cells {
            cell.details["independent_feeds"] = json!(ports.len());
        }
        Some(cells)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(independent: bool, trial: usize) -> Graph {
        let mut job = Job::parse(include_str!("../../../examples/science.json")).unwrap();
        for (k, v) in [
            ("independent_feeds", json!(independent)),
            ("feed_mode", json!("counter")),
            ("objective", json!("area")),
            ("towers", json!(8)),
            ("fold", json!(true)),
            ("bridge", json!(0)),
            ("casters", json!(0)),
            ("islands", json!(false)),
            ("opposed", json!(1)),
        ] {
            job.design.insert(k.to_owned(), v);
        }
        let plan = crate::plan::for_layout(&job).unwrap();
        super::super::lower(&job, &plan, trial).unwrap()
    }

    fn producers<'a>(g: &'a Graph, item: &str) -> Vec<&'a Block> {
        g.blocks
            .iter()
            .filter(|b| b.kind == "row" && b.cell.outputs.iter().any(|f| f.name == item))
            .collect()
    }

    #[test]
    fn two_full_local_inputs_can_feed_independent_rows() {
        let g = graph(true, 1);
        let rows = producers(&g, "productivity-module");
        assert_eq!(rows.len(), 2);
        for r in rows {
            assert_eq!(r.cell.count, 2);
            assert_eq!(r.cell.outputs.len(), 1);
            assert_eq!(r.cell.inputs.len(), 2);
            assert!(r.full.is_empty());
            assert!(r
                .cell
                .inputs
                .iter()
                .all(|p| (p.rate - 200. / 3.).abs() < EPS));
        }
    }

    #[test]
    fn a_balanced_pair_shares_the_output_of_a_mixed_input_row() {
        let g = graph(true, 2);
        let rows = producers(&g, "flying-robot-frame");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].cell.outputs.len(), 1);
        let fork = g
            .blocks
            .iter()
            .find(|b| b.kind == "fork" && b.cell.inputs[0].name == "flying-robot-frame")
            .unwrap();
        assert_eq!(fork.cell.outputs.len(), 2);
        assert!(fork.cell.outputs.iter().all(|o| (o.rate - 20.).abs() < EPS));
    }

    #[test]
    fn separate_outputs_remain_available() {
        for coupled in [graph(true, 0), graph(false, 3)] {
            for item in ["productivity-module", "flying-robot-frame"] {
                let whole = producers(&coupled, item);
                assert_eq!(whole.len(), 1);
                assert_eq!(whole[0].cell.outputs.len(), 2);
            }
        }
    }
}
