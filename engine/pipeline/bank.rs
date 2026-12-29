//! Parallel pumps share an intake and a discharge manifold. Both leads must
//! be independently routable; one surface contact between them defeats the cut.
use super::route::{Field, Step};
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Site {
    origin: P,
    d: u8,
    count: i32,
}

impl Site {
    fn tap(self, i: i32, k: i32) -> P {
        let along = if self.d.is_multiple_of(2) { E } else { S };
        self.origin.step(along, i).step(self.d, k)
    }
    fn fits(self, m: &Field) -> bool {
        (0..self.count).all(|i| (0..4).all(|k| m.fits(self.tap(i, k), k as usize)))
    }
    fn connect(self, m: &Field, first: usize) -> Option<Vec<Step>> {
        let mut work = m.clone();
        for i in 0..self.count {
            for k in 0..4 {
                work.occupy(self.tap(i, k), k as usize)
            }
        }
        let mut steps = Vec::new();
        for side in [first, 1 - first] {
            let pts = (0..self.count)
                .map(|i| self.tap(i, 3 * side as i32))
                .collect::<Vec<_>>();
            steps.extend(work.connect(&pts, side)?);
        }
        Some(steps)
    }
    fn place(self, b: &mut Board, name: &str, steps: Vec<Step>) -> Answer<()> {
        for i in 0..self.count {
            b.pipe(self.tap(i, 0), name)?;
            let p = self.tap(i, 1).max(self.tap(i, 2));
            pump(b, p, self.d, name)?;
            b.pipe(self.tap(i, 3), name)?;
        }
        for s in steps {
            s.place(b, name)?;
        }
        Ok(())
    }
}

// A new row must be covered by the already connected roboports. The main
// construction pass places ports after routing when none are preallocated.
fn covered(ports: &[P], size: P, y: i32) -> bool {
    let mut end = 0;
    for &P(x, v) in ports {
        if v - 55 <= y && y < v + 55 && x - 55 <= end {
            end = end.max(x + 55)
        }
    }
    end >= size.0 || ports.is_empty()
}

fn range(b: &Board, size: P, job: &Job) -> (P, P) {
    let mut ports = b
        .entities
        .iter()
        .filter(|e| e.name == "roboport")
        .map(|e| e.pos)
        .collect::<Vec<_>>();
    ports.sort_unstable();
    let (a, z) = b.bounds();
    let top = a.1.min(0);
    let bottom = z.1.max(size.1);
    let max = job
        .constraints
        .get("max_interface_width")
        .and_then(|v| v.as_i64())
        .and_then(|w| i32::try_from(w).ok())
        .unwrap_or(size.1 + 6);
    let slack = (max - (bottom - top)).clamp(0, 6);
    let up = (1..=slack)
        .take_while(|&n| covered(&ports, size, top - n))
        .last()
        .unwrap_or(0);
    let down = (1..=slack)
        .take_while(|&n| covered(&ports, size, bottom + n - 1))
        .last()
        .unwrap_or(0);
    (P(1, top - up), P(size.0 - 1, bottom + down))
}

fn stations(m: &Field, size: P, cut: &Cut) -> Vec<Site> {
    let count = (cut.flow / PUMP_RATE).ceil() as i32;
    if count > LIMIT {
        return Vec::new();
    }
    let mut scores = Vec::new();
    for origin in rect(m.lo, m.hi) {
        if !m.fits(origin, 0) {
            continue;
        }
        for d in [N, E, S, W] {
            let site = Site { origin, d, count };
            if !site.fits(m) {
                continue;
            }
            let z = site.tap(count - 1, 3);
            let extra = (-origin.1.min(z.1)).max(0) + (origin.1.max(z.1) + 1 - size.1).max(0);
            let a = site.tap(count / 2, 0);
            let q = site.tap(count / 2, 3);
            let score = a.distance(cut.pair[0]) + q.distance(cut.pair[1]) + extra * 14;
            scores.push((score, site));
        }
    }
    scores.sort_unstable();
    scores.into_iter().take(60).map(|(_, s)| s).collect()
}

pub(super) fn install(
    b: &mut Board,
    g: &Graph,
    size: P,
    job: &Job,
    supply: &Supply,
    nodes: &Points,
) -> Answer<()> {
    let candidates = cutsets(b, g, nodes, supply, true);
    let (lo, hi) = range(b, size, job);
    let (a, z) = b.bounds();
    let original = (P(1, a.1.min(0)), P(size.0 - 1, z.1.max(size.1)));
    let mut windows = vec![original];
    if (lo, hi) != original {
        windows.push((lo, hi));
    }
    for (lo, hi) in windows {
        for cut in candidates.iter().take(5) {
            let head = g.flood(*supply.feeds.first().unwrap(), &cut.pair);
            let tail = nodes
                .difference(&head)
                .filter(|p| !cut.pair.contains(p))
                .copied()
                .collect::<Points>();
            let m = Field::new(b, lo, hi, [&head, &tail], supply, cut.pair);
            let sites = stations(&m, size, cut);

            for site in sites {
                let Some(path) = site.connect(&m, 1).or_else(|| site.connect(&m, 0)) else {
                    continue;
                };
                let mut next = b.clone();
                remove(&mut next, cut.pair);
                site.place(&mut next, &supply.name, path)?;
                let (a, z) = next.bounds();
                if let Some(w) = job
                    .constraints
                    .get("max_interface_width")
                    .and_then(|v| v.as_f64())
                {
                    if (z.1 - a.1) as f64 > w {
                        continue;
                    }
                }
                let graph = Graph::read(&next)?;
                let parts = [site.tap(0, 0), site.tap(0, 3)].map(|p| graph.flood(p, &[]));
                if !head.is_subset(&parts[0])
                    || !tail.is_subset(&parts[1])
                    || !parts[0].is_disjoint(&parts[1])
                    || parts.iter().any(|group| graph.bounds(group).extent() > LIMIT)
                {
                    continue;
                }
                *b = next;
                return Ok(());
            }
        }
    }
    Err(format!(
        "{} 超过 {LIMIT} 格且缺少可布线的加压泵站",
        supply.name
    ))
}
