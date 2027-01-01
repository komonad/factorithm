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
    let mut circuits = None;
    for (id, arm) in b
        .entities
        .iter()
        .enumerate()
        .filter(|(_, a)| a.name.ends_with("inserter"))
    {
        let stroke = arm.stroke()?;
        if !touches(stroke.pickup.tile) {
            continue;
        }
        let destination = b.get(stroke.drop.tile)?;
        if destination.pos == source.pos {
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
            let permitted = if arm.attrs["control_behavior"]["circuit_set_filters"] == true {
                let bus = circuits.get_or_insert_with(|| super::paths::circuits::Filters::new(b));
                bus.owns(*b.occ.get(&source.pos)?, id, arm, item)?
            } else {
                crate::inserters::permits(arm, item)
            };
            if permitted && receiver.is_none_or(|op| op.inputs.iter().any(|(k, _)| k == item)) {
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
    if target.shared_inventory() {
        return inventory_recipes(b,source,target,(!source.recipe.is_empty()).then_some(source.recipe.as_str())).is_some();
    }
    let Some(recipe) = data().recipes.get(&source.recipe) else {
        return false;
    };
    let sink = data().recipes.get(&target.recipe);
    extractions(b, source, recipe, sink).is_some()
}

pub(crate) fn inventory_contact(
    b: &Board,
    source: &Entity,
    target: &Entity,
    recipe: &Recipe,
) -> bool {
    let arms: Vec<_> = b
        .entities
        .iter()
        .enumerate()
        .filter(|(_, arm)| {
            arm.stroke().is_some_and(|s| {
                b.get(s.pickup.tile).is_some_and(|e| e.pos == target.pos)
                    && b.get(s.drop.tile)
                        .is_some_and(|e| e.pos != target.pos && e.pos != source.pos)
            })
        })
        .collect();
    let filters = super::paths::circuits::Filters::new(b);
    !recipe.outputs.is_empty()
        && recipe.outputs.iter().all(|(k, _)| {
            target.stores(k) && arms.iter().any(|&(id, arm)| filters.permits(id, arm, k))
        })
}

/// A missing handoff cannot be repaired by additional processing time.
/// Verify continuity after trimming and applying the final belt tiers.
pub(crate) fn check_supplied(b: &Board, plan: &crate::plan::Plan) -> crate::plan::Answer<()> {
    let mut paths = super::paths::Paths::new(b);
    for op in plan.processes.iter().filter(|op| op.machine == "recycler") {
        let Some(item) = op.inputs.keys().find(|k| plan.inputs_s.contains_key(*k)) else {
            continue;
        };
        let inputs: Vec<_> = b
            .ports
            .iter()
            .filter(|(_, k, out)| !out && k == item)
            .filter_map(|(p, _, _)| b.occ.get(p).copied())
            .collect();
        if inputs.is_empty() {
            continue;
        }
        let mut targets = b
            .entities
            .iter()
            .enumerate()
            .filter_map(|(i, e)| (e.recipe == op.recipe).then_some(i))
            .collect::<BTreeSet<_>>();
        paths.walk(item, &inputs, |id, _| {
            if let Some(s) = b.entities[id].stroke() {
                if let Some(t) = b.occ.get(&s.drop.tile) {
                    targets.remove(t);
                }
            }
        });
        if let Some(&id) = targets.first() {
            return Err(format!(
                "回收机原料 {} 没有接通 · {:?}",
                item, b.entities[id].pos
            ));
        }
    }
    Ok(())
}

/// An automatic recycler may take single-output products from several
/// assemblers. All of their reverse recipes must have an inventory path.
pub(crate) fn inventory_recipes(b:&Board,source:&Entity,target:&Entity,fixed:Option<&str>)->Option<BTreeSet<String>>{
    let mut recipes=BTreeSet::new();
    if let Some(name)=fixed {
        recipes.insert(name.to_owned());
    } else {
        for e in &b.entities{
            let Some(s)=e.stroke() else {continue;};
            if !b.get(s.drop.tile).is_some_and(|m|m.pos==source.pos){continue;}
            let maker=b.get(s.pickup.tile)?;
            let [(item,_)]=data().recipes.get(&maker.recipe)?.outputs.as_slice()else{return None;};
            if maker.attrs["control_behavior"]["set_recipe"]==true||!crate::inserters::permits(e,item){return None;}
            recipes.insert(format!("{item}-recycling"));
        }
    }
    if recipes.is_empty(){return None;}
    for key in &recipes{
        let recipe=data().recipes.get(key)?;
        if !recipe.ignored_by_stats.is_empty()||!inventory_contact(b,source,target,recipe){return None;}
    }
    Some(recipes)
}
