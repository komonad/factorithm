//! Enumerate consecutive track incidences. A station between two tracks
//! may touch both. Opposing dischargers occupy distinct belt lanes.
use super::*;

#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(super) struct Assignment {
    pub tracks: Vec<Set>,
    pub band: Vec<usize>,
    pub height: Vec<i32>,
    pub price: i64,
}

impl Assignment {
    pub fn track(&self, item: usize) -> usize {
        self.tracks
            .iter()
            .position(|set| set & (1 << item) != 0)
            .unwrap()
    }
}

struct Search<'a> {
    model: &'a Model<'a>,
    result: Vec<Assignment>,
    tracks: Vec<Set>,
    domains: Vec<Vec<usize>>,
    band: Vec<usize>,
    visits: usize,
}

impl Search<'_> {
    fn visit(&mut self, remaining: Set) {
        if self.visits == 0 {
            return;
        }
        self.visits -= 1;
        if remaining == 0 {
            if self.tracks.first() > self.tracks.last() {
                return;
            }
            self.domains.clear();
            for r in &self.model.rows {
                let mut seen = self
                    .tracks
                    .iter()
                    .enumerate()
                    .filter(|&(_, set)| r.solid() & *set != 0)
                    .map(|(i, _)| i);
                self.domains.push(match (seen.next(), seen.next()) {
                    (None, None) => (0..=self.tracks.len()).collect(),
                    (Some(a), None) => vec![a, a + 1],
                    (Some(a), Some(b)) if a + 1 == b && seen.next().is_none() => vec![b],
                    _ => return,
                });
            }
            self.place(0);
            return;
        }
        // All open incidences must close on the very next track. Counting
        // their union also detects incompatible one-sided demands early.
        let frontier = self
            .model
            .rows
            .iter()
            .filter(|r| r.solid() & !remaining != 0)
            .fold(0, |all, r| all | (r.solid() & remaining));
        if frontier.count_ones() > 2
            || frontier.count_ones() == 2 && frontier & self.model.nonlocal != 0
        {
            return;
        }
        let loose = remaining & !self.model.nonlocal;
        for k in bits(remaining) {
            let first = 1 << k;
            let pairs = bits(loose)
                .filter(|&j| j > k && loose & first != 0)
                .map(|j| first | 1 << j)
                .filter(|&pair| {
                    self.model.rows.iter().all(|r| {
                        (r.output & pair).count_ones() < 2
                            && (r.output & pair == 0 || r.feed & pair == 0)
                    })
                });
            for track in pairs.chain([first]) {
                if self.visits == 0 {
                    return;
                }
                let rest = remaining & !track;
                if frontier & !track != 0 {
                    continue;
                }
                self.tracks.push(track);
                self.visit(rest);
                self.tracks.pop();
            }
        }
    }

    fn place(&mut self, i: usize) {
        if self.visits == 0 {
            return;
        }
        self.visits -= 1;
        if i == self.model.rows.len() {
            self.complete();
            return;
        }
        let row = &self.model.rows[i];
        for j in 0..self.domains[i].len() {
            if self.visits == 0 {
                return;
            }
            let slot = self.domains[i][j];
            // Identical service sites are interchangeable.
            if i > 0
                && matches!(row.site, Site::Burner)
                && matches!(self.model.rows[i - 1].site, Site::Burner)
                && slot < self.band[i - 1]
            {
                continue;
            }
            if row.output != 0
                && self.tracks.iter().any(|&t| {
                    t & row.output != 0
                        && bits(t)
                            .filter_map(|k| self.model.items[k].source)
                            .any(|donor| donor < i && self.band[donor] == slot)
                })
            {
                continue;
            }
            self.band.push(slot);
            self.place(i + 1);
            self.band.pop();
        }
    }

    fn complete(&mut self) {
        let n = self.tracks.len();
        let mut width = vec![0i32; n + 1];
        let mut height = vec![0; n + 1];
        for (i, (&slot, r)) in self.band.iter().zip(&self.model.rows).enumerate() {
            height[slot] = height[slot].max(r.size.1);
            width[slot] += r.width(r.pitch()) + 1 + self.model.extension(i).iter().sum::<i32>();
        }
        for (&slot, r) in self.band.iter().zip(&self.model.rows) {
            if slot > 0
                && slot < n
                && r.solid() & self.tracks[slot - 1] != 0
                && r.solid() & self.tracks[slot] != 0
                && height[slot] - r.size.1 > 4
            {
                return;
            }
        }
        let mut h = n as i32;
        for (slot, value) in height.iter_mut().enumerate() {
            let edges = i32::from(slot != 0) + i32::from(slot != n);
            if *value == 0 && edges == 2 {
                return;
            }
            if *value > 0 {
                *value += edges;
            }
            h += *value;
        }
        let span = width.iter().max().copied().unwrap_or_default();
        let mut price = i64::from(span) * i64::from(h);
        let mut fluid_rows = BTreeMap::<_, (usize, usize)>::new();
        for (&slot, r) in self.band.iter().zip(&self.model.rows) {
            for k in r.fluids.iter().copied().chain(r.valve.map(|v| v.0)) {
                let range = fluid_rows.entry(k).or_insert((slot, slot));
                range.0 = range.0.min(slot);
                range.1 = range.1.max(slot);
            }
        }
        for (_, (first, last)) in fluid_rows {
            price += i64::from(height[first..last].iter().sum::<i32>());
        }
        if let Some(w) = self.model.job.max_depth {
            price += i64::from((span - w).max(0)) * i64::from(h);
        }
        if let Some(y) = self.model.job.max_interface {
            price += i64::from((h - y).max(0)) * i64::from(span);
        }
        self.result.push(Assignment {
            tracks: self.tracks.clone(),
            band: self.band.clone(),
            height,
            price,
        });
    }
}

pub(super) fn alternatives(model: &Model<'_>) -> Vec<Assignment> {
    let mut solver = Search {
        model,
        result: vec![],
        tracks: vec![],
        domains: vec![],
        band: vec![],
        visits: 65536,
    };
    solver.visit((1 << model.items.len()) - 1);
    solver.result.sort_unstable_by_key(|t| t.price);
    solver.result
}
