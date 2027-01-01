//! Numeric game data shared with the offline verifier. Fluid sockets follow
//! prototype order, so ingredient and product maps must retain insertion order.

use serde::de::{MapAccess, Visitor};
use serde::{Deserialize, Deserializer};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    sync::OnceLock,
};

mod profiles;
pub use profiles::recipes;

pub type Map<T> = BTreeMap<String, T>;
pub type Rates = Map<f64>;
pub const PACKS: [&str; 6] = [
    "automation-science-pack",
    "logistic-science-pack",
    "military-science-pack",
    "chemical-science-pack",
    "production-science-pack",
    "utility-science-pack",
];
pub const BASE_RAW: [&str; 6] = [
    "stone",
    "coal",
    "iron-ore",
    "copper-ore",
    "water",
    "crude-oil",
];
pub const VULCANUS_RAW: [&str; 5] = ["calcite", "lava", "sulfuric-acid", "coal", "tungsten-ore"];
pub const FULGORA_RAW: [&str; 2] = ["scrap", "heavy-oil"];
pub const AQUILO_RAW: [&str; 5] = [
    "ammoniacal-solution",
    "fluorine",
    "lithium-brine",
    "crude-oil",
    "holmium-plate",
];

pub fn local_inputs(surface: &str) -> Option<&'static [&'static str]> {
    match surface {
        "vulcanus" => Some(&VULCANUS_RAW),
        "fulgora" => Some(&FULGORA_RAW),
        "aquilo" => Some(&AQUILO_RAW),
        _ => None,
    }
}
pub const BASE: [&str; 6] = [
    "stone",
    "coal",
    "molten-iron",
    "molten-copper",
    "water",
    "crude-oil",
];

fn ordered<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<(String, f64)>, D::Error> {
    struct Pairs;
    impl<'de> Visitor<'de> for Pairs {
        type Value = Vec<(String, f64)>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("ordered quantities")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut pairs = Vec::new();
            while let Some(pair) = map.next_entry()? {
                pairs.push(pair);
            }
            Ok(pairs)
        }
    }
    d.deserialize_map(Pairs)
}

#[derive(Deserialize)]
struct Condition {
    property: String,
    min: Option<f64>,
    max: Option<f64>,
}
fn permits(conditions: &[Condition], properties: &Rates) -> bool {
    conditions.iter().all(|c| {
        properties
            .get(&c.property)
            .is_some_and(|&x| c.min.is_none_or(|a| x >= a) && c.max.is_none_or(|z| x <= z))
    })
}

#[derive(Deserialize)]
pub struct Burner {
    pub item: String,
    pub joules: f64,
    pub watts: f64,
    pub effectivity: f64,
}
#[derive(Deserialize)]
pub struct Machine {
    pub footprint: Option<[i32; 2]>,
    pub vector_to_place_result: Option<[f64; 2]>,
    #[serde(default)]
    pub use_mirroring: bool,
    #[serde(default)]
    pub automatic: bool,
    pub size: i32,
    pub slots: usize,
    pub speed: f64,
    pub prod: f64,
    pub beacons: bool,
    pub burner: Option<Burner>,
    pub fluid_ports: Vec<(String, i32, f64, f64)>,
    /// Indices into fluid_ports whose pipe connection permits flow in both directions.
    #[serde(default)]
    pub bidirectional_ports: Vec<usize>,
    categories: Vec<String>,
    surface_conditions: Vec<Condition>,
    #[serde(default)]
    pub planning_only: bool,
}

#[derive(Deserialize)]
pub struct Interval {
    pub min: f64,
    pub max: f64,
}

#[derive(Deserialize)]
pub struct Recipe {
    pub time: f64,
    pub prod: bool,
    pub limit: f64,
    categories: Vec<String>,
    #[serde(default)]
    surface_conditions: Vec<Condition>,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    parameter: bool,
    pub independent_probability: Option<Rates>,
    pub shared_probability: Option<Map<Interval>>,
    probability: Option<Value>,
    pub(crate) extra_count_fraction: Option<Value>,
    #[serde(deserialize_with = "ordered")]
    pub inputs: Vec<(String, f64)>,
    #[serde(deserialize_with = "ordered")]
    pub outputs: Vec<(String, f64)>,
    #[serde(default)]
    pub ignored_by_productivity: Rates,
    #[serde(default)]
    pub ignored_by_stats: Rates,
    #[cfg(not(target_arch = "wasm32"))]
    #[serde(default)]
    pub input_ignored_by_stats: Rates,
    #[serde(default)]
    pub socket_indices: Map<Map<Vec<usize>>>,
    #[serde(default)]
    pub shared_sockets: Map<Map<Vec<Vec<usize>>>>,
}
impl Recipe {
    pub fn deterministic(&self) -> bool {
        !self.hidden
            && !self.parameter
            && !self.outputs.is_empty()
            && self.independent_probability.is_none()
            && self.shared_probability.is_none()
            && self.extra_count_fraction.is_none()
            && self.probability.is_none()
    }
}

