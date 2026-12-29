//! A residual processor can share the back of a sorter if every pickup
//! excludes all downstream demands. Only independent, unboosted pairs
//! move upstream. At least one terminal pair must accept the entire mix.
use super::*;
use crate::salvage::{distribution::Blend, Role};
use std::collections::BTreeSet;

impl Layout {
    pub(in crate::salvage::overflow) fn upstream(
        &self,
        mix: &Blend,
        job: &Job,
        board: &mut Board,
        end: P,
    ) -> Option<(Board, Vec<Board>)> {
        let fixed = self.fixed_pairs().max(1);
        let width = self.bank.pose.size.0;
        let mut remaining = self.clone();
        let mut prefix = Board::default();
        let mut edge = end.0;
        let mut allocated = 0.;
        // The near face of the through belt is occupied by the selectors.
        // The straight section on the far face ends at the collector elbow.
        let mut left = end.0;
        while board.get(P(left - 1, end.1)).is_some_and(|e| {
            (e.name.ends_with("transport-belt") || e.name.ends_with("splitter")) && e.d == E
        }) {
            left -= 1;
        }
        let max_filters = job.rules().inserters[BULK].filters;
        while remaining.bank.pairs > fixed && edge - left >= width {
            let origin = P(edge - width, end.1);
            let intake = *remaining.bank.pickups.last()?;
            let mut taps = self.bank.pickups(false, intake.arms);
            let first = origin + P(taps.next()?, 0);
            if !self.bank.pickups(false, intake.arms).all(|x| {
                let p = origin + P(x, 0);
                board.get(p).is_some_and(|e| e.name.ends_with("transport-belt")
                    && e.d == E && board.bend(e).is_none())
            }) {
                edge -= 1;
                continue;
            }
            let mut protect = BTreeSet::new();
            for e in &board.entities {
                if let Some(Role::Tap { item, kind, .. }) = e.recovery.as_deref() {
                    let pin = match *kind {
                        "priority" => e.pos + P(2, -2),
                        "filter" => e.pos + P(1, -2),
                        _ => e.pos,
                    };
                    if pin.1 == end.1 - 2 && pin.0 >= first.0 {
                        protect.insert(item.as_str());
                    }
                }
            }
            for stage in &self.stages {
                protect.extend(stage.fresh.keys().map(String::as_str));
            }
            let eligible = mix.available.iter().filter(|(k, _)| !protect.contains(k.as_str()))
                .map(|(k, q)| (k.clone(), *q)).collect::<Rates>();
            // Earlier positions can only have a smaller eligible set.
            if eligible.values().sum::<f64>() + EPS < allocated + intake.feed_s {
                break;
            }
            let (mode, names) = if protect.len() <= max_filters {
                ("blacklist", protect.into_iter().collect::<Vec<_>>())
            } else if eligible.len() <= max_filters {
                ("whitelist", eligible.keys().map(String::as_str).collect())
            } else {
                break;
            };
            let mut unit = Board::default();
            job.quality.build(job.modules, || {
                self.bank.pair(&mut unit, origin, false, &eligible, intake)
            }).ok()?;
            if unit.occ.keys().any(|p| board.get(*p).is_some() || board.reserved.contains(p)) {
                edge -= 1;
                continue;
            }
            let filters = names.iter().enumerate().map(|(i, name)| {
                json!({"index": i+1, "name":name, "quality":"normal", "comparator":"="})
            }).collect::<Vec<_>>();
            for x in self.bank.pickups(false, intake.arms) {
                let index = *unit.occ.get(&(origin + P(x, 1)))?;
                let arm = &mut unit.entities[index];
                if !filters.is_empty() {
                    arm.attrs["use_filters"] = json!(true);
                    arm.attrs["filter_mode"] = json!(mode);
                    arm.attrs["filters"] = json!(filters);
                }
            }
            prefix.append(&unit, P::default()).ok()?;
            remaining.bank.pairs -= 1;
            remaining.bank.pickups.pop();
            allocated += intake.feed_s;
            edge = origin.0;
        }
        if remaining.bank.pairs == self.bank.pairs { return None; }
        let mut tail = Board::default();
        job.quality.build(job.modules, || {
            remaining.build(&mut tail, P::default(), &mix.peak)
        }).ok()?;
        let variants = remaining.flanks(job, &mix.peak);
        board.append(&prefix, P::default()).ok()?;
        Some((tail, variants))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::salvage::sorting::{Mode, Sorter};

    #[test]
    fn intake_reserves_only_materials_still_needed_downstream() -> Answer<()> {
        let job = Job::parse(r#"{"surface":"fulgora","beacons":false,"inserters":["bulk-inserter"],
            "quality":{"machines":"normal","modules":"normal","inserters":"normal"}}"#)?;
        let rates = Rates::from([
            ("iron-gear-wheel".to_owned(), 7.),
            ("concrete".to_owned(), 5.),
            ("ice".to_owned(), 1.),
            ("stone".to_owned(), 1.),
        ]);
        job.inserters.scope(|| job.quality.build(job.modules, || {
            let mut bank = Bank::plan(&rates, &job)?;
            bank.assign(&rates, &job, 5);
            assert!(bank.pairs >= 2);
            let layout = Layout { bank, stages: vec![] };
            let mut sorter = Sorter::default();
            sorter.add(Mode::Parallel, "ice", 1., 0.1, false);
            sorter.add(Mode::Parallel, "stone", 1., 0.1, false);
            let mut b = Board::default();
            for x in 0..5 {
                b.belt(P(x,0),E)?;
            }
            let end = sorter.place(&mut b, P(5,0), N, &mut Default::default())?;
            let (tail, _) = layout.upstream(&Blend::new(&rates, &rates), &job, &mut b, end).unwrap();
            let mut moved = 0;
            for arm in &b.entities {
                if arm.name == BULK && arm.pos.1 == 1 && arm.d == N {
                    moved += 1;
                    assert!(!crate::inserters::permits(arm, "stone"));
                    assert!(crate::inserters::permits(arm, "concrete"));
                    assert!(arm.attrs["control_behavior"]["circuit_enabled"] == true);
                }
            }
            assert!(moved >= 1);
            let pairs = b.entities.iter().chain(&tail.entities)
                .filter(|e| e.name == RECYCLER).count();
            assert_eq!(pairs as i32, 2 * layout.bank.pairs);
            assert!(tail.entities.iter().any(|e| e.name == RECYCLER));
            Ok(())
        }))
    }
}
