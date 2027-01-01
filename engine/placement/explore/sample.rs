//! Independent draws for the production graph and floor. Floor settings depend
//! on the prepared graph's dimensions; a local revision keeps those settings.

use super::{data, json, prefers, shape, Answer, Graph, Job, Plan, Twister, Value};
use crate::board::{dimensions, POLE};

impl Twister {
    // randrange draws the bit length of n, even when n is a power of two.
    pub(super) fn index(&mut self, n: usize) -> usize {
        let count = u32::try_from(n).expect("sample size fits u32");
        assert_ne!(count, 0);
        loop {
            let index = self.next() >> count.leading_zeros();
            if index < count {
                return index as usize;
            }
        }
    }

    fn pick<T: Copy>(&mut self, choices: &[T]) -> T {
        choices[self.index(choices.len())]
    }

    fn uniform(&mut self, a: f64, b: f64) -> f64 {
        a + (b - a) * self.draw()
    }
}

pub(super) use crate::power::strict as aligned;

fn adaptive(job: &Job) -> bool {
    !job.platform() && job.power.get("alignment").is_some_and(|v| v == "adaptive")
}

pub(super) fn pole(job: &Job) -> i32 {
    if job.platform() {
        return 0;
    }
    dimensions(
        job.power
            .get("pole")
            .and_then(Value::as_str)
            .unwrap_or(POLE),
        0,
    )
    .0
}

fn base(job: &Job, plan: &Plan) -> Job {
    let mut cfg = job.clone();
    let objective = match job.objective.as_str() {
        "occupancy"
        | "machine_occupancy"
        | "non_routing_occupancy"
        | "manhattan_hull"
        | "machines"
        | "compact" => "area",
        "underground" | "wiring" | "belts" | "pipes" => "balanced",
        "balanced" | "entities" => "arms",
        other => other,
    };
    let switches = job
        .constraints
        .get("switches")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let tails = if job.discharge == "adaptive" {
        &[-1, 1][..]
    } else {
        &[]
    };
    let policy = json!({
        "objective":objective, "reserve":0.06, "hand_use":0.93, "lane":104,
        "max_taps":3, "towers":job.towers.min(8), "direct":true,
        "switches":switches, "compact":false, "shared":true, "fold":true,
        "fan_tails":tails, "split_feeds":true, "serial_feeds":true,
        "recessed_feeds":false, "open_cores":false, "star":true, "star_pitch":9,
        "bridge":8, "rim":2, "islands":true, "pair":true, "share_targets":false,
        "supplement":false, "flexible":true, "side_ports":true, "bank":1,
        "choices":[], "individual":true, "pool_capacity":false,
        "pair_bus":false, "independent_feeds":false, "feed_mode":"forward"
    });
    cfg.design.extend(policy.as_object().unwrap().clone());
    let mut inlets = json!({});
    if prefers(job, "input_belts")
        || job
            .constraints
            .get("minimum_input_belts")
            .is_some_and(|v| v == true)
    {
        for (item, &rate) in &plan.inputs_s {
            if !data().is_fluid(item) && rate > super::EPS {
                inlets[item] =
                    json!(((rate / data().belt_rate(item) - 1e-12).ceil() as usize).max(1));
            }
        }
    }
    let floor = json!({
        "align":false, "squeeze":false, "stitch":true, "free_outputs":true,
        "bank_weight":1, "pivot":true, "locality":0.67, "contour":false,
        "rematch":true, "reverse":true, "escape":2, "compact_sinks":true,
        "inlets":inlets, "supply_order":false, "balance_ports":true, "grid_freedom":2,
        "grid_variant":0, "interlock":false, "repair":[]
    });
    cfg.floor.extend(floor.as_object().unwrap().clone());
    let allocation = json!({
        "single":false, "turns":true, "polish":105, "express":72, "simplify":4,
        "lock":true, "branch":false, "lattice":0, "legalize":true, "regular":false,
        "shorten":2, "nodes":1, "pipe_passes":4, "thin":0, "relocate":2, "belt_price":62,
        "negotiate":true, "axis_price":0, "archive":0,"guard_capacity":false, "joint_power":false
    });
    cfg.allocation
        .extend(allocation.as_object().unwrap().clone());
    cfg
}

pub(super) fn graph(cfg: &Job, plan: &Plan, trial: usize) -> Answer<Graph> {
    let mut g = crate::synthesis::lower(cfg, plan, trial)?;
    crate::discharge::stage(&mut g, cfg, plan)?;
    Ok(g)
}

