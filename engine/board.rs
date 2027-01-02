//! Integer anchors are the floors of entity centers; rectangles have exclusive high edges.

use crate::catalog::{data, Map, PACKS};
use crate::plan::{Answer, Process};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    ops::{Add, Sub},
};

pub const N: u8 = 0;
pub const E: u8 = 1;
pub const S: u8 = 2;
pub const W: u8 = 3;
pub const LOAD: &str = "ee-infinity-loader";
pub const FLUID: &str = "ee-infinity-pipe";
pub const POWER: &str = "ee-infinity-accumulator-primary-output";
pub const POLE: &str = "substation";
pub const TURBO: &str = "turbo-transport-belt";
pub const EXPRESS: &str = "express-transport-belt";
pub const STACK: &str = "stack-inserter";
pub const BULK: &str = "bulk-inserter";
pub const TOWER: &str = "heating-tower";
pub const HEAT: &str = "heat-pipe";
pub const BEACON: &str = "beacon";

/// Layer IDs also identify underground intervals in the routing grid.
#[derive(Clone, Copy, Debug)]
pub(crate) struct BeltTier {
    pub ground: &'static str,
    pub underground: &'static str,
    pub splitter: &'static str,
    pub layer: usize,
    pub key: &'static str,
}

impl BeltTier {
    pub const ALL: [Self; 4] = [
        Self {
            ground: TURBO,
            underground: "turbo-underground-belt",
            splitter: "turbo-splitter",
            layer: 1,
            key: "turbo",
        },
        Self {
            ground: EXPRESS,
            underground: "express-underground-belt",
            splitter: "express-splitter",
            layer: 7,
            key: "express",
        },
        Self {
            ground: "fast-transport-belt",
            underground: "fast-underground-belt",
            splitter: "fast-splitter",
            layer: 5,
            key: "fast",
        },
        Self {
            ground: "transport-belt",
            underground: "underground-belt",
            splitter: "splitter",
            layer: 4,
            key: "basic",
        },
    ];

    pub fn by_name(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|b| name == b.ground || name == b.underground)
    }

    pub fn component(name: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|t| t.ground == name || t.underground == name || t.splitter == name)
    }

    pub fn by_layer(layer: usize) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.layer == layer)
    }

    pub fn by_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|b| b.key == key)
    }

    pub fn reach(self) -> i32 {
        data().belts[self.key].reach
    }

    pub fn routing_reach(self) -> i32 {
        crate::inserters::tiers().physical(self).reach()
    }
}

#[derive(Clone, Copy, Default, Debug, Eq, Ord, PartialEq, PartialOrd, Hash)]
pub struct P(pub i32, pub i32);
impl Add for P {
    type Output = P;
    fn add(self, b: P) -> P {
        P(self.0 + b.0, self.1 + b.1)
    }
}
impl Sub for P {
    type Output = P;
    fn sub(self, b: P) -> P {
        P(self.0 - b.0, self.1 - b.1)
    }
}
impl P {
    pub fn step(self, d: u8, n: i32) -> Self {
        self + match d % 4 {
            N => P(0, -n),
            E => P(n, 0),
            S => P(0, n),
            _ => P(-n, 0),
        }
    }
    pub fn distance(self, p: P) -> i32 {
        (p.0 - self.0).abs() + (p.1 - self.1).abs()
    }
    pub fn square(self, p: P) -> i32 {
        (p.0 - self.0).pow(2) + (p.1 - self.1).pow(2)
    }
    pub fn area(self) -> i32 {
        self.0 * self.1
    }
    pub fn index(self, width: i32) -> usize {
        (self.0 + self.1 * width) as usize
    }
    pub fn inside(self, size: P) -> bool {
        self.0 >= 0 && self.1 >= 0 && self.0 < size.0 && self.1 < size.1
    }
    pub fn neighbors(self) -> [P; 4] {
        [
            self.step(N, 1),
            self.step(E, 1),
            self.step(S, 1),
            self.step(W, 1),
        ]
    }
    /// Exact 90-degree clockwise rotation of tile `[x, x+1] x [y, y+1]`.
    pub fn rotate_cw(self) -> Self {
        P(-self.1 - 1, self.0)
    }
}

