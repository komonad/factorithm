//! Stock-dependent recipe selection. Red carries inventory and green feeds the
//! previous requests back to both deciders. Recipe output takes one game tick.

use super::Part;
use crate::board::{Board, E, P};
use crate::plan::Answer;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Copy)]
pub(super) struct Stock {
    pub low: u32,
    pub high: u32,
    pub critical: u32,
}

impl Stock {
    pub fn new(rate: f64, seconds: f64, floor: u32) -> Self {
        let low = floor.max((rate * seconds).ceil() as u32);
        Self {
            low,
            high: 2 * low,
            critical: low / 2,
        }
    }
}

fn condition(signal: &Value, op: &str, value: u32) -> Value {
    json!({"first_signal":signal,"comparator":op,"constant":value,"compare_type":"and"})
}

// A conjunction describes a single request. The first condition in the next
// conjunction starts a new alternative in Factorio's decider expression.
fn either(groups: Vec<Vec<Value>>) -> Vec<Value> {
    let mut result = Vec::new();
    for mut group in groups {
        if !result.is_empty() {
            group[0]["compare_type"] = json!("or");
        }
        result.extend(group);
    }
    result
}

fn requests(items: &[Value; 2], recipes: &[Value; 2], stock: [Stock; 2]) -> [Vec<Value>; 2] {
    let [a, b] = items;
    let [ra, rb] = recipes;
    let [x, y] = stock;
    // An urgent second buffer can preempt a long refill. The two grants
    // remain disjoint even when both buffers are empty at startup.
    let first = either(vec![
        vec![condition(a, "<", x.critical)],
        vec![condition(a, "<", x.low), condition(b, "≥", y.critical)],
        vec![
            condition(ra, ">", 0),
            condition(a, "<", x.high),
            condition(b, "≥", y.critical),
        ],
    ]);
    let second = either(vec![
        vec![condition(b, "<", y.critical), condition(a, "≥", x.critical)],
        vec![
            condition(b, "<", y.low),
            condition(a, "≥", x.low),
            condition(ra, "=", 0),
        ],
        vec![
            condition(rb, ">", 0),
            condition(b, "<", y.high),
            condition(a, "≥", x.low),
            condition(ra, "=", 0),
        ],
    ]);
    [first, second]
}

pub(super) fn install(
    board: &mut Board,
    machine: usize,
    parts: &[Part<'_>; 2],
    bins: &[usize],
    positions: [P; 2],
    stock: [Stock; 2],
) -> Answer<()> {
    let items = parts
        .each_ref()
        .map(|p| json!({"type":"item","name":p.item}));
    let recipes = parts
        .each_ref()
        .map(|p| json!({"type":"recipe","name":p.process.recipe}));
    for &id in bins {
        let chest=&mut board.entities[id];
        let limits=parts.iter().zip(stock).filter(|(part,_)|chest.cargo.iter().any(|k|k==part.item))
            .map(|(part,level)|(part.item,level.high as usize + crate::inserters::hand_capacity(crate::board::STACK)));
        if let Some(bar)=crate::contacts::storage::working_stock(limits).get("bar"){
            chest.attrs["bar"]=bar.clone();
        }
    }
    let mut gates = [0; 2];
    for (i, conditions) in requests(&items, &recipes, stock).into_iter().enumerate() {
        let behavior = json!({"decider_conditions":{
            "conditions":conditions,
            "outputs":[{"signal":recipes[i],"copy_count_from_input":false,"constant":1}]
        }});
        let id = board.add(
            "decider-combinator",
            positions[i],
            E,
            json!({"control_behavior":behavior}),
        )?;
        gates[i] = id;
        board.wire(bins[i], id, 1);
        board.wires.push([id + 1, 4, id + 1, 2]);
        board.wires.push([id + 1, 3, machine + 1, 1]);
    }
    for pair in bins.windows(2) {
        board.wire(pair[0], pair[1], 1);
    }
    board.wires.push([gates[0] + 1, 4, gates[1] + 1, 2]);
    Ok(())
}

fn supplied_by_switch(board: &Board, chest: P) -> bool {
    (0..4).any(|d| {
        board
            .get(chest.step(d, 1))
            .is_some_and(|arm| arm.name.ends_with("inserter") && arm.d == d)
            && board
                .get(chest.step(d, 2))
                .is_some_and(|source| source.attrs["control_behavior"]["set_recipe"] == true)
    })
}

/// Probe the actual downstream ingredient slots after placement. Only
/// chest-to-machine transfers are paired with consumers in the game.
pub(crate) fn guards(board: &Board) -> Vec<Value> {
    let mut buffers: BTreeMap<P, (BTreeSet<P>, BTreeSet<&str>)> = BTreeMap::new();
    for e in board
        .entities
        .iter()
        .filter(|e| e.name.ends_with("inserter"))
    {
        let Some(chest) = board.get(e.pos.step(e.d, 1)) else {
            continue;
        };
        if chest.name != "steel-chest"
            || chest.cargo.is_empty()
            || !supplied_by_switch(board, chest.pos)
        {
            continue;
        }
        let Some(next) = board.get(e.pos.step(e.d, -1)) else {
            continue;
        };
        if next.recipe.is_empty() {
            continue;
        }
        let group = buffers.entry(next.pos).or_default();
        group.0.insert(chest.pos);
        group.1.extend(chest.cargo.iter().map(String::as_str));
    }
    buffers
        .into_iter()
        .map(|(p, (bins, items))| {
            let consumer = board.get(p).unwrap().center();
            let bins = bins
                .into_iter()
                .map(|q| board.get(q).unwrap().center())
                .collect::<Vec<_>>();
            json!({"consumer":consumer,"bins":bins,"items":items})
        })
        .collect()
}
