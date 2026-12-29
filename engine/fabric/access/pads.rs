//! Reopen a complete unbranched run around a service footprint. Both
//! boundary headings, belt tier, contacts, and observed paths stay fixed.
use super::*;

pub(crate) struct Corridors<'a> {
    base: &'a Board,
    size: P,
    pins: Contacts,
    runs: Vec<Segment>,
    owner: BTreeMap<P, usize>,
    bores: Bores,
}

impl<'a> Corridors<'a> {
    pub(crate) fn new(b: &'a Board) -> Option<Self> {
        let (lo, size) = b.bounds();
        if lo.0 < 0 || lo.1 < 0 || check_grid(size).is_err() {
            return None;
        }
        let pins = Contacts::new(b);
        let mut runs = vec![];
        let mut owner = BTreeMap::new();
        for &start in &pins.roots {
            let Some(run) = Segment::trace(b, &pins, start) else {
                continue;
            };
            let layer = level(run.kind).1;
            if run.freed.len() < 3
                || run.freed.iter().any(|&p| {
                    owner.contains_key(&p)
                        || b.get(p).is_none_or(|e| {
                            e.name != run.kind
                                && BeltTier::by_name(&e.name).is_none_or(|t| t.layer != layer)
                        })
                })
            {
                continue;
            }
            for &p in &run.freed {
                owner.insert(p, runs.len());
            }
            runs.push(run);
        }
        (!runs.is_empty()).then(|| Self {
            base: b,
            size,
            pins,
            runs,
            owner,
            bores: Bores::index(b),
        })
    }

    pub(crate) fn allows(&self, p: P) -> bool {
        self.owner.contains_key(&p)
    }

    pub(crate) fn avoid(&self, cuts: &BTreeSet<P>) -> Option<Board> {
        let mut ids = cuts
            .iter()
            .filter_map(|p| self.owner.get(p).copied())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return None;
        }
        ids.sort_by_key(|&i| self.runs[i].length);
        for pass in 0..if ids.len() > 1 { 2 } else { 1 } {
            if pass == 1 {
                ids.reverse();
            }
            let mut claimed = self.bores.clone();
            claimed.exclude(cuts);
            let mut edits = Vec::new();
            for &id in &ids {
                let run = &self.runs[id];
                let Some(edit) = run.avoid(self.base, &self.pins, self.size, &claimed) else {
                    break;
                };
                claimed.reserve(&edit);
                edits.push((run.clone(), edit));
            }
            if edits.len() != ids.len() {
                continue;
            }
            if let Some(next) = transaction::replace_runs(self.base, &edits, &self.pins) {
                return Some(next);
            }
        }
        None
    }
}
