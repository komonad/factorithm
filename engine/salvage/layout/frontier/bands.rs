//! Reconsider the number of manufacturing rows after the collector takes
//! ownership of local processors. The shelf widths and beacon clearances
//! follow the remaining production cells and the assembled supply board.
use super::*;

pub(super) fn profile(columns: &Value) -> usize {
    let selected = columns["separation"].as_object();
    let converted = selected
        .into_iter()
        .flat_map(|m| m.values())
        .filter(|v| *v == "processor" || *v == "extract")
        .count();
    2 * converted + usize::from(selected.is_some_and(|m| m.values().any(|v| v == "through")))
}

fn alternatives(widths: &[i32], rack: P, height: i32, pad: i32) -> Vec<usize> {
    let total = widths.iter().map(|&v| i64::from(v)).sum::<i64>();
    let longest = widths.iter().max().copied().unwrap_or(0);
    let mut spans = Vec::new();
    let mut edge = i64::MAX;
    for n in 1..=widths.len() as i64 {
        let projected = (total + n - 1) / n + 8;
        let bound = projected.max(i64::from(longest + 8)).max(i64::from(rack.0));
        if bound >= edge {
            break;
        }
        let depth = i64::from(rack.1) + n * i64::from(height + pad);
        spans.push((depth * bound, n as usize));
        edge = bound;
        if bound <= i64::from(rack.0) {
            break;
        }
    }
    spans.sort_unstable();
    spans.into_iter().take(2).map(|(_, n)| n).collect()
}

impl Screen {
    pub(super) fn bands(&mut self, plan: &Plan, trial: usize) -> Value {
        let mut roots = BTreeMap::<(bool, usize, bool), Leader>::new();
        for leader in self.best.values() {
            let (_, job, _) = leader;
            let c = &job.floor["recovery_columns"];
            if c["output_arms"] == true || c["shared_tail"] == true {
                continue;
            }
            let key = (
                super::super::super::joint(job),
                profile(c),
                c["matrix"] == true,
            );
            if roots.get(&key).is_none_or(|l| leader.0 < l.0) {
                roots.insert(key, leader.clone());
            }
        }
        let start = self.tested;
        let reached = self.projected;
        let mut profiles = BTreeMap::<usize, usize>::new();
        for (_, job, space) in roots.into_values() {
            let Ok((local, mut graph, plant)) = assembly(&job, plan, trial, false) else {
                continue;
            };
            if attach(&plant, &mut graph, &local, false).is_err() {
                continue;
            }
            let mut dims = graph
                .blocks
                .iter()
                .filter(|b| !matches!(b.kind, "fork" | "join" | "goal"))
                .map(|b| b.cell.size)
                .collect::<Vec<_>>();
            if dims.len() < 2 {
                continue;
            }
            dims.sort_by_key(|p| p.1);
            let rows = dims.iter().map(|p| p.0).collect::<Vec<_>>();
            let height = dims[dims.len() / 2].1;
            let pad = if job.beacons {
                crate::board::dimensions(crate::board::BEACON, N).0
            } else {
                1
            };
            let rack = plant.sources().size + P(3, 0);
            let margin = plant.net.reserve_fraction(job.seconds as u64).min(0.5);
            for n in alternatives(&rows, rack, height, pad) {
                let mut target = job.clone();
                let f = &mut target.floor;
                f.insert("rows".into(), json!(n));
                f.insert("recovery_capacity".into(), json!("envelope"));
                f.insert("flow_rows".into(), json!(n > 1));
                f.insert("span_supply".into(), json!(true));
                if job.expected && job.beacons {
                    target
                        .allocation
                        .entry("reserve_margin".into())
                        .or_insert(json!(margin));
                }
                let mut settings = Vec::new();
                for gap in 0..=1 {
                    for border in [space.border, pad.saturating_sub(1)] {
                        for ordered in [false, true] {
                            let option = Space {
                                gap,
                                border,
                                ordered,
                                aisle: pad,
                                overlap: 0,
                            };
                            if !settings.contains(&option) {
                                settings.push(option);
                            }
                        }
                    }
                }
                let before = self.projected;
                self.evaluate(plan, target, trial, settings.into_iter(), None);
                *profiles.entry(n).or_default() += self.projected - before;
            }
        }
        json!({"tested":self.tested-start,"projected":self.projected-reached,"rows":profiles})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn the_width_of_the_supply_board_changes_the_row_domain() {
        let cells = [5; 12];
        assert_eq!(alternatives(&cells, P(69, 24), 8, 3), [1]);
        let rows = alternatives(&cells, P(35, 24), 8, 3);
        assert_eq!(rows[0], 2);
        assert!(rows.contains(&3));
        assert!(alternatives(&[], P(35, 24), 8, 3).is_empty());
    }
}