pub fn rect(start: P, end: P) -> impl Iterator<Item = P> {
    (start.1..end.1).flat_map(move |y| (start.0..end.0).map(move |x| P(x, y)))
}
pub fn tiles(p: P, size: P) -> impl Iterator<Item = P> {
    let start = p - P(size.0 / 2, size.1 / 2);
    rect(start, start + size)
}
pub fn square(p: P, side: i32) -> impl Iterator<Item = P> {
    tiles(p, P(side, side))
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Pin {
    pub p: P,
    pub d: u8,
    /// Optional bitset of entry headings with the same lane assignment.
    pub arrivals: u8,
}
impl Pin {
    pub fn new(p: P, d: u8) -> Self {
        Self { p, d, arrivals: 0 }
    }
    pub fn shift(self, delta: P) -> Self {
        Self {
            p: self.p + delta,
            ..self
        }
    }
    pub fn next(self) -> P {
        self.p.step(self.d, 1)
    }
    pub fn before(self) -> P {
        self.p.step(self.d, -1)
    }
    pub fn rotate_cw(self) -> Self {
        let a = self.arrivals & 0xF;
        Self {
            p: self.p.rotate_cw(),
            d: (self.d + 1) % 4,
            arrivals: ((a << 1) | (a >> 3)) & 0xF,
        }
    }
}
#[derive(Clone, Debug)]
pub struct Flow {
    pub name: String,
    pub rate: f64,
    pub pin: Pin,
}
impl Flow {
    pub fn new(k: &str, q: f64, p: P, d: u8) -> Self {
        Self {
            name: k.into(),
            rate: q,
            pin: Pin::new(p, d),
        }
    }
}

pub fn dimensions(name: &str, d: u8) -> P {
    if matches!(
        name,
        "pump" | "arithmetic-combinator" | "decider-combinator" | "selector-combinator"
    ) {
        return if d.is_multiple_of(2) {
            P(1, 2)
        } else {
            P(2, 1)
        };
    }
    if name.ends_with("splitter") {
        return if d % 2 == 1 { P(1, 2) } else { P(2, 1) };
    }
    let side = match name {
        "cargo-wagon" => return if d.is_multiple_of(2) { P(2,6) } else { P(6,2) },
        "straight-rail" => 2,
        POWER | POLE | "big-electric-pole" => 2,
        BEACON | TOWER | "storage-tank" => 3,
        "roboport" => 4,
        _ => {
            let db = data();
            if let Some(m) = db.machines.get(name) {
                return m.size_at(d);
            }
            if let Some(m)=db.drills.get(name) {
                return m.size_at(d);
            }
            let catalog = crate::plan::nodes::data();
            let [w, h] = catalog.footprints.get(name).copied()
                .or_else(|| catalog.devices.get(name).map(|m| [m.width, m.height]))
                .unwrap_or([1, 1]);
            return if d.is_multiple_of(2) { P(w, h) } else { P(h, w) };
        },
    };
    P(side, side)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    pub pos: P,
    pub size: P,
    pub name: String,
    pub d: u8,
    pub attrs: Value,
    pub recipe: String,
    pub cargo: Vec<String>,
    pub(crate) recovery: Option<std::sync::Arc<crate::salvage::Role>>,
}
impl Entity {
    pub fn new(name: &str, pos: P, d: u8, mut attrs: Value) -> Self {
        if let Some(grade) = crate::quality::active().entity(name, data()) {
            attrs["quality"] = json!(grade);
        }
        Self {
            pos,
            size: dimensions(name, d),
            name: name.into(),
            d,
            attrs,
            recipe: String::new(),
            cargo: Vec::new(),
            recovery: None,
        }
    }
    pub fn tiles(&self) -> impl Iterator<Item = P> {
        tiles(self.pos, self.size)
    }
    pub fn center(&self) -> (f64, f64) {
        (
            self.pos.0 as f64 + (self.size.0 % 2) as f64 * 0.5,
            self.pos.1 as f64 + (self.size.1 % 2) as f64 * 0.5,
        )
    }
    pub fn contact(&self) -> impl Iterator<Item = P> {
        tiles(self.pos, self.size + P(2, 2))
    }
    pub(crate) fn lane_items(&self)->Option<[&str;2]>{
        if self.name!=LOAD || self.attrs["type"]!="output"{return None}
        let filters=&self.attrs["filters"];
        Some([filters[0]["name"].as_str()?,filters[1]["name"].as_str()?])
    }
    pub(crate) fn production_site(&self) -> bool {
        if self.shared_inventory() {return false;}
        !self.recipe.is_empty()
            || data().machines.contains_key(&self.name)
            || crate::plan::nodes::data().devices.get(&self.name).is_some_and(|device| {
                matches!(device.kind.as_str(), "mining-drill" | "offshore-pump" | "lab" |
                    "rocket-silo" | "generator" | "boiler" | "reactor" | "solar-panel" |
                    "accumulator" | "fusion-generator" | "fusion-reactor")
            })
    }
    pub fn external(&self) -> bool {
        matches!(self.name.as_str(), LOAD | FLUID)
    }
    pub(crate) fn is_pole(&self) -> bool {
        self.name == POLE || self.name.ends_with("-electric-pole")
    }
    pub fn electrical(&self) -> bool {
        matches!(
            self.name.as_str(),
            BEACON
                | POWER
                | "pump"
                | "lab" | "biolab" | "rocket-silo" | "pumpjack"
                | "steam-engine" | "steam-turbine" | "solar-panel" | "accumulator"
                | "lightning-rod"
                | "roboport"
                | "decider-combinator"
                | "arithmetic-combinator"
                | "selector-combinator"
        ) || (self.name.ends_with("inserter") && self.name != "burner-inserter")
            || data().drills.get(&self.name).is_some_and(|m| !m.burner)
            || data()
                .machines
                .get(&self.name)
                .is_some_and(|m| m.burner.is_none())
    }
    pub fn color(&self) -> &'static str {
        if let Some(i) = PACKS.iter().position(|&k| k == self.recipe) {
            return [
                "#ff686b", "#7cde83", "#ccdae4", "#49b5ff", "#cd89ff", "#ffde60",
            ][i];
        }
        match self.name.as_str() {
            "foundry" => "#d78350",
            "centrifuge" => "#a2bc6e",
            "biochamber" => "#cee188",
            "cryogenic-plant" => "#9cebf6",
            "electromagnetic-plant" => "#5fc6a9",
            "electric-furnace" | "stone-furnace" | "steel-furnace" => "#aa8997",
            "chemical-plant" | "oil-refinery" => "#9094e3",
            "roboport" => "#a993ff",
            BEACON => "#3b5063",
            POLE | POWER => "#fdc05c",
            FLUID | LOAD => "#ffffff",
            STACK => "#f4c25e",
            "lightning-rod" => "#d8acff",
            HEAT => "#ee9137",
            TOWER => "#ef5841",
            n if n.ends_with("inserter") => "#a1d8b2",
            n if n.contains("pipe") => "#62b6e8",
            n if n.starts_with("express-") => "#8095cf",
            n if n.ends_with("splitter") => "#94f7c9",
            n if n.ends_with("-belt") => "#479386",
            _ => "#abc2ca",
        }
    }
    pub fn serialized(&self, index: usize) -> Value {
        let (x, y) = self.center();
        let mut v = self.attrs.clone();
        v["entity_number"] = json!(index + 1);
        v["name"] = json!(self.name);
        v["position"] = json!({"x":x,"y":y});
        if self.name=="cargo-wagon" {
            v["orientation"]=json!(f64::from(self.d)/4.);
        } else if self.d != 0 {
            v["direction"] = json!(self.d * 4);
        }
        // Furnaces and recyclers select their recipes from the incoming item.
        if !self.recipe.is_empty()
            && self.name != "recycler"
            && !data().machines.get(&self.name).is_some_and(|m| m.automatic)
        {
            v["recipe"] = json!(self.recipe);
            v["recipe_quality"] = json!("normal");
        }
        v
    }
}

