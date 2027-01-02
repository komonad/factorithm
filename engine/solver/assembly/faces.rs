//! Straight parallel tracks beside a bank. A hand centered one tile
//! outside a 3×3 machine may land one tile inside it. A longer hand can
//! also stand beyond a near belt and reach over that belt.
use super::*;
use serde::Serialize;

#[derive(Clone, Debug)]
pub(super) struct Cargo {
    pub item: String,
    pub rate: f64,
    pub feed: bool,
}
#[derive(Clone, Copy, Debug)]
pub(super) struct Contact {
    pub side: u8,
    pub track: i32,
    pub base: i32,
    pub hand: Hand,
    pub count: usize,
}
#[derive(Clone, Debug)]
pub(super) struct Track {
    pub cargo: Vec<Cargo>,
    pub contact: Contact,
}

/// The shared discharge track separates the two banks. All hardware on
/// its side stays between the discharge and the machine. The other face
/// can carry inputs independently of its neighbor.
pub(super) fn exposed(tracks:&[Track], side:u8)->bool {
    let Some(out)=tracks.iter().find(|t|!t.cargo[0].feed) else {return false;};
    out.contact.side==side && tracks.iter().all(|t|{
        t.contact.side!=side || t.contact.track<=out.contact.track
    })
}

pub(super) fn depth(tracks:&[Track], side:u8)->i32 {
    tracks.iter().filter(|r| r.contact.side==side)
        .map(|r|r.contact.track).max().unwrap_or(0)
}

#[derive(Serialize, Default)]
pub(super) struct Stats {
    pub groupings: u64,
    pub contacts: u64,
    pub collisions: u64,
    pub discharge_limited:u64,
    pub insufficient_slots: u64,
    pub admitted: u64,
    pub same_face: u64,
    pub exposed_outlet: u64,
    pub opposite_feeds: u64,
    pub reach_over_belt: u64,
    pub offset_hand: u64,
    pub minimum_depth: Option<i32>,
}

pub(super) struct Domain<'a> {
    pub work: Vec<Cargo>,
    hands: &'a [Hand],
    count: usize,
    pub width: i32,
    pub height:i32,
}

impl<'a> Domain<'a> {
    pub fn new(op: &Process, hands: &'a [Hand], count: usize) -> Self {
        let P(width,height)=data().machines[&op.machine].size_at(N);
        let work = [(&op.inputs, true), (&op.outputs, false)]
            .into_iter()
            .flat_map(|(items, feed)| {
                items
                    .iter()
                    .filter(|(k, _)| !data().is_fluid(k))
                    .map(move |(k, &n)| Cargo {
                        item: k.clone(),
                        rate: n * op.runs_s,
                        feed,
                    })
            })
            .collect();
        Self {
            work,
            hands,
            count,
            width,height,
        }
    }

