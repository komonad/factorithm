//! One receive face per machine bank. The supplier count follows its
//! crafting capacity, the hand windows come from the overlapping edges,
//! and all remaining materials enter on the far side of the receiver.
use super::*;
use crate::catalog::Rates;
use crate::weave;

mod cluster;
mod spine;

struct Face<'a> {
    device: &'a Node,
    step: usize,
    item: &'a str,
    runs: f64,
    rate: f64,
    width: i32,
    size: i32,
    sources: usize,
    open: f64,
    store: bool,
}

impl<'a> Face<'a> {
    fn derive(
        job: &Job,
        n: &'a Node,
        plan: &Plan,
        policy: &Policy,
        item: &'a str,
        rate: f64,
    ) -> Option<Self> {
        let step = provider(plan, item)?;
        let op = &plan.processes[step];
        let m = &data().machines[&op.machine];
        if m.vector_to_place_result.is_some()
            || op.outputs.len() != 1
            || m.size_at(N) != P(m.size, m.size)
            || op.inputs.keys().any(|k| k == item)
            || plan.outputs_s.contains_key(item)
        {
            return None;
        }
        let width = dimensions(&n.entity, N).0;
        let rate = rate / f64::from(n.count);
        let runs = needs(plan, step, item, rate);
        let size = m.size;
        let open = n.loading_fraction(item);
        if open <= EPS {
            return None;
        }
        let continuous = runs * policy.margin / op.capacity(policy.towers);
        let needed = |ratio: f64| ((continuous / ratio - EPS).ceil() as usize).max(1);
        let store = open < 1.
            && job
                .design
                .get("buffers")
                .and_then(Value::as_bool)
                .unwrap_or(needed(open) > needed(1.));
        let sources = needed(if store { 1. } else { open });
        if sources > (width + 2 * (size - 1)).div_euclid(size) as usize {
            return None;
        }
        Some(Self {
            device: n,
            step,
            item,
            runs,
            rate,
            width,
            size,
            sources,
            open,
            store,
        })
    }

    /// A dedicated producer can only clear its output while its receiver is open.
    /// Multiple independent receivers can accept one another's share.
    fn provision(&self, group: &mut Block, fan: usize) {
        if self.store || self.open >= 1. || fan > 1 {
            return;
        }
        for service in &mut group.cell.services {
            if service.step == self.step {
                service.required /= self.open;
            }
        }
    }

    fn build(
        &self,
        job: &Job,
        plan: &Plan,
        policy: &Policy,
        columns: usize,
        double: bool,
    ) -> Option<Block> {
        let n = self.device;
        let mut group = Block::new("node", self.step);
        let total = self.sources * columns;
        let step = self
            .size
            .max((self.width + self.sources as i32 - 1) / self.sources as i32);
        let extent = step * (self.sources as i32 - 1) + self.size;
        let margin = if job.design.get("variable_pitch").is_some_and(|v|v==true) {
            // Reserve a beacon column between consecutive transfer groups.
            (extent + 3 - step * self.sources as i32).max(0)
        } else { 0 };
        let pitch = step * self.sources as i32 + margin;
        let centers = rows::intake_face(
            &mut group,
            plan,
            policy,
            self.step,
            self.runs * columns as f64,
            rows::Intake {
                count: total, pitch: step, per_receiver: self.sources, gap: margin,
                opposed: job.design.get("align_receivers").is_some_and(|v|v==true),
            },
        )?;
        let y = self.size;
        let r = self.width / 2;
        let top = y + if self.store { 3 } else { 1 };
        let height = dimensions(&n.entity, N).1;
        let mut bank = Vec::new();
        let rate = self.rate / self.sources as f64;
        for (i, sources) in centers.chunks_exact(self.sources).enumerate() {
            let x = pitch * i as i32 + (extent - self.width).div_euclid(2);
            let pos = P(x + r, top + height / 2);
            let b = &mut group.cell.board;
            put(b, n, pos, N).ok()?;
            bank.push(pos);
            let required = if self.store {
                self.runs
            } else {
                self.runs / self.open
            };
            group.cell.services.push(Service {
                step: self.step,
                required,
                centers: sources.to_vec(),
            });
            for p in sources {
                let a = p.0 - self.size / 2;
                let window = a.max(x)..(a + self.size).min(x + self.width);
                let pads = weave::pads(b, window, p.0, y);
                if self.store {
                    self.buffer(b, plan, policy, &pads, rate, S)?;
                } else {
                    let count =
                        hands::transfer(b, &pads, S, self.item, rate / self.open, policy, None)?;
                    for pad in &pads[..count] {
                        let s = b.get(*pad)?.stroke()?;
                        if b.get(s.pickup.tile)?.pos != *p || b.get(s.drop.tile)?.pos != pos {
                            return None;
                        }
                    }
                }
            }
        }
        let repeats = if double { 2 } else { 1 };
        self.complete(job, plan, &group, &bank, top + height, repeats == 2, S)
    }

