//! Energy flows use MW (MJ/s). Steam retains a single supply temperature per network.
use super::{
    devices::{consumption, fuel},
    *,
};
use crate::plan::balance::Ledger;

#[derive(Clone, Debug, Serialize)]
pub struct Power {
    pub target_mw: f64,
    pub internal_mw: f64,
    pub gross_mw: f64,
    pub peak_mw: f64,
    pub mean_mw: f64,
    pub net_mw: f64,
    pub storage_mj: f64,
    pub required_storage_mj: f64,
    pub cycle_s: f64,
}

pub(super) fn complete(job: &Job, site: &str, specs: &mut Vec<Spec>) -> Answer<Option<f64>> {
    let mut has = specs
        .iter()
        .map(|s| s.entity.clone())
        .collect::<BTreeSet<_>>();
    let add = |name: &str, specs: &mut Vec<Spec>, has: &mut BTreeSet<String>| {
        if has.insert(name.into()) {
            specs.push(Spec {
                entity: name.into(),
                ..Default::default()
            });
        }
    };
    if has.contains("nuclear-reactor") || has.contains("heating-tower") {
        add("heat-exchanger", specs, &mut has);
    }
    let external = |k: &str| job.raw.as_ref().is_some_and(|r| r.iter().any(|v| v == k));
    if job.power_mw.is_some()
        && !has.contains("steam-engine")
        && !has.contains("steam-turbine")
        && !has.contains("solar-panel")
    {
        if has.contains("heat-exchanger") {
            add("steam-turbine", specs, &mut has)
        } else if has.contains("boiler") || external("steam") {
            add("steam-engine", specs, &mut has)
        } else {
            add("solar-panel", specs, &mut has)
        }
    }
    if has.contains("heat-exchanger")
        && !has.contains("nuclear-reactor")
        && !has.contains("heating-tower")
    {
        return Err("换热器需要热源 nuclear-reactor 或 heating-tower".into());
    }
    if (has.contains("steam-engine") || has.contains("steam-turbine"))
        && !has.contains("heat-exchanger")
        && !external("steam")
        && !job.recipes.contains_key("steam")
    {
        add("boiler", specs, &mut has);
    }
    if has.contains("boiler") && has.contains("heat-exchanger") {
        return Err("同一蒸汽管网只能有一种供汽温度".into());
    }
    let heater = ["boiler", "heat-exchanger"]
        .into_iter()
        .find(|&k| has.contains(k));
    if heater.is_some()
        && !external("water")
        && !job.recipes.contains_key("water")
        && data().shore.get(site).is_some_and(|s| s.fluid == "water")
    {
        add("offshore-pump", specs, &mut has)
    }
    let mut supply = heater.map(|name| data().devices[name].target_temperature);
    for s in specs {
        if let Some(t) = s.temperature {
            if supply.replace(t).is_some_and(|other| other != t) {
                return Err("发电机的蒸汽温度与供汽管网不符".into());
            }
        }
    }
    Ok(supply)
}

fn steam_energy(temperature: f64) -> Q {
    let steam = &data().power["steam"];
    (decimal(temperature) - decimal(steam["temperature"].as_f64().unwrap()))
        * decimal(steam["joules_per_degree"].as_f64().unwrap())
        / whole(1_000_000)
}

