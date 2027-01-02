use super::{Answer, Map, Rates};
use crate::catalog::{profile, Catalog, BASE, BASE_RAW, PACKS};
use crate::linear::{decimal, number, scalar, whole, Q};
use num_traits::Zero;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeSet;

const DESIGN: &[&str] = &[
    "objective",
    "reserve",
    "hand_use",
    "lane",
    "max_taps",
    "towers",
    "device_towers",
    "sink_contacts",
    "sink_population",
    "shared_bank",
    "shared_casting",
    "casting_span",
    "share_suppliers",
    "shared_branches",
    "shared_inlets",
    "repeat_bays",
    "variable_pitch",
    "align_receivers",
    "single_bank",
    "infill",
    "parallel_feeds",
    "buried_feeds",
    "opposed_pipes",
    "opposed_banks",
    "reverse_chain",
    "outer_rails",
    "mixed_inlets",
    "buffers",
    "direct",
    "switches",
    "compact",
    "shared",
    "fold",
    "fan_tails",
    "fan_pitch",
    "split_feeds",
    "serial_feeds",
    "recessed_feeds",
    "paired_pickups",
    "open_cores",
    "star",
    "star_pitch",
    "bridge",
    "rim",
    "islands",
    "casters",
    "pair",
    "share_targets",
    "supplement",
    "flexible",
    "side_ports",
    "bank",
    "outlets",
    "bulk_outlets",
    "seed",
    "choices",
    "machine_counts",
    "individual",
    "opposed",
    "pool_capacity",
    "pair_bus",
    "pooled_buses",
    "bus_rows",
    "contiguous_rows",
    "facing_suppliers",
    "independent_feeds",
    "feed_mode",
    "return_lanes",
    "assembly",
    "dense",
];
const FLOOR: &[&str] = &[
    "resolved",
    "shared_tracks",
    "perimeter_taps",
    "assignment",
    "recovery_supply",
    "headers",
    "parallel_rows",
    "recovery_links",
    "recovery_contacts",
    "recovery_storage",
    "recovery_capacity",
    "recovery_overlap",
    "recovery_reserve",
    "recovery_band",
    "recovery_sort",
    "recovery_faces",
    "recovery_rows",
    "recovery_lateral",
    "recovery_pack",
    "beacon_bands",
    "pack_columns",
    "packing_depth",
    "repack_pads",
    "repack_choice",
    "repack_span",
    "station_slack",
    "balance_stations",
    "output_ends",
    "sort_ports",
    "nest_inputs",
    "nest_stations",
    "free_drains",
    "dedicated_draws",
    "balanced_inputs",
    "redundant_feeds",
    "route_feedback",
    "recovery_share",
    "recovery_columns",
    "flow_rows",
    "span_supply",
    "contacts",
    "row_counts",
    "rotations",
    "sequence",
    "compaction",
    "refit",
    "inlet_faces",
    "feed_ends",
    "transverse",
    "regions",
    "variant",
    "rows",
    "gap",
    "aisle",
    "border",
    "aspect",
    "rounds",
    "seed",
    "anneal",
    "inventory",
    "align",
    "squeeze",
    "stitch",
    "align_rows",
    "free_outputs",
    "bank_weight",
    "pivot",
    "inset",
    "locality",
    "restarts",
    "contour",
    "intake",
    "trim",
    "rematch",
    "reverse",
    "trunk",
    "bundle",
    "rebalance",
    "escape",
    "source_capacity",
    "source_saving",
    "source_span",
    "tighten",
    "opposed_outlets",
    "crop",
    "compact_sinks",
    "inlets",
    "exchange",
    "supply_order",
    "through",
    "regional",
    "inlet_reserve",
    "frontage",
    "balance_ports",
    "residual",
    "pickup_routes",
    "paired_feeds",
    "collect",
    "spines",
    "route_focus",
    "grid_freedom",
    "grid_variant",
    "interlock",
    "packing",
    "route_pressure",
    "sequence_pair",
    "slicing",
    "banded",
    "spatial_inputs",
    "repair",
];
const ALLOCATION: &[&str] = &[
    "margin",
    "reserve_margin",
    "branch_reserve",
    "price",
    "pre_seconds",
    "post_seconds",
    "repairs",
    "single",
    "share",
    "turns",
    "swap_lanes",
    "arrival_limit",
    "inlet_run",
    "movable_inputs",
    "group_inputs",
    "inventory_contacts",
    "source_turns",
    "handoffs",
    "polish",
    "express",
    "simplify",
    "lock",
    "branch",
    "lattice",
    "legalize",
    "regular",
    "shorten",
    "nodes",
    "pipe_passes",
    "thin",
    "relocate",
    "reserve_power",
    "belt_price",
    "hull_price",
    "bend_price",
    "extra_pairs",
    "negotiate",
    "service",
    "previews",
    "axis_price",
    "early_bend",
    "archive",
    "guard_capacity",
    "joint_power",
    "exchanges",
];
const MINIMIZE: &[&str] = &[
    "area",
    "manhattan_hull",
    "compact",
    "logistics_tiles",
    "route_shape",
    "depth",
    "interface_width",
    "arms",
    "ups",
    "ups_entities",
    "belt_hand_contacts",
    "unpaired_arms",
    "unpaired_output_arms",
    "unpaired_chutes",
    "beacons",
    "machines",
    "entities",
    "cost",
    "inputs",
    "input_belts",
    "underground_pairs",
    "wiring",
    "belts",
    "pipes",
    "poles",
    "surface_belts",
    "underground_ends",
    "splitters",
    "belt_entities",
    "pipe_entities",
    "largest_void",
    "largest_clear_square",
    "equipment_gap_depth",
    "equipment_gaps",
    "largest_equipment_gap",
    "irregular_tiles",
    "cohesion_cost",
    "edge_recess_tiles",
    "detached_site_tiles",
    "row_mismatch_tiles",
    "remote_tiles",
    "remote_depth",
    "largest_remote_area",
    "process_span",
    "mean_process_gap",
    "max_process_gap",
    "pattern_loss",
    "belt_backtrack",
    "longest_belt_backtrack",
    "open_area",
    "receiver_gap_tiles",
    "open_area_2",
    "open_area_3",
    "inlet_open_area",
    "logistics_missing",
    "roboports",
    "construction_missing",
    "parallel_columns",
    "double_beacon_span",
    "beacon_order",
    "beacon_disorder",
    "beacon_disorder_area",
    "production_gap",
    "beacon_stagger",
    "beacon_irregularity",
    "aspect_ratio",
    "turns",
    "belt_turns",
    "belt_changes",
    "layout_complexity",
    "pipe_turns",
    "diagonal_wires",
    "pole_axes",
    "short_belts",
    "short_pipes",
    "heat_pipes",
    "heat_sources",
    "cost_index",
    "input_index",
    "routing_tiles",
    "pipe_tiles",
    "belt_tiles",
    "used",
    "empty_tiles",
    "width",
    "height",
    "underground",
];
const MAXIMIZE: &[&str] = &[
    "pattern_score",
    "repeat_score",
    "mirror_score",
    "arm_symmetry",
    "recycler_sorting",
    "occupancy",
    "non_routing_occupancy",
    "machine_occupancy",
    "beacon_joins",
    "beacon_run_score",
    "beacon_periodic_links",
    "beacon_periodic_sites",
    "longest_periodic_run",
    "arm_run_score",
    "machine_run_score",
    "row_score",
    "alignment",
    "direct",
    "shared_rows",
    "used_fraction",
    "across_rows",
];

