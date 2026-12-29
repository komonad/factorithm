//! Physical equipment options share the layout planner's inferred inputs,
//! surface filter and productivity rules.

use super::{job, select_site, Answer, Catalog, Job};
use crate::quality::Quality;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) fn defaults(db: &Catalog) -> Value {
    let mut grades = db.levels.keys().collect::<Vec<_>>();
    grades.sort_by(|a, b| db.levels[*a].total_cmp(&db.levels[*b]));
    let poles: Value = serde_json::from_str(include_str!("../../resources/poles.json"))
        .expect("pole prototype table");
    let mut research = BTreeMap::new();
    for (key, value) in db.bonus.values() {
        if *value > 0. {
            research.insert(key, (3. / value + super::EPS).floor() as u32);
        }
    }
    json!({
        "grades":grades,"quality":Quality::default(),"modules":crate::quality::Modules::default(),"levels":job::legendary_levels(db),
        "standard_levels":job::standard_levels(),
        "research":research,"poles":poles,"beacon_slots":db.beacon.slots,
        "furnace_fuel":"coal","furnace_fuels":db.furnace_fuels,
        "beacons":true, "machine_modules":true, "fill_machine_slots":true,
        "power":{"pole":"substation","quality":"normal","alignment":"free"}
    })
}

pub(crate) fn equipment(job: &Job) -> Answer<Value> {
    let plan = select_site(job, true)?;
    let db = job.rules();
    let active = plan
        .processes
        .iter()
        .map(|op| (&op.recipe, op))
        .collect::<BTreeMap<_, _>>();
    let recipes = active
        .keys()
        .copied()
        .chain(job.buildings.keys())
        .chain(job.productivity_modules.keys())
        .chain(job.speed_modules.keys())
        .chain(job.equipment.keys())
        .collect::<BTreeSet<_>>();
    let options = recipes
        .into_iter()
        .map(|id| {
            let recipe = &db.recipes[id];
            let machines = db
                .options(recipe, Some(&plan.surface))
                .into_iter()
                .filter_map(|name| {
                    let m = &db.machines[name];
                    if m.planning_only
                        || m.burner.as_ref().is_some_and(|b| {
                            !m.automatic
                                && job.raw.as_ref().is_some_and(|raw| !raw.contains(&b.item))
                        })
                    {
                        return None;
                    }
                    let mut option = json!({
                        "machine":name, "slots":m.slots, "beacons":m.beacons,
                        "max_prod":if recipe.prod {m.slots} else {0},
                        "speed":m.speed, "productivity":m.prod
                    });
                    if m.automatic {
                        option["automatic"] = json!(true);
                        if let Some(burner) = &m.burner {
                            option["fuel"] =
                                json!(job.furnace_fuel.as_ref().unwrap_or(&burner.item));
                        }
                    }
                    Some(option)
                })
                .collect::<Vec<_>>();
            let chosen = active
                .get(id)
                .map(|op| json!({"machine":op.machine, "prod":op.prod, "speed":op.speed}));
            json!({"recipe":id, "machines":machines, "chosen":chosen})
        })
        .collect::<Vec<_>>();
    Ok(
        json!({"surface":plan.surface,"options":options,"quality":plan.quality,"modules":plan.modules,
        "beacons":job.beacons, "machine_modules":job.machine_modules, "fill_machine_slots":job.fill_machine_slots,
        "inputs_s":plan.inputs_s, "layout_limitations":plan.layout_limitations}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn equipment_respects_recipe_productivity_and_excludes_planning_only_models() {
        let job = Job::parse(
            r#"{"per_min":{"electronic-circuit":7200},"raw":["iron-plate","copper-cable"]}"#,
        )
        .unwrap();
        let report = equipment(&job).unwrap();
        let row = &report["options"][0];
        let choices = row["machines"].as_array().unwrap();
        assert_eq!(row["recipe"], "electronic-circuit");
        assert!(choices
            .iter()
            .any(|m| m["machine"] == "electromagnetic-plant" && m["max_prod"] == 5));
        assert!(choices
            .iter()
            .any(|m| m["machine"] == "assembling-machine-3" && m["max_prod"] == 4));
        assert!(choices
            .iter()
            .any(|m| m["machine"] == "assembling-machine-1"
                && m["slots"] == 0
                && m["beacons"] == false));
        let pinned = Job::parse(r#"{"per_min":{"electronic-circuit":7200},"raw":["iron-plate","copper-cable"],"equipment":{"electronic-circuit":{"assembling-machine-3":[2]}}}"#).unwrap();
        let result = equipment(&pinned).unwrap();
        assert_eq!(
            result["options"][0]["chosen"],
            json!({"machine":"assembling-machine-3","prod":2,"speed":2})
        );
        assert!(result["options"][0]["machines"].as_array().unwrap().len() > 1);
    }

    #[test]
    fn inferred_imports_are_shared_with_the_layout_search() {
        let job = Job::parse(r#"{"surface":"aquilo","per_min":{"cryogenic-science-pack":28800}}"#)
            .unwrap();
        let display = equipment(&job).unwrap();
        let plan = super::super::for_layout(&job).unwrap();
        assert_eq!(display["inputs_s"], json!(plan.inputs_s));
        assert_eq!(
            display["options"].as_array().unwrap().len(),
            plan.processes.len()
        );
    }
}
