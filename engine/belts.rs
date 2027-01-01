//! External belt limits. A slot holds one item per layer and a belt
//! advances eight slots per tile across its two lanes.
use crate::board::{BeltTier, Board, E, FLUID, LOAD, N, STACK, W};
use crate::catalog::Catalog;
use crate::plan::{Answer, Job, Plan, EPS};
use serde::Serialize;
use serde_json::{json, Value};
mod economy;
pub(crate) use economy::{grades,shorten_spans};
mod junction;
pub(crate) use junction::delay;
mod receivers;
pub(crate) use receivers::retap;
mod inlet;
pub(crate) use inlet::projects_extension;
#[cfg(not(target_arch="wasm32"))]
pub(crate) use inlet::matches_tier;
pub(crate) use economy::tracks;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Tiers(u16);

impl Default for Tiers {
    fn default() -> Self {
        Self::from_tiers(BeltTier::ALL)
    }
}

impl Serialize for Tiers {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.iter().map(|t| t.key))
    }
}

impl Tiers {
    pub(crate) fn from_tiers(tiers: impl IntoIterator<Item = BeltTier>) -> Self {
        Self(tiers.into_iter().fold(0, |bits, t| bits | 1 << t.layer))
    }

    pub fn permits(self, t: BeltTier) -> bool {
        self.0 & (1 << t.layer) != 0
    }
    pub(crate) fn iter(self) -> impl Iterator<Item = BeltTier> {
        BeltTier::ALL.into_iter().filter(move |&t| self.permits(t))
    }
    pub fn primary(self) -> BeltTier {
        self.iter().next().expect("nonempty belt selection")
    }