pub(crate) fn modules(prod: usize, total: usize, inventory: i32) -> Vec<Value> {
    let modules = crate::quality::active_modules();
    let (speed, grade) = if inventory == 1 {
        (modules.beacon_id(), modules.beacon.quality)
    } else {
        (modules.speed_id(), modules.speed.quality)
    };
    [
        (
            modules.productivity_id(),
            modules.productivity.quality,
            0..prod,
        ),
        (speed, grade, prod..total),
    ]
    .into_iter()
    .filter(|(_, _, range)| !range.is_empty())
    .map(|(name, quality, range)| {
        let slots = range
            .map(|i| json!({"inventory":inventory,"stack":i,"count":1}))
            .collect::<Vec<_>>();
        json!({"id":{"name":name,"quality":quality},"items":{"in_inventory":slots}})
    })
    .collect()
}

#[derive(Clone, Debug, PartialEq)]
pub struct Tunnel {
    pub a: P,
    pub b: P,
    pub d: u8,
    pub layer: usize,
}
impl Tunnel {
    pub fn inside(&self) -> impl Iterator<Item = P> + '_ {
        (1..self.a.distance(self.b)).map(move |i| self.a.step(self.d, i))
    }
}

#[derive(Default, Clone, PartialEq)]
pub struct Board {
    pub entities: Vec<Entity>,
    pub occ: BTreeMap<P, usize>,
    pub wires: Vec<[usize; 4]>,
    pub reserved: BTreeSet<P>,
    pub power_reserve: Vec<P>,
    /// Terrain masks may prohibit belt tunnels while allowing buried pipes.
    pub tunnel_barriers: BTreeMap<P,u16>,
    /// Occupied inserter anchors and the interchangeable contacts on their working face.
    pub hands: Vec<(Vec<P>, Vec<P>)>,
    /// Attaching more pipes at these tiles would change a commissioned cold start.
    pub heat_clearance: BTreeSet<P>,
    pub pipes: Map<Vec<P>>,
    /// One or more accessible connection points for each local fluid network.
    pub terminals: Map<Vec<P>>,
    pub openings: BTreeMap<P, String>,
    pub faces: Vec<(P, u8, String)>,
    pub tunnels: Vec<Tunnel>,
    pub tails: Vec<crate::discharge::Tail>,
    pub ports: Vec<(P, String, bool)>,
    /// Input demand on each solid loader, normalized to a 240/s supply.
    pub feeder_load: BTreeMap<P, f64>,
}

impl Board {
    pub(crate) fn generates_power(&self)->bool{
        self.entities.iter().any(|e|matches!(e.name.as_str(),"solar-panel"|"steam-engine"|"steam-turbine"|"fusion-generator"))
    }
    /// Rotate every entity, reservation, fluid port, tunnel, hand pool, and discharge tail 90 degrees clockwise around the origin.
    pub fn rotate_cw(&mut self) {
        self.occ.clear();
        for (id, e) in self.entities.iter_mut().enumerate() {
            let old_h = e.size.1;
            e.pos = P(-e.pos.1 - (old_h % 2), e.pos.0);
            e.d = (e.d + 1) % 4;
            e.size = P(old_h, e.size.0);
            for p in e.tiles() {
                self.occ.insert(p, id);
            }
        }
        self.reserved = self.reserved.iter().map(|p| p.rotate_cw()).collect();
        self.tunnel_barriers=self.tunnel_barriers.iter().map(|(&p,&mask)|(p.rotate_cw(),mask)).collect();
        for p in &mut self.power_reserve {
            *p = p.rotate_cw();
        }
        for (anchors, slots) in &mut self.hands {
            for p in anchors.iter_mut().chain(slots) {
                *p = p.rotate_cw();
            }
        }
        self.heat_clearance = self.heat_clearance.iter().map(|p| p.rotate_cw()).collect();
        for ps in self.pipes.values_mut() {
            for p in ps {
                *p = p.rotate_cw();
            }
        }
        for ps in self.terminals.values_mut() {
            for p in ps {
                *p = p.rotate_cw();
            }
        }
        self.openings = std::mem::take(&mut self.openings)
            .into_iter()
            .map(|(p, k)| (p.rotate_cw(), k))
            .collect();
        for (p, d, _) in &mut self.faces {
            let pin = Pin::new(*p, *d).rotate_cw();
            *p = pin.p;
            *d = pin.d;
        }
        for t in &mut self.tunnels {
            t.a = t.a.rotate_cw();
            t.b = t.b.rotate_cw();
            t.d = (t.d + 1) % 4;
        }
        for t in &mut self.tails {
            t.drop = t.drop.rotate_cw();
            t.forward = (t.forward + 1) % 4;
            t.toward = (t.toward + 1) % 4;
        }
        for (p, _, _) in &mut self.ports {
            *p = p.rotate_cw();
        }
        self.feeder_load = std::mem::take(&mut self.feeder_load)
            .into_iter()
            .map(|(p, q)| (p.rotate_cw(), q))
            .collect();
    }

