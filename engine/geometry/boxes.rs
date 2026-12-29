//! Connected fluid boxes in a set of placed machines.
use super::*;
use crate::plan::Answer;
use std::collections::BTreeMap;

#[derive(Debug, Clone, Copy)]
pub(crate) struct Mouth {
    pub tile: P,
    pub direction: u8,
    pub primary: bool,
    pub bidirectional: bool,
}

impl Mouth {
    pub fn inside(self) -> P {
        self.tile.step(self.direction, -1)
    }
}

#[derive(Debug)]
pub(crate) struct Circuit {
    pub fluid: String,
    pub inlet: bool,
    pub machines: Vec<P>,
    pub mouths: Vec<Mouth>,
    pub shared: bool,
}

impl Circuit {
    /// Several one-way intakes can feed the same process while their
    /// external pipe networks remain independent.
    pub fn relays(&self) -> bool {
        self.shared
            && self
                .mouths
                .iter()
                .filter(|m| m.bidirectional)
                .nth(1)
                .is_some()
    }
}

/// Only reciprocal bidirectional mouths can extend a supply through
/// adjacent machines. Other openings remain available as individual taps.
pub(crate) fn circuits<'a>(machines: impl IntoIterator<Item = &'a Entity>) -> Answer<Vec<Circuit>> {
    let mut boxes = Vec::<Circuit>::new();
    let mut sites = BTreeMap::new();
    for e in machines {
        if e.recipe.is_empty() {
            continue;
        }
        for s in e.sockets()? {
            if s.primary {
                boxes.push(Circuit {
                    fluid: s.fluid,
                    inlet: s.inlet,
                    machines: vec![e.pos],
                    mouths: Vec::new(),
                    shared: false,
                });
            }
            let i = boxes.len() - 1;
            let mouth = Mouth {
                tile: e.pos + P(s.dx, s.dy),
                direction: s.direction,
                primary: s.primary,
                bidirectional: s.bidirectional,
            };
            boxes[i].shared |= !s.primary;
            boxes[i].mouths.push(mouth);
            if mouth.bidirectional {
                sites.insert((mouth.inside(), mouth.direction), i);
            }
        }
    }

    let mut visited = vec![false; boxes.len()];
    let mut result = Vec::new();
    for (i, initial) in boxes.iter().enumerate() {
        if !initial.shared {
            continue;
        }
        if visited[i] {
            continue;
        }
        let mut group = Circuit {
            fluid: initial.fluid.clone(),
            inlet: initial.inlet,
            machines: Vec::new(),
            mouths: Vec::new(),
            shared: true,
        };
        let mut pending = vec![i];
        while let Some(id) = pending.pop() {
            if std::mem::replace(&mut visited[id], true) {
                continue;
            }
            let current = &boxes[id];
            group.machines.push(current.machines[0]);
            for &m in &current.mouths {
                if let Some(&j) = sites
                    .get(&(m.tile, m.direction ^ 2))
                    .filter(|_| m.bidirectional)
                {
                    let other = &boxes[j];
                    if other.shared && other.fluid == current.fluid && other.inlet == current.inlet
                    {
                        pending.push(j);
                        continue;
                    }
                }
                group.mouths.push(m);
            }
        }
        result.push(group);
    }
    result.extend(boxes.into_iter().filter(|g| !g.shared));
    Ok(result)
}
