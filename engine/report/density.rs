//! Rates per 100 tiles of the occupied bounding rectangle. Surface outlets
//! and orbital receipts remain distinct even when they carry the same product.
use crate::{catalog::Rates, plan::Plan};
use serde_json::{json, Value};

fn densities(area: u64, outputs: &Rates, orbit: &Rates, research: f64, mw: f64) -> Value {
    if area == 0 {
        return Value::Null;
    }
    let factor = 100. / area as f64;
    let per_min = |rates: &Rates| {
        rates
            .iter()
            .map(|(name, rate)| (name.clone(), rate * 60. * factor))
            .collect::<Rates>()
    };
    let mut values = json!({
        "body_area": area,
        "outputs_per_min_per_100_tiles": per_min(outputs),
        "orbital_per_min_per_100_tiles": per_min(orbit)
    });
    if research > 0. {
        values["research_per_min_per_100_tiles"] = json!(research * 60. * factor);
    }
    if mw > 0. {
        values["net_mw_per_100_tiles"] = json!(mw * factor);
    }
    values
}

pub(super) fn planned(area: i32, p: &Plan, cargo: &Rates) -> Value {
    let research = p
        .nodes
        .iter()
        .filter(|n| n.unit == "research-units/s")
        .map(|n| n.rate_s)
        .sum();
    let mw = p.power.as_ref().map_or(0., |power| power.target_mw);
    densities(area.max(0) as u64, &p.outputs_s, cargo, research, mw)
}

#[cfg(any(test, not(target_arch = "wasm32")))]
pub(crate) fn measured(area: u64, case: &Value) -> Value {
    let mut outputs = Rates::new();
    let mut orbit = Rates::new();
    let (mut research, mut mw) = (0., 0.);
    for outlet in case["outputs"].as_array().into_iter().flatten() {
        if let (Some(name), Some(rate)) = (outlet["name"].as_str(), outlet["rate"].as_f64()) {
            *outputs.entry(name.to_owned()).or_default() += rate;
        }
    }
    for service in case["services"].as_array().into_iter().flatten() {
        let rate = service["rate_s"].as_f64().unwrap_or_default();
        match (service["id"].as_str(), service["unit"].as_str()) {
            (Some("orbit"), Some("items/s")) => {
                if let Some(item) = service["item"].as_str() {
                    *orbit.entry(item.to_owned()).or_default() += rate;
                }
            }
            (Some("electricity"), Some("MW")) => {
                mw += service["actual_mw"].as_f64().unwrap_or_default()
            }
            (Some("research"), Some("research-units/s")) => research += rate,
            _ => (),
        }
    }
    densities(area, &outputs, &orbit, research, mw)
}

/// Partition the unfolded belt length by the set of materials that can
/// reach each entity. Both lanes of a shared run contribute a single span.
/// The empty set includes any unlabelled feeders in imported drawings.
pub(crate) fn belt_spans(b: &crate::board::Board) -> Value {
    use std::collections::{BTreeMap, BTreeSet};
    let streams = crate::contacts::paths::Paths::new(b).streams();
    let mut buried = vec![0; b.entities.len()];
    for link in b.tunnels.iter().filter(|t| t.layer != 3) {
        if let Some(&id) = b.occ.get(&link.a) {
            buried[id] += (link.a.distance(link.b) - 1).max(0);
        }
    }
    let mut spans = BTreeMap::<BTreeSet<&str>, i32>::new();
    for (id, e) in b.entities.iter().enumerate() {
        if e.name.ends_with("belt") || e.name.ends_with("splitter") {
            let items = streams[id].iter().flatten().copied().collect();
            *spans.entry(items).or_default() += e.size.area() + buried[id];
        }
    }
    Value::Array(
        spans
            .into_iter()
            .map(|(items, tiles)| json!({"items":items,"tiles":tiles}))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lane_sharing_charges_one_tunnel_and_includes_unlabelled_belts() {
        use crate::board::{Board, E, P};
        let mut b = Board::default();
        b.port(P(0, 0), "iron-plate|copper-plate", false).unwrap();
        b.belt(P(1, 0), E).unwrap();
        b.underground(P(2, 0), P(6, 0), E, 1).unwrap();
        b.belt(P(7, 0), E).unwrap();
        b.belt(P(7, 5), E).unwrap();
        assert_eq!(
            belt_spans(&b),
            json!([
                {"items":[],"tiles":1},{"items":["copper-plate","iron-plate"],"tiles":7}
            ])
        );
    }

    #[test]
    fn density_aggregates_duplicate_outlets_and_separates_destinations_and_units() {
        let case = json!({
            "outputs":[{"name":"iron-plate","rate":1.},{"name":"iron-plate","rate":3.}],
            "services":[
                {"id":"sink-1","unit":"launches/s","rate_s":0.01},
                {"id":"orbit","item":"iron-plate","unit":"items/s","rate_s":5.,"target_s":6.,"loaded":900},
                {"id":"research","unit":"research-units/s","rate_s":7.},
                {"id":"electricity","unit":"MW","actual_mw":12.}
            ]
        });
        assert_eq!(
            measured(200, &case),
            json!({
                "body_area":200,"outputs_per_min_per_100_tiles":{"iron-plate":120.},
                "orbital_per_min_per_100_tiles":{"iron-plate":150.},
                "research_per_min_per_100_tiles":210.,"net_mw_per_100_tiles":6.
            })
        );
        assert!(measured(0, &case).is_null());
    }
}