    /// Delete unwired anchors. Occupancy is zero-based and wire endpoints are one-based.
    pub(crate) fn remove_unwired(&mut self, removed: &BTreeSet<P>) {
        if removed.is_empty() {
            return;
        }
        let mut ids = Vec::with_capacity(self.entities.len());
        let mut next = 0;
        self.entities.retain(|e| {
            let keep = !removed.contains(&e.pos);
            if keep {
                next += 1;
            }
            ids.push(if keep { next } else { 0 });
            keep
        });
        self.occ.retain(|_, i| {
            let id = ids[*i];
            if id == 0 {
                return false;
            }
            *i = id - 1;
            true
        });
        for [a, _, z, _] in &mut self.wires {
            *a = ids[*a - 1];
            *z = ids[*z - 1];
            debug_assert!(*a > 0 && *z > 0);
        }
    }

    pub fn get(&self, p: P) -> Option<&Entity> {
        self.occ.get(&p).map(|&i| &self.entities[i])
    }
    pub(crate) fn move_anchors(&mut self, moves: &BTreeMap<P, P>) {
        if !moves.is_empty() {
            for (used, _) in &mut self.hands {
                for p in used {
                    if let Some(&q) = moves.get(p) {
                        *p = q;
                    }
                }
            }
        }
    }