fn grid(mut cfg: Job, plan: &Plan, trial: usize, r: &mut Twister) -> Answer<(Job, Graph)> {
    let station = pole(&cfg);
    let channel = 4 + station;
    // Service corridors have to share the beacon rows with station footprints.
    let center = 7 - station as usize;
    let policy = json!({
        "casters":r.pick(&[0,0,2]), "fan_pitch":r.pick(&[12,12,13,14]),
        "open_cores":true, "paired_pickups":r.pick(&[true,false]),
        "outlets":5, "bulk_outlets":6, "opposed":r.pick(&[1,2]),
        "star_pitch":r.pick(&[9,10,10,11]), "towers":cfg.towers.min(r.pick(&[center - 1, center, center + 1]))
    });
    cfg.design.extend(policy.as_object().unwrap().clone());
    let g = graph(&cfg, plan, trial)?;
    let gap = r.pick(&[3, 4, 5]);
    let aisle = r.pick(&[channel - 2, channel - 1, channel - 1, channel]);
    let nominal = shape::Shape::measure(&g, gap, aisle).outline(&cfg, channel, 3., false);
    let rows = r.pick(&[nominal - 1, nominal, nominal, nominal + 1]).max(1);
    let floor = json!({
        "gap":gap, "aisle":aisle, "aspect":3.0, "border":channel, "stitch":false,
        "rows":rows, "seed":r.next() >> 3, "rounds":170,
        "anneal":(g.blocks.len()*565).max(20000), "restarts":2, "exchange":0.86,
        "regional":r.pick(&[true,true,false]), "inset":r.uniform(0.28,0.55),
        "inventory":false, "through":"full", "residual":"tight", "rebalance":crate::placement::LOAD_ALLOWANCE,
        "source_capacity":210, "source_saving":10,"crop":[0,0,channel,0],"trim":2,
        "intake":0.63,"bundle":0,"trunk":17,"collect":false,"spines":0,"inlet_reserve":null
    });
    cfg.floor.extend(floor.as_object().unwrap().clone());
    let allocation = json!({
        "margin":0.016, "bend_price":12,"price":780,"share":0.41,"repairs":2,
        "pre_seconds":14, "post_seconds":14, "extra_pairs":14, "simplify":3,
        "reserve_power":0, "service":false, "previews":0,"early_bend":0,"exchanges":0
    });
    cfg.allocation
        .extend(allocation.as_object().unwrap().clone());
    Ok((cfg, g))
}