    #[allow(clippy::too_many_arguments)]
    fn complete(
        &self,
        job: &Job,
        plan: &Plan,
        group: &Block,
        bank: &[P],
        y: i32,
        double: bool,
        face: u8,
    ) -> Option<Block> {
        let n = self.device;
        let receivers = bank.len() * if double { 2 } else { 1 };
        let share = receivers as f64 / f64::from(n.count);
        let rest = n
            .inputs_s
            .iter()
            .filter(|(k, _)| k.as_str() != self.item)
            .map(|(k, v)| (k.clone(), v * share))
            .collect::<Rates>();
        for tracks in rows::tracks(plan, &rest, f64::INFINITY, None) {
            let mut staged = group.clone();
            if self
                .back(
                    &mut staged,
                    job,
                    plan,
                    bank,
                    &tracks,
                    y,
                    share,
                    double,
                    face,
                )
                .is_some()
            {
                let total = staged
                    .cell
                    .services
                    .iter()
                    .filter(|s| s.step == self.step)
                    .map(|s| s.centers.len())
                    .sum::<usize>();
                staged.details = json!({"item":self.item,"transfers":[self.item],"receivers":receivers,
                    "count":total,"rate":self.rate*receivers as f64});
                return finish_bank(staged).ok();
            }
        }
        None
    }

    fn buffer(
        &self,
        b: &mut Board,
        plan: &Plan,
        policy: &Policy,
        pads: &[P],
        rate: f64,
        d: u8,
    ) -> Option<()> {
        let closed = self.device.details["cargo_closed_ticks"].as_f64()?;
        let peak = rate / self.open;
        let group = hands::choose("direct", &[(self.item, peak)], pads.len(), policy)?;
        let n = group.hands.len();
        let burst = (rate * closed / (60. * n as f64) - EPS).ceil() as usize;
        let store = crate::contacts::storage::Buffer::new(self.item, &plan.surface, burst)?;
        let mut exits = Vec::new();
        for &at in &pads[..n] {
            store.install(b, at.step(d, 1)).ok()?;
            exits.push(at.step(d, 2));
            hands::transfer(b, &[at], d, self.item, rate / n as f64, policy, None)?;
        }
        hands::place(b, &exits, d, &group, &[self.item])
    }