#[derive(Clone, Copy, Debug, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Effort {
    First,
    Balanced,
    Deep,
    Continuous,
}

#[derive(Clone, Copy, Debug, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PlacementMode {
    #[default]
    Standard,
    Adaptive,
}

#[derive(Clone, Copy, Debug, Deserialize, Default, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SurplusStrategy {
    #[default]
    Auto,
    Direct,
    Manufacture,
}

/// A quick witness records the geometric constraints used to generate the
/// floor. Final admission and ranking always use the original job.
#[derive(Clone, Copy, Debug, Deserialize, serde::Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum RouteBounds {
    Requested,
    Interface,
    Depth,
    Free,
}

#[derive(Clone, Debug, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Job {
    pub per_min: Rates,
    pub sources: Vec<super::nodes::Spec>,
    pub sinks: Vec<super::nodes::Spec>,
    pub power_mw: Option<f64>,
    #[serde(skip)]
    pub(crate) auxiliary_mw: Option<f64>,
    #[serde(skip)]
    pub(crate) target_order: Vec<String>,
    pub spm: Option<f64>,
    pub game: String,
    pub surface: String,
    pub raw: Option<Vec<String>>,
    pub objective: String,
    pub optimize: Vec<Value>,
    pub seed: u32,
    pub levels: Map<u32>,
    pub recipes: Map<String>,
    pub buildings: Map<String>,
    pub furnace_fuel: Option<String>,
    pub(crate) quality: crate::quality::Quality,
    pub(crate) inserters: crate::inserters::Allowed,
    pub inserter_capacity_level: Option<u8>,
    pub belt_stack_size: Option<u8>,
    #[serde(skip)]
    pub(crate) belts: crate::belts::Belts,
    #[serde(skip)]
    pub(crate) modules: crate::quality::Modules,
    pub productivity_modules: Map<usize>,
    pub speed_modules: Map<usize>,
    pub machine_modules: bool,
    pub fill_machine_slots: bool,
    pub beacons: bool,
    #[serde(skip)]
    pub(crate) equipment: super::alternatives::Equipment,
    pub input_prices: Rates,
    pub build_prices: Rates,
    pub input_limits_s: Rates,
    pub max_interface: Option<i32>,
    pub max_depth: Option<i32>,
    pub max_arms: Option<usize>,
    pub max_entities: Option<usize>,
    pub max_cost: Option<f64>,
    pub attempts: Option<usize>,
    pub effort: Option<Effort>,
    pub byproducts: bool,
    pub molten_copper_overflow: Option<u8>,
    pub fluid_overflow: Map<u8>,
    pub recycle_overflow: bool,
    pub demand_control: bool,
    pub surplus_strategy: SurplusStrategy,
    pub recycle: Vec<String>,
    pub expected: bool,
    pub power: Map<Value>,
    pub constraints: Map<Value>,
    pub best_effort: bool,
    pub planner: String,
    pub oil: String,
    pub discharge: String,
    pub design: Map<Value>,
    pub placement: PlacementMode,
    #[cfg(not(target_arch = "wasm32"))]
    #[serde(skip)]
    pub(crate) worker: Option<crate::ProposalWorker>,
    pub layout_search: Map<Value>,
    pub floor: Map<Value>,
    pub beacon_passes: Vec<usize>,
    pub joint_compaction: Option<bool>,
    pub(crate) first_route: Option<RouteBounds>,
    pub joint_search_steps: Option<usize>,
    pub allocation: Map<Value>,
    pub(crate) service_allocation: Option<Map<Value>>,
    pub area_slack: f64,
    pub towers: usize,
    pub utilization: f64,
    pub keep: usize,
    pub warmup: Value,
    pub period: Value,
    pub copies: usize,
    pub sample: usize,
    pub seconds: usize,
    pub stall: Vec<usize>,
    pub strict: bool,
    pub activity: bool,
    pub arm_activity: bool,
    pub surface_activity: bool,
    pub job: String,
    pub native: bool,
    pub fresh: bool,
    pub orbit: Option<String>,
    pub clear_asteroids: bool,
    #[serde(skip)]
    pub(super) exact_rates: Map<Q>,
    #[serde(skip)]
    pub(super) exact_caps: Map<Q>,
}

pub(super) fn amount(v: &Value) -> Answer<Q> {
    match v {
        Value::Number(n) => number(&n.to_string()),
        Value::String(s) => number(s),
        _ => Err("需要整数、小数或分数".into()),
    }
}

fn quantities(value: &mut Value, field: &str) -> Answer<Map<Q>> {
    let mut out = Map::new();
    if let Some(v) = value.get_mut(field) {
        let table = v
            .as_object_mut()
            .ok_or_else(|| format!("{field} 应为物料数量表"))?;
        for (k, x) in table {
            let exact = amount(x).map_err(|msg| format!("{field} 中 {k} 的数量无效。{msg}"))?;
            let n = scalar(&exact);
            if !n.is_finite() || exact < Q::zero() || k.is_empty() {
                return Err(format!("{field} 中 {k} 的数量无效"));
            }
            *x = json!(n);
            out.insert(k.to_owned(), exact);
        }
    }
    Ok(out)
}

pub(super) fn legendary_levels(db: &Catalog) -> Map<u32> {
    db.bonus
        .values()
        .filter(|(_, step)| *step > 0.)
        .map(|(key, step)| (key.clone(), 10.min((3. / step + super::EPS).floor() as u32)))
        .collect()
}

pub(super) fn standard_levels() -> Map<u32> {
    [
        ("processing-unit", 1),
        ("low-density-structure", 1),
        ("plastic-bar", 0),
        ("steel-plate", 6),
    ]
    .into_iter()
    .map(|(k, v)| (k.to_owned(), v))
    .collect()
}