    pub fn tag(&mut self, p: P, item: &str) {
        let contents = &mut self.entities[self.occ[&p]].cargo;
        if !contents.iter().any(|k| k == item) {
            contents.push(item.to_owned());
        }
    }
    pub fn insert(&mut self, e: Entity) -> Answer<usize> {
        let id = self.entities.len();
        for p in e.tiles() {
            if let Some(other) = self.get(p) {
                return Err(format!("位置重叠 {p:?} {} / {}", e.name, other.name));
            }
        }
        self.occ.extend(e.tiles().map(|p| (p, id)));
        self.entities.push(e);
        Ok(id)
    }
    pub fn add(&mut self, name: &str, p: P, d: u8, attrs: Value) -> Answer<usize> {
        if name.ends_with("inserter") && !crate::inserters::allowed(name) {
            return Err(format!(
                "此结构需要{} ({name})，不在 inserters 允许范围内",
                crate::catalog::label(name)
            ));
        }
        self.insert(Entity::new(name, p, d, attrs))
    }
    pub fn wire(&mut self, a: usize, b: usize, kind: usize) {
        self.wires.push([a + 1, kind, b + 1, kind]);
    }
    pub fn machine(&mut self, process: &Process, pos: P, d: u8) -> Answer<usize> {
        let n = process.prod + process.speed;
        debug_assert!(n <= data().machines[&process.machine].slots);
        let inventory = if n == 0 {
            json!({})
        } else {
            json!({"items":modules(process.prod,n,4)})
        };
        let mut e = Entity::new(&process.machine, pos, d, inventory);
        e.recipe = process.recipe.clone();
        e.cargo.extend(process.outputs.keys().cloned());
        self.insert(e)
    }
    pub fn beacon(&mut self, pos: P) -> Answer<usize> {
        self.add(BEACON, pos, N, json!({"items":modules(0,2,1)}))
    }
    pub fn belt(&mut self, p: P, d: u8) -> Answer<usize> {
        self.add(TURBO, p, d, json!({}))
    }
    pub fn underground(&mut self, a: P, b: P, d: u8, layer: usize) -> Answer<()> {
        self.tunnel(a, b, d, layer, false, BeltTier::routing_reach)
    }
    /// Once tiers have been installed a layer denotes the actual item grade.
    pub(crate) fn installed_span(&mut self, a: P, b: P, d: u8, layer: usize) -> Answer<()> {
        self.tunnel(a, b, d, layer, false, BeltTier::reach)
    }
    pub fn connect_socket(&mut self, a: P, b: P, d: u8) -> Answer<()> {
        self.tunnel(a, b, d, 3, true, BeltTier::routing_reach)
    }
    fn tunnel(&mut self, a: P, b: P, d: u8, layer: usize, on_port: bool, reach_of: fn(BeltTier) -> i32) -> Answer<()> {
        let (reach, belt) = if layer == 3 {
            (data().pipe_reach, None)
        } else {
            let tier =
                BeltTier::by_layer(layer).ok_or_else(|| format!("未知的地下线路层 {layer}"))?;
            (reach_of(tier), Some(tier.underground))
        };
        let span = a.distance(b);
        if d > W || !(1..=reach).contains(&span) || a.step(d, span) != b {
            return Err(format!(
                "地下线路 {a:?} 到 {b:?} 必须同向且端点间距不超过 {reach} 格"
            ));
        }
        if !self.tunnel_barriers.is_empty() && (1..span).any(|step|
            self.tunnel_barriers.get(&a.step(d,step)).is_some_and(|bits|bits & (1<<layer)!=0)) {
            return Err(format!("地下线路 {a:?} 到 {b:?} 被地形阻断"));
        }
        if (!on_port && self.get(a).is_some()) || self.get(b).is_some() {
            return Err(format!("地下线路端点已占用 {a:?} 到 {b:?}"));
        }
        if let Some(name) = belt {
            self.add(name, a, d, json!({"type":"input"}))?;
            self.add(name, b, d, json!({"type":"output"}))?;
        } else {
            if on_port {
                let id = *self.occ.get(&a).ok_or("管口缺少实体")?;
                let e = &mut self.entities[id];
                if e.name != "pipe" {
                    return Err(format!("无法从 {a:?} 接入地下管道"));
                }
                e.name = "pipe-to-ground".into();
                e.d = d ^ 2;
            } else {
                self.add("pipe-to-ground", a, d ^ 2, json!({}))?;
            }
            self.add("pipe-to-ground", b, d, json!({}))?;
        }
        self.tunnels.push(Tunnel { a, b, d, layer });
        Ok(())
    }
    pub fn pipe(&mut self, p: P, k: &str) -> Answer<()> {
        if self.pipes.get(k).is_some_and(|v| v.contains(&p)) {
            return Ok(());
        }
        self.add("pipe", p, N, json!({}))?;
        self.tag(p, k);
        self.pipes.entry(k.into()).or_default().push(p);
        self.terminals.entry(k.into()).or_default().push(p);
        Ok(())
    }
    pub fn port(&mut self, p: P, k: &str, out: bool) -> Answer<usize> {
        if !out {
            if let Some((left,right))=k.split_once('|'){
                if left.is_empty() || right.is_empty() || right.contains('|') ||
                    data().is_fluid(left) || data().is_fluid(right){
                    return Err(format!("无效的分道物料 {k}"))
                }
                let index=self.port(p,left,false)?;
                self.entities[index].attrs["filters"][1]["name"]=json!(right);
                self.tag(p,right);
                return Ok(index)
            }
        }
        let id = if let Some(&temperature) = data().fluids.get(k) {
            let amount = if out { 0. } else { 1. };
            let mode = if out { "at-most" } else { "at-least" };
            self.pipes.entry(k.into()).or_default().push(p);
            self.terminals.entry(k.into()).or_default().push(p);
            self.add(FLUID,p,N,json!({"infinity_settings":{"name":k,"percentage":amount,"temperature":temperature,"mode":mode}}))?
        } else if out {
            self.add(LOAD, p, E, json!({"type":"input"}))?
        } else {
            self.add(
                LOAD,
                p,
                E,
                json!({"type":"output","filter_mode":"whitelist","filters":[
                {"index":1,"name":k,"quality":"normal","comparator":"="},
                {"index":2,"name":k,"quality":"normal","comparator":"="}]}),
            )?
        };
        self.tag(p, k);
        self.ports.push((p, k.into(), out));
        Ok(id)
    }
    pub fn bounds(&self) -> (P, P) {
        let (mut lo, mut hi) = (P(i32::MAX, i32::MAX), P(i32::MIN, i32::MIN));
        for &P(x, y) in self.occ.keys() {
            lo = P(lo.0.min(x), lo.1.min(y));
            hi = P(hi.0.max(x + 1), hi.1.max(y + 1));
        }
        (lo, hi)
    }
    /// Independent of test fixtures and of the order in which poles are installed.
    pub(crate) fn production_bounds(&self) -> Option<(P, P)> {
        self.equipment_bounds(false)
    }
    /// Body dimensions include permanent grid infrastructure and exclude test ports.
    pub(crate) fn body_bounds(&self) -> Option<(P, P)> {
        self.equipment_bounds(true)
    }
    fn equipment_bounds(&self, include_poles: bool) -> Option<(P, P)> {
        self.entities
            .iter()
            .filter(|e| !e.external() && e.name != POWER && (include_poles || !e.is_pole()))
            .map(|e| {
                let lo = e.pos - P(e.size.0 / 2, e.size.1 / 2);
                (lo, lo + e.size)
            })
            .reduce(|(a, z), (l, h)| (P(a.0.min(l.0), a.1.min(l.1)), P(z.0.max(h.0), z.1.max(h.1))))
    }
    /// Rotate about the origin. Tile centers sit on half-integers. The
    /// anchor of an even-height footprint lies on a horizontal grid line.
    pub(crate) fn clockwise(&mut self) {
        let tile = |P(x, y): P| P(-y - 1, x);
        let right = |d: u8| (d + 1) % 4;
        for e in &mut self.entities {
            e.pos = P(-e.pos.1 - e.size.1 % 2, e.pos.0);
            e.size = P(e.size.1, e.size.0);
            e.d = right(e.d);
        }
        self.occ = std::mem::take(&mut self.occ)
            .into_iter()
            .map(|(p, i)| (tile(p), i))
            .collect();
        self.tunnel_barriers=std::mem::take(&mut self.tunnel_barriers).into_iter().map(|(p,mask)|(tile(p),mask)).collect();
        for set in [&mut self.reserved, &mut self.heat_clearance] {
            *set = std::mem::take(set).into_iter().map(tile).collect();
        }
        for p in &mut self.power_reserve {
            *p = tile(*p);
        }
        for (used, slots) in &mut self.hands {
            for p in used.iter_mut().chain(slots) {
                *p = tile(*p)
            }
        }
        for p in self
            .pipes
            .values_mut()
            .chain(self.terminals.values_mut())
            .flatten()
        {
            *p = tile(*p);
        }
        for (p, d, _) in &mut self.faces {
            *p = tile(*p);
            *d = right(*d);
        }
        self.openings = std::mem::take(&mut self.openings)
            .into_iter()
            .map(|(p, k)| (tile(p), k))
            .collect();
        for tail in &mut self.tails {
            tail.drop = tile(tail.drop);
            tail.forward = right(tail.forward);
            tail.toward = right(tail.toward);
        }
        for t in &mut self.tunnels {
            t.a = tile(t.a);
            t.b = tile(t.b);
            t.d = right(t.d);
        }
        for (p, _, _) in &mut self.ports {
            *p = tile(*p)
        }
        self.feeder_load = std::mem::take(&mut self.feeder_load)
            .into_iter()
            .map(|(p, q)| (tile(p), q))
            .collect();
    }
    pub fn append(&mut self, other: &Self, offset: P) -> Answer<()> {
        let base = self.entities.len();
        for e in &other.entities {
            let mut moved = e.clone();
            moved.pos = moved.pos + offset;
            self.insert(moved)?;
        }
        self.wires.extend(
            other
                .wires
                .iter()
                .map(|&[a, b, c, d]| [a + base, b, c + base, d]),
        );
        self.reserved
            .extend(other.reserved.iter().map(|&p| p + offset));
        self.power_reserve.extend(other.power_reserve.iter().map(|&p|p+offset));
        self.tunnel_barriers.extend(other.tunnel_barriers.iter().map(|(&p,&mask)|(p+offset,mask)));
        let shift_face = |face: &[P]| face.iter().map(|&p| p + offset).collect::<Vec<_>>();
        self.hands.extend(
            other
                .hands
                .iter()
                .map(|(used, slots)| (shift_face(used), shift_face(slots))),
        );
        self.heat_clearance
            .extend(other.heat_clearance.iter().map(|&p| p + offset));
        for (k, ps) in &other.pipes {
            self.pipes
                .entry(k.clone())
                .or_default()
                .extend(ps.iter().map(|&p| p + offset));
        }
        for (k, ps) in &other.terminals {
            self.terminals
                .entry(k.clone())
                .or_default()
                .extend(ps.iter().map(|&p| p + offset));
        }
        self.faces.extend(
            other
                .faces
                .iter()
                .map(|(p, d, k)| (*p + offset, *d, k.clone())),
        );
        self.openings
            .extend(other.openings.iter().map(|(&p, k)| (p + offset, k.clone())));
        self.tails
            .extend(other.tails.iter().map(|t| t.shift(offset)));
        self.tunnels.extend(other.tunnels.iter().map(|t| Tunnel {
            a: t.a + offset,
            b: t.b + offset,
            ..*t
        }));
        self.feeder_load
            .extend(other.feeder_load.iter().map(|(&p, &q)| (p + offset, q)));
        self.ports.extend(
            other
                .ports
                .iter()
                .map(|(p, k, out)| (*p + offset, k.clone(), *out)),
        );
        Ok(())
    }
    // A straight, unused belt after the last pickup can end one tile
    // earlier. Removing an obstruction could open a second underground span.
    fn unused_terminal(&self, pin: Pin) -> bool {
        let Some(source) = self.get(pin.p) else {
            return false;
        };
        let id = self.occ[&pin.p] + 1;
        if !source.name.ends_with("transport-belt")
            || source.attrs.get("control_behavior").is_some()
            || self.wires.iter().any(|w| w[0] == id || w[2] == id)
            || self.tails.iter().any(|t| t.drop == pin.p)
            // Removing the crossing of another belt can expose an empty
            // span. A pipe pair remains legal without a surface crossing.
            || self.tunnels.iter().any(|t| t.layer != 3 && t.inside().any(|p| p == pin.p))
            || self.get(pin.before()).is_none_or(|e| {
                !e.name.ends_with("belt") || e.d != pin.d || e.attrs["type"] == "input"
            })
        {
            return false;
        }
        for d in [N, E, S, W] {
            let Some(e) = self.get(pin.p.step(d, 1)) else {
                continue;
            };
            if e.name.ends_with("inserter")
                || (d % 2 != pin.d % 2
                    && (e.name.ends_with("belt") || e.name.ends_with("splitter") || e.name == LOAD)
                    && e.d == (d + 2) % 4
                    && e.attrs["type"] != "input")
            {
                return false;
            }
        }
        [N, E, S, W].iter().all(|&d| {
            self.get(pin.p.step(d, 2))
                .is_none_or(|e| e.hand_reach()!=Some(2) || e.d % 2 != d % 2)
        })
    }
    /// Check each planned crossing against the first same-tier mouth in
    /// travel order. Perpendicular lines and parallel tiers pair independently.
    pub(crate) fn check_belt_pairs(&self) -> Answer<()> {
        let mut paired = vec![false; self.entities.len()];
        for t in self.tunnels.iter().filter(|t| t.layer != 3) {
            let belt = BeltTier::by_layer(t.layer).ok_or("未知地下带等级")?;
            let span = t.a.distance(t.b);
            if !(1..=belt.reach()).contains(&span) || t.a.step(t.d, span) != t.b {
                return Err(format!("地下带方向或间距无效 {:?}", t.a));
            }
            for (p, kind) in [(t.a, "input"), (t.b, "output")] {
                let Some(&i) = self.occ.get(&p) else {
                    return Err(format!("地下带缺少端点 {p:?}"));
                };
                let e = &self.entities[i];
                if e.d != t.d || e.name != belt.underground || e.attrs["type"] != kind || paired[i]
                {
                    return Err(format!("地下带配对冲突 {p:?}"));
                }
                paired[i] = true;
            }
            for p in t.inside() {
                if let Some(e) = self.get(p) {
                    if e.name == belt.underground && e.d % 2 == t.d % 2 {
                        return Err(format!("地下带被同级端点截断 {p:?}"));
                    }
                }
            }
        }
        for (e, paired) in self.entities.iter().zip(paired) {
            if !paired && e.name.ends_with("underground-belt") {
                return Err(format!("未配对的地下带 {:?}", e.pos));
            }
        }
        Ok(())
    }

