//! Relative machine positions incident to a transfer. Each distinct
//! placement retains all legal hand bases and orientations at that offset.
use super::*;
use crate::board::rect;

#[derive(Default)]
pub(super) struct Exchange {
    pub automatic: bool,
    pub mirrors:[bool;2],
    pub options: Vec<(P, u8, Hand)>,
}
impl Exchange {
    pub fn capacity(&self) -> f64 {
        if self.automatic {
            return f64::INFINITY;
        }
        let mut rates = BTreeMap::<P, f64>::new();
        for &(p, _,arm) in &self.options {
            let q = inserters::throughput(arm.name, "direct");
            let rate = rates.entry(p).or_default();
            *rate = rate.max(q);
        }
        rates.values().sum()
    }
}

pub(super) fn domain(a: &Process, b: &Process, hands: &[Hand]) -> BTreeMap<(u8, u8, P), Exchange> {
    let db = data();
    let source = &db.machines[&a.machine];
    let target = &db.machines[&b.machine];
    let mut edges = BTreeMap::<(u8, u8, P), Exchange>::new();
    let accepts = source.vector_to_place_result.is_some()
        && a.outputs.keys().all(|item| b.inputs.contains_key(item));
    let poses = |m: &crate::catalog::Machine| {
        if m.vector_to_place_result.is_some() || m.size_at(N) != m.size_at(1) {
            4
        } else {
            1
        }
    };
    for s in 0..poses(source) {
        let left = source.size_at(s);
        let start = P(-left.0 / 2, -left.1 / 2);
        let mut endpoints = Vec::new();
        for &arm in hands {
            let spec = &db.inserters[arm.name];
            if spec.burner {continue;}
            for d in 0..4 {
                let stroke = spec.stroke(P(0, 0), d);
                for q in rect(start, start + left) {
                    let p = q - stroke.pickup.tile;
                    let z = p + stroke.drop.tile;
                    if !(p - start).inside(left) && !(z - start).inside(left) {
                        endpoints.push((z, Some((p, d, arm)),false));
                    }
                }
            }
        }
        if accepts {
            for mirror in [false,true] {
                if let Some(drop)=source.eject(P(0,0),s,mirror) {
                    endpoints.push((drop.tile,None,mirror));
                }
            }
        }
        for t in 0..poses(target) {
            let right = target.size_at(t);
            for &(z, option,mirror) in &endpoints {
                for v in rect(P(0, 0), right) {
                    let lo = z - v;
                    let hi = lo + right;
                    if lo.0 < start.0 + left.0
                        && hi.0 > start.0
                        && lo.1 < start.1 + left.1
                        && hi.1 > start.1
                    {
                        continue;
                    }
                    let center = lo + P(right.0 / 2, right.1 / 2);
                    if let Some((p, d, h)) = option {
                        if !(p - lo).inside(right) {
                            edges
                                .entry((s, t, center))
                                .or_default()
                                .options
                                .push((p, d, h));
                        }
                    } else {
                        let record=edges.entry((s,t,center)).or_default();
                        record.automatic=true;
                        record.mirrors[usize::from(mirror)]=true;
                    }
                }
            }
        }
    }
    edges
}
