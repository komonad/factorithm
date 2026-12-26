//! A disposal stage is attached to the assembler that owns its feed.
//! Positions are read after the final orientation and production trim.
use crate::{board::Board, catalog::Rates};
use serde_json::{json, Value};

#[derive(Clone, Debug, serde::Serialize)]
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

pub(crate) fn operations(b: &Board) -> Vec<Value> {
    b.entities
        .iter()
        .filter_map(|e| {
            let op = e.disposal.as_ref()?;
            let (x, y) = e.center();
            let mut detail = json!(op.as_ref());
            detail["recipe"] = json!(e.recipe);
            detail["machine"] = json!(e.name);
            detail["x"] = json!(x);
            detail["y"] = json!(y);
            Some(detail)
        })
        .collect()
}
