//! Storage exposed through more than one tile. Physical contacts at
//! different positions on the same body share a single inventory.
use crate::board::{Board, Entity, P};
use serde_json::json;
use std::collections::BTreeSet;

pub(crate) const CAR: &str = "cargo-wagon";
pub(crate) const SILO: &str = "rocket-silo";

impl Entity {
    pub(crate) fn storage_silo(&self) -> bool {
        self.name == SILO
            && !self.attrs["tags"]["factorithm_node"].is_string()
            && self.attrs["recipe"] == "rocket-part"
            && matches!(
                self.attrs["recipe_quality"].as_str(),
                Some("uncommon" | "rare" | "epic" | "legendary")
            )
    }
    pub(crate) fn shared_inventory(&self) -> bool {
        self.name == CAR || self.storage_silo()
    }
    pub(crate) fn transfer_inventory(&self) -> bool {
        self.name.ends_with("-chest") || self.shared_inventory()
    }

    /// Production flows are normal quality. A matching rocket ingredient
    /// would enter the crafting inventory, beyond the pickup arms' reach.
    pub(crate) fn stores(&self, item: &str) -> bool {
        if self.name != CAR {
            return self.transfer_inventory() && self.open_slots() != Some(0);
        }
        let slots = &self.attrs["inventory"];
        let open = slots["bar"].as_u64().unwrap_or(40).min(40);
        let mut assigned = BTreeSet::new();
        for f in slots["filters"].as_array().into_iter().flatten() {
            let Some(i) = f["index"].as_u64().filter(|n| *n > 0 && *n <= open) else {
                continue;
            };
            assigned.insert(i);
            let normal = f["quality"].as_str().unwrap_or("normal") == "normal";
            let matches = match f["comparator"].as_str().unwrap_or("=") {
                "=" | "≥" | ">=" => normal,
                "≤" | "<=" => true,
                "<" | "≠" | "!=" => !normal,
                _ => false,
            };
            if f["name"] == item && matches {
                return true;
            }
        }
        (assigned.len() as u64) < open
    }
}

pub(crate) fn silo(center: P) -> Entity {
    Entity::new(
        SILO,
        center,
        0,
        json!({"recipe":"rocket-part","recipe_quality":"uncommon"}),
    )
}

/// A filter per open slot prevents the fastest material from blocking
/// the other products when a downstream consumer pauses.
pub(crate) fn car(center: P, d: u8, demand: &crate::catalog::Map<usize>) -> Option<Entity> {
    let db = crate::catalog::data();
    let mut slots = Vec::new();
    for (k, &n) in demand {
        let count = n.max(1).div_ceil(db.inventory_stack(k)?);
        if count > 40 - slots.len() {
            return None;
        }
        for _ in 0..count {
            slots.push(json!({"index":slots.len()+1,"name":k,"quality":"normal","comparator":"="}));
        }
    }
    if slots.is_empty() {
        return None;
    }
    let mut inventory = json!({"filters":slots});
    if slots.len() < 40 {
        inventory["bar"] = json!(slots.len());
    }
    Some(Entity::new(
        CAR,
        center,
        d,
        json!({"inventory":inventory,"orientation":f64::from(d)/4.,"enable_logistics_while_moving":false}),
    ))
}

/// Import snaps every straight rail to an odd tile center in both
/// coordinates. Rolling stock and neighbouring machines keep the exact
/// coordinates in the document. Translate all layers by the same phase.
pub(crate) fn rail_phase(b: &Board) -> crate::plan::Answer<P> {
    let mut offset = None;
    for rail in b.entities.iter().filter(|e| e.name == "straight-rail") {
        let p = P(1 - rail.pos.0.rem_euclid(2), 1 - rail.pos.1.rem_euclid(2));
        if offset.is_some_and(|q| p != q) {
            return Err("货车轨道不在同一建造网格".into());
        }
        offset = Some(p);
    }
    Ok(offset.unwrap_or_default())
}

pub(crate) fn align(b: &mut Board) -> crate::plan::Answer<()> {
    let p = rail_phase(b)?;
    if p != P::default() {
        let mut out = Board::default();
        out.append(b, p)?;
        *b = out;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn an_ingredient_of_a_different_grade_stays_in_cargo() {
        let mut e = silo(P(0, 0));
        assert!(e.stores("processing-unit") && e.stores("low-density-structure"));
        assert_eq!(e.serialized(0)["recipe_quality"], "uncommon");
        e.attrs["recipe_quality"] = json!("normal");
        assert!(!e.stores("processing-unit"));
        e.attrs["recipe_quality"] = json!("rare");
        e.attrs["tags"] = json!({"factorithm_node":"sink"});
        assert!(!e.shared_inventory());
    }

    #[test]
    fn locked_slots_are_unavailable_even_if_the_filter_matches() {
        let mut e = car(
            P(1, 0),
            0,
            &[
                ("advanced-circuit".to_string(), 64),
                ("electronic-circuit".into(), 300),
            ]
            .into_iter()
            .collect(),
        )
        .unwrap();
        assert_eq!(e.attrs["inventory"]["bar"], 3);
        assert!(e.stores("electronic-circuit") && e.stores("advanced-circuit"));
        assert!(!e.stores("processing-unit"));
        e.attrs["inventory"]["bar"] = json!(1);
        assert!(!e.stores("electronic-circuit"));
    }
}
