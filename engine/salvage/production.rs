//! Separate automatic recovery operations at their solid material boundary.

use crate::{
    catalog::Rates,
    plan::{Answer, Job, Plan, Process, EPS},
};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn validate(job: &Job, ops: &[Process], exports: &Rates) -> Answer<()> {
    let db = job.rules();
    let mut feeds = BTreeSet::new();
    for op in ops.iter().filter(|op| op.machine == "recycler") {
        let (k, q) = op.inputs.first_key_value().ok_or("回收配方缺少原料")?;
        if op.inputs.len() != 1
            || (*q - 1.).abs() > EPS
            || db.is_fluid(k)
            || op.outputs.keys().any(|v| db.is_fluid(v))
            || !feeds.insert(k.as_str())
        {
            return Err(format!(
                "回收工序需要单一固体进料和可分拣的固体产物 · {}",
                op.recipe
            ));
        }
    }
    if feeds.is_empty() {
        return Err("未找到需要分拣的回收工序".into());
    }
    for k in exports.keys().filter(|k| !job.per_min.contains_key(*k)) {
        if !ops
            .iter()
            .any(|p| p.machine == "recycler" && p.outputs.contains_key(k))
        {
            return Err(format!("{} 的余料来自回收机以外的工序", k));
        }
    }
    Ok(())
}
/// A sorted stream has a single owner until it joins the input manifold.
/// A feed can supply an intermediate recovery step or a manufacturing inlet.
#[derive(Clone)]
pub(super) struct Network<'a> {
    pub root: &'a Process,
    pub feed: &'a str,
    pub branches: Vec<(&'a str, &'a Process)>,
    pub direct: Vec<String>,
    pub factory: Plan,
}

pub(crate) struct Conflict {
    pub reason: String,
    pub recipes: Vec<String>,
}

impl From<&str> for Conflict {
    fn from(reason: &str) -> Self {
        Self {
            reason: reason.into(),
            recipes: Vec::new(),
        }
    }
}

pub(crate) fn sorting_conflict(plan: &Plan) -> Option<Conflict> {
    Network::analyze(plan).err()
}

impl<'a> Network<'a> {
    pub fn new(plan: &'a Plan) -> Answer<Self> {
        Self::analyze(plan).map_err(|e| e.reason)
    }

    /// A full inventory can close its own feed while its limiting output
    /// waits for a co-product. Follow the other ingredients upstream, including
    /// conversions through a fluid network, to find independent pickup needs.
    pub fn restart_inputs(&self) -> BTreeSet<String> {
        let limiting=self.direct.iter().filter(|k|{
            self.factory.inputs_s[*k]+EPS>=self.root.runs_s*self.root.outputs[*k]
        }).collect::<BTreeSet<_>>();
        let mut needed=BTreeSet::new();
        let mut stack=self.factory.processes.iter()
            .filter(|op|op.inputs.keys().any(|k|limiting.contains(k)))
            .flat_map(|op|op.inputs.keys()).collect::<Vec<_>>();
        while let Some(item)=stack.pop(){
            if !needed.insert(item.clone()) || self.factory.inputs_s.contains_key(item) {continue;}
            for op in self.factory.processes.iter().filter(|op|op.outputs.contains_key(item)){
                stack.extend(op.inputs.keys());
            }
        }
        needed.retain(|k|self.direct.contains(k) && !limiting.contains(k));
        needed
    }