    pub fn secondary(self) -> Option<BeltTier> {
        self.iter().nth(1)
    }
    /// Layers 1 and 7 map to the two fastest permitted belt types.
    /// Single-tier layouts can time-share the surface but cannot braid.
    pub fn auxiliary_fraction(self) -> f64 {
        let db = crate::catalog::data();
        self.secondary().map_or(0.75, |aux| {
            db.belts[aux.key].speed / db.belts[self.primary().key].speed
        })
    }
    pub fn physical(self, logical: BeltTier) -> BeltTier {
        match logical.layer {
            1 => self.primary(),
            7 => self.secondary().unwrap_or_else(|| self.primary()),
            _ if self.permits(logical) => logical,
            _ => self.primary(),
        }
    }
    fn parse(value: Option<&Value>, db: &Catalog) -> Answer<Self> {
        let Some(value) = value else {
            return Ok(Self::from_tiers(
                BeltTier::ALL
                    .into_iter()
                    .filter(|t| db.belts.contains_key(t.key)),
            ));
        };
        let mut tiers = Self(0);
        for name in value
            .as_array()
            .filter(|a| !a.is_empty())
            .ok_or("belts.allowed 需要非空的传送带等级数组")?
        {
            let tier = name
                .as_str()
                .and_then(BeltTier::by_key)
                .filter(|t| db.belts.contains_key(t.key))
                .ok_or_else(|| format!("{} 不支持 belts.allowed 中的传送带等级 {name}", db.game))?;
            if tiers.permits(tier) {
                return Err(format!("belts.allowed 中的传送带等级重复 {name}"));
            }
            tiers.0 |= 1 << tier.layer;
        }
        Ok(tiers)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Side {
    pub tier: &'static str,
    pub stacked: bool,
    #[serde(skip)]
    pub max_layers: u8,
}

impl Default for Side {
    fn default() -> Self {
        Self {
            tier: "turbo",
            stacked: true,
            max_layers: 4,
        }
    }
}

impl Side {
    pub fn belt(self) -> BeltTier {
        BeltTier::by_key(self.tier).expect("validated belt tier")
    }

    pub fn layers(self, db: &Catalog, item: &str) -> usize {
        if self.stacked && db.game != "base" {
            db.stack(item).min(self.max_layers.into())
        } else {
            1
        }
    }

    pub fn speed(self, db: &Catalog) -> f64 {
        db.belts[self.tier].speed * 480.
    }

    pub fn rate(self, db: &Catalog, item: &str) -> f64 {
        self.speed(db) * self.layers(db, item) as f64
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Belts {
    pub allowed: Tiers,
    pub input: Side,
    pub output: Side,
}

impl Belts {
    pub fn parse(value: Option<&Value>, db: &Catalog) -> Answer<Self> {
        let allowed = Tiers::parse(value.and_then(|v| v.get("allowed")), db)?;
        let auto = Side {
            tier: allowed.primary().key,
            stacked: db.game != "base",
            max_layers: if db.game == "base" { 1 } else { 4 },
        };
        let mut result = Self {
            allowed,
            input: auto,
            output: auto,
        };
        let Some(v) = value else { return Ok(result) };
        for (role, options) in v
            .as_object()
            .ok_or("belts 需要包含 input 或 output 的对象")?
        {
            let side = match role.as_str() {
                "allowed" => continue,
                "input" => &mut result.input,
                "output" => &mut result.output,
                _ => return Err(format!("未知的传送带接口 belts.{role}")),
            };
            for (key, setting) in options
                .as_object()
                .ok_or_else(|| format!("belts.{role} 需要传送带设置对象"))?
            {
                match key.as_str() {
                    "tier" => {
                        side.tier = setting
                            .as_str()
                            .and_then(BeltTier::by_key)
                            .filter(|t| db.belts.contains_key(t.key))
                            .ok_or_else(|| {
                                format!(
                                    "{} 不支持传送带等级 belts.{role}.tier = {setting}",
                                    db.game
                                )
                            })?
                            .key
                    }
                    "stacked" => {
                        side.stacked = setting
                            .as_bool()
                            .ok_or_else(|| format!("belts.{role}.stacked 应为布尔值"))?
                    }
                    _ => return Err(format!("未知传送带参数 belts.{role}.{key}")),
                }
            }
            if side.stacked && db.game == "base" {
                return Err(format!("纯本体不支持传送带堆叠 belts.{role}.stacked"));
            }
            if !allowed.permits(side.belt()) {
                return Err(format!(
                    "belts.{role}.tier = {} 不在 belts.allowed 允许范围内",
                    side.tier
                ));
            }
        }
        Ok(result)
    }
}

impl Job {
    pub(crate) fn effective_belts(&self) -> Belts {
        let mut result = self.belts;
        result.output.stacked &= self.inserters.contains(STACK);
        result
    }
}

impl Tiers {
    fn realize(self, b: &mut Board) -> Answer<()> {
        if self == Self::default() {
            return Ok(());
        }
        for entity in &mut b.entities {
            let Some(t) = BeltTier::component(&entity.name) else {
                continue;
            };
            let actual = self.physical(t);
            let name = if entity.name == t.underground {
                actual.underground
            } else if entity.name == t.splitter {
                actual.splitter
            } else {
                actual.ground
            };
            entity.name = name.to_owned();
        }
        for span in b.tunnels.iter_mut().filter(|t| t.layer != 3) {
            let tier = BeltTier::by_layer(span.layer).ok_or("未知地下带等级")?;
            span.layer = self.physical(tier).layer;
        }
        Ok(())
    }

    pub fn check(self, b: &Board) -> Answer<()> {
        for e in &b.entities {
            if BeltTier::component(&e.name).is_some_and(|t| !self.permits(t)) {
                return Err(format!("蓝图包含未允许的传送带组件 {} {:?}", e.name, e.pos));
            }
        }
        Ok(())
    }
}

/// The placement pass can reserve a straight launch even before a route
/// is known. A completed route also has corner and tunnel options.
pub(crate) fn outside_row(b:&Board,out:bool)->bool{
    let d=if out {W}else{E};
    b.ports.iter().any(|&(p,_,role)| {
        role==out && b.get(p).is_some_and(|e|e.name==LOAD)
         && !b.get(p.step(d,1)).is_some_and(|e| {
            e.d==E && e.name.ends_with("transport-belt")
            && e.attrs.get("control_behavior").is_none()
            && (out || e.cargo.len()<=1)
        })
    })
}

impl Side {
    /// A bank stays aligned. Preserve its contact geometry when every
    /// component can be retiered together, including paired mouths.
    fn connect(self, b: &mut Board, out: bool) -> Answer<()> {
        let d = if out { E } else { W };
        let belt = self.belt().ground;
        let anchors = b
            .ports
            .iter()
            .filter(|(_, _, role)| *role == out)
            .map(|(p, k, _)| (*p, k.clone()))
            .collect::<Vec<_>>();
        let extend = outside_row(b,out);
        if extend && !out && inlet::install(b,self.belt()) {return Ok(());}
        for (p, k) in anchors {
            let id = b.occ[&p];
            let fluid = b.entities[id].name == FLUID;
            if !extend {
                if !fluid {
                    let tile = b.occ[&p.step(d ^ 2, 1)];
                    b.entities[tile].name = belt.into();
                }
                continue;
            }
            let outer = p.step(d, 1);
            if b.get(outer).is_some() {
                return Err(format!("传送带接口被占用 {outer:?}"));
            }
            b.occ.remove(&p);
            b.occ.insert(outer, id);
            b.entities[id].pos = outer;
            if let Some(rate) = b.feeder_load.remove(&p) {
                b.feeder_load.insert(outer, rate);
            }
            if fluid {
                b.add("pipe", p, N, json!({}))?;
                b.pipes.entry(k.clone()).or_default().push(outer);
                if let Some(terminals) = b.terminals.get_mut(&k) {
                    for q in terminals.iter_mut().filter(|q| **q == p) {
                        *q = outer;
                    }
                }
            } else {
                b.add(belt, p, E, json!({}))?;
            }
            b.tag(p, &k);
        }
        if extend {
            for (p, _, role) in &mut b.ports {
                if *role == out {
                    *p = p.step(d, 1);
                }
            }
        }
        Ok(())
    }
}

impl Belts {
    pub fn install(self, b: &mut Board, plan: &Plan) -> Answer<()> {
        self.allowed.realize(b)?;
        let primary = self.allowed.primary();
        for (out, side) in [(false, self.input), (true, self.output)] {
            // A secondary tunnel can terminate immediately before a loader.
            // Its outlet and its inlet must keep the same physical tier.
            let other_tier = out && b.ports.iter().any(|&(p,_,role)| {
                role && b.get(p).is_some_and(|e|e.name==LOAD)
                    && b.get(p.step(W,1)).and_then(|e|BeltTier::by_name(&e.name))
                        .is_some_and(|t|t.key!=side.tier)
            });
            if side.tier != primary.key || other_tier {
                side.connect(b, out)?;
            }
        }
        let cap = if self.input.stacked {
            self.input.max_layers
        } else {
            1
        };
        if cap < 4 {
            for e in &mut b.entities {
                if e.name == LOAD && e.attrs["type"] == "output" {
                    let limit = e.attrs["belt_stack_size_override"].as_u64().unwrap_or(4);
                    e.attrs["belt_stack_size_override"] = json!(limit.min(u64::from(cap)));
                }
            }
        }
        if !self.output.stacked {
            for e in b.entities.iter().filter(|e| e.name == STACK) {
                let Some(end) = b.get(e.pos.step(e.d, -1)) else {
                    continue;
                };
                if BeltTier::component(&end.name).is_some()
                    && e.cargo
                        .iter()
                        .chain(end.cargo.iter())
                        .any(|k| plan.outputs_s.contains_key(k))
                {
                    return Err(format!("成品带不允许堆叠出料 {:?}", e.pos));
                }
            }
        }
        economy::size(b, plan);
        b.check_belt_pairs()?;
        self.allowed.check(b)?;
        let db = crate::catalog::data();
        for (out, side, rates) in [
            (false, self.input, &plan.inputs_s),
            (true, self.output, &plan.outputs_s),
        ] {
            for (item, rate) in rates {
                if db.is_fluid(item) {
                    continue;
                }
                let capacity = b
                    .ports
                    .iter()
                    .filter(|(_, _, role)| *role == out)
                    .map(|(p, k, _)| {
                        let e = &b.entities[b.occ[p]];
                        let lanes=e.lane_items().map_or_else(
                            ||if k==item{2}else{0},
                            |pair|pair.iter().filter(|&&v|v==item).count());
                        let mut layers = side.layers(db, item);
                        if !out {
                            if let Some(n) = e.attrs["belt_stack_size_override"].as_u64() {
                                layers = layers.min(n as usize);
                            }
                        }
                        side.speed(db) * layers as f64 * lanes as f64 / 2.
                    })
                    .sum::<f64>();
                if *rate > capacity + EPS {
                    let role = if out { "出口" } else { "入口" };
                    return Err(format!(
                        "{item} {role}运力不足，需要 {rate:.3}/s，可用 {capacity:.3}/s"
                    ));
                }
            }
        }
        Ok(())
    }
}
