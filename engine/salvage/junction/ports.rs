//! Build the splitter network backwards from the occupied feed rows.
//! A prefix with zero net transfer separates two independent inlet groups.
//! Only rows joined by a transfer ever have to become adjacent.

use super::{allocation, Answer, Intake, Step};

#[derive(Clone)]
struct Path {
    rows: Vec<i32>,
    free: Vec<i32>,
    steps: Vec<(i32, Step)>,
    span: i32,
    travel: i32,
}

impl Path {
    fn place(&mut self, step: Step, top: i32) {
        let (a, z) = match step {
            Step::Bend(a, z) => {
                self.travel += (z - a).abs();
                (a.min(z), a.max(z))
            }
            Step::Split(a) => (a, a + 1),
        };
        let occupied = &mut self.free[(a - top) as usize..=(z - top) as usize];
        let x = *occupied.iter().max().unwrap();
        occupied.fill(x + 1);
        self.span = self.span.max(x + 1);
        self.steps.push((x, step));
    }

    fn transfer(mut self, i: usize, y: i32, top: i32) -> Self {
        for j in 0..2 {
            let source = y + j as i32;
            let target = self.rows[i + j];
            if source != target {
                self.place(Step::Bend(source, target), top);
            }
            self.rows[i + j] = source;
        }
        self.place(Step::Split(y), top);
        self
    }

    fn finish(self, m: i32) -> Intake {
        let ports = (0..m as usize)
            .map(|i| self.rows[(2 * i + 1) * self.rows.len() / (2 * m as usize)])
            .collect();
        let steps = self
            .steps
            .into_iter()
            .rev()
            .map(|(x, step)| (self.span - x, step))
            .collect();
        Intake {
            ports,
            steps,
            width: self.span + 1,
            distance: self.travel,
        }
    }
}

impl Intake {
    pub(super) fn from_outlets(slots: &[i32], m: i32) -> Answer<Self> {
        let compact = Self::best(slots, m)?;
        let mut splits = allocation(slots.len(), m as usize)?;
        splits.sort_unstable();
        let top = slots[0];
        let mut paths = vec![Path {
            rows: slots.to_vec(),
            free: vec![0; (slots[slots.len() - 1] - top + 1) as usize],
            steps: Vec::new(),
            span: 0,
            travel: 0,
        }];
        for (_, i) in splits.into_iter().rev() {
            let mut options = Vec::new();
            for path in paths {
                let a = path.rows[i];
                let z = path.rows[i + 1] - 1;
                // Anchoring to either end keeps one output straight. An
                // interior split can shorten both neighbouring transfers.
                if a < z {
                    options.push(path.clone().transfer(i, a, top));
                    if a + 1 < z {
                        options.push(path.clone().transfer(i, a + (z - a) / 2, top));
                    }
                }
                options.push(path.transfer(i, z, top));
            }
            options.sort_by_key(|p| (p.span, p.travel, p.steps.len()));
            options.truncate(slots.len());
            paths = options;
        }
        let mut best = compact;
        for path in paths {
            let score = |p: &Intake| (p.width, p.distance, p.steps.len());
            let other = path.finish(m);
            if score(&other) < score(&best) {
                best = other;
            }
        }
        Ok(best)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disconnected_banks_retain_local_inlets() -> Answer<()> {
        for pitch in 4..=14 {
            let slots = [0, 1, pitch, pitch + 1, 2 * pitch, 2 * pitch + 1];
            let natural = Intake::from_outlets(&slots, 4)?;
            let bank = Intake::best(&slots, 4)?;
            assert_eq!(natural.ports.len(), 4);
            assert_eq!(natural.ports[0], 0);
            assert_eq!(natural.ports[3], 2 * pitch + 1);
            assert!(natural.width <= bank.width);
            assert!(natural.distance < bank.distance);
            assert_eq!(natural.distance, 2 * (pitch - 2));
            assert_eq!(
                natural
                    .steps
                    .iter()
                    .filter(|(_, s)| matches!(s, Step::Split(_)))
                    .count(),
                4
            );
        }
        Ok(())
    }

    #[test]
    fn consecutive_transfers_retain_their_source_order() -> Answer<()> {
        for n in 1..=16 {
            let slots = (0..n).map(|i| -7 + i * 3 + 2 * (i / 2)).collect::<Vec<_>>();
            for m in 1..=n {
                let plan = Intake::from_outlets(&slots, m)?;
                let mut rows = plan.ports;
                for (_, s) in plan.steps {
                    match s {
                        Step::Bend(a, b) => {
                            let old = rows.iter().position(|&p| p == a).unwrap();
                            rows[old] = b;
                            assert!(rows.windows(2).all(|p| p[0] < p[1]));
                        }
                        Step::Split(a) => {
                            assert!(rows.contains(&a) || rows.contains(&(a + 1)));
                            rows.extend([a, a + 1]);
                            rows.sort_unstable();
                            rows.dedup();
                        }
                    }
                }
                assert_eq!(rows, slots);
            }
        }
        Ok(())
    }
}