    fn analyze(plan: &'a Plan) -> Result<Self, Conflict> {
        let mut root = None;
        let mut branches = Vec::new();
        let mut owned = BTreeMap::new();
        let mut factory = plan.clone();
        factory.recycle_s.clear();
        factory.processes.retain(|op| op.machine != "recycler");
        let mut balance = plan.outputs_s.clone();
        // The plant owns both the crafting graph and the installed devices.
        // Their net draws share the same sorted primary and secondary supplies.
        for device in &plan.nodes {
            for (k, &rate) in &device.inputs_s {
                *balance.entry(k.clone()).or_default() += rate;
            }
            for (k, &rate) in &device.outputs_s {
                *balance.entry(k.clone()).or_default() -= rate;
            }
        }
        for p in &factory.processes {
            for (k, n) in &p.inputs {
                *balance.entry(k.clone()).or_default() += p.runs_s * n;
            }
            for (k, n) in &p.outputs {
                *balance.entry(k.clone()).or_default() -= p.runs_s * n;
            }
        }
        balance.retain(|_, q| *q > EPS);
        factory.inputs_s = balance;
        for op in plan.processes.iter().filter(|op| op.machine == "recycler") {
            let (k, _) = op.inputs.first_key_value().ok_or("回收机缺少进料")?;
            if plan.inputs_s.contains_key(k) {
                if root.replace((k.as_str(), op)).is_some() {
                    return Err("分拣阵列需要单一外供回收原料".into());
                }
            } else {
                branches.push((k.as_str(), op))
            }
            for item in op
                .outputs
                .keys()
                .filter(|k| factory.inputs_s.contains_key(*k))
            {
                if let Some(other) = owned.insert(item, &op.recipe) {
                    return Err(Conflict {
                        reason: format!(
                            "{} 同时来自 {} 和 {}，回收分拣需要单一来源",
                            crate::catalog::label(item),
                            crate::catalog::label(other),
                            crate::catalog::label(&op.recipe)
                        ),
                        recipes: vec![other.clone(), op.recipe.clone()],
                    });
                }
            }
        }
        let (feed, root) = root.ok_or("没有外供回收原料")?;
        for &(k, op) in &branches {
            if !root.outputs.contains_key(k)
                || !op.outputs.keys().any(|v| owned.contains_key(v))
            {
                return Err(Conflict {
                    reason: format!("二次分拣需要独立的上游产物 · {k}"),
                    recipes: vec![op.recipe.clone()],
                });
            }
        }
        if plan
            .inputs_s
            .keys()
            .any(|k| k != feed && !crate::catalog::data().is_fluid(k))
        {
            return Err("回收阵列暂不支持额外的固体外供".into());
        }
        for k in factory.inputs_s.keys().filter(|k| !owned.contains_key(*k)) {
            if !plan.inputs_s.contains_key(k) {
                return Err(Conflict {
                    reason: format!("生产区有未连接的物料 · {k}"),
                    recipes: Vec::new(),
                });
            }
        }
        let direct = root
            .outputs
            .keys()
            .filter(|k| owned.contains_key(*k) && !branches.iter().any(|(feed, _)| *feed == k.as_str()))
            .cloned()
            .collect();
        Ok(Self {
            feed,
            root,
            branches,
            direct,
            factory,
        })
    }

    pub fn branch_draw(&self, item:&str, op:&Process) -> f64 {
        op.runs_s + self.factory.inputs_s.get(item).copied().unwrap_or_default()
    }

    pub fn input_belts(&self) -> i32 {
        (self.root.runs_s / crate::catalog::data().belt_rate(self.feed)).ceil() as i32
    }

    /// Leave intake capacity for short runs of poor yields. Independent
    /// origins can use one lane group per row without further fan-out.
    pub fn inlets(&self, job: &Job, rows: i32, banks: i32) -> i32 {
        let minimum = self.input_belts();
        if !unstacked() || job.constraints.get("minimum_input_belts").is_some_and(|v| v == true) {
            return minimum;
        }
        let available = self.root.runs_s / job.utilization.min(0.93);
        let rate = crate::catalog::data().belt_rate(self.feed);
        minimum.max(((available / rate).ceil() as i32).min(rows * banks))
    }

    /// A non-binary fanout alternates locally. Before backpressure the
    /// busiest outlet sees more than the mean and can stall one lane.
    /// Additional inlets help only while the feed is the limiting cut.
    pub fn manifold_inlets(&self, job: &Job, rows: i32, banks: i32, take: f64) -> i32 {
        let minimum = self.inlets(job, rows, banks);
        let outlets = rows * banks;
        let balanced = minimum > 0 && outlets % minimum == 0
            && (outlets as u32 / minimum as u32).is_power_of_two();
        if unstacked() || balanced || outlets <= minimum || minimum == 0
            || job.constraints.get("minimum_input_belts").is_some_and(|v| v == true)
        {
            return minimum;
        }
        let rate = crate::catalog::data().belt_rate(self.feed);
        let useful = (self.root.runs_s / job.utilization.min(0.93)).min(take * f64::from(outlets));
        minimum.max(((useful / rate - EPS).ceil() as i32).min(outlets))
    }

    /// Independent draws split the external supply uniformly across banks.
    /// Every material diverted from a subset of banks is limited by that share.
    pub fn bank_capacity(&self, take: f64, rows: i32, banks: i32) -> f64 {
        let flow = f64::from(self.input_belts()) * crate::catalog::data().belt_rate(self.feed);
        (flow / f64::from(banks)).min(take * f64::from(rows))
    }

    /// Number of independent discharge pairs that fit one input belt
    /// and its common return tunnel, at the machines' full crafting rate.
    pub fn faces(&self, beacons: usize, job: &Job) -> usize {
        let Some(bore) = crate::inserters::tiers().secondary() else {
            return 1;
        };
        if !unstacked() || job.floor.get("recovery_faces").is_some_and(|v| v == 1) {
            return 1;
        }
        let pair = self.machine_rate(beacons);
        let feed = crate::catalog::data().belt_rate(self.feed);
        let output = 2. * pair * self.root.outputs.values().sum::<f64>();
        let carry = job.rules().belts[bore.key].speed * 480.;
        let gains = (self.root.runs_s / (pair * job.utilization.min(0.95))).ceil();
        if gains > 1. && 2. * pair <= feed + EPS && output <= carry + EPS && bore.reach() >= 4 {
            2
        } else {
            1
        }
    }

