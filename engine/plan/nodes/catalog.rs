//! Space Age device parameters sampled at the same revision as the recipe graph.
use crate::catalog::{Map, Rates};
use crate::quality::Grade;
use serde::Deserialize;
use serde_json::Value;
use std::sync::OnceLock;

pub(crate) const DATA: &str = include_str!("../../../resources/nodes.json");

#[derive(Deserialize)]
pub(crate) struct Rules {
    pub version: String,
    pub devices: Map<Device>,
    pub footprints: Map<[i32; 2]>,
    pub deposits: Map<Deposit>,
    pub shore: Map<Shore>,
    pub technologies: Map<Technology>,
    pub day: Rates,
    pub power: Map<Value>,
    pub research_speed: Vec<f64>,
    pub research_productivity: f64,
    pub mining_productivity: f64,
    pub launch_ticks: Map<u64>,
    pub cargo_closed_ticks: Map<u64>,
    pub resource_drain: Rates,
}
pub(crate) fn data() -> &'static Rules {
    static DATASET: OnceLock<Rules> = OnceLock::new();
    DATASET.get_or_init(|| serde_json::from_str(DATA).expect("bundled device rules"))
}

#[derive(Deserialize)]
pub(crate) struct Deposit {
    pub sites: Vec<String>,
    pub category: String,
    pub time: f64,
    pub product: String,
    pub amount: f64,
    pub fluid: Option<(String, f64)>,
    pub normal: Option<f64>,
    pub minimum: Option<f64>,
}
#[derive(Deserialize)]
pub(crate) struct Shore {
    pub tile: String,
    pub fluid: String,
    pub destroy: bool,
    #[serde(default)]
    pub blocked_underground: Vec<String>,
}
impl Shore {
    pub(crate) fn blocked_layers(&self) -> u16 {
        self.blocked_underground
            .iter()
            .filter_map(|k| {
                if k == "pipe-to-ground" {
                    Some(3)
                } else {
                    crate::board::BeltTier::by_name(k).map(|t| t.layer)
                }
            })
            .fold(0, |bits, layer| bits | (1 << layer))
    }
}
#[derive(Deserialize)]
pub(crate) struct Technology {
    pub time: f64,
    pub packs: Rates,
    pub count: Option<u64>,
    pub count_formula: Option<String>,
}
#[derive(Deserialize, Default)]
#[serde(default)]
pub(crate) struct Device {
    pub ports: Vec<Port>,
    pub shore_tiles: Vec<[i32; 2]>,
    pub collision_box: [[f64; 2]; 2],
    pub fluid_source_offset: Option<[i32; 2]>,
    pub module_inventory: Option<i32>,
    pub kind: String,
    pub width: i32,
    pub height: i32,
    pub slots: usize,
    pub drain_w: f64,
    pub drain: f64,
    pub watts: Rates,
    pub active_w: f64,
    pub output_w: Rates,
    pub speed: Rates,
    pub fluid_s: Rates,
    pub mining_bonus: bool,
    pub mining_radius: Rates,
    pub parts: u64,
    pub burner: bool,
    pub effectivity: f64,
    pub buffer_j: Rates,
    pub inputs: Vec<String>,
    pub resource_categories: Vec<String>,
    pub surface_conditions: Vec<Value>,
    pub maximum_temperature: f64,
    pub minimum_input_temperature: f64,
    pub target_temperature: f64,
}
#[derive(Deserialize)]
pub(crate) struct Port {
    pub x: f64,
    pub y: f64,
    pub d: u8,
    pub fluid: Option<String>,
    pub output: bool,
}
impl Device {
    pub fn allowed(&self, site: &Rates) -> bool {
        self.surface_conditions.iter().all(|c| {
            let n = site
                .get(c["property"].as_str().unwrap_or_default())
                .copied()
                .unwrap_or_default();
            c["min"].as_f64().is_none_or(|min| n >= min)
                && c["max"].as_f64().is_none_or(|max| n <= max)
        })
    }

    pub fn electric_w(&self, grade: Grade, consumption: f64) -> f64 {
        if self.burner
            || self.watts.is_empty()
            || matches!(
                self.kind.as_str(),
                "accumulator" | "generator" | "solar-panel" | "reactor" | "boiler"
            )
        {
            return 0.;
        }
        let w = self.watts[grade.name()];
        if self.kind == "beacon" || self.kind == "roboport" {
            return w.round();
        }
        (w * consumption + self.drain_w).ceil()
    }
}

pub(super) fn rotate([mut x, mut y]: [i32; 2], d: u8) -> crate::board::P {
    for _ in 0..d {
        (x, y) = (-y, x)
    }
    crate::board::P(x, y)
}

impl Device {
    pub(crate) fn interaction_radius(&self) -> i32 {
        let land = self
            .shore_tiles
            .iter()
            .flatten()
            .map(|x| x.abs())
            .max()
            .unwrap_or_default();
        let collision = self
            .collision_box
            .iter()
            .flatten()
            .map(|x| (2. * x.abs()).ceil() as i32)
            .max()
            .unwrap_or_default();
        land.max(collision)
    }

    /// Pair geometry is expressed in the frame of the north-facing device.
    /// Shore tiles may overlap. Each base must stay on dry terrain.
    pub(crate) fn compatible(&self, p: crate::board::P, d: u8) -> bool {
        if self.shore_tiles.contains(&[p.0, p.1])
            || self
                .shore_tiles
                .iter()
                .any(|&t| p + rotate(t, d) == crate::board::P(0, 0))
        {
            return false;
        }
        let [[left, top], [right, bottom]] = self.collision_box;
        let (mut x, mut y, mut u, mut v) = (left, top, right, bottom);
        for _ in 0..d {
            (x, y, u, v) = (-v, x, -y, u)
        }
        x + f64::from(p.0) >= right
            || u + f64::from(p.0) <= left
            || y + f64::from(p.1) >= bottom
            || v + f64::from(p.1) <= top
    }

    pub(crate) fn pitch(&self) -> i32 {
        (1..=self.interaction_radius())
            .find(|&dx| self.compatible(crate::board::P(dx, 0), 0))
            .unwrap_or_else(|| self.interaction_radius() + 1)
    }
}
