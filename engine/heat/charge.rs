//! Estimate the peak temperature reachable from installed fuel before
//! replenishment. Heat can arrive at one junction from several towers.
use super::{data, network::Network, Board, Value, P};
use std::collections::{BTreeMap, BTreeSet};

pub(super) const AMBIENT: f64 = 15.;
const CONDUCTANCE: f64 = 15e6;

pub(super) fn gradient(watts: f64) -> f64 {
    1. + watts / CONDUCTANCE
}

#[derive(Default)]
pub(super) struct Trace {
    pub rise: f64,
    pub warm: Vec<(u32, u32)>,
}

pub(super) struct Field {
    pub dt: f64,
    pub trace: BTreeMap<P, Trace>,
}

pub(super) fn potential(b: &Board, net: &Network, h: &Value) -> Option<Field> {
    let db = data();
    let t = &db.thermal;
    let energy = h["heat_joules"].as_f64()?;
    let rating = h["capacity_watts"]
        .as_f64()
        .map(|w| w / net.towers.len() as f64)
        .unwrap_or(t.watts);
    if rating <= 0. || energy <= 0. {
        return None;
    }
    let ids = net
        .distance
        .keys()
        .enumerate()
        .map(|(i, &p)| (p, i))
        .collect::<BTreeMap<_, _>>();
    let mut loads = vec![0.; ids.len()];
    for e in &b.entities {
        let Some(&watts) = db.heat_watts.get(&e.name).filter(|&&w| w > 0.) else {
            continue;
        };
        let group = e
            .contact()
            .filter_map(|p| b.get(p))
            .filter_map(|n| ids.get(&n.pos).copied())
            .collect::<BTreeSet<_>>();
        for &i in &group {
            loads[i] += watts / group.len() as f64;
        }
    }
    let mut burn = vec![];
    let mut duration = 0f64;
    for v in h["ignition"].as_array()? {
        let p = P(v["x"].as_i64()? as i32, v["y"].as_i64()? as i32);
        let left = v["count"].as_f64()? * energy;
        if left > 0. {
            burn.push((*ids.get(&p)?, left));
            duration = duration.max(left / rating);
        }
    }
    let mut capacity = vec![t.pipe_capacity; ids.len()];
    for p in net.towers.keys() {
        capacity[ids[p]] = t.tower_capacity;
    }
    let mut edges = Vec::new();
    let mut dt = 1. / 60f64;
    for (&p, neighbors) in &net.neighbors {
        let i = ids[&p];
        // Limit total outflow in one explicit step to the node's stored heat.
        dt = dt.min(capacity[i] / (CONDUCTANCE * neighbors.len() as f64));
        for q in neighbors {
            let j = ids[q];
            if i < j {
                edges.push((i, j));
            }
        }
    }
    let mut heat = vec![0f64; ids.len()];
    let mut traces = Vec::with_capacity(ids.len());
    traces.resize_with(ids.len(), Trace::default);
    let mut start = vec![u32::MAX; ids.len()];
    let mut delta = heat.clone();
    let limit = t.maximum - AMBIENT;
    let thaw = t.freezing - AMBIENT;
    let draw = loads
        .into_iter()
        .enumerate()
        .filter(|(_, w)| *w > 0.)
        .map(|(i, w)| (i, w * dt))
        .collect::<Vec<_>>();
    // Follow diffusion for two further burn intervals. The estimate is
    // used for ordering candidate refills, not for steady-state demand.
    let steps = ((duration * 3.).min(600.) / dt).ceil() as usize;
    for sample in 0..steps as u32 {
        delta.fill(0.);
        for &(i, j) in &edges {
            let d = heat[i] - heat[j];
            let flow = (d - d.clamp(-1., 1.)) * (CONDUCTANCE * dt);
            delta[i] -= flow;
            delta[j] += flow;
        }
        for &(i, w) in &draw {
            if heat[i] >= thaw {
                delta[i] -= w;
            }
        }
        for (i, left) in &mut burn {
            let supply = left.min(dt * rating);
            *left -= supply;
            delta[*i] += supply;
        }
        for i in 0..ids.len() {
            heat[i] = (heat[i] + delta[i] / capacity[i]).clamp(0., limit);
            let trace = &mut traces[i];
            trace.rise = trace.rise.max(heat[i]);
            if heat[i] >= thaw {
                start[i] = start[i].min(sample);
            } else if start[i] != u32::MAX {
                trace.warm.push((start[i], sample));
                start[i] = u32::MAX;
            }
        }
    }
    for (v, from) in traces.iter_mut().zip(start) {
        if from != u32::MAX {
            v.warm.push((from, steps as u32));
        }
    }
    Some(Field {
        dt,
        trace: ids.into_keys().zip(traces).collect(),
    })
}