    /// A lateral feeder sees only one lane of an underground mouth.
    /// Opening the span can turn the same approach into a two-lane bend.
    pub(crate) fn filters_lanes(&self,t:&Tunnel)->bool {
        t.layer != 3 && self.isolates_lanes(t.a, t.b, t.d)
    }

    fn side_loaded_mouths(&self, a: P, z: P, d: u8) -> bool {
        [a, z].into_iter().any(|p| {
            [(d + 1) % 4, (d + 3) % 4].into_iter()
                .any(|s| self.feeds_belt(p.step(s, -1), s))
        })
    }

    /// A belt between two mouths also has to stay isolated from any
    /// perpendicular feed that cannot turn or terminate one tile earlier.
    pub(crate) fn isolates_lanes(&self, a: P, z: P, d: u8) -> bool {
        let sides = [(d + 1) % 4, (d + 3) % 4];
        if self.side_loaded_mouths(a, z, d) {
            return true;
        }
        (1..a.distance(z)).any(|i| {
            let p = a.step(d, i);
            !self.occ.contains_key(&p) && sides.into_iter().any(|s| {
                let pin = Pin::new(p.step(s, -1), s);
                self.feeds_belt(pin.p, s)
                    && !self.unused_terminal(pin)
                    && crate::fabric::pickup_turn(self, pin).is_none()
            })
        })
    }

