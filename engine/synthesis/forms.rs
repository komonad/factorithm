//! Interchangeable implementations of a production unit. Edges refer to
//! logical port numbers. A substitution may move ports and change internal
//! transport, but the incident flow and required work must remain valid.
use super::{Block, Cell, Flow, Graph, Plan, EPS};
use crate::plan::Job;
use std::collections::BTreeMap;

pub(crate) const STRIDE: u8 = 8;
pub(crate) const RECOVERY: u8 = 3;
pub(crate) const SORTER_FACES: u8 = RECOVERY + 3;

fn same_flows(a: &[Flow], b: &[Flow]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(s, t)| s.name == t.name && (s.rate - t.rate).abs() <= EPS)
}

fn equivalent(a: &Cell, b: &Cell) -> bool {
    let work = |c: &Cell| {
        let mut by_step = BTreeMap::<usize, f64>::new();
        for s in &c.services {
            *by_step.entry(s.step).or_default() += s.required;
        }
        by_step
    };
    if a.step != b.step
        || !same_flows(&a.inputs, &b.inputs)
        || !same_flows(&a.outputs, &b.outputs)
        || !a.board.terminals.iter().map(|(k, v)| (k, v.len())).eq(b
            .board
            .terminals
            .iter()
            .map(|(k, v)| (k, v.len())))
        || !a.board.pipes.keys().eq(b.board.pipes.keys())
        || !a.board.ports.is_empty()
        || !b.board.ports.is_empty()
    {
        return false;
    }
    let (x, y) = (work(a), work(b));
    x.len() == y.len()
        && x.iter()
            .all(|(i, q)| y.get(i).is_some_and(|v| (q - v).abs() <= EPS))
}

fn identical(a: &Cell, b: &Cell) -> bool {
    let (u, v) = (&a.board, &b.board);
    a.size == b.size
        && a.origin == b.origin
        && u.entities.len() == v.entities.len()
        && u.wires == v.wires
        && u.entities.iter().zip(&v.entities).all(|(e, f)| {
            e.pos == f.pos
                && e.d == f.d
                && e.name == f.name
                && e.recipe == f.recipe
                && e.attrs == f.attrs
        })
}

impl Block {
    pub(crate) fn offer(&mut self, id: u8, c: Cell) -> bool {
        if id == 0
            || id > u8::MAX / STRIDE
            || !equivalent(&self.cell, &c)
            || identical(&self.cell, &c)
            || self.forms.values().any(|f| identical(f, &c))
        {
            return false;
        }
        self.forms.insert(id, c.into());
        true
    }
}

pub(crate) fn shared(g: &mut Graph, job: &Job, plan: &Plan) {
    if job.design.contains_key("return_lanes") {
        return;
    }
    for b in &mut g.blocks {
        if b.banks.is_some() || b.cell.services.is_empty() {
            continue;
        }
        for filter in super::returns::filters(job) {
            let id = match filter {
                crate::fabric::lanes::collector::Filter::Splitter => 1,
                crate::fabric::lanes::collector::Filter::Entrance => 2,
            };
            if let Some((_, c)) = super::returns::changes(&b.cell, plan, filter) {
                b.offer(id, c);
            }
        }
    }
}

/// Replay needs only the selected forms. The codes do not depend on how
/// many other variants fit the same envelope.
pub(crate) fn selected(job: &Job) -> std::collections::BTreeSet<u8> {
    job.floor
        .get("assignment")
        .and_then(|a| a["sites"].as_array())
        .into_iter()
        .flatten()
        .filter_map(|v| u8::try_from(v[1].as_u64()?).ok())
        .map(|code| code / STRIDE)
        .filter(|&id| id != 0)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{Pin, E, P};
    #[test]
    fn substitutions_preserve_port_identity_and_demand() {
        let mut b = Block::new("row", 0);
        b.outlet("iron-plate", 20., Pin::new(P(0, 0), E));
        let mut c = b.cell.clone();
        c.board.belt(P(1, 0), E).unwrap();
        c.outputs[0].pin.p = P(1, 0);
        c.outputs[0].rate = 19.;
        assert!(!b.offer(2, c.clone()));
        c.outputs[0].rate = 20.;
        c.outputs[0].name = "copper-plate".into();
        assert!(!b.offer(2, c.clone()));
        c.outputs[0].name = "iron-plate".into();
        assert!(b.offer(2, c.clone()));
        assert!(!b.offer(3, c));
    }
}
