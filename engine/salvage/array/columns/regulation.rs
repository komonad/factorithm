//! A feed has a finite inlet rate. Allocate complete speed modules after
//! nearby beacon sites are known, retaining the attainable inlet throughput.

use super::*;
use crate::salvage::Role;
use std::collections::BTreeMap;

struct Load {
    index: usize,
    order: usize,
    steps: Vec<f64>,
    arm_limit: f64,
    installed: usize,
}

impl Load {
    fn current(&self) -> f64 {
        self.steps[self.installed]
    }

    fn last(&self) -> f64 {
        *self.steps.last().unwrap()
    }
}

type Rails = BTreeMap<usize, (f64, Vec<Load>)>;

/// Every step buys one discrete module. Merge the monotone load curves
/// across all rails, paying attention to the fraction of each outlet used.
/// Leave fractional gains at the inlet limit until full steps are spent.
fn allocate(rails: &mut Rails, target: f64) -> f64 {
    let mut service = BTreeMap::new();
    let mut steps = Vec::new();
    let mut capacity = 0.;
    for (&id, (inlet, group)) in rails.iter() {
        let current = group.iter().map(Load::current).sum::<f64>();
        service.insert(id, current);
        capacity += current.min(*inlet);
        for (i, machine) in group.iter().enumerate() {
            for k in machine.installed + 1..machine.steps.len() {
                let value = machine.steps[k];
                if value <= machine.steps[k - 1] + EPS {
                    break;
                }
                steps.push((value / machine.arm_limit, value, machine.order, id, i, k));
            }
        }
    }
    steps.sort_by(|a, b| {
        a.0.total_cmp(&b.0)
            .then_with(|| a.1.total_cmp(&b.1))
            .then_with(|| b.2.cmp(&a.2))
    });
    for clip in [false, true] {
        for &(_, _, _, id, i, k) in &steps {
            if capacity + EPS >= target {
                return capacity;
            }
            let (inlet, group) = rails.get_mut(&id).unwrap();
            let load = &mut group[i];
            let used = service.get_mut(&id).unwrap();
            if load.installed + 1 != k || *used + EPS >= *inlet {
                continue;
            }
            let gain = load.steps[k] - load.current();
            if !clip && *used + gain > *inlet + EPS {
                continue;
            }
            load.installed = k;
            capacity += gain.min(*inlet - *used);
            *used += gain;
        }
    }
    capacity
}

pub(in crate::salvage) fn balance(b: &mut Board, op: &Process, job: &Job) -> Answer<Option<f64>> {
    let mut rails = Rails::new();
    let locked = job.speed_override(&op.recipe).is_some() || job.equipment.contains_key(&op.recipe);
    let mut station = op.clone();
    for (id, m) in b.entities.iter().enumerate() {
        let Some(Role::Rail {
            rail,
            order,
            inlet_s,
            arm_limit_s,
            ..
        }) = m.recovery.as_deref()
        else {
            continue;
        };
        if m.recipe != op.recipe {
            return Err("回收机的进料分组与配方不符".into());
        }
        let level = crate::towers::coverage_on(b, m.pos, m.size);
        let steps = (0..=op.speed)
            .map(|n| {
                station.speed = n;
                station.capacity(level).min(*arm_limit_s)
            })
            .collect();
        let row = rails.entry(*rail).or_insert_with(|| (*inlet_s, Vec::new()));
        row.1.push(Load {
            index: id,
            arm_limit: *arm_limit_s,
            order: *order,
            steps,
            installed: if locked { op.speed } else { 0 },
        });
    }
    if rails.is_empty() {
        return Ok(None);
    }
    let supply = rails
        .values()
        .map(|(inlet, g)| inlet.min(g.iter().map(Load::last).sum()))
        .sum::<f64>();
    let demand = job
        .floor
        .get("recovery_reserve")
        .and_then(|v| v.as_f64())
        .map(|margin| (op.runs_s * (1. + margin)).min(supply))
        .unwrap_or(supply);
    let capacity = allocate(&mut rails, demand);
    for (_, (_, group)) in rails {
        for load in group {
            let e = &mut b.entities[load.index];
            if load.installed != op.speed {
                if load.installed + op.prod == 0 {
                    e.attrs.as_object_mut().unwrap().remove("items");
                } else {
                    e.attrs["items"] = json!(modules(op.prod, load.installed + op.prod, 4));
                }
            }
            if let Role::Rail {
                capacity_s,
                installed,
                ..
            } = std::sync::Arc::make_mut(e.recovery.as_mut().unwrap())
            {
                *capacity_s = load.current();
                *installed = load.installed;
            }
        }
    }
    if capacity + EPS < op.runs_s {
        return Err("进料与出料臂可维持的回收速率不足".into());
    }
    Ok(Some(capacity))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(order: usize, base: f64) -> Load {
        Load {
            index: order,
            arm_limit: 12.,
            order,
            installed: 0,
            steps: (0..5).map(|v| base + v as f64 * 0.75).collect(),
        }
    }

    #[test]
    fn feeder_saturation_never_requires_a_faster_leading_machine() {
        let mut inlet = Rails::from([(
            0,
            (
                30.,
                vec![
                    row(0, 6.4),
                    row(1, 4.75),
                    row(2, 4.75),
                    row(3, 4.75),
                    row(4, 4.75),
                ],
            ),
        )]);
        assert_eq!(allocate(&mut inlet, 30.), 30.);
        let inlet = &inlet[&0].1;
        assert_eq!(inlet[0].installed, 0);
        assert!(inlet[4].installed >= inlet[1].installed);
        let mut locked = Rails::from([(0, (30., vec![row(0, 4.75), row(1, 4.75)]))]);
        assert_eq!(allocate(&mut locked, 30.), 15.5);
        assert!(locked[&0].1.iter().all(|m| m.installed == 4));
    }

    #[test]
    fn reserve_is_shared_across_independent_rails() {
        let mut fragile = row(0, 5.);
        fragile.arm_limit = 7.;
        let mut group = Rails::from([(0, (10., vec![fragile])), (1, (12., vec![row(0, 6.)]))]);
        assert_eq!(allocate(&mut group, 11.75), 11.75);
        assert_eq!(group[&0].1[0].installed, 0);
        assert_eq!(group[&1].1[0].installed, 1);
        let mut tight = Rails::from([(0, (5.1, vec![row(0, 5.)])), (1, (10., vec![row(0, 6.)]))]);
        assert_eq!(allocate(&mut tight, 11.75), 11.75);
        assert_eq!(tight[&0].1[0].installed, 0);
        assert_eq!(tight[&1].1[0].installed, 1);
    }
}