    pub(super) fn choices(&self, cargo: &[Cargo],stats:&mut Stats) -> Vec<Contact> {
        let mut result = vec![];
        for &hand in self.hands {
            if cargo.iter().any(|c|!c.feed && c.rate>inserters::discharge_lane(hand.name,&c.item)+EPS) {
                stats.discharge_limited+=1;
                continue;
            }
            let duty = cargo
                .iter()
                .map(|c| {
                    let rate = inserters::belt_service(
                        hand.name,
                        &c.item,
                        c.feed,
                        inserters::hand_capacity(hand.name).min(data().stack(&c.item)),
                    );
                    if rate <= EPS {
                        return f64::INFINITY;
                    }
                    c.rate / self.count as f64 / rate
                })
                .sum::<f64>();
            let count = ((duty - EPS).ceil() as usize).max(1);
            if count > self.width as usize {
                continue;
            }
            for base in 1..=hand.reach {
                if hand.reach - base >= self.height {
                    continue;
                }
                for side in [N, S] {
                    result.push(Contact {
                        side,
                        base,
                        hand,
                        track: base + hand.reach,
                        count,
                    });
                }
            }
        }
        result
    }
    pub fn enumerate(&mut self, mut visit: impl FnMut(&[Track])) -> Stats {
        let mut stats = Stats::default();
        if !self.work.is_empty() {
            self.partition(&self.work, &mut vec![], &mut stats, &mut visit);
        }
        stats
    }
    fn partition(
        &self,
        remaining: &[Cargo],
        parts: &mut Vec<Vec<Cargo>>,
        stats: &mut Stats,
        visit: &mut impl FnMut(&[Track]),
    ) {
        let Some((first, other)) = remaining.split_first() else {
            stats.groupings += 1;
            let options = parts.iter().map(|c| self.choices(c,stats)).collect::<Vec<_>>();
            self.place(parts, &options, &mut Vec::new(), stats, visit);
            return;
        };
        let cap = |c: &Cargo| data().belt_rate(&c.item);
        // Identical dischargers on one side all land on the same lane.
        let load = if first.feed {
            first.rate
        } else {
            2. * first.rate
        };
        if load <= cap(first) + EPS {
            parts.push(vec![first.clone()]);
            self.partition(other, parts, stats, visit);
            parts.pop();
        }
        if first.feed && first.rate <= cap(first) * 0.5 + EPS {
            for (i, q) in other.iter().enumerate() {
                if !q.feed || q.rate > cap(q) * 0.5 + EPS {
                    continue;
                }
                let mut rest = other.to_vec();
                let next = rest.remove(i);
                parts.push(vec![first.clone(), next]);
                self.partition(&rest, parts, stats, visit);
                parts.pop();
            }
        }
    }
    fn place(
        &self,
        parts: &[Vec<Cargo>],
        options: &[Vec<Contact>],
        current: &mut Vec<Track>,
        stats: &mut Stats,
        visit: &mut impl FnMut(&[Track]),
    ) {
        let i = current.len();
        if i == parts.len() {
            let height=self.height+depth(current,N)+depth(current,S);
            if [N,S].into_iter().any(|d|exposed(current,d)){
                stats.exposed_outlet+=1;
                stats.opposite_feeds+=u64::from(current.iter().any(|t|t.contact.side!=current[0].contact.side));
            }
            stats.admitted += 1;
            stats.minimum_depth = Some(stats.minimum_depth.map_or(height, |n| n.min(height)));
            stats.same_face += u64::from(
                current
                    .iter()
                    .all(|r| r.contact.side == current[0].contact.side),
            );
            stats.offset_hand += u64::from(current.iter().any(|r| r.contact.base > 1));
            stats.reach_over_belt += u64::from(current.iter().any(|t| {
                current.iter().any(|r| {
                    r.contact.side == t.contact.side
                        && r.contact.track < t.contact.track
                        && r.contact.track > t.contact.base
                })
            }));
            visit(current);
            return;
        }
        for &c in &options[i] {
            stats.contacts += 1;
            let mut slots = c.count;
            let mut collision = false;
            for t in current
                .iter()
                .map(|x| x.contact)
                .filter(|x| x.side == c.side)
            {
                if c.track == t.track || c.base == t.track || t.base == c.track {
                    collision = true;
                    break;
                }
                if c.base == t.base {
                    slots += t.count;
                }
            }
            if collision {
                stats.collisions += 1;
                continue;
            }
            if slots > self.width as usize {
                stats.insufficient_slots += 1;
                continue;
            }
            current.push(Track {
                cargo: parts[i].clone(),
                contact: c,
            });
            self.place(parts, options, current, stats, visit);
            current.pop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{STACK,BULK};
    #[test]
    fn multilayer_discharge_depends_on_the_placing_hand(){
        let hands=super::super::hands();
        let domain=Domain{work:vec![],hands:&hands,count:64,width:3,height:3};
        let options=|feed,rate|domain.choices(&[Cargo{item:"iron-plate".into(),rate,feed}],&mut Stats::default())
            .into_iter().map(|c|c.hand.name).collect::<std::collections::BTreeSet<_>>();
        let full=options(false,120.);
        assert_eq!(full,[STACK].into_iter().collect());
        for name in [inserters::LONG,BULK] {
            assert!(options(false,30.).contains(name));
            assert!(!options(false,30.01).contains(name));
            assert!(options(true,120.).contains(name));
        }
        assert!(options(false,120.01).is_empty());
    }
}
