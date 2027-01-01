//! Production and electric load share a coverage profile. LP bounds use the
//! allowed end of the profile, placement chooses discrete populations and
//! the final board determines the realized rate of each installed device.
use super::devices::consumption;
use super::*;
use crate::board::{Board, Entity};

#[derive(Clone, Debug)]
pub(crate) struct Profile {
    pub capacity: Vec<f64>,
    pub watts: Vec<f64>,
    pub limit: usize,
}

impl Column {
    pub(super) fn profile(&mut self, job: &Job, device: &Device, base: &Q) -> Answer<()> {
        let db = job.rules();
        let spec = &self.spec;
        let supported = !device.burner
            && device.slots > 0
            && matches!(device.kind.as_str(), "mining-drill" | "lab" | "rocket-silo");
        let allowed = if job.beacons && supported {
            db.beacon.profile.len()
        } else {
            0
        };
        if spec.towers.is_some_and(|n| n > allowed) {
            return Err(format!("{} 插件塔覆盖上限为 {allowed}", self.id));
        }
        if allowed == 0 {
            return Ok(());
        }
        let bound = job
            .design
            .get("device_towers")
            .map(|v| {
                v.as_u64()
                    .filter(|&k| k <= db.beacon.profile.len() as u64)
                    .ok_or("device_towers 需要有效的插件塔数")
            })
            .transpose()?;
        let default = bound.map_or(job.towers, |v| job.towers.min(v as usize));
        // With no requested rate the bare census defines the target.
        let census = if self.role == "sink" {
            spec.per_min.is_none()
        } else {
            job.per_min.is_empty() && job.power_mw.is_none() && job.sinks.is_empty()
        };
        let limit = spec.towers.unwrap_or(if census { 0 } else { default });
        let mut capacity = Vec::new();
        let mut watts = Vec::new();
        let launch = self.details["minimum_launch_ticks"]
            .as_u64()
            .map(|n| whole(60) / whole(n));
        let mut maximum = self.capacity.clone();
        for k in 0..=allowed {
            let transmitted = db.transmission(k, job.quality.beacons);
            let speed = job.modules.speed_factor(
                db,
                spec.productivity_modules,
                spec.speed_modules,
                transmitted,
            );
            let rated = if k == 0 {
                self.capacity.clone()
            } else {
                let rate = &self.capacity * decimal(speed) / base;
                if let Some(bound) = &launch {
                    rate.min(bound.clone())
                } else {
                    rate
                }
            };
            if k == limit {
                maximum = rated.clone()
            }
            capacity.push(scalar(&rated));
            let use_factor = consumption(
                job,
                spec.productivity_modules,
                spec.speed_modules,
                transmitted,
            );
            watts.push(device.electric_w(self.quality, use_factor));
        }
        self.capacity = maximum;
        self.profile = Some(Profile {
            capacity,
            watts,
            limit,
        });
        Ok(())
    }

    pub(super) fn population(&self, rate: &Q) -> (u64, usize) {
        let minimum = || {
            self.spec
                .count
                .map(u64::from)
                .unwrap_or_else(|| rounded_up(&(rate / &self.capacity)))
        };
        let Some(profile) = self.profile.as_ref() else {
            return (minimum(), 0);
        };
        let db = crate::catalog::data();
        let device = &data().devices[&self.spec.entity];
        let side = device.width.min(device.height).max(1) as u64;
        let reach = 2 * db.beacon.reach as u64 + 3;
        // Count non-overlapping rows whose footprints can intersect the
        // broadcast square. Fixed-point power uses the actual shared pads.
        let bound = ((reach + side - 1).div_ceil(side).pow(2) - 1).max(1);
        if self.spec.towers.is_some() {
            let n = minimum();
            let k = (0..=profile.limit)
                .find(|&k| n as f64 * profile.capacity[k] + crate::plan::EPS >= scalar(rate))
                .unwrap_or(profile.limit);
            return (n, k);
        }
        let mut options = Vec::new();
        for k in 0..=profile.limit {
            let speed = profile.capacity[k];
            let needed = (scalar(rate) / speed - 1e-10).ceil().max(1.) as u64;
            let n = self.spec.count.map_or(needed, u64::from);
            if n < needed {
                continue;
            }
            let towers = (k as u64).max(n.saturating_mul(k as u64).div_ceil(bound));
            let area = n
                .saturating_mul(side * side)
                .saturating_add(towers.saturating_mul(9));
            options.push((area, towers, k, n));
        }
        options
            .into_iter()
            .min()
            .map(|(_, _, k, n)| (n, k))
            .unwrap_or_else(|| (minimum(), profile.limit))
    }
}

impl Node {
    pub(crate) fn required_at(&self, e: &Entity) -> f64 {
        let fraction = e.attrs["tags"]["assigned_share"]
            .as_f64()
            .unwrap_or(1. / f64::from(self.count));
        self.rate_s * fraction
    }
    pub(crate) fn coverage_required(&self) -> bool {
        self.profile
            .as_ref()
            .is_some_and(|p| self.capacity_s > p.capacity[0] + crate::plan::EPS)
    }
}

pub(crate) fn installed(b: &Board, plan: &mut super::super::Plan) -> Answer<()> {
    for n in &mut plan.nodes {
        let Some(p) = &n.profile else { continue };
        let mut capacities = Vec::new();
        let mut towers = Vec::new();
        let mut watts = 0.;
        for e in b
            .entities
            .iter()
            .filter(|e| e.attrs["tags"]["factorithm_node"] == n.id)
        {
            let k = crate::towers::coverage_on(b, e.pos, e.size);
            let level = k.min(p.capacity.len() - 1);
            let q = p.capacity[level];
            let required = n.required_at(e);
            if required > q + crate::plan::EPS {
                return Err(format!(
                    "{} {:?} 插件塔覆盖 {k} 座，产能 {q:.6}/s 低于需求 {required:.6}/s",
                    n.entity, e.pos
                ));
            }
            capacities.push(q);
            towers.push(k);
            watts += p.watts[level];
        }
        let total = capacities.iter().sum::<f64>();
        if capacities.len() != n.count as usize || total + crate::plan::EPS < n.rate_s {
            return Err(format!("{} 设备产能与计划不符", n.id));
        }
        n.capacity_s = total / f64::from(n.count);
        n.utilization = n.rate_s / total;
        n.load_mw = watts / 1e6;
        n.details["coverage"] = json!(towers);
        n.details["installed_capacity_s"] = json!(total);
        n.details["unit_capacities_s"] = json!(capacities);
        n.update_limits();
    }
    Ok(())
}

impl Node {
    pub(super) fn update_limits(&mut self) {
        if let Some(k) = self.details["productivity_factor"].as_f64() {
            if self.entity == "lab" || self.entity == "biolab" {
                self.details["cycles_s_per_device"] = json!(self.capacity_s / k);
            }
        }
    }
}