#[derive(Deserialize)]
pub struct Drill {
    pub footprint: [i32; 2],
    pub vector_to_place_result: [f64; 2],
    pub use_mirroring: bool,
    pub burner: bool,
}

#[derive(Deserialize)]
pub struct Inserter {
    pub use_mirroring: bool,
    pub pickup: [f64; 2],
    pub insert: [f64; 2],
    pub filters: usize,
    pub wait_for_full_hand: bool,
    pub belt_layers: usize,
    pub burner: bool,
}

#[derive(Deserialize)]
pub struct Beacon {
    pub reach: i32,
    pub base: f64,
    pub per_quality: f64,
    pub profile: Vec<f64>,
    pub slots: f64,
}
#[derive(Deserialize, Default)]
pub struct Thermal {
    pub pipe_capacity: f64,
    pub tower_capacity: f64,
    pub freezing: f64,
    pub maximum: f64,
    pub watts: f64,
    pub effectivity: f64,
    pub fuels: Rates,
    pub ports: Vec<(i32, i32, i32)>,
}
#[derive(Deserialize)]
pub struct Belt {
    pub speed: f64,
    pub reach: i32,
}
#[derive(Deserialize, Default)]
pub struct Rocket {
    pub weight: u64,
    pub slots: u64,
}
#[derive(Deserialize)]
pub struct Cargo {
    pub weight: f64,
    pub stack: u64,
}
#[derive(Deserialize)]
pub struct Catalog {
    pub game: String,
    #[serde(skip)]
    pub site_order: Vec<String>,
    #[serde(skip)]
    machine_order: Vec<String>,
    #[serde(default)]
    pub rocket: Rocket,
    #[serde(default)]
    pub cargo: Map<Cargo>,
    #[serde(default)]
    pub spoil_ticks: Map<u64>,
    pub version: String,
    pub surfaces: Map<Rates>,
    #[serde(default)]
    pub furnace_fuels: Rates,
    pub machines: Map<Machine>,
    pub fluids: Rates,
    pub recipes: Map<Recipe>,
    pub bonus: Map<(String, f64)>,
    pub levels: Rates,
    pub modules: Map<Rates>,
    pub stack_sizes: Map<usize>,
    pub heating: Vec<String>,
    entity_conditions: Map<Vec<Condition>>,
    pub heat_watts: Rates,
    #[serde(default)]
    pub lightning: Rates,
    #[serde(default)]
    pub thermal: Thermal,
    pub drills: Map<Drill>,
    pub inserters: Map<Inserter>,
    pub steel_chest_slots: usize,
    pub pipe_reach: i32,
    pub belts: Map<Belt>,
    pub beacon: Beacon,
}

pub fn data() -> &'static Catalog {
    static DB: OnceLock<Catalog> = OnceLock::new();
    DB.get_or_init(|| profiles::load("space-age"))
}
pub fn profile(game: &str) -> Result<&'static Catalog, String> {
    static VANILLA: OnceLock<Catalog> = OnceLock::new();
    match game {
        "base" => Ok(VANILLA.get_or_init(|| profiles::load("base"))),
        "space-age" => Ok(data()),
        other => Err(format!("未知数据集 {other}")),
    }
}

pub fn labels() -> &'static Map<String> {
    static LABELS: OnceLock<Map<String>> = OnceLock::new();
    LABELS.get_or_init(|| {
        serde_json::from_str(include_str!("../resources/labels.json")).expect("embedded labels")
    })
}
pub fn label(key: &str) -> &str {
    labels().get(key).map_or(key, String::as_str)
}

impl Catalog {
    pub fn allowed(&self, entity: &str, site: &str) -> bool {
        self.entity_conditions
            .get(entity)
            .is_none_or(|v| permits(v, &self.surfaces[site]))
    }
    pub fn is_fluid(&self, k: &str) -> bool {
        self.fluids.contains_key(k)
    }
    pub(crate) fn inventory_stack(&self, item: &str) -> Option<usize> {
        self.stack_sizes.get(item).copied()
    }