/// The order of the requested products determines the initial traversal of
/// the production network. Quantity tables themselves use sorted keys.
#[derive(Deserialize, Default)]
struct Targets {
    #[serde(default, deserialize_with = "target_names")]
    per_min: Vec<String>,
}

fn target_names<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    struct Keys;
    impl<'de> serde::de::Visitor<'de> for Keys {
        type Value = Vec<String>;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a table of products and rates")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(
            self,
            mut m: A,
        ) -> Result<Self::Value, A::Error> {
            let mut result = Vec::new();
            while let Some(k) = m.next_key::<String>()? {
                if result.contains(&k) {
                    return Err(serde::de::Error::custom(format!("重复目标 {k}")));
                }
                result.push(k);
                m.next_value::<serde::de::IgnoredAny>()?;
            }
            Ok(result)
        }
    }
    d.deserialize_map(Keys)
}

fn check_allocation(prices: &Map<Value>) -> Answer<()> {
    if let Some(k) = prices.keys().find(|k| !ALLOCATION.contains(&k.as_str())) {
        return Err(format!("未知布局设置 {k}"));
    }
    if prices.get("hull_price").is_some_and(|v| v.as_u64().is_none_or(|n| n > 64)) {
        return Err("allocation.hull_price 需要 0 至 64 的整数".into());
    }
    for name in ["source_turns", "handoffs", "movable_inputs", "inventory_contacts", "group_inputs"] {
        if prices.get(name).is_some_and(|v| !v.is_boolean()) {
            return Err(format!("allocation.{name} 需要布尔值"));
        }
    }
    if let Some(v) = prices.get("reserve_margin") {
        if !v.as_f64().is_some_and(|x| (0.0..=1.0).contains(&x)) {
            return Err("allocation.reserve_margin 需要 0 至 1 的数值".into());
        }
    }
    Ok(())
}

impl Job {
    pub fn parse(input: &str) -> Answer<Self> {
        let value = serde_json::from_str(input.trim_start_matches('\u{feff}'))
            .map_err(|e| format!("配置格式错误 · {e}"))?;
        let mut job = Self::from_value(value, false)?;
        if job.spm.is_none() {
            job.target_order =
                serde_json::from_str::<Targets>(input.trim_start_matches('\u{feff}'))
                    .map_err(|e| format!("目标顺序无效 · {e}"))?
                    .per_min;
            job.target_order.retain(|k| k!="electricity");
        }
        Ok(job)
    }

