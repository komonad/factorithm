use super::*;
use crate::linear::frac;
use num_traits::Signed;

pub(super) fn consumption(job: &Job, prod: usize, speed: usize, transmitted: f64) -> f64 {
    let db = job.rules();
    1. + prod as f64 * db.modules[job.modules.productivity_id()]["consumption"]
        + speed as f64 * db.modules[job.modules.speed_id()]["consumption"]
        + transmitted * db.modules[job.modules.beacon_id()]["consumption"]
}

impl Column {
    pub(super) fn compile(
        job: &Job,
        site: &str,
        s: &Spec,
        role: &'static str,
        id: String,
        steam: Option<f64>,
    ) -> Answer<Self> {
        let db = job.rules();
        let lava = s.entity == "lava";
        let entity = if lava {
            ["bulk-inserter", "fast-inserter", "inserter"]
                .into_iter()
                .find(|arm| job.inserters.contains(arm))
                .ok_or("岩浆投放需要短距机械臂")?
        } else {
            &s.entity
        };
        let d = data()
            .devices
            .get(entity)
            .ok_or_else(|| format!("未知图内设备 {entity}"))?;
        let kind = if lava { "lava" } else { &d.kind };
        s.check(kind)?;
        if (role == "sink") != matches!(kind, "lab" | "rocket-silo" | "lava") {
            return Err(format!("{entity} 不能用作 {role}"));
        }
        if s.productivity_modules.saturating_add(s.speed_modules) > d.slots {
            return Err(format!("{entity} 只有 {} 个插件槽", d.slots));
        }
        if s.fuel.is_some() && !d.burner {
            return Err(format!("{entity} 无燃料槽"));
        }
        if !d.allowed(&db.surfaces[site]) {
            return Err(format!("{site} 无法建造 {entity}"));
        }
        let quality = s.quality.unwrap_or(if lava {
            job.quality.arm(entity)
        } else {
            job.quality.machines
        });
        let mut c = Self {
            spec: s.clone(),
            id,
            quality,
            role,
            inputs: Amounts::new(),
            outputs: Amounts::new(),
            unit: "items/s",
            capacity: Q::zero(),
            profile: None,
            fixed: None,
            load_w: d.electric_w(
                quality,
                consumption(job, s.productivity_modules, s.speed_modules, 0.),
            ),
            details: json!({}),
        };
        let grade = quality.name();
        let module_rate =
            decimal(job.modules.productivity_bonus(db)) * whole(s.productivity_modules);
        let speed = (Q::one()
            + decimal(db.modules[job.modules.productivity_id()]["speed"])
                * whole(s.productivity_modules)
            + decimal(job.modules.speed_bonus(db)) * whole(s.speed_modules))
        .max(frac(1, 5));
        let level = |k: &str| job.levels.get(k).copied().unwrap_or(0);
        match kind {
            "mining-drill" => {
                let name = s.resource.as_deref().ok_or("矿机需要指定 resource 矿床")?;
                let dep = data()
                    .deposits
                    .get(name)
                    .ok_or_else(|| format!("未知矿床 {name}"))?;
                if !dep.sites.iter().any(|t| t == site) {
                    return Err(format!("{site} 没有 {name} 矿床"));
                }
                if !d.resource_categories.contains(&dep.category)
                    || (dep.fluid.is_some() && d.burner)
                {
                    return Err(format!("{entity} 无法开采 {name}"));
                }
                let yield_pct = s.yield_percent.unwrap_or(100.);
                if let Some(normal) = dep.normal {
                    let minimum = 100. * dep.minimum.unwrap_or_default() / normal;
                    if !(minimum..=100. * u32::MAX as f64 / normal).contains(&yield_pct) {
                        return Err(format!(
                            "{name} 的丰度须至少为 {minimum}% 且矿量不超出游戏范围"
                        ));
                    }
                } else if s.yield_percent.is_some() {
                    return Err(format!("{name} 不使用百分比丰度"));
                }
                let mining = if d.mining_bonus {
                    level("mining-productivity")
                } else {
                    0
                };
                let factor =
                    Q::one() + decimal(data().mining_productivity) * whole(mining) + module_rate;
                c.unit = "cycles/s";
                c.capacity = decimal(d.speed[grade]) * &speed / decimal(dep.time);
                c.outputs.insert(
                    dep.product.clone(),
                    decimal(dep.amount) * decimal(yield_pct) / whole(100) * &factor,
                );
                if let Some((fluid, q)) = &dep.fluid {
                    c.inputs.insert(fluid.clone(), decimal(*q));
                }
                if d.burner {
                    let (item, energy) = fuel(job, s, d)?;
                    *c.inputs.entry(item).or_default() +=
                        decimal(d.active_w) / energy / &c.capacity;
                }
                let drain = (d.drain * data().resource_drain[grade] * 100.).floor() / 100.;
                c.details = json!({"deposit":name,"product":dep.product,"yield_percent":yield_pct,
                    "mining_radius":d.mining_radius[grade],
                    "mining_productivity":mining,"yield_multiplier":scalar(&factor),
                    "depletion_per_cycle":drain,"resource_amount":dep.normal.map(|n|(n*yield_pct/100.).round())});
            }
            "offshore-pump" => {
                let shore = data()
                    .shore
                    .get(site)
                    .ok_or_else(|| format!("{site} 没有取液地块"))?;
                if s.resource.as_ref().is_some_and(|f| f != &shore.fluid) {
                    return Err(format!("{site} 近海泵只能抽取 {}", shore.fluid));
                }
                c.capacity = decimal(d.fluid_s[grade].round());
                c.unit = "fluid/s";
                c.outputs.insert(shore.fluid.clone(), Q::one());
                c.details = json!({"tile":shore.tile,"fluid":shore.fluid});
            }
            "lab" => {
                let name = s.technology.as_deref().ok_or("研究所需要指定 technology")?;
                let tech = data()
                    .technologies
                    .get(name)
                    .ok_or_else(|| format!("{name} 没有可用的实验室研究配方"))?;
                let research = level("research-speed");
                let productivity = level("research-productivity");
                let research_factor = Q::one()
                    + data()
                        .research_speed
                        .iter()
                        .take(research as usize)
                        .map(|v| decimal(*v))
                        .sum::<Q>();
                let factor = Q::one()
                    + decimal(data().research_productivity) * whole(productivity)
                    + module_rate;
                let cycles =
                    decimal(d.speed[grade]) * &speed * &research_factor / decimal(tech.time);
                c.unit = "research-units/s";
                c.capacity = &cycles * &factor;
                for (pack, q) in &tech.packs {
                    if !d.inputs.contains(pack) {
                        return Err(format!("{entity} 无法消耗 {pack}"));
                    }
                    c.inputs
                        .insert(pack.clone(), decimal(*q) * decimal(d.drain) / &factor);
                }
                c.details = json!({"technology":name,"unit_seconds":tech.time,"research_units":tech.count,
                    "count_formula":tech.count_formula,"science_pack_drain":d.drain,
                    "research_speed":research,"research_speed_factor":scalar(&research_factor),
                    "research_productivity":productivity,"productivity_factor":scalar(&factor),"cycles_s_per_device":scalar(&cycles)});
            }
            "rocket-silo" => {
                let r = &db.recipes["rocket-part"];
                let (tech, bonus) = &db.bonus["rocket-part"];
                let factor = Q::one()
                    + (decimal(*bonus) * whole(level(tech)) + module_rate).min(decimal(r.limit));
                let parts = whole(d.parts) / &factor;
                let crafting = decimal(d.speed[grade]) * &speed / decimal(r.time) / &parts;
                let interval = data().launch_ticks[grade];
                let launch = whole(60) / whole(interval);
                c.unit = "launches/s";
                c.capacity = crafting.clone().min(launch.clone());
                for (item, q) in &r.inputs {
                    c.inputs.insert(item.clone(), decimal(*q) * &parts);
                }
                let mut grams = Q::zero();
                let mut slots = 0;
                for (item, &n) in &s.cargo {
                    if n == 0 || n as u64 > super::super::payload(item)? {
                        return Err(format!("单次运载数量无效 {item}"));
                    }
                    let cargo = &db.cargo[item];
                    slots += (n as u64).div_ceil(cargo.stack);
                    grams += decimal(cargo.weight) * whole(n);
                    *c.inputs.entry(item.clone()).or_default() += whole(n);
                }
                if slots > db.rocket.slots || grams > whole(db.rocket.weight) {
                    return Err("火箭货物总重量或格数超限".into());
                }
                c.details = json!({"parts":d.parts,"rocket_part_level":level(tech),"productivity_factor":scalar(&factor),
                    "crafts_per_launch":scalar(&parts),"crafting_limit_s":scalar(&crafting),
                    "minimum_launch_ticks":interval,"cargo_closed_ticks":data().cargo_closed_ticks[grade],"launch_limit_s":scalar(&launch),"cargo":s.cargo,
                    "payload_g":scalar(&grams),"payload_slots":slots,"waiting_included":false});
            }
            "lava" => {
                let shore = data()
                    .shore
                    .get(site)
                    .filter(|v| v.destroy)
                    .ok_or("投放销毁需要岩浆地块")?;
                let item = s
                    .resource
                    .as_deref()
                    .ok_or("岩浆销毁需要指定 resource 物品")?;
                if !db.materials().contains(item) || db.is_fluid(item) {
                    return Err(format!("无法向岩浆投放 {item}"));
                }
                if s.quality.is_some_and(|q| q != job.quality.arm(entity)) {
                    return Err("投放臂品质由 quality.inserters 指定".into());
                }
                let rate = job.inserters.scope(|| {
                    job.quality.build(job.modules, || {
                        let batch = crate::inserters::hand_capacity(entity).min(db.stack(item));
                        crate::inserters::belt_service_at(entity, false, true, batch)
                    })
                });
                c.capacity = decimal(rate);
                c.spec.entity = entity.into();
                c.inputs.insert(item.into(), Q::one());
                c.details =
                    json!({"tile":shore.tile,"disposal":"lava","overflow":s.per_min.is_none()});
            }
            "generator" | "solar-panel" | "reactor" | "boiler" => c.energy(job, site, d, steam)?,
            _ => return Err(format!("不支持的图内设施 {entity}")),
        }
        if !c.capacity.is_positive() {
            return Err(format!("{entity} 可用产能为零"));
        }
        c.profile(job, d, &speed)?;
        if role == "sink" {
            c.fixed = s.requested(&c.capacity)?;
        }
        Ok(c)
    }
}

pub(super) fn fuel(job: &Job, s: &Spec, d: &Device) -> Answer<(String, Q)> {
    let item = s.fuel.as_deref().unwrap_or("coal");
    let energy = *job
        .rules()
        .furnace_fuels
        .get(item)
        .ok_or_else(|| format!("{} 无法燃烧 {item}", s.entity))?;
    Ok((item.into(), decimal(energy) * decimal(d.effectivity)))
}
