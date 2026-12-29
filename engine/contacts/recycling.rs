//! Static output ownership for a fixed recycling recipe. The chute can be
//! covered by a working arm or terminate in a consuming machine. A side
//! pickup that races an open chute cannot guarantee an independent rate.

use crate::board::{Board, Entity};
use crate::catalog::{data, Recipe};
use std::collections::BTreeSet;

pub(crate) struct Extraction<'a> {
    pub arm: &'a Entity,
    pub destination: &'a Entity,
    pub products: Vec<&'a str>,
}

/// A free ground tile accepts a spill. These solid footprints have no
/// receiving inventory and leave the output available to other contacts.
pub(crate) fn covers_chute(target: &Entity) -> bool {
    target.stroke().is_some()
        || target.is_pole()
        || matches!(
            target.name.as_str(),
            "pipe"
                | "pipe-to-ground"
                | "beacon"
                | "heat-pipe"
                | "lightning-rod"
                | "lightning-collector"
                | "stone-wall"
                | "small-lamp"
        )
}

pub(crate) fn extractions<'a>(
    b: &'a Board,
    source: &Entity,
    recipe: &'a Recipe,
    sink: Option<&Recipe>,
) -> Option<Vec<Extraction<'a>>> {
    let outlet = b.get(source.recycler_drop())?;
    let touches = |p| b.get(p).is_some_and(|e| e.pos == source.pos);
    let mut assigned = BTreeSet::new();
    if let Some(target) = sink {
        for (item, _) in &recipe.outputs {
            if target.inputs.iter().any(|(k, _)| k == item) {
                assigned.insert(item.as_str());
            }
        }
        if assigned.is_empty() || outlet.attrs["control_behavior"]["set_recipe"] == true {
            return None;
        }
    } else if !covers_chute(outlet) {
        return None;
    }
    let mut result = Vec::new();
    for arm in b.entities.iter().filter(|a| a.name.ends_with("inserter")) {
        let stroke = arm.stroke()?;
        if !touches(stroke.pickup.tile) {
            continue;
        }
        let destination = b.get(stroke.drop.tile)?;
        if destination.pos == source.pos
            || arm.attrs["control_behavior"]["circuit_set_filters"] == true
        {
            return None;
        }
        let receiver = if stroke.drop.on_belt(destination).is_some() {
            None
        } else {
            if destination.attrs["control_behavior"]["set_recipe"] == true {
                return None;
            }
            Some(data().recipes.get(&destination.recipe)?)
        };
        let mut products = Vec::new();
        for (item, _) in &recipe.outputs {
            if crate::inserters::permits(arm, item)
                && receiver.is_none_or(|op| op.inputs.iter().any(|(k, _)| k == item))
            {
                if !assigned.insert(item.as_str()) {
                    return None;
                }
                products.push(item.as_str());
            }
        }
        if products.is_empty() {
            return None;
        }
        result.push(Extraction {
            arm,
            destination,
            products,
        });
    }
    (assigned.len() == recipe.outputs.len() && !assigned.is_empty()).then_some(result)
}

pub(crate) fn fixed_contact(b: &Board, source: &Entity, target: &Entity) -> bool {
    let Some(recipe) = data().recipes.get(&source.recipe) else {
        return false;
    };
    let sink = data().recipes.get(&target.recipe);
    extractions(b, source, recipe, sink).is_some()
}