impl Column {
    pub(super) fn energy(
        &mut self,
        job: &Job,
        site: &str,
        d: &Device,
        supply: Option<f64>,
    ) -> Answer<()> {
        let grade = self.quality.name();
        let surface = &job.rules().surfaces[site];
        self.unit = "MW";
        match d.kind.as_str() {
            "solar-panel" => {
                let factor = decimal(surface["solar-power"]) / whole(100);
                let peak = decimal(d.output_w[grade].round()) * factor / whole(1_000_000);
                let day = &data().day;
                let cycle = surface["day-night-cycle"] / 60.;
                let night = if cycle > 0. {
                    decimal(day["morning"]) - decimal(day["evening"])
                } else {
                    Q::zero()
                };
                let ramp = if cycle > 0. {
                    decimal(day["evening"]) - decimal(day["dusk"]) + decimal(day["dawn"])
                        - decimal(day["morning"])
                } else {
                    Q::zero()
                };
                let mean = Q::one() - &night - &ramp / whole(2);
                self.capacity = &peak * &mean;
                self.outputs.insert(ELECTRICITY.into(), Q::one());
                self.details = json!({"cycle_s":cycle,"surface_percent":surface["solar-power"],
                    "peak_mw_per_device":scalar(&peak),"mean_factor":scalar(&mean),
                    "night":scalar(&night),"twilight":scalar(&ramp)});
            }
            "generator" => {
                let Some(temp) = supply else {
                    return Err("使用独立蒸汽来源时，请用 temperature 指明供汽温度".into());
                };
                let max = data().devices["heat-exchanger"].target_temperature;
                if !(d.minimum_input_temperature..=max).contains(&temp) {
                    return Err(format!("{} 的供汽温度无效", self.spec.entity));
                }
                let heat = steam_energy(temp.min(d.maximum_temperature));
                let volume = decimal(d.fluid_s[grade].round());
                self.capacity =
                    (&heat * &volume).min(decimal(d.output_w[grade].round()) / whole(1_000_000));
                self.inputs.insert("steam".into(), heat.recip());
                self.outputs.insert(ELECTRICITY.into(), Q::one());
                self.details = json!({"temperature":temp,"maximum_temperature":d.maximum_temperature,"steam_limit_s":scalar(&volume)});
            }
            "boiler" => {
                let heat = steam_energy(d.target_temperature);
                self.capacity = decimal(d.watts[grade].round()) / whole(1_000_000);
                let fluids = &data().power;
                let ratio = decimal(fluids["steam"]["joules_per_degree"].as_f64().unwrap())
                    / decimal(fluids["water"]["joules_per_degree"].as_f64().unwrap());
                self.inputs.insert("water".into(), ratio / &heat);
                self.outputs.insert("steam".into(), heat.recip());
                if d.burner {
                    let (item, energy) = fuel(job, &self.spec, d)?;
                    self.inputs.insert(item, whole(1_000_000) / energy);
                } else {
                    self.inputs.insert(HEAT.into(), Q::one());
                }
                self.details = json!({"temperature":d.target_temperature});
            }
            "reactor" => {
                self.capacity = decimal(d.watts[grade].round()) / whole(1_000_000);
                let (item, energy) = if self.spec.entity == "nuclear-reactor" {
                    if self
                        .spec
                        .fuel
                        .as_deref()
                        .is_some_and(|v| v != "uranium-fuel-cell")
                    {
                        return Err("核反应堆需要铀燃料棒".into());
                    }
                    let n = decimal(data().power["uranium-fuel-cell"].as_f64().unwrap());
                    self.outputs
                        .insert("depleted-uranium-fuel-cell".into(), whole(1_000_000) / &n);
                    ("uranium-fuel-cell".into(), n)
                } else {
                    fuel(job, &self.spec, d)?
                };
                self.inputs.insert(item, whole(1_000_000) / energy);
                self.outputs.insert(HEAT.into(), Q::one());
                self.details =
                    json!({"effectivity":d.effectivity,"neighbor_bonus":0,"controlled_fuel":true});
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}

impl System {
    pub(super) fn power(&self, job: &Job, out: &mut ResultNodes, load: &Q) -> Answer<()> {
        let mut peak = 0.;
        let mut mean = 0.;
        let mut cycle = 0.;
        let mut reserve = 0.;
        let mut discharge = 0.;
        let mut charge = 0.;
        for c in &out.items {
            if !c.outputs_s.contains_key(ELECTRICITY) {
                continue;
            }
            let capacity = c.capacity_s * f64::from(c.count);
            mean += capacity;
            if c.entity != "solar-panel" {
                peak += capacity;
                continue;
            }
            cycle = c.details["cycle_s"].as_f64().unwrap();
            let max = c.details["peak_mw_per_device"].as_f64().unwrap() * f64::from(c.count);
            peak += max;
            // The deficit includes the two triangles where the linear ramps
            // fall below a constant load, plus the completely dark interval.
            reserve += cycle
                * c.rate_s
                * (c.details["night"].as_f64().unwrap()
                    + c.details["twilight"].as_f64().unwrap() * c.rate_s / max / 2.);
            discharge += c.rate_s;
            charge += max - c.rate_s;
        }
        let mut store = 0.;
        if reserve > 0. {
            let d = &data().devices["accumulator"];
            let q = self
                .storage
                .as_ref()
                .and_then(|s| s.quality)
                .unwrap_or(job.quality.machines);
            let mj = d.buffer_j[q.name()] / 1e6;
            let max_in = d.watts[q.name()].round() / 1e6;
            let max_out = d.output_w[q.name()].round() / 1e6;
            let req = (reserve / mj).max(discharge / max_out).max(charge / max_in);
            let minimum = (req - 1e-9).ceil().max(1.);
            let count = self
                .storage
                .as_ref()
                .and_then(|s| s.count)
                .unwrap_or(minimum as u32);
            if f64::from(count) < minimum {
                return Err(format!("连续供电至少需要 {minimum} 个 {} 蓄电池", q.name()));
            }
            store = mj * f64::from(count);
            out.items.push(Node{profile:None,id:"storage".into(),entity:"accumulator".into(),role:"storage",quality:q,count,
                unit:"MW",capacity_s:max_out,rate_s:discharge,utilization:discharge/(f64::from(count)*max_out),
                inputs_s:Rates::new(),outputs_s:Rates::new(),load_mw:0.,speed_modules:0,productivity_modules:0,
                details:json!({"stored_mj":store,"required_mj":reserve,"max_charge_mw":max_in*f64::from(count)})});
        }
        let target = scalar(&self.export);
        let internal = scalar(load);
        out.power = Some(Power {
            target_mw: target,
            internal_mw: internal,
            gross_mw: target + internal,
            peak_mw: peak,
            mean_mw: mean,
            net_mw: mean - internal,
            storage_mj: store,
            required_storage_mj: reserve,
            cycle_s: cycle,
        });
        Ok(())
    }
}

// Loads are reserved per installed device. The discrete population changes
// only at a capacity boundary when the fuel chain itself consumes power.
pub(in crate::plan) fn load(job: &Job, ledger: &Ledger) -> Q {
    let db = job.rules();
    let mut watts = ledger
        .nodes
        .items
        .iter()
        .map(|n| n.load_mw * 1e6)
        .sum::<f64>();
    for (op, rate) in ledger.operations.values() {
        let count = rounded_up(&(rate / (op.capacity(db, job.towers) * decimal(job.utilization))));
        let beacons = if op.beacons { job.towers } else { 0 };
        let transmitted = db.transmission(beacons, job.quality.beacons);
        let use_factor = consumption(job, op.prod, op.speed, transmitted);
        watts +=
            data().devices[&op.machine].electric_w(job.quality.machines, use_factor) * count as f64;
        watts += data().devices["beacon"].electric_w(job.quality.beacons, 1.)
            * beacons as f64
            * count as f64;
    }
    watts = watts.max(job.auxiliary_mw.unwrap_or_default() * 1e6);
    decimal(watts.round()) / whole(1_000_000)
}

pub(crate) fn installed_load(
    job: &Job,
    plan: &crate::plan::Plan,
    b: &crate::board::Board,
) -> Answer<f64> {
    let mut watts = 0.;
    for e in &b.entities {
        if !e.electrical() {
            continue;
        }
        if e.name == crate::board::POWER {
            return Err("净发电目标不能接入测试电源".into());
        }
        let Some(device) = data().devices.get(&e.name) else {
            if matches!(
                e.name.as_str(),
                "decider-combinator" | "arithmetic-combinator" | "selector-combinator"
            ) {
                watts += 1000.;
                continue;
            }
            if e.name == "lightning-rod" {
                continue;
            }
            return Err(format!("缺少 {} 的设备用电参数", e.name));
        };
        let grade = if let Some(q) = e.attrs.get("quality") {
            serde_json::from_value(q.clone()).map_err(|_| "电力设备品质无效")?
        } else {
            Grade::Normal
        };
        let mut prod = 0;
        let mut speed = 0;
        for item in e.attrs["items"].as_array().into_iter().flatten() {
            let count = item["items"]["in_inventory"].as_array().map_or(0, Vec::len);
            if item["id"]["name"] == job.modules.productivity_id() {
                prod += count
            }
            if item["id"]["name"] == job.modules.speed_id() {
                speed += count
            }
        }
        let transmitted = if device.slots > 0 && e.name != "beacon" {
            job.rules().transmission(
                crate::towers::coverage_at(b, e.pos, e.size.0),
                plan.quality.beacons,
            )
        } else {
            0.
        };
        watts += device.electric_w(grade, consumption(job, prod, speed, transmitted));
    }
    Ok(watts.round() / 1e6)
}