    pub(super) fn from_value(mut data: Value, site: bool) -> Answer<Self> {
        let obj = data.as_object_mut().ok_or("配置必须是 JSON 对象")?;
        obj.remove("hand_fraction");
        if let Some(opts) = obj.get_mut("allocation").and_then(Value::as_object_mut) {
            opts.remove("economy");
        }
        if obj.contains_key("spm") && obj.contains_key("per_min") {
            return Err("spm 与 per_min 只能选择一种目标写法".into());
        }
        if obj.get("raw").is_some_and(|v| !v.is_array()) {
            return Err("raw 应为物料名称数组".into());
        }
        let internal = obj.contains_key("power_mw")
            || obj.get("per_min").is_some_and(|d| d.get("electricity").is_some())
            || ["sources", "sinks"].iter().any(|k| obj.get(*k).and_then(Value::as_array).is_some_and(|a|!a.is_empty()));
        if !obj.contains_key("spm") && !obj.contains_key("per_min") {
            if site || internal {
                obj.insert("per_min".into(), json!({}));
            } else {
                obj.insert("spm".into(), json!(14400));
            }
        }
        if let Some(rate) = obj.get("spm") {
            if !rate.is_number() {
                return Err("spm 须为正数".into());
            }
            let rates: Map<_> = PACKS
                .iter()
                .map(|k| (k.to_string(), rate.clone()))
                .collect();
            obj.insert("per_min".into(), json!(rates));
        }
        let default_planner = !obj.contains_key("planner");
        for (k, v) in [
            ("game", json!("space-age")),
            ("surface", json!("nauvis")),
            ("objective", json!("balanced")),
            ("planner", json!("fixed")),
            ("oil", json!("crude")),
            ("discharge", json!("adaptive")),
            ("warmup", json!("auto")),
            ("period", Value::Null),
            ("seconds", json!(105)),
            ("sample", json!(48)),
            ("copies", json!(1)),
            ("keep", json!(1)),
            ("strict", json!(true)),
            ("best_effort", json!(true)),
            ("activity", json!(true)),
            ("arm_activity", json!(true)),
            ("surface_activity", json!(true)),
            ("job", json!("verify")),
            ("towers", json!(if obj.get("objective").is_some_and(|v| v=="ups") { 12 } else { 8 })),
            ("beacons", json!(true)),
            ("machine_modules", json!(true)),
            ("fill_machine_slots", json!(true)),
            ("utilization", json!(1.)),
            ("area_slack", json!(0.05)),
        ] {
            obj.entry(k).or_insert(v);
        }
        if (internal || obj["game"] == "base") && !obj.contains_key("quality") {
            obj.insert(
                "quality".into(),
                json!(crate::quality::Quality::uniform(
                    crate::quality::Grade::Normal
                )),
            );
        }
        if let Some(grades) = obj.get_mut("quality").and_then(Value::as_object_mut) {
            if let Some(machines) = grades.get("machines").cloned() {
                grades.entry("heating_towers").or_insert(machines);
            }
        }
        let local_cargo = obj["surface"]=="fulgora" && obj.get("sinks")
            .and_then(Value::as_array).is_some_and(|s|s.iter().any(|node|
                node["entity"]=="rocket-silo" && node["cargo_per_min"].is_object()));
        if !site && obj["game"] == "space-age" && (!internal || local_cargo || obj["per_min"].get("electromagnetic-science-pack").is_some()) {
            let surface = obj["surface"].as_str().unwrap_or_default();
            if let Some(inputs) = crate::catalog::local_inputs(surface) {
                let preset = obj.get("raw").is_none_or(|v| {
                    v.as_array().is_some_and(|a| {
                        a.len() == inputs.len() && inputs.iter().all(|k| a.iter().any(|v| v == k))
                    })
                });
                if preset
                    && !["byproducts", "expected", "recycle_overflow", "recycle"]
                        .iter()
                        .any(|k| obj.contains_key(*k))
                {
                    match surface {
                        "fulgora" => {
                            obj.entry("raw").or_insert_with(|| json!(inputs));
                            obj.insert("recycle_overflow".into(), json!(true));
                            if default_planner {
                                obj.insert("planner".into(), json!("auto"));
                            }
                        }
                        "aquilo"
                            if obj["per_min"].get("cryogenic-science-pack").is_some()
                                && obj["per_min"].get("solid-fuel").is_none() =>
                        {
                            obj.insert("recycle".into(), json!(["solid-fuel"]));
                            if obj
                                .get("equipment")
                                .and_then(|e| e.get("solid-fuel-from-ammonia"))
                                .is_none()
                            {
                                if let Some(table) = obj
                                    .entry("productivity_modules")
                                    .or_insert_with(|| json!({}))
                                    .as_object_mut()
                                {
                                    table.entry("solid-fuel-from-ammonia").or_insert(json!(0));
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }
        let equipment = obj.remove("equipment");
        let modules = obj.remove("modules");
        let belts = obj.remove("belts");
        let mut exact = quantities(&mut data, "per_min")?;
        let caps = quantities(&mut data, "input_limits_s")?;
        let mut job: Job =
            serde_json::from_value(data).map_err(|e| format!("配置格式错误 · {e}"))?;
        let level = job.inserter_capacity_level.unwrap_or(7);
        let layers = job.belt_stack_size.unwrap_or(if job.game == "base" {
            1
        } else if level < 7 {
            3
        } else {
            4
        });
        if job.game == "base" && layers != 1 {
            return Err("纯本体不支持传送带堆叠".into());
        }
        job.inserters
            .resolve(&job.game, job.inserter_capacity_level, layers)?;
        job.belts = crate::belts::Belts::parse(belts.as_ref(), profile(&job.game)?)?;
        if job.inserter_capacity_level.is_some() || job.belt_stack_size.is_some() {
            job.inserter_capacity_level = Some(level);
            job.belt_stack_size = Some(layers);
            for (role, side) in [
                ("input", &mut job.belts.input),
                ("output", &mut job.belts.output),
            ] {
                if layers == 1 && belts.as_ref().is_some_and(|v| v[role]["stacked"] == true) {
                    return Err("启用传送带堆叠需要至少两层堆叠科技".into());
                }
                side.max_layers = layers;
                side.stacked &= layers > 1;
            }
        }
        job.modules = crate::quality::Modules::parse(modules.as_ref(), job.quality.modules)?;
        for value in exact.values_mut() {
            *value /= whole(60);
        }
        if let Some(mw) = exact.remove("electricity") {
            if job.power_mw.replace(scalar(&mw)).is_some() {
                return Err("电力目标重复，请选择 power_mw 或 per_min.electricity".into());
            }
            job.per_min.remove("electricity");
        }
        if job.has_nodes() && (site || job.game != "space-age") {
            return Err("图内设施需要太空时代单地表求解".into());
        }
        if job.power_mw.is_some_and(|q| !q.is_finite() || q <= 0.) {
            return Err("power_mw 须为正的净外送功率".into());
        }
        job.target_order = if job.spm.is_some() {
            PACKS.iter().map(|k| k.to_string()).collect()
        } else {
            job.per_min.keys().cloned().collect()
        };
        job.exact_rates = exact;
        job.exact_caps = caps;
        job.validate(site)?;
        if let Some(options) = equipment {
            job.equipment = super::alternatives::parse(&job, &options)?;
        }
        Ok(job)
    }
    /// Inlet counts describe the repeated cell. The material balance
    /// accounts for the combined capacity before a plan is partitioned.
    pub(super) fn inlet_budget(&self,item:&str)->Option<u64>{
        let local=self.floor.get("inlets")?.get(item)?.as_u64()?;
        let copies=self.floor.get("regions").and_then(|v|v["count"].as_u64()).unwrap_or(1);
        Some(local.saturating_mul(copies))
    }

    pub fn has_nodes(&self) -> bool {
        self.power_mw.is_some() || !self.sources.is_empty() || !self.sinks.is_empty()
    }
    pub fn rules(&self) -> &'static Catalog {
        profile(&self.game).expect("validated game profile")
    }
    pub(crate) fn overflow_threshold(&self) -> u8 {
        self.fluid_overflow.get("molten-copper").copied()
            .or(self.molten_copper_overflow).unwrap_or(70)
    }
    pub(super) fn external(&self) -> BTreeSet<String> {
        let standard: &[&str] = if self.game == "base" {
            &BASE_RAW
        } else {
            crate::catalog::local_inputs(&self.surface).unwrap_or(&BASE)
        };
        self.raw.as_ref().map_or_else(
            || standard.iter().map(|k| k.to_string()).collect(),
            |v| v.iter().cloned().collect(),
        )
    }
    /// Transport components priced by placement before exact paths exist.
    pub(super) fn default_levels(&self) -> Map<u32> {
        use crate::quality::Grade::Legendary;
        if self.game != "space-age" {
            return Map::new();
        }
        let q = self.quality;
        let legendary = q.machines == Legendary
            && q.inserters == Legendary
            && q.heating_towers == Legendary
            && q.arm("burner-inserter") == Legendary
            && (!self.beacons
                || (q.beacons == Legendary && self.modules.beacon.quality == Legendary))
            && (!self.machine_modules
                || (self.modules.speed.quality == Legendary
                    && self.modules.productivity.quality == Legendary));
        if legendary {
            legendary_levels(self.rules())
        } else {
            standard_levels()
        }
    }

    pub(crate) fn envelope(&self) -> bool {
        self.constraints.contains_key("max_manhattan_hull")
            || self.constraints.contains_key("min_non_routing_occupancy")
            || ["manhattan_hull", "non_routing_occupancy"]
                .iter()
                .any(|&key| {
                    self.objective == key
                        || self
                            .optimize
                            .iter()
                            .any(|s| s == key || s.get(key).is_some())
                })
    }

    pub(crate) fn footprint_key(&self) -> &'static str {
        if self.envelope() { "manhattan_hull" } else { "area" }
    }

    /// Unbeaconed rows can trade service headroom for a different number
    /// of machines. Keep the rated row as a peer until both are routed.
    pub(crate) fn vary_rows(&self)->bool {
        self.joint_search_steps!=Some(0) && !self.beacons && !self.recycle_overflow
            && !self.platform()
            && (self.placement==PlacementMode::Adaptive
                || matches!(self.objective.as_str(),"area"|"compact"|"cohesion_cost"|"non_routing_occupancy"|"manhattan_hull"))
    }

    pub(crate) fn update_priority(&self) -> bool {
        self.optimize.first().map_or(self.objective=="ups", |key| key=="ups" || key.get("ups").is_some())
    }

    pub(crate) fn machine_density(&self) -> bool {
        const KEY: &str = "machine_occupancy";
        self.envelope()
            || self.constraints.contains_key("min_machine_occupancy")
            || if self.optimize.is_empty() {
                self.objective == KEY
            } else {
                self.optimize
                    .iter()
                    .any(|v| v == KEY || v.get(KEY).is_some())
            }
    }

    pub(crate) fn route_targets(&self) -> [bool; 2] {
        if let Some(focus) = self.floor.get("route_focus").and_then(Value::as_bool) {
            return [focus; 2];
        }
        let mut targets = [false; 2];
        let mut add = |key: &str| match key {
            "wiring" | "routing_tiles" | "logistics_tiles" | "compact" => targets = [true; 2],
            "belts" | "belt_tiles" => targets[0] = true,
            "pipes" | "pipe_tiles" => targets[1] = true,
            _ => {}
        };
        if self.optimize.is_empty() {
            add(&self.objective);
        }
        for spec in &self.optimize {
            if let Some(key) = spec
                .as_str()
                .or_else(|| spec.as_object()?.keys().next().map(String::as_str))
            {
                add(key);
            }
        }
        targets
    }
    pub(super) fn goal(&self) -> &str {
        match self.objective.as_str() {
            "balanced" if self.recycle_overflow && self.surface == "fulgora" => "inputs",
            "underground"
            | "wiring"
            | "belts"
            | "pipes"
            | "entities"
            | "occupancy"
            | "machine_occupancy"
            | "non_routing_occupancy"
            | "manhattan_hull"
            | "compact"
            | "cohesion_cost"
            | "repeat_score"
            | "mirror_score"
            | "pattern_score"
            | "beacon_order"
            | "alignment"
            | "layout_complexity" => "area",
            other => other,
        }
    }
    pub(crate) fn for_surface(&self, surface: &str) -> std::borrow::Cow<'_, Self> {
        if self.surface == surface {
            return std::borrow::Cow::Borrowed(self);
        }
        let mut job = self.clone();
        job.surface = surface.to_owned();
        std::borrow::Cow::Owned(job)
    }

    pub(crate) fn platform(&self) -> bool {
        self.surface == "space-platform"
    }

    pub(crate) fn connected(&self) -> bool {
        !self.platform()
            && self
                .constraints
                .get("construction")
                .is_some_and(|v| v == "connected")
    }
    pub(crate) fn grid_alignment(&self) -> &str {
        if let Some(mode) = self.power.get("alignment").and_then(Value::as_str) {
            return mode;
        }
        let geometric = |k: &str| matches!(k, "diagonal_wires" | "pole_axes");
        if self.constraints.contains_key("max_diagonal_wires")
            || self.constraints.contains_key("max_pole_axes")
            || (self.optimize.is_empty() && geometric(&self.objective))
            || self.optimize.iter().any(|v| {
                v.as_str()
                    .or_else(|| v.as_object()?.keys().next().map(String::as_str))
                    .is_some_and(geometric)
            })
        {
            "adaptive"
        } else {
            "free"
        }
    }

    pub(super) fn grid_size(&self) -> Answer<u64> {
        let option = |name: &str| self.power.get(name).and_then(Value::as_str);
        if let Some(k) = self.power.iter().find_map(|(k, v)| {
            (!matches!(k.as_str(), "pole" | "quality" | "alignment") || !v.is_string()).then_some(k)
        }) {
            return Err(format!("电网设置无效 {k}"));
        }
        if !matches!(
            self.grid_alignment(),
            "adaptive" | "free" | "strict"
        ) {
            return Err("未知电网对齐方式".into());
        }
        let pole = option("pole").unwrap_or("substation");
        let quality = option("quality").unwrap_or("normal");
        let poles: Value = serde_json::from_str(include_str!("../../resources/poles.json"))
            .expect("pole prototype table");
        poles[pole][quality]["size"]
            .as_u64()
            .ok_or_else(|| format!("未知供电设备或品质 {pole} / {quality}"))
    }

    fn validate(&mut self, site: bool) -> Answer<()> {
        if self
            .floor
            .get("recovery_faces")
            .is_some_and(|v| !matches!(v.as_u64(), Some(1 | 2)))
        {
            return Err("floor.recovery_faces 需要 1 或 2".into());
        }
        if self
            .floor
            .get("recovery_sort")
            .is_some_and(|v| !matches!(v.as_str(), Some("splitters" | "arms" | "parallel" | "mixed" | "reserve")))
        {
            return Err("floor.recovery_sort 需要 splitters、reserve、mixed、parallel 或 arms".into());
        }
        if let Some(raw) = self.floor.get("recovery_columns") {
            crate::salvage::validate_columns(raw)?;
            if self.floor.contains_key("recovery_rows") || self.floor.contains_key("recovery_band") {
                return Err("回收进料轴不能同时按行和列布置".into());
            }
        }
        if self.floor.get("recovery_rows").is_some_and(|v| {
            v.as_u64().is_none_or(|n| n == 0 || n > i32::MAX as u64)
        }) {
            return Err("floor.recovery_rows 需要正整数".into());
        }
        if self.floor.get("recovery_band").is_some_and(|v| v.as_u64().is_none_or(|x|x>i32::MAX as u64)){
            return Err("floor.recovery_band 需要非负的行号".into())
        }
        if self.floor.get("recovery_reserve").is_some_and(|v|
            v.as_f64().is_none_or(|x| !x.is_finite() || x<0.)) {
            return Err("floor.recovery_reserve 需要非负的回收产能余量".into());
        }
        if self.floor.get("headers").is_some_and(|v| !v.is_boolean()) {
            return Err("floor.headers 需要布尔值".into());
        }
        if let Some(value) = self.floor.get("parallel_rows") {
            crate::synthesis::parallel::validate(value)?;
        }
        if self.floor.get("recovery_overlap").is_some_and(|v| {
            v.as_u64().is_none_or(|n| n > crate::fabric::GRID_TILES as u64)
        }) {
            return Err("floor.recovery_overlap 需要非负的重叠行数".into());
        }
        if self.floor.get("recovery_capacity").is_some_and(|v| {
            !matches!(v.as_str(), Some("peak" | "envelope" | "continuous"))
        }) {
            return Err("floor.recovery_capacity 需要 peak、envelope 或 continuous".into());
        }
        if self.floor.get("recovery_share").is_some_and(|v| !v.is_boolean()) {
            return Err("floor.recovery_share 需要布尔值".into());
        }
        if self.design.get("pooled_buses").is_some_and(|v|!v.is_boolean()){
            return Err("design.pooled_buses 需要布尔值".into());
        }
        if self.design.get("bus_rows").is_some_and(|v|!matches!(v.as_u64(),Some(1..=64))) {
            return Err("design.bus_rows 需要 1 到 64 的整数".into());
        }
        if self.floor.get("nest_stations").is_some_and(|v| !v.is_boolean() && !matches!(v.as_u64(), Some(0..=3))) {
            return Err("floor.nest_stations 需要布尔值或 0 到 3 的整数".into());
        }
        for key in ["dedicated_draws","redundant_feeds","balanced_inputs","sort_ports","nest_inputs","balance_stations"]{
            if self.floor.get(key).is_some_and(|v|!v.is_boolean()){
                return Err(format!("floor.{key} 需要布尔值"));
            }
        }
        if self.floor.get("free_drains").is_some_and(|v|!v.is_boolean()){
            return Err("floor.free_drains 需要布尔值".into());
        }
        if self.design.get("contiguous_rows").is_some_and(|v|!v.is_boolean()){
            return Err("design.contiguous_rows 需要布尔值".into());
        }
        if self.floor.get("route_feedback").is_some_and(|v| !v.is_boolean()) {
            return Err("floor.route_feedback 需要布尔值".into());
        }
        if self.floor.get("repack_span").is_some_and(|v| !matches!(v.as_u64(), Some(0..=4))) {
            return Err("floor.repack_span 需要 0 到 4 的整数".into());
        }
        if self.floor.get("repack_choice").is_some_and(|v|!matches!(v.as_u64(),Some(0..=15))){
            return Err("floor.repack_choice 需要 0 到 15 的整数".into());
        }
        if self.floor.get("repack_pads").is_some_and(|v|!matches!(v.as_u64(),Some(0..=16))){
            return Err("floor.repack_pads 需要 0 到 16 的整数".into());
        }
        if self.floor.get("station_slack").is_some_and(|v|!matches!(v.as_u64(),Some(0..=3))){
            return Err("floor.station_slack 需要 0 到 3 的整数".into());
        }
        if self.floor.get("output_ends").is_some_and(|v|!matches!(v.as_str(),Some("nearest"|"longest"))){
            return Err("floor.output_ends 需要 nearest 或 longest".into());
        }
        if self.floor.get("packing_depth").is_some_and(|v|!v.as_i64().is_some_and(|n|(1..=i64::from(i32::MAX)).contains(&n))){
            return Err("floor.packing_depth 需要正整数".into());
        }
        if self.floor.get("pack_columns").is_some_and(|v|!matches!(v.as_u64(),Some(0..=3))){
            return Err("floor.pack_columns 需要 0 到 3 的整数".into());
        }
        if self.floor.get("beacon_bands").is_some_and(|v| !v.is_boolean()) {
            return Err("floor.beacon_bands 需要布尔值".into());
        }
        if self.floor.get("recovery_pack").is_some_and(|v| !v.is_boolean()) {
            return Err("floor.recovery_pack 需要布尔值".into());
        }
        if self.floor.get("recovery_lateral").is_some_and(|v|!v.is_boolean()) {
            return Err("floor.recovery_lateral 需要布尔值".into());
        }
        if self.floor.get("recovery_storage").is_some_and(|v|!matches!(v.as_str(),Some("silo"|"wagon"))) {
            return Err("floor.recovery_storage 需要 silo 或 wagon".into());
        }
        if self.floor.get("recovery_contacts").is_some_and(|v| {
            !matches!(v.as_str(), Some("belt" | "chute" | "pickup" | "hybrid"))
        }) {
            return Err("floor.recovery_contacts 需要 belt、chute、pickup 或 hybrid".into());
        }
        if self.floor.get("recovery_links").is_some_and(|v| {
            !matches!(
                v.as_str(),
                Some("buffered" | "cascade" | "shallow" | "narrow" | "inlet" | "return" | "pickup")
            )
        }) {
            return Err(
                "floor.recovery_links 需要 buffered、cascade、shallow、narrow、inlet、return 或 pickup".into(),
            );
        }
        if self.floor.get("recovery_supply").is_some_and(|v| {
            !matches!(
                v.as_str(),
                Some("priority" | "pooled" | "separate" | "joint" | "service")
            )
        }) {
            return Err(
                "floor.recovery_supply 需要 priority、separate、pooled、joint 或 service".into(),
            );
        }
        if self.overflow_threshold() > 99 {
            return Err("熔融铜溢流阈值应为 1 到 99，填 0 可停用".into());
        }
        let db = profile(&self.game)?;
        for (fluid, &level) in &self.fluid_overflow {
            if !db.is_fluid(fluid) || level > 99 {
                return Err(format!("fluid_overflow.{fluid} 需要有效的流体与 0 到 99 的整数阈值"));
            }
            if level != 0 && (self.per_min.contains_key(fluid)
                || self.raw.as_ref().is_some_and(|raw| raw.contains(fluid))) {
                return Err(format!("销液不能用于外供或目标产物 {fluid}"));
            }
            if fluid == "molten-copper" && self.molten_copper_overflow.is_some_and(|v|v!=level) {
                return Err("熔融铜溢流阈值重复且不一致".into());
            }
        }
        if let Some(fuel) = &self.furnace_fuel {
            if !db.furnace_fuels.contains_key(fuel) {
                return Err(format!("{} 中的燃料炉不能使用 {fuel}", self.game));
            }
        }
        if self.game == "base"
            && (self.quality != crate::quality::Quality::uniform(crate::quality::Grade::Normal)
                || [
                    self.modules.productivity,
                    self.modules.speed,
                    self.modules.beacon,
                ]
                .iter()
                .any(|m| m.quality != crate::quality::Grade::Normal))
        {
            return Err("纯本体仅支持普通品质".into());
        }
        check_allocation(&self.allocation)?;
        if let Some(prices) = &self.service_allocation {
            if self.floor.get("resolved").is_none_or(|v| v != true) || self.attempts != Some(1) {
                return Err("service_allocation 仅适用于单轮回放".into());
            }
            check_allocation(prices)?;
        }
        if self.joint_search_steps.is_some_and(|n|n>32) {
            return Err("joint_search_steps 须在 0 到 32 之间".into());
        }
        for &radius in &self.beacon_passes {
            crate::normalize::validate_radius(radius)?;
        }
        if !(db.surfaces.contains_key(&self.surface) || (!site && self.surface == "auto")) {
            return Err(format!("未知地表 {}", self.surface));
        }
        if !matches!(
            self.objective.as_str(),
            "balanced"
                | "repeat_score"
                | "mirror_score"
                | "pattern_score"
                | "alignment"
                | "route_shape"
                | "beacon_periodic_links"
                | "beacon_order" | "beacon_periodic_sites"
                | "longest_periodic_run"
                | "layout_complexity"
                | "manhattan_hull"
                | "non_routing_occupancy"
                | "depth"
                | "interface_width"
                | "area"
                | "cohesion_cost"
                | "compact"
                | "occupancy"
                | "machine_occupancy"
                | "arms"
                | "ups"
                | "cost"
                | "inputs"
                | "machines"
                | "entities"
                | "underground"
                | "wiring"
                | "belts"
                | "pipes"
        ) {
            return Err(format!("未知优化目标 {}", self.objective));
        }
        if self.planner == "lp" {
            self.planner = "auto".into();
        }
        if !matches!(self.planner.as_str(), "fixed" | "auto" | "milp") {
            return Err(format!("未知工艺规划方式 {}", self.planner));
        }
        if !matches!(self.oil.as_str(), "crude" | "water") {
            return Err("oil 需要 crude 或 water".into());
        }
        if !matches!(self.discharge.as_str(), "adaptive" | "straight") {
            return Err("discharge 需要 adaptive 或 straight".into());
        }
        if self.towers > db.beacon.profile.len()
            || !(self.utilization > 0. && self.utilization <= 1.)
        {
            return Err("名义插件塔数或设备利用率无效".into());
        }
        if !self.beacons {
            self.towers = 0;
        }
        if !self.machine_modules {
            if let Some((recipe, _)) = self
                .productivity_modules
                .iter()
                .chain(&self.speed_modules)
                .find(|&(_, &n)| n > 0)
            {
                return Err(format!("已禁用机内插件，{recipe} 的插件数量必须为 0"));
            }
        }
        if !site
            && self.recycle_overflow
            && self.surface == "vulcanus"
            && self.recycle.is_empty()
            && self.external().contains("lava")
            && self
                .external()
                .iter()
                .all(|k| crate::catalog::VULCANUS_RAW.contains(&k.as_str()))
        {
            // Local foundry co-products have no scrap sorting stage.
            self.recycle_overflow = false;
            self.byproducts = false;
        }
        if self.recycle_overflow {
            if !self.recycle.is_empty() {
                return Err("混合余料回收与单独指定回收物料不能同时启用".into());
            }
            self.expected = true;
            self.byproducts = true;
        }
        let raw = self.external();
        if self.raw.as_ref().is_some_and(|a| a.len() != raw.len()) {
            return Err("外部输入不能重复".into());
        }
        if (!site && self.per_min.is_empty() && !self.has_nodes())
            || self.per_min.values().any(|n| *n <= 0. || !n.is_finite())
        {
            return Err("请填写产品和有效的每分钟需求量".into());
        }
        if self.sources.is_empty() && self.raw.is_some() && self.per_min.keys().any(|k| raw.contains(k)) {
            return Err("目标产品必须在厂内生产".into());
        }
        let materials = db.materials();
        for k in raw.iter().chain(self.per_min.keys()) {
            if !materials.contains(k.as_str()) {
                return Err(format!("未知物料 {k}"));
            }
        }
        let mut sinks = BTreeSet::new();
        for k in &self.recycle {
            if !sinks.insert(k) || raw.contains(k) || self.per_min.contains_key(k) {
                return Err(format!("回收物料必须是互不重复的内部余料 {k}"));
            }
            let returns = db.recipes.get(&format!("{k}-recycling"));
            if !returns.is_some_and(|recipe| {
                matches!(recipe.inputs.as_slice(), [(name, amount)] if name == k && *amount == 1.)
                    && matches!(recipe.outputs.as_slice(), [(name, amount)] if name == k && *amount == 1.)
                    && recipe.independent_probability.as_ref().and_then(|p| p.get(k))
                         .is_some_and(|&v| (0.0..1.0).contains(&v))
            }) {
                return Err(format!("物料 {k} 不支持闭环自回收"));
            }
        }
        if let Some(k) = self.input_limits_s.keys().find(|k| !raw.contains(*k)) {
            return Err(format!("输入限额需要对应外供原料 {k}"));
        }
        if self
            .input_prices
            .values()
            .chain(self.build_prices.values())
            .any(|n| !n.is_finite() || *n < 0.)
        {
            return Err("价格应为非负数".into());
        }
        for (k, v) in self.default_levels() {
            self.levels.entry(k).or_insert(v);
        }
        for (key, &count) in &self.levels {
            if self.game == "space-age" {
                match key.as_str() {
                    "mining-productivity" | "research-productivity" => continue,
                    "research-speed" if (count as usize) <= super::nodes::data().research_speed.len() => continue,
                    _ => {}
                }
            }
            let bonus = db.bonus.values().find(|(name, _)| key == name);
            if bonus.is_none_or(|(_, v)| decimal(*v) * whole(count) > whole(3)) {
                return Err(format!("科技等级无效 {key}"));
            }
        }
        if self.attempts == Some(0)
            || [self.keep, self.sample, self.copies, self.seconds].contains(&0)
        {
            return Err("搜索轮数、保留数量、样本、复制数和时长应为正整数".into());
        }
        let warmup = if self.warmup == "auto" {
            340
        } else {
            self.warmup
                .as_u64()
                .filter(|n| *n > 0)
                .ok_or("预热时间应为 auto 或正整数")?
        };
        if !self.stall.is_empty()
            && !matches!(self.stall.as_slice(),[a,b] if *a>0&&a<b&&(*b as u64)<warmup)
        {
            return Err("停产起止时刻必须在预热时段内".into());
        }
        if self.job.is_empty()
            || !self
                .job
                .chars()
                .all(|c| c.is_alphanumeric() || c == '-' || c == '_')
        {
            return Err("验证任务名无效".into());
        }
        if self.max_arms == Some(0)
            || self.max_entities == Some(0)
            || self.max_cost.is_some_and(|n| n <= 0.)
            || self.max_depth.is_some_and(|n| n < 1)
            || self.max_interface.is_some_and(|n| n < 1)
            || !(0.0..=1.0).contains(&self.area_slack)
        {
            return Err("尺寸、数量和造价限制无效".into());
        }
        for (map, allowed) in [
            (&self.design, DESIGN),
            (&self.floor, FLOOR),
        ] {
            if let Some(k) = map.keys().find(|k| !allowed.contains(&k.as_str())) {
                return Err(format!("未知布局设置 {k}"));
            }
        }
        // Archived strip searches store an empty list for the unused
        // buffer set. Receiver layouts use a boolean for this setting.
        if self.design.get("buffers").and_then(Value::as_array).is_some_and(Vec::is_empty) {
            self.design.remove("buffers");
        }
        if self.design.get("casting_span").is_some_and(|v|
            v.as_u64().is_none_or(|n| n == 0 || n > crate::pipeline::LIMIT as u64)) {
            return Err("casting_span 需要有效的生产排长度".into());
        }
        for k in ["infill","buried_feeds","parallel_feeds","opposed_pipes","opposed_banks","reverse_chain","sink_contacts","shared_bank","buffers","share_suppliers","shared_branches","shared_casting","shared_inlets","repeat_bays","variable_pitch","align_receivers","single_bank","outer_rails"] {
            if self.design.get(k).is_some_and(|v|!v.is_boolean()){return Err(format!("design.{k} 需要布尔值"))}
        }
        if self.design.get("dense").is_some_and(|v|!v.is_boolean()) {
            return Err("design.dense 需要布尔值".into());
        }
        if let Some(v) = self.design.get("return_lanes") {
            crate::synthesis::returns::selection(v)?;
        }
        for (key, value) in &self.layout_search {
            let whole = |low, high| value.as_u64().is_some_and(|n| (low..=high).contains(&n));
            let ok = match key.as_str() {
                "rows" => whole(1, 1024),
                "seed" => whole(0, u32::MAX.into()),
                "anneal" => whole(0, 10_000_000),
                "border" | "gap" | "aisle" | "trim" => whole(0, 120_000),
                "crop" => value.as_array().is_some_and(|v| {
                    v.len() == 4 && v.iter().all(|x| x.as_u64().is_some_and(|n| n <= 120_000))
                }),
                "rebalance" => value.as_f64().is_some_and(|n| (0.0..=1.0).contains(&n)),
                "bend_price" => whole(0, 1_000_000),
                _ => return Err(format!("未知搜索参数 layout_search.{key}")),
            };
            if !ok {
                return Err(format!("无效的搜索参数 layout_search.{key}"));
            }
        }
        if self
            .floor
            .get("variant")
            .is_some_and(|v| v.as_u64().is_none_or(|n| n > u32::MAX as u64))
        {
            return Err("floor.variant 需要非负 32 位整数".into());
        }
        if self.floor.get("resolved").is_some_and(|v| {
            !v.is_boolean() || (v == true && !self.floor.contains_key("variant"))
        }) {
            return Err("floor.resolved 需要布尔值，启用时须提供 floor.variant".into());
        }
        if let Some(mode) = self.floor.get("shared_tracks") {
            if !matches!(mode.as_str(), Some("compact" | "regular"))
                || self.floor.keys().any(|k| {
                    !matches!(k.as_str(), "resolved" | "variant" | "shared_tracks")
                })
            {
                return Err("floor.shared_tracks 取 compact 或 regular，可配合 variant 回放".into());
            }
        }
        if let Some(taps) = self.floor.get("perimeter_taps") {
            if !taps.as_array().is_some_and(|v| v.len() == 2)
                || !taps[0].is_string()
                || taps[1].as_u64().is_none_or(|n| n == 0)
                || self.floor.keys().any(|k| !matches!(k.as_str(), "resolved" | "perimeter_taps" | "variant"))
                || self.design.get("shared").is_some_and(|v| v != false)
            {
                return Err("floor.perimeter_taps 需要独立生产排的配方名和正整数编号".into());
            }
        }
        if self.floor.get("contacts").is_some_and(|v| !v.is_boolean()) {
            return Err("floor.contacts 需要布尔值".into());
        }
        if self
            .floor
            .get("transverse")
            .is_some_and(|v| !v.is_boolean() && v != "clockwise" && v != "counterclockwise")
        {
            return Err("floor.transverse 需要布尔值、clockwise 或 counterclockwise".into());
        }
        if let Some(counts) = self.floor.get("row_counts") {
            if self.floor.get("contacts").is_some_and(|v| v == true)
                && counts.as_array().is_some_and(|a| a.len() != 1)
            {
                return Err("floor.contacts 使用一个相同的每排设备数".into());
            }
            if counts.as_array().is_none_or(|v| {
                v.is_empty() || v.len() > 4 || v.iter().any(|q| !matches!(q.as_u64(), Some(1..=64)))
            }) {
                return Err(
                    "floor.row_counts 仅适用于一至四排共用传送带的设备，每排 1 至 64 台".into(),
                );
            }
        }
        if let Some(inlets) = self.floor.get("inlets") {
            let requested = inlets.as_object().ok_or("入口限制需要物品数量表")?;
            for (item, n) in requested {
                if !raw.contains(item)
                    || db.is_fluid(item)
                    || n.as_u64().is_none_or(|count| count == 0)
                {
                    return Err(format!("{item} 的入口限制无效"));
                }
            }
        }
        let mut seen = BTreeSet::new();
        for entry in &self.optimize {
            let (key, tol) = if let Some(k) = entry.as_str() {
                (k, 0.)
            } else if let Some(row) = entry.as_object().filter(|r| r.len() == 1) {
                let (k, v) = row.iter().next().unwrap();
                (k.as_str(), v.as_f64().unwrap_or(-1.))
            } else {
                return Err("优化顺序需要指标名或带相对容差的指标".into());
            };
            if !seen.insert(key)
                || !(0.0..=1.0).contains(&tol)
                || !(key == "tick_us" || MINIMIZE.contains(&key) || MAXIMIZE.contains(&key))
            {
                return Err(format!("优化指标重复或无效 {key}"));
            }
            if key == "tick_us" && self.copies < 2 {
                return Err("tick_us 需要至少两份蓝图".into());
            }
        }
        for (key, value) in &self.constraints {
            let valid = match key.as_str() {
                "minimum_input_belts" | "switches" => value.is_boolean(),
                "heat_network" => matches!(value.as_str(), Some("connected" | "stackable" | "perimeter")),
                "construction" => matches!(value.as_str(), Some("connected" | "perimeter")),
                "min_occupancy" | "min_machine_occupancy" | "min_non_routing_occupancy" => {
                    value.as_f64().is_some_and(|v| (0.0..=1.0).contains(&v))
                }
                "max_aspect_ratio" => value.as_f64().is_some_and(|v| v >= 1.),
                other => {
                    value.as_f64().is_some_and(|v| v >= 0.)
                        && (other
                            .strip_prefix("max_")
                            .is_some_and(|k| MINIMIZE.contains(&k))
                            || other
                                .strip_prefix("min_")
                                .is_some_and(|k| MAXIMIZE.contains(&k)))
                }
            };
            if !valid {
                return Err(format!("无效布局限制 {key}"));
            }
        }
        for (key, v) in [
            ("max_interface_width", &mut self.max_interface),
            ("max_depth", &mut self.max_depth),
        ] {
            // The metric check accepts JSON floats. Search the same integer
            // grid for e.g. 44, 44.0 and 44.5 tiles of available depth.
            if let Some(value) = self.constraints.get(key).and_then(Value::as_f64) {
                let width = i32::try_from(value.floor() as i64).map_err(|_| "布局尺寸无效")?;
                *v = Some(v.map_or(width, |n| n.min(width)));
            }
        }
        self.grid_size()?;
        Ok(())
    }
}