    #[allow(clippy::too_many_arguments)]
    fn back(
        &self,
        g: &mut Block,
        job: &Job,
        plan: &Plan,
        bank: &[P],
        tracks: &[rows::Track<'_>],
        y: i32,
        share: f64,
        double: bool,
        face: u8,
    ) -> Option<()> {
        let n = self.device;
        let hands = tracks
            .iter()
            .map(|t| contacts(n, &t.items))
            .collect::<Vec<_>>();
        let width = hands.iter().map(Vec::len).sum::<usize>() as i32;
        if width > self.width {
            return None;
        }
        let mut taps = vec![BTreeSet::new(); tracks.len()];
        let mut faces = vec![(bank.to_vec(), face, y)];
        if double {
            let parallel = opposed(g, bank, y, tracks.len() as i32)?;
            faces.push((parallel, N, y + 1 + tracks.len() as i32));
        }
        for (centers, d, row) in faces {
            let mut index = 0;
            while index < centers.len() {
                let first = centers[index];
                let pair = centers
                    .get(index + 1)
                    .is_some_and(|q| q.0 - first.0 == self.width);
                let count = if pair { 2 } else { 1 };
                for local in 0..count {
                    let center = centers[index + local];
                    let toward = if pair && local == 0 {
                        1
                    } else if local > 0 {
                        -1
                    } else {
                        0
                    };
                    let desired = if toward > 0 {
                        center.0 + (self.width + 1) / 2 - width
                    } else if toward < 0 {
                        center.0 - self.width / 2
                    } else {
                        center.0 - width / 2
                    };
                    let mut ordered = hands.iter().enumerate().collect::<Vec<_>>();
                    if toward < 0 {
                        ordered.reverse();
                    }
                    let lo = center.0 - self.width / 2;
                    let hi = center.0 + (self.width + 1) / 2 - width;
                    let board = &g.cell.board;
                    let free = |p: P| board.get(p).is_none() && !board.reserved.contains(&p);
                    let mut x = (lo..=hi)
                        .filter(|&start| {
                            let mut cursor = start;
                            for &(i, arms) in &ordered {
                                let rail = P(0, y).step(face, 1 + i as i32).1;
                                for _ in arms {
                                    if !free(P(cursor, row)) || !free(P(cursor, rail)) {
                                        return false;
                                    }
                                    cursor += 1;
                                }
                            }
                            true
                        })
                        .min_by_key(|&v| v.abs_diff(desired))?;
                    for (i, arms) in ordered {
                        let rail_y = P(0, y).step(face, 1 + i as i32).1;
                        for (items, attrs) in arms {
                            let arm = pickup(job, n, items, (row - rail_y).abs() == 2)?;
                            let b = &mut g.cell.board;
                            let id = b.add(arm, P(x, row), d, attrs.clone()).ok()?;
                            let stroke = b.entities[id].stroke()?;
                            if b.get(stroke.drop.tile)?.pos != center
                                || stroke.pickup.tile.1 != rail_y
                            {
                                return None;
                            }
                            taps[i].insert(x);
                            x += 1;
                        }
                    }
                }
                index += count;
            }
        }
        let edge = bank[0].0 - self.width / 2;
        for (i, t) in tracks.iter().enumerate() {
            let y = P(0, y).step(face, 1 + i as i32).1;
            // A mixed belt needs both side tiles for its two incoming lanes.
            // Keep its merge clear of the parallel rail, even for raw feeds.
            let merge = t.items.len() > 1
                && (tracks.len() > 1 || t.items.iter().any(|k| !plan.inputs_s.contains_key(*k)));
            let start = edge - 2 * i32::from(merge);
            let end = *taps[i].last()?;
            let board = &mut g.cell.board;
            let buried = job
                .design
                .get("buried_feeds")
                .and_then(Value::as_bool)
                .unwrap_or_else(|| job.design.get("infill").is_some_and(|v| v == true));
            let pin = if buried && end > start {
                // A lane pair joins at a surface tile with lateral access.
                let pin = straight(board, t.items[0], start, start, y).ok()?;
                rows::trunk::run(board, t.items[0], y, start + 1, &taps[i])?;
                pin
            } else {
                straight(board, t.items[0], start, end, y).ok()?
            };
            if t.items.len() > 1 {
                for x in start..=end {
                    let at = P(x, y);
                    if board
                        .get(at)
                        .is_some_and(|e| e.cargo.iter().any(|k| k == t.items[0]))
                    {
                        board.tag(at, t.items[1]);
                    }
                }
            }
            track_port(g, n, &t.items, share, pin);
        }
        Some(())
    }
}

fn opposed(g: &mut Block, bank: &[P], y: i32, tracks: i32) -> Option<Vec<P>> {
    let peer = turned(g)?;
    let size = g.cell.board.get(bank[0])?.size;
    let delta = P(bank[0].0 + bank.last()?.0 + size.0 % 2, 2 * y + tracks + 2);
    append(g, peer, delta)?;
    Some(
        bank.iter()
            .rev()
            .map(|&p| delta - p - P(size.0 % 2, size.1 % 2))
            .collect(),
    )
}

fn turned(g: &Block) -> Option<Block> {
    let mut peer = g.clone();
    for _ in 0..2 {
        for c in peer.cell.services.iter_mut().flat_map(|s| &mut s.centers) {
            let e = peer.cell.board.get(*c)?;
            *c = P(-c.1 - e.size.1 % 2, c.0);
        }
        for f in peer.cell.inputs.iter_mut().chain(&mut peer.cell.outputs) {
            f.pin = f.pin.rotate_cw();
        }
        peer.cell.board.rotate_cw();
    }
    Some(peer)
}

fn append(g: &mut Block, mut peer: Block, delta: P) -> Option<()> {
    g.cell.board.append(&peer.cell.board, delta).ok()?;
    let n = g.cell.inputs.len();
    g.full.extend(peer.full.iter().map(|i| i + n));
    for f in &mut peer.cell.inputs {
        f.pin = f.pin.shift(delta);
    }
    g.cell.inputs.extend(peer.cell.inputs);
    for service in &mut peer.cell.services {
        for center in &mut service.centers {
            *center = *center + delta;
        }
    }
    g.cell.services.extend(peer.cell.services);
    Some(())
}

pub(super) fn groups(job: &Job, plan: &Plan, n: &Node, trial: usize) -> Option<Vec<Block>> {
    let policy = Policy::new(job, trial).ok()?;
    if !policy.direct {
        return None;
    }
    let mut options = n
        .inputs_s
        .iter()
        .filter_map(|(item, &rate)| Face::derive(job, n, plan, &policy, item, rate))
        .collect::<Vec<_>>();
    options.sort_by(|a, b| b.rate.total_cmp(&a.rate));
    let count = n.count as usize;
    for f in options {
        let depth = policy.for_item(job, f.item).ok()?.island_depth;
        if depth >= 2 && count.is_multiple_of(2) && f.sources == 1 {
            if let Some(group) = spine::bank(&f, job, plan, &policy, trial, depth) {
                return Some(vec![group]);
            }
            if depth == 3 {
                continue;
            }
        }
        if depth > 0 && (count.is_multiple_of(2) || f.sources == 2) {
            if let Some(paired) = cluster::bank(&f, job, plan, &policy, trial, depth) {
                return Some(paired);
            }
            continue;
        }
        let align = job.design.get("align_receivers").is_some_and(|v|v==true);
        let paired = job.design.get("shared_bank").is_some_and(|v|v==true);
        let max_cols = if align && paired && count.is_multiple_of(2) {count / 2} else {count};
        let cols = (1..=max_cols)
            .rev()
            .find(|&cols| {
                let span = cols as i32 * (f.size * f.sources as i32).max(f.width);
                let op = &plan.processes[f.step];
                job.max_depth.is_none_or(|d| span <= d)
                    && op.inputs.iter().all(|(k, q)| {
                        data().is_fluid(k)
                            || q * f.runs * (if align {cols.div_ceil(2)} else {cols}) as f64 <= data().belt_rate(k) / 2. + EPS
                    })
            })
            .unwrap_or(1);
        let mut widths = (1..=cols).rev().collect::<Vec<_>>();
        if align {
            widths.sort_by_key(|&w| {
                let groups=count.div_ceil(w);
                (count % w != 0, paired && !groups.is_multiple_of(2), groups)
            });
        } else if trial % 3 == 1 {
            widths.reverse();
        }
        for cols in widths {
            let groups = count.div_ceil(cols);
            let mut packs = BTreeMap::new();
            let mut out = Vec::new();
            let mut i = 0;
            while i < groups {
                let size = (count + i) / groups;
                let shared = job.design.get("shared_bank").is_some_and(|v| v == true)
                    && i + 1 < groups
                    && size == (count + i + 1) / groups;
                let unit = packs
                    .entry((size, shared))
                    .or_insert_with(|| f.build(job, plan, &policy, size, shared));
                let Some(unit) = unit else { break };
                out.push(unit.clone());
                i += if shared { 2 } else { 1 };
            }
            if i == groups {
                return Some(out);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan;

    #[test]
    fn producers_with_opposite_fluid_inlets_can_load_a_receiver() {
        let base = json!({
            "surface":"fulgora",
            "raw":["accumulator","electrolyte","holmium-solution","supercapacitor",
                "rocket-fuel","processing-unit","low-density-structure"],
            "sinks":[{"entity":"rocket-silo","quality":"legendary",
                "count":6,"cargo_per_min":{"electromagnetic-science-pack":14400},
                "productivity_modules":4}],
            "quality":{"machines":"legendary","modules":"legendary",
                "inserters":"legendary","beacons":"legendary"},
            "levels":{"rocket-part":10},"towers":8
        });
        let job = Job::parse(&base.to_string()).unwrap();
        let plan = plan::for_layout(&job).unwrap();
        let n = &plan.nodes[0];
        let banks = job.inserters.scope(||job.quality.build(job.modules,|| {
            crate::inserters::dispatch(&job,&plan,||{
                let policy = Policy::new(&job,0)?;
                let item="electromagnetic-science-pack";
                let f=Face::derive(&job,n,&plan,&policy,item,n.inputs_s[item]).unwrap();
                assert!(f.store);
                let mut block=Block::new("node",f.step);
                let centers=rows::intake_face(&mut block,&plan,&policy,f.step,f.runs*3.,
                    rows::Intake {count: f.sources*3, pitch:f.size.max((f.width + f.sources as i32 - 1)/f.sources as i32),
                        per_receiver:f.sources,gap:0,opposed:false});
                assert!(centers.is_some(), "no feed for {} suppliers", f.sources);
                Ok(groups(&job,&plan,n,0).unwrap())
            })
        })).unwrap();
        assert_eq!(banks.iter().map(|g|g.details["receivers"].as_u64().unwrap()).sum::<u64>(),6);
        for g in banks {
            assert_eq!(g.details["item"],"electromagnetic-science-pack");
            let b=&g.cell.board;
            for f in &g.cell.inputs {
                assert!(b.get(f.pin.before()).is_none(), "blocked lateral supply for {} at {:?}, {:?}",f.name,f.pin,b.get(f.pin.before()).map(|e|(&e.name,&e.cargo)));
            }
            for hand in &b.entities {
                let Some(stroke)=hand.stroke() else {continue};
                assert!(b.get(stroke.pickup.tile).is_some());
                assert!(b.get(stroke.drop.tile).is_some());
            }
        }
    }
}