    /// Normalized spans must clear an obstacle or select a lane.
    pub(crate) fn check_belt_spans(&self)->Answer<()> {
        self.check_belt_pairs()?;
        for t in self.tunnels.iter().filter(|t|t.layer!=3) {
            if !self.filters_lanes(t) && !t.inside().any(|p| self.occ.contains_key(&p)) {
                return Err(format!("地下带跨越空地 {:?}",t.a));
            }
        }
        Ok(())
    }

    /// A local edit that clears a crossing must be able to open it safely.
    pub fn open_spans(&mut self) -> Answer<()> {
        self.expand_spans(false)
    }

    /// A routed floor may use an underground section to separate two
    /// flows even when the intermediate tiles are empty.
    pub(crate) fn finish_spans(&mut self) -> Answer<()> {
        self.expand_spans(true)
    }

    fn expand_spans(&mut self, preserve_feeds: bool) -> Answer<()> {
        // Expand short crossings first. Each new surface belt can be a
        // physical obstruction for a longer crossing in the other direction.
        let mut tunnels = self.tunnels.clone();
        tunnels.sort_by_key(|t| t.a.distance(t.b));
        let mut occupied = BTreeSet::new();
        let mut retained = Vec::new();
        let mut turns = Vec::new();
        let mut unused = BTreeSet::new();
        let mut clear = Vec::new();
        for t in tunnels {
            if t.layer == 3 || self.side_loaded_mouths(t.a, t.b, t.d)
                || preserve_feeds && self.isolates_lanes(t.a, t.b, t.d)
                || t.inside()
                    .any(|p| self.occ.contains_key(&p) || occupied.contains(&p))
            {
                retained.push(t);
                continue;
            }
            let Some(mouth) = self.get(t.a) else {
                return Err("地下带缺少入口".into());
            };
            let Some(prefix) = mouth.name.strip_suffix("underground-belt") else {
                return Err("地下带入口实体无效".into());
            };
            if self.get(t.b).is_none_or(|e| e.name != mouth.name) {
                return Err("地下带两端类型不一致".into());
            }
            let name = format!("{prefix}transport-belt");
            for p in t.inside() {
                for d in [(t.d + 1) % 4, (t.d + 3) % 4] {
                    let source = Pin::new(p.step(d, -1), d);
                    if !self.get(source.p).is_some_and(|e| {
                        e.d == d
                            && (e.name.ends_with("belt")
                                || e.name.ends_with("splitter")
                                || e.name == LOAD)
                            && e.attrs["type"] != "input"
                    }) {
                        continue;
                    }
                    if self.unused_terminal(source) {
                        unused.insert(source.p);
                        continue;
                    }
                    let Some(to) = crate::fabric::pickup_turn(self, source) else {
                        return Err(format!("地下带转地面会引入侧入 {p:?}"));
                    };
                    turns.push((self.occ[&source.p], to));
                }
                occupied.insert(p);
            }
            clear.push((t, name));
        }
        // Validate both flanks of every opening before moving any endpoint.
        self.tunnels = retained;
        for (id, d) in turns {
            self.entities[id].d = d;
        }
        self.remove_unwired(&unused);
        for (t, name) in clear {
            for p in [t.a, t.b] {
                let e = &mut self.entities[self.occ[&p]];
                e.name.clone_from(&name);
                if let Some(fields) = e.attrs.as_object_mut() {
                    fields.remove("type");
                }
            }
            let cargo = self.entities[self.occ[&t.a]].cargo.clone();
            for p in t.inside() {
                let id = self.add(&name, p, t.d, json!({}))?;
                self.entities[id].cargo.clone_from(&cargo);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_second_belt_requires_the_unused_terminal_as_an_obstacle() -> Answer<()> {
        for layer in [1, 3] {
            let mut b = Board::default();
            b.underground(P(0, 0), P(0, 2), S, 1)?;
            b.underground(P(-1, -1), P(-1, 3), S, layer)?;
            b.belt(P(-2, 1), E)?;
            b.belt(P(-1, 1), E)?;
            for _ in 0..4 {
                let mut expanded = b.clone();
                expanded.finish_spans()?;
                assert_eq!(expanded.tunnels.len(), if layer == 3 { 1 } else { 2 });
                expanded.check_belt_spans()?;
                b.clockwise();
            }
        }
        Ok(())
    }

    #[test]
    fn rotation_preserves_footprints_and_tunnel_mouths() -> Answer<()> {
        let mut b = Board::default();
        b.underground(P(0, 2), P(5, 2), E, 1)?;
        b.add("turbo-splitter", P(2, 2), E, json!({}))?;
        b.add("recycler", P(4, 4), N, json!({}))?;
        b.pipe(P(2, 6), "water")?;
        b.reserved.insert(P(-4, 6));
        let initial = b.clone();
        for _ in 0..4 {
            b.clockwise();
            b.check_belt_spans()?;
            for (i, e) in b.entities.iter().enumerate() {
                assert!(e.tiles().all(|p| b.occ.get(&p) == Some(&i)));
            }
        }
        assert_eq!(b.occ, initial.occ);
        assert_eq!(b.reserved, initial.reserved);
        assert_eq!(b.pipes, initial.pipes);
        for (e, old) in b.entities.iter().zip(initial.entities) {
            assert_eq!((e.pos, e.d, e.size), (old.pos, old.d, old.size));
        }
        Ok(())
    }

    #[test]
    fn side_feeding_either_mouth_retains_its_lane_filter()->Answer<()>{
        for p in [P(1,1),P(4,1)]{
            let mut b=Board::default();
            b.underground(P(1,1),P(4,1),E,1)?;
            b.belt(p.step(N,1),S)?;
            for _ in 0..4{
                b.open_spans()?;
                assert_eq!(b.tunnels.len(),1);
                b.check_belt_spans()?;
                b.clockwise();
            }
        }
        Ok(())
    }

    #[test]
    fn opening_a_span_cannot_join_an_independent_feeder() -> Answer<()> {
        let mut b = Board::default();
        b.underground(P(0, 1), P(4, 1), E, 1)?;
        b.belt(P(2, 0), S)?;
        for _ in 0..4 {
            assert!(b.open_spans().is_err());
            b.finish_spans()?;
            assert_eq!(b.tunnels.len(), 1);
            b.check_belt_spans()?;
            b.clockwise();
        }
        b.belt(P(2, -1), S)?;
        b.open_spans()?;
        assert!(b.tunnels.is_empty());
        assert!(b.get(P(2, 0)).is_none());
        Ok(())
    }

    #[test]
    fn opposite_bores_on_one_axis_compete_for_the_same_tier() -> Answer<()> {
        let mut b = Board::default();
        b.underground(P(0, 0), P(6, 0), E, 7)?;
        b.underground(P(7, 0), P(2, 0), W, 7)?;
        assert!(b.check_belt_spans().is_err());
        Ok(())
    }

    #[test]
    fn physical_mouth_pairs_must_match_the_planned_path() -> Answer<()> {
        let mut b = Board::default();
        b.underground(P(0, 0), P(10, 0), E, 1)?;
        assert!(b.check_belt_spans().is_err());
        b.underground(P(2, 0), P(6, 0), E, 7)?;
        b.add(HEAT, P(4, 0), N, json!({}))?;
        b.check_belt_spans()?;
        let end = b.occ[&P(10, 0)];
        b.entities[end].d = W;
        assert!(b.check_belt_spans().is_err());
        b.entities[end].d = E;
        b.underground(P(3, 0), P(5, 0), E, 1)?;
        assert!(b.check_belt_spans().is_err());
        Ok(())
    }

    #[test]
    fn each_belt_layer_uses_its_own_mouth_and_reach() {
        for tier in BeltTier::ALL {
            let mut b = Board::default();
            let a = P(2, 2);
            let z = a.step(E, tier.reach());
            assert!(b.underground(a, z.step(E, 1), E, tier.layer).is_err());
            assert!(b.underground(a, z, E + 4, tier.layer).is_err());
            assert!(b.entities.is_empty());
            b.underground(a, z, E, tier.layer).unwrap();
            assert_eq!(b.get(a).unwrap().name, tier.underground);
            assert_eq!(b.get(z).unwrap().name, tier.underground);
            b.open_spans().unwrap();
            assert_eq!(b.entities.len() as i32, tier.reach() + 1);
            assert!(b.entities.iter().all(|e| e.name == tier.ground));
        }
    }
}