pub(super) fn fresh(
    job: &Job,
    plan: &Plan,
    i: usize,
    trial: usize,
    r: &mut Twister,
) -> Answer<(Job, Graph)> {
    let mut cfg = base(job, plan);
    cfg.design.insert("seed".into(), json!(i));
    if aligned(job) {
        return grid(cfg, plan, trial, r);
    }
    let lean = r.draw() < 0.85;
    let separate = lean || r.draw() < 0.6;
    let area = matches!(
        job.objective.as_str(),
        "area" | "compact" | "machine_occupancy" | "non_routing_occupancy" | "manhattan_hull"
    );
    let pitch = crate::inserters::tiers().primary().reach() + 1;
    let mut policy = json!({
        "fan_pitch":pitch, "pool_capacity":i%3!=1, "pair_bus":i%4!=2, "independent_feeds":i%5!=4,
        "paired_pickups":i%3==1, "casters":r.pick(&[0,0,0,0,1]),
        "individual":separate, "opposed":r.pick(&[1,1,1,2]),
        "outlets":r.pick(&[4,5,5,6]), "bulk_outlets":r.pick(&[5,6,6])
    });
    if area {
        let compact = json!({
            "individual":true, "open_cores":i.is_multiple_of(5), "recessed_feeds":true,
            "paired_pickups":false, "pool_capacity":true, "bridge":if i%4==3{8}else{0},
            "islands":i%4==1, "star_pitch":r.pick(&[9,9,10,11]), "casters":r.pick(&[0,0,2,3]),
            "reserve":r.pick(&[0.04,0.06,0.06,0.08]), "objective":r.pick(&["arms","area"]),
            "feed_mode":r.pick(&["compact","counter","counter","forward"])
        });
        policy
            .as_object_mut()
            .unwrap()
            .extend(compact.as_object().unwrap().clone());
    }
    if adaptive(job) {
        policy["open_cores"] = json!(true);
        policy["towers"] = json!(job.towers.min(r.pick(&[6, 7, 7, 8])));
        policy["fan_pitch"] = json!((pitch + pole(job) - 1 + (i % 2) as i32).clamp(12, 20));
        policy["star_pitch"] = json!(r.pick(&[9, 10, 10]));
        policy["paired_pickups"] = json!(!i.is_multiple_of(3));
    }
    if !job.beacons
        && !crate::inserters::allowed(crate::board::STACK)
        && crate::inserters::allowed(crate::inserters::LONG)
    {
        policy["hand_use"] = json!(0.72);
        policy["objective"] = json!("cost");
    }

    if job.update_priority() {
        policy["objective"] = json!("ups");
        policy["towers"] = json!(job.towers.min([10, 8, 12, 7][i % 4]));
        policy["bridge"] = policy["towers"].clone();
        policy["pool_capacity"] = json!(true);
    }
    if !job.design.contains_key("pooled_buses") {
        policy["pooled_buses"] = json!(i%3!=0 || !separate);
    }
    cfg.design.extend(policy.as_object().unwrap().clone());
    let g = graph(&cfg, plan, trial)?;
    let mut aspect = if prefers(job, "interface_width") {
        r.uniform(2.65, 3.45)
    } else {
        r.uniform(2., 3.35)
    };
    let cap = job
        .constraints
        .get("max_aspect_ratio")
        .and_then(Value::as_f64);
    if let Some(max) = cap {
        aspect = r.uniform((max * 0.8).max(1.), max);
    }
    let mut gap = if lean {
        r.pick(&[3, 3, 3, 4, 4])
    } else {
        r.pick(&[4, 5])
    };
    let mut rows = shape::Shape::measure(&g, gap, 5).outline(job, 3, aspect, false);
    if area {
        gap = r.pick(&[2, 3, 3, 3]);
        let counts = shape::Shape::measure(&g, gap, 5).counts(job, 3, None);
        rows = if i.is_multiple_of(6) {
            counts[(i / 6) % counts.len()]
        } else {
            r.pick(shape::shortlist(job, &counts))
        };
    } else if cap.is_some() && job.max_depth.is_none() {
        rows += r.pick(&[0, 0, 0, 1]);
    }
    let crop = [0, r.index(3), 3 + r.pick(&[0, 1, 1, 2]), 1 + r.index(3)];
    let mut floor = json!({
        "rows":rows, "gap":gap, "aisle":5, "border":3, "aspect":aspect, "crop":crop,
        "seed":r.next() >> 3, "rounds":175, "anneal":(g.blocks.len()*890).max(26000),
        "restarts":3, "trim":r.pick(&[2,4,6]), "exchange":r.pick(&[0.8,0.85,0.92,1.]),
        "regional":r.draw()<0.92, "intake":r.uniform(0.48,0.83), "inset":r.uniform(0.30,0.56),
        "inventory":r.draw()<0.15, "through":match r.index(5){0=>json!(true),4=>json!(false),_=>json!("full")},
        "rebalance":r.pick(&[0.,crate::placement::LOAD_ALLOWANCE]), "source_capacity":r.pick(&[204,210,222]),
        "source_saving":r.pick(&[4,9,14]),
        "inlet_reserve":prefers(job,"splitters").then(||r.pick(&[0.015,0.025,0.05])),
        "residual":if i.is_multiple_of(2){"tight"}else{"all"}, "collect":i%4!=3,
        "spines":r.pick(&[0.5,0.85,1.2]), "bundle":if separate{0}else{r.pick(&[16,24,30])},
        "trunk":r.pick(&[14,17,22])
    });
    if area && !adaptive(job) {
        let compact = json!({
            "trim":r.pick(&[2,4,5,6,7]), "interlock":i%5==2,
            "crop":[0,r.index(2),3+r.index(3),r.index(3)], "through":"full", "restarts":2,
            "anneal":(g.blocks.len()*430).max(25000), "spines":r.pick(&[0.,0.5,0.85]),
            "residual":"tight", "collect":true, "inventory":false
        });
        floor
            .as_object_mut()
            .unwrap()
            .extend(compact.as_object().unwrap().clone());
    }
    if adaptive(job) {
        let border = r.pick(&[3, 4, 4, 5]);
        floor["stitch"] = json!(false);
        floor["aisle"] = json!(r.pick(&[3, 4, 4, 4, 5]));
        floor["border"] = json!(border);
        floor["rows"] = json!(shape::Shape::measure(&g, gap, 5).outline(job, 3, aspect, false));
        floor["crop"] = json!([0, 0, border, 0]);
        floor["inventory"] = json!(false);
    }
    cfg.floor.extend(floor.as_object().unwrap().clone());
    let mut allocation = json!({
        "margin":0.018, "bend_price":46, "early_bend":11, "exchanges":3, "price":550,
        "share":0.4, "repairs":1, "service":true, "reserve_power":if adaptive(job){3}else{7},
        "pre_seconds":10, "post_seconds":12, "previews":1, "extra_pairs":16
    });
    if area {
        let tighter = json!({
            "previews":0, "archive":22, "guard_capacity":true, "relocate":1,
            "reserve_power":r.pick(&[4,6,8]), "joint_power":i.is_multiple_of(3), "margin":0.014,
            "pre_seconds":7, "post_seconds":8
        });
        allocation
            .as_object_mut()
            .unwrap()
            .extend(tighter.as_object().unwrap().clone());
    }
    cfg.allocation
        .extend(allocation.as_object().unwrap().clone());
    Ok((cfg, g))
}
