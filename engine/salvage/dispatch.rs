//! A disposal stage is attached to the assembler that owns its feed.
//! Positions are read after the final orientation and production trim.
use crate::{board::Board, catalog::Rates};
use serde_json::{json, Value};

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Dispatch {
    pub runs_s: f64,
    pub fresh_s: Rates,
    pub returned_s: Rates,
    pub product: String,
    pub product_s: f64,
    pub recycling: String,
    pub to_mixed_belt: bool,
    pub capacity_s: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub(crate) struct Intake {
    pub feed_s: f64,
    pub peak_s: f64,
    pub hand_s: f64,
    pub arms: i32,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
#[serde(untagged)]
pub(crate) enum Role {
    Assembly(Dispatch),
    Intake(Intake),
    Outlet { capacity_s: f64, outputs_s: Rates },
    Rail {
        rail: usize,
        order: usize,
        inlet_s: f64,
        arm_limit_s: f64,
        installed: usize,
        capacity_s: f64,
    },
    Tap {
        item: String,
        kind: &'static str,
        arrivals_s: f64,
        draw_s: f64,
        capture_s: f64,
        hands: i32,
    },
}

#[derive(Default, serde::Serialize)]
struct Balance {
    fresh_s: Rates,
    returned_s: Rates,
    mixed_input_s: Rates,
    local_input_s: Rates,
    short_s: Rates,
}

impl Balance {
    fn add(&mut self, contract: &Dispatch) {
        for (name, rate) in &contract.fresh_s {
            *self.fresh_s.entry(name.clone()).or_default() += rate;
            *self.mixed_input_s.entry(name.clone()).or_default() -= rate;
        }
        for (name, rate) in &contract.returned_s {
            *self.returned_s.entry(name.clone()).or_default() += rate;
        }
        let target = if contract.to_mixed_belt {
            &mut self.mixed_input_s
        } else {
            &mut self.local_input_s
        };
        *target.entry(contract.product.clone()).or_default() += contract.product_s;
    }

    fn finish(&mut self, surplus: &Rates) {
        // Recovered ingredients in a closed loop never enter the feed belt.
        // Fresh draws are checked before adding any manufactured products.
        for (item, q) in &self.fresh_s {
            let short = q - surplus.get(item).copied().unwrap_or_default();
            if short > crate::plan::EPS {
                self.short_s.insert(item.clone(), short);
            }
        }
        for (item, q) in surplus {
            *self.mixed_input_s.entry(item.clone()).or_default() += q;
        }
        self.mixed_input_s.retain(|_, q| *q > crate::plan::EPS);
    }
}

pub(crate) fn manifest<'a>(
    boards: impl IntoIterator<Item = &'a Board>,
    surplus: &Rates,
    located: bool,
) -> Value {
    let mut balance = Balance::default();
    let mut stages = Vec::new();
    let mut taps = Vec::new();
    let mut intakes = Vec::new();
    let mut outlets = Vec::new();
    let mut rails=Vec::new();
    let mut fixed = 0;
    let mut mixed = 0;
    let mut counts = crate::catalog::Map::<usize>::new();
    for e in boards.into_iter().flat_map(|b| &b.entities) {
        if e.name == "recycler" {
            if e.recipe.is_empty() {
                mixed += 1;
            } else {
                fixed += 1;
            }
        }
        let place = |mut row: Value, dst: &mut Vec<Value>| {
            if located {
                let (x, y) = e.center();
                row["x"] = json!(x);
                row["y"] = json!(y);
            }
            dst.push(row);
        };
        match e.recovery.as_deref() {
            Some(Role::Assembly(stage)) => {
                let mut row = json!(stage);
                row["recipe"] = json!(e.recipe);
                row["machine"] = json!(e.name);
                balance.add(stage);
                place(row, &mut stages);
            }
            Some(Role::Intake(load)) => place(json!(load), &mut intakes),
            Some(rail @ Role::Rail { .. }) => {
                *counts.entry(e.recipe.clone()).or_default() += 1;
                place(json!(rail), &mut rails);
            }
            Some(outlet @ Role::Outlet { .. }) => {
                *counts.entry(e.recipe.clone()).or_default() += 1;
                let mut row = json!(outlet);
                row["recipe"] = json!(e.recipe);
                place(row, &mut outlets);
            }
            Some(tap @ Role::Tap { .. }) => place(json!(tap), &mut taps),
            None if !e.recipe.is_empty() => *counts.entry(e.recipe.clone()).or_default() += 1,
            None => (),
        }
    }
    balance.finish(surplus);
    let machines = counts.values().sum::<usize>() + mixed + stages.len();
    let mut result = json!({
        "manufacturing":stages,"fixed_recyclers":fixed,"mixed_recyclers":mixed,
        "machine_count":machines,"process_counts":counts,"balance":balance
    });
    if !rails.is_empty(){result["rails"]=json!(rails);}
    if !outlets.is_empty() {
        result["outlets"] = json!(outlets);
    }
    if !intakes.is_empty() {
        result["intakes"] = json!(intakes);
    }
    if !taps.is_empty() {
        result["sorters"] = json!(taps);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closed_returns_are_disjoint_from_mixed_input_and_fresh_draws() {
        let mut bill = Balance::default();
        let mut stage = Dispatch {
            runs_s: 1.,
            fresh_s: Rates::from([("steel-plate".into(), 6.)]),
            returned_s: Rates::from([("steel-plate".into(), 2.)]),
            product: "steel-chest".into(),
            product_s: 1.,
            recycling: "steel-chest-recycling".into(),
            to_mixed_belt: false,
            capacity_s: 2.,
        };
        bill.add(&stage);
        stage.to_mixed_belt = true;
        stage.fresh_s.insert("steel-plate".into(), 8.);
        stage.returned_s.clear();
        bill.add(&stage);
        bill.finish(&Rates::from([("steel-plate".into(), 19.)]));
        assert_eq!(bill.fresh_s["steel-plate"], 14.);
        assert_eq!(bill.returned_s["steel-plate"], 2.);
        assert_eq!(bill.mixed_input_s["steel-plate"], 5.);
        assert_eq!(bill.mixed_input_s["steel-chest"], 1.);
        assert_eq!(bill.local_input_s["steel-chest"], 1.);
        assert!(bill.short_s.is_empty());
    }
}
