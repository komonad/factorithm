//! A terminal can deliver to a straight receiving belt by hand. A second
//! commodity can continue on its original lane or arrive by another hand.
//! The two endpoints of each swing are fixed before negotiating routes.
use super::*;
use crate::{inserters, plan::Job, solver::floor::wire};

#[derive(Clone, Copy, Debug)]
struct Arm {
    name: &'static str,
    site: P,
    facing: u8,
    mirror: bool,
    stop: Option<P>,
}

#[derive(Clone, Copy, Debug)]
struct Feed {
    index: usize,
    to: Pin,
    arm: Option<Arm>,
}

impl Feed {
    fn install(&self, draft: &mut Draft) -> Option<()> {
        let link = &mut draft.links[self.index];
        if let Some(arm) = self.arm {
            let b = &mut draft.b;
            let id = b.add(arm.name, arm.site, arm.facing, json!({})).ok()?;
            b.entities[id].set_mirror(arm.mirror);
            b.tag(arm.site, &link.item);
            b.tag(link.to.p, &link.item);
            b.belt(self.to.p, self.to.d).ok()?;
            b.tag(self.to.p, &link.item);
            if let Some(stop) = arm.stop {
                b.reserved.insert(stop);
            }
        }
        link.to = self.to;
        Some(())
    }

    fn contacts(&self) -> impl Iterator<Item = P> {
        let hand = self.arm.map(|a| a.site);
        let stop = self.arm.and_then(|a| a.stop);
        std::iter::once(self.to.before())
            .chain(hand)
            .chain(stop)
            .chain(self.arm.map(|_| self.to.p))
    }
}

fn straight(p: P, d: u8) -> Pin {
    Pin {
        p,
        d,
        arrivals: 1 << d,
    }
}

fn arms(survey: &Survey<'_>, job: &Job, index: usize, side: Option<Lane>) -> Vec<Feed> {
    let b = survey.b;
    let link = &survey.links[index];
    let p = link.to.p;
    let Some(receiver) = b.get(p) else {
        return vec![];
    };
    let Some(tier) = BeltTier::by_name(&receiver.name) else {
        return vec![];
    };
    let db = data();
    if receiver.name != tier.ground
        || link.rate <= 0.
        || link.item.contains('|')
        || db.spoil_ticks.contains_key(&link.item)
        || receiver.attrs.get("control_behavior").is_some()
        || survey.protected.contains(&p)
        || link.from.next() == p
        || DIRS.into_iter().any(|d| access::feeds(b, p.step(d, -1), d))
    {
        return vec![];
    }
    let tier = inserters::tiers().physical(tier);
    let mut result = vec![];
    let mut selected = BTreeMap::new();
    for (name, proto) in &db.inserters {
        if proto.burner
            || name == STACK
            || !inserters::allowed(name)
            || !db.allowed(name, &job.surface)
        {
            continue;
        }
        let Some(reach) = proto.reach() else {
            continue;
        };
        let limit = inserters::transfer(name, &link.item, tier)
            .min(inserters::discharge_lane(name, &link.item));
        if link.rate > limit * (5.5 / 6.) + EPS {
            continue;
        }
        // Each reach has one tile footprint. Keep the highest service margin.
        let pick = selected.entry(reach).or_insert((name.as_str(), limit));
        if (limit, name.as_str()) > (pick.1, pick.0) {
            *pick = (name.as_str(), limit);
        }
    }
    for (reach, (name, _)) in selected {
        for d in DIRS {
            if d == receiver.d {
                continue;
            }
            let site = p.step(d, reach);
            let stroke = db.inserters[name].stroke(site, d);
            let q = stroke.pickup.tile;
            if !survey.free(site)
                || !survey.free(q)
                || stroke.drop.tile != p
            {
                continue;
            }
            let mirror = match side {
                Some(lane) => {
                    let Some(m) = db.inserters[name].aim(site, d, false, receiver.d, lane) else {
                        continue;
                    };
                    m
                }
                None => false,
            };
            let to = straight(q, d ^ 2);
            let clear = to.next();
            if clear != site
                && b.get(clear)
                    .is_some_and(|e| BeltTier::component(&e.name).is_some() || e.name == LOAD)
            {
                continue;
            }
            let stop = (clear != site && b.get(clear).is_none()).then_some(clear);
            if DIRS.into_iter().any(|v| {
                let at = q.step(v, -1);
                access::feeds(b, at, v) && !(v == to.d && at == link.from.p)
            }) {
                continue;
            }
            if link.from.next() == q && link.from.d != to.d {
                continue;
            }
            if link.from.next() != q && !survey.free(to.before()) {
                continue;
            }
            result.push(Feed {
                index,
                to,
                arm: Some(Arm {
                    name,
                    site,
                    facing: d,
                    mirror,
                    stop,
                }),
            });
        }
    }
    result
}

