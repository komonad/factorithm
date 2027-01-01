//! Compute the largest integral shipment in the requested item ratio.
//! Cargo weight and stack slots are separate, simultaneous limits.
use super::*;
use num_traits::ToPrimitive;

impl Spec {
    pub(super) fn shipment(&self) -> Answer<Self> {
        if self.cargo_per_min.is_empty() {
            return Ok(self.clone());
        }
        if self.entity != "rocket-silo" || !self.cargo.is_empty() || self.per_min.is_some() {
            return Err("cargo_per_min 仅用于火箭发射井，与每发载量和发射频率互斥".into());
        }
        let mut rates = Amounts::new();
        let mut max = Map::new();
        for (k, v) in &self.cargo_per_min {
            let rate = amount(v)?;
            let cap = super::super::payload(k)?;
            if !scalar(&rate).is_finite() || rate <= Q::zero() {
                return Err(format!("{k} 每分钟发货量须为正数"));
            }
            rates.insert(k.clone(), rate);
            max.insert(k.clone(), cap);
        }
        let db = crate::catalog::data();
        let (first, &limit) = max.iter().min_by_key(|(_, n)| **n).unwrap();
        for n in (1..=limit).rev() {
            let freq = &rates[first] / whole(n);
            let mut manifest = Map::new();
            let mut mass = Q::zero();
            let mut slots = 0;
            for (k, q) in &rates {
                let count = q / &freq;
                if !count.is_integer() || count > whole(max[k]) {
                    break;
                }
                let count = count.to_u32().ok_or("运载数量超出范围")?;
                mass += decimal(db.cargo[k].weight) * whole(count);
                slots += u64::from(count).div_ceil(db.cargo[k].stack);
                if mass > whole(db.rocket.weight) || slots > db.rocket.slots {
                    break;
                }
                manifest.insert(k.clone(), count);
            }
            if manifest.len() == rates.len() {
                let mut spec = self.clone();
                spec.cargo = manifest;
                spec.cargo_per_min.clear();
                spec.per_min = Some(json!(freq.to_string()));
                return Ok(spec);
            }
        }
        Err("单舱无法按该比例装运，请拆分成独立的发射任务".into())
    }
}

pub(crate) fn shipments(nodes: &[Node]) -> Rates {
    let mut rates = Rates::new();
    for n in nodes {
        for (k, q) in n.details["cargo"].as_object().into_iter().flatten() {
            *rates.entry(k.clone()).or_default() += q.as_f64().unwrap_or_default() * n.rate_s;
        }
    }
    rates
}

impl Node {
    /// The cargo inventory is closed during the flight and reset phases.
    /// Part ingredients enter a separate inventory throughout the cycle.
    pub(crate) fn loading_fraction(&self, item: &str) -> f64 {
        if self.details["cargo"].get(item).is_none() {
            return 1.;
        }
        let closed = self.details["cargo_closed_ticks"]
            .as_f64()
            .unwrap_or_default();
        (1. - closed * self.rate_s / (60. * f64::from(self.count))).clamp(0., 1.)
    }
}