    /// All calibrated inserters carry at most sixteen items per swing.
    pub fn stack(&self, k: &str) -> usize {
        self.inventory_stack(k).unwrap_or(16).min(16)
    }
    pub fn belt_rate(&self, k: &str) -> f64 {
        if self.game == "base" {
            self.belts["express"].speed * 480.
        } else {
            crate::inserters::belt(k).rate(self, k)
        }
    }
    pub(crate) fn transmission(&self, towers: usize, beacon: crate::quality::Grade) -> f64 {
        if towers == 0 {
            return 0.;
        }
        let b = &self.beacon;
        let n = towers.min(b.profile.len());
        n as f64 * b.slots * (b.base + beacon.level(self) * b.per_quality) * b.profile[n - 1]
    }
    pub fn building(&self, r: &Recipe, site: &str, choice: Option<&String>) -> Option<&str> {
        let props = self.surfaces.get(site)?;
        if !r.deterministic() || !permits(&r.surface_conditions, props) {
            return None;
        }
        self.machines
            .iter()
            .filter(|(k, m)| {
                !m.planning_only
                    && choice.is_none_or(|name| name == *k)
                    && permits(&m.surface_conditions, props)
                    && r.categories.iter().any(|c| m.categories.contains(c))
            })
            .max_by(|(_, a), (_, b)| {
                a.burner
                    .is_none()
                    .cmp(&b.burner.is_none())
                    .then(a.prod.total_cmp(&b.prod))
                    .then(a.slots.cmp(&b.slots))
                    .then(a.speed.total_cmp(&b.speed))
                    .then(b.size.cmp(&a.size))
            })
            .map(|(k, _)| k.as_str())
    }
    pub fn display(&self) -> Value {
        let mut items = Map::<Map<Vec<String>>>::new();
        for (name, r) in &self.recipes {
            // Ingredients of probabilistic recipes are valid external inputs.
            // Only a supported production route adds a target surface.
            if r.hidden || r.parameter {
                continue;
            }
            for (k, _) in &r.inputs {
                items.entry(k.clone()).or_default();
            }
            if !r.deterministic() {
                continue;
            }
            for (k, _) in &r.outputs {
                items.entry(k.clone()).or_default();
            }
            if name == crate::catalyst::RECIPE {
                // The closed loop exposes only its net feed and surplus.
                use crate::catalyst::{FEED, PRODUCT, SURFACE};
                items
                    .entry(PRODUCT.into())
                    .or_default()
                    .insert(SURFACE.into(), vec![FEED.into()]);
                continue;
            }
            if r.outputs.iter().filter(|(k, _)| !self.is_fluid(k)).count() > 1 {
                continue;
            }
            for site in self.surfaces.keys() {
                let Some(build) = self.building(r, site, None) else {
                    continue;
                };
                let mut inputs: Vec<String> = r.inputs.iter().map(|(k, _)| k.clone()).collect();
                if let Some(b) = &self.machines[build].burner {
                    if !inputs.contains(&b.item) {
                        inputs.push(b.item.clone());
                    }
                }
                for (k, _) in &r.outputs {
                    if inputs.contains(k) {
                        continue;
                    }
                    let by_site = items.entry(k.clone()).or_default();
                    if !by_site.contains_key(site) || name == k {
                        by_site.insert(site.clone(), inputs.clone());
                    }
                }
            }
        }
        let items:Vec<_>=items.iter().map(|(k,sites)|{
            let inputs=sites.get("nauvis").or_else(||sites.values().next()).cloned().unwrap_or_default();
            json!({"name":k,"label":label(k),"fluid":self.is_fluid(k),"surfaces":sites.keys().collect::<Vec<_>>(),
                "default_raw":inputs,"raw_by_surface":sites})
        }).collect();
        let mut sites = self.surfaces.keys().collect::<Vec<_>>();
        sites.sort_by_key(|s| (*s != "nauvis", *s == "space-platform", *s));
        let surface_raw = self
            .surfaces
            .keys()
            .filter_map(|k| local_inputs(k).map(|items| (k, items)))
            .collect::<std::collections::BTreeMap<_, _>>();
        let nodes=if self.game=="space-age"{crate::plan::nodes::catalog(self)}else{Value::Null};
        json!({"nodes":nodes,"version":self.version,"generator_version":crate::GENERATOR_VERSION,"surfaces":sites,"heating":self.heating,"items":items,"labels":labels(),"base_raw":BASE, "surface_raw":surface_raw,"settings":crate::plan::defaults(self)})
    }
    pub fn materials(&self) -> BTreeSet<&str> {
        self.recipes
            .values()
            .filter(|r| !r.parameter)
            .flat_map(|r| r.inputs.iter().chain(&r.outputs))
            .map(|(k, _)| k.as_str())
            .collect()
    }
}