#[derive(Clone, Default)]
struct Branch {
    rank: i64,
    feeds: Vec<Feed>,
    used: BTreeSet<P>,
}

impl Branch {
    fn append(&mut self, survey: &Survey<'_>, feed: Feed) -> bool {
        let from = survey.links[feed.index].from;
        for p in feed.contacts() {
            if !self.used.insert(p)
                || survey.links.iter().enumerate().any(|(i, l)| {
                    (l.from.next() == p && i != feed.index)
                        || (i == feed.index
                            && from.next() == p
                            && p != feed.to.before()
                            && p != feed.to.p)
                })
            {
                return false;
            }
        }
        self.rank += i64::from(wire(from, feed.to)) + i64::from(feed.arm.is_some()) * 3;
        self.feeds.push(feed);
        true
    }
}

pub(crate) fn alternatives(draft: &Draft, job: &Job) -> Vec<Draft> {
    let explicit = job.allocation.get("handoffs").and_then(|v| v.as_bool());
    if explicit == Some(false)
        || (explicit.is_none() && !flexible_feeds(job) && !job.design.contains_key("assembly"))
        || job.recycle_overflow
        || job.platform()
        || data().heating.contains(&job.surface)
    {
        return vec![];
    }
    let Some(survey) = Survey::contacts(&draft.b, draft.size, &draft.links, false) else {
        return vec![];
    };
    let swap = job.allocation.get("swap_lanes").is_none_or(|v| v != false);
    let mut groups = vec![];
    for m in shareable(&draft.b, draft.size, &draft.links, 0) {
        let [i, j] = m.inputs;
        let d = m.heading as u8;
        let links = m.inputs.map(|k| &draft.links[k]);
        let p = links[0].to.p;
        let lanes = m.inputs.map(|k| survey.producer(&draft.links[k]));
        let mut choices = Vec::new();
        for flip in [false, true] {
            if flip && !(m.swappable && swap) {
                continue;
            }
            let pair = [0, 1].map(|a| {
                let side = Lane::deposited(d, links[a ^ usize::from(flip)].to.d).unwrap();
                let k = m.inputs[a];
                let mut options = arms(&survey, job, k, Some(side));
                let to = straight(p, d);
                if lanes[a] == Some(Supply::Single(side)) && survey.free(to.before()) {
                    options.push(Feed {
                        index: k,
                        to,
                        arm: None,
                    });
                }
                options
            });
            for &a in &pair[0] {
                for &z in &pair[1] {
                    if a.arm.is_some() || z.arm.is_some() {
                        choices.push(vec![a, z]);
                    }
                }
            }
        }
        if !choices.is_empty() {
            groups.push((vec![i, j], choices));
        }
    }
    for (&p, ids) in &survey.incoming {
        let &[i] = ids.as_slice() else {
            continue;
        };
        let l = &draft.links[i];
        let Some(e) = draft.b.get(p) else {
            continue;
        };
        if e.d != l.to.d
            || l.to.arrivals != 0
            || e.cargo.iter().any(|k| *k != l.item)
            || draft.links.iter().any(|other| other.from.p == p)
        {
            continue;
        }
        let options = arms(&survey, job, i, None);
        if !options.is_empty() {
            groups.push((vec![i], options.into_iter().map(|a| vec![a]).collect()));
        }
    }
    if groups.is_empty() {
        return vec![];
    }
    let mut beam = vec![Branch::default()];
    let penalty = i64::from(draft.size.area());
    let width = if explicit == Some(true) { 16 } else { 5 };
    for (ids, options) in groups {
        let mut next = vec![];
        for s in &beam {
            let mut unchanged = s.clone();
            for &i in &ids {
                let l = &draft.links[i];
                let entry = l.to.before();
                let closed = !survey.free(entry) || !unchanged.used.insert(entry);
                unchanged.rank += i64::from(wire(l.from, l.to)) + penalty * i64::from(closed);
            }
            next.push(unchanged);
            for feeds in &options {
                let mut step = s.clone();
                if feeds.iter().all(|&f| step.append(&survey, f)) {
                    next.push(step);
                }
            }
        }
        next.sort_by_key(|s| s.rank);
        next.truncate(width + 1);
        beam = next;
    }
    beam.into_iter()
        .filter(|v| !v.feeds.is_empty())
        .filter_map(|step| {
            let mut branch = draft.clone();
            step.feeds
                .iter()
                .all(|e| e.install(&mut branch).is_some())
                .then_some(branch)
        })
        .take(width)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contacts::paths::Paths;
    use crate::inserters::LONG;
    fn setup() -> (Job, Draft) {
        let job=Job::parse(r#"{"spm":60,"inserters":["fast-inserter","long-handed-inserter"],"allocation":{"handoffs":true,"swap_lanes":false}}"#).unwrap();
        let mut b = Board::default();
        let mut links = Vec::new();
        for x in 8..12 {
            b.belt(P(x, 7), E).unwrap();
        }
        for (item, y, d) in [("iron-plate", 13, S), ("copper-plate", 1, N)] {
            let from = P(0, y);
            b.port(from, item, false).unwrap();
            links.push(Link {
                from: Pin::new(from, E),
                to: Pin::new(P(8, 7), d),
                item: item.into(),
                rate: 0.5,
            });
        }
        (
            job,
            Draft {
                b,
                size: P(14, 15),
                links,
                offsets: vec![],
            },
        )
    }

    #[test]
    fn an_axial_handoff_can_claim_either_lane_without_moving_its_pivot() {
        let (job, draft) = setup();
        let survey = Survey::new(&draft).unwrap();
        for lane in [Lane::Left, Lane::Right] {
            let feed = arms(&survey, &job, 0, Some(lane)).into_iter()
                .find(|f| f.arm.unwrap().site == P(7, 7)).unwrap();
            let mut copy = draft.clone();
            feed.install(&mut copy).unwrap();
            let hand = copy.b.get(P(7, 7)).unwrap();
            let target = copy.b.get(P(8, 7)).unwrap();
            assert_eq!(hand.stroke().unwrap().drop.landing(&copy.b, target), Some(lane));
        }
    }

    #[test]
    fn a_pair_of_long_swings_preserves_ownership_over_occupied_tiles() {
        let (job, mut draft) = setup();
        for y in [6, 8] {
            draft.b.add("steel-chest", P(8, y), N, json!({})).unwrap();
        }
        job.inserters.scope(|| {
            let mut trials = alternatives(&draft, &job);
            assert!(!trials.is_empty());
            let winner = trials
                .iter_mut()
                .find(|d| d.b.get(P(8, 5)).is_some() && d.b.get(P(8, 9)).is_some())
                .unwrap();
            for y in [5, 9] {
                let arm = winner.b.get(P(8, y)).unwrap();
                assert_eq!(arm.name, LONG);
                assert_eq!(arm.stroke().unwrap().drop.tile, P(8, 7));
            }
            crate::fabric::negotiated(
                &mut winner.b,
                winner.size,
                &winner.links,
                1,
                &BTreeMap::new(),
                &job,
            )
            .unwrap();
            let streams = Paths::new(&winner.b).streams();
            let at = winner.b.occ[&P(8, 7)];
            assert_eq!(streams[at][Lane::Left as usize], ["iron-plate"]);
            assert_eq!(streams[at][Lane::Right as usize], ["copper-plate"]);
        });
    }

    #[test]
    fn contact_domains_preserve_swing_points_for_all_rotations() {
        let (job, mut draft) = setup();
        draft.links.pop();
        let p = draft.links[0].to.p;
        let id = draft.b.occ[&p];
        for d in DIRS {
            draft.b.entities[id].d = d;
            draft.links[0].to.d = d;
            let s = Survey::contacts(&draft.b, draft.size, &draft.links, false).unwrap();
            let variants = arms(&s, &job, 0, None);
            assert!(!variants.is_empty());
            for variant in variants {
                let mut next = draft.clone();
                variant.install(&mut next).unwrap();
                let stroke = next
                    .b
                    .get(variant.arm.unwrap().site)
                    .unwrap()
                    .stroke()
                    .unwrap();
                assert_eq!(stroke.pickup.tile, variant.to.p);
                assert_eq!(stroke.drop.tile, p);
                assert_ne!(variant.to.d, d ^ 2);
                assert_eq!(variant.to.arrivals, 1 << variant.to.d);
            }
        }
    }

    #[test]
    fn a_transfer_requires_rate_headroom_and_a_free_receiver() {
        let (job, mut draft) = setup();
        for link in &mut draft.links {
            link.rate = 52.;
        }
        assert!(alternatives(&draft, &job).is_empty());
        for link in &mut draft.links {
            link.rate = 0.5;
        }
        assert!(!alternatives(&draft, &job).is_empty());
        draft.b.belt(P(7, 7), E).unwrap();
        assert!(alternatives(&draft, &job).is_empty());
    }

    #[test]
    fn the_rate_tracks_research_speed_and_item_stack_size() {
        let low = Job::parse(
            r#"{"spm":60,"inserter_capacity_level":0,"belt_stack_size":1}"#,
        )
        .unwrap();
        let tier = BeltTier::by_key("fast").unwrap();
        let rate = || inserters::transfer(LONG, "iron-plate", tier);
        assert!(rate() > 0.);
        assert!(low.inserters.scope(rate) < rate());
        assert!(inserters::transfer(LONG, "tank", tier) < rate());
        assert!(
            inserters::transfer(LONG, "iron-plate", BeltTier::by_key("basic").unwrap()) < rate()
        );
    }
}