    pub fn machine_rate(&self, beacons: usize) -> f64 {
        let yield_all = self.root.outputs.values().sum::<f64>();
        let speed = if unstacked() {
            lane_rate() * 2.
        } else {
            crate::catalog::data().belt_rate(self.feed)
        };
        let discharge = speed / yield_all;
        pickups(self.root, beacons, 3).rate.min(discharge)
    }
}

pub(super) fn unstacked() -> bool {
    !crate::inserters::allowed(crate::board::STACK)
}

pub(super) fn lane_rate() -> f64 {
    let tier = crate::inserters::tiers().primary();
    crate::catalog::data().belts[tier.key].speed * 240.
}

pub(super) struct Pickups {
    pub count: i32,
    pub rate: f64,
}

/// All pickups on a face can reach both lanes. Opposing machines share
/// the same belt budget.
fn face(op: &Process, beacons: usize, positions: i32, sides: usize) -> Pickups {
    use crate::{
        board::BULK,
        inserters::{hand_capacity, throughput},
    };
    let db = crate::catalog::data();
    let feed = op.inputs.first_key_value().unwrap().0;
    let hand = hand_capacity(BULK);
    let hand_rate = crate::inserters::belt_service(BULK, feed, true, hand.min(db.stack(feed)));
    let speed = hand_rate
        .min(throughput(BULK, "feed-running") * db.stack(feed).min(hand) as f64 / hand as f64);
    let demand = op.capacity(beacons).min(db.belt_rate(feed) / sides as f64);
    let count = ((demand / speed).ceil() as i32).clamp(1, positions);
    Pickups {
        count,
        rate: sides as f64 * demand.min(speed * f64::from(count)),
    }
}

pub(super) fn pickups(op: &Process, beacons: usize, positions: i32) -> Pickups {
    face(op, beacons, positions, 2)
}

#[derive(Clone, Copy)]
pub(super) struct Branch {
    pub sides: usize,
    pub contacts: i32,
    pub rate: f64,
}

impl Branch {
    fn new(op: &Process, sides: usize, positions: i32) -> Self {
        let input = face(op, 0, positions, sides);
        let hands = sides as f64
            * if unstacked() {
                lane_rate()
            } else {
                crate::inserters::throughput(crate::board::STACK, "extract")
            };
        let belt = crate::catalog::data().belt_rate(op.inputs.first_key_value().unwrap().0);
        // One recycling operation consumes one item. A discharge arm moves
        // products, so its service rate is divided by the total expected yield.
        let output = hands.min(belt) / op.outputs.values().sum::<f64>();
        Self {
            sides,
            contacts: input.count,
            rate: input.rate.min(output),
        }
    }

    pub fn orientations(&self) -> impl Iterator<Item = i32> {
        std::iter::once(-1).chain((self.sides == 1).then_some(1))
    }

    pub fn size(op: &Process, required: f64) -> Self {
        for (sides, positions) in [(1, 1), (1, 2), (2, 1)] {
            let candidate = Self::new(op, sides, positions);
            if candidate.rate + EPS >= required {
                return candidate;
            }
        }
        Self::new(op, 2, 2)
    }
}

pub(super) fn branch_rate(op: &Process) -> f64 {
    Branch::new(op, 2, 2).rate
}

#[test]
fn only_unequal_stacked_fanout_reserves_an_extra_inlet() {
    use serde_json::json;

    let mut config: serde_json::Value =
        serde_json::from_str(include_str!("../../examples/fulgora-orbit.json")).unwrap();
    config["levels"]["scrap-recycling"] = json!(5);
    let job = Job::parse(&config.to_string()).unwrap();
    let plan = crate::plan::for_layout(&job).unwrap();
    let panel = crate::placement::regions::divide(&plan, 2);
    let net = Network::new(&panel).unwrap();
    job.inserters.scope(|| {
        let minimum = net.input_belts();
        assert_eq!(net.manifold_inlets(&job, 4, 3, 180.), minimum);
        assert_eq!(net.manifold_inlets(&job, 3, 3, 180.), minimum + 1);
        assert_eq!(net.manifold_inlets(&job, 3, 3, 160.), minimum);
        let mut fixed = job.clone();
        fixed.constraints.insert("minimum_input_belts".into(), json!(true));
        assert_eq!(net.manifold_inlets(&fixed, 3, 3, 180.), minimum);
    });
}
