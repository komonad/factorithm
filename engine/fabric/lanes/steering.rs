//! A single commodity can switch lanes along a private feed if every
//! discharge into the feed can reach the requested lane without moving.
use super::*;

#[derive(Clone, Default)]
pub(super) struct Steering(pub Vec<(usize, bool)>);

impl Steering {
    pub(super) fn apply(&self, board: &mut Board) {
        for &(id, mirror) in &self.0 {
            board.entities[id].set_mirror(mirror);
        }
    }
}

impl Survey<'_> {
    pub(super) fn steer(&self, index: usize, lane: Lane) -> Option<Steering> {
        let link = &self.links[index];
        let b = self.b;
        let mut tiles = BTreeSet::new();
        let mut p = link.from.p;
        loop {
            let belt = b.get(p)?;
            if !tiles.insert(p)
                || self.protected.contains(&p)
                || self.incoming.contains_key(&p)
                || !belt.name.ends_with("belt")
                || belt.attrs.get("control_behavior").is_some()
                || belt.cargo.iter().any(|k| *k != link.item)
            {
                return None;
            }
            let mut inputs = DIRS.into_iter().filter(|&d| b.feeds_belt(p.step(d, -1), d));
            let input = inputs.next();
            if inputs.next().is_some() {
                return None;
            }
            if let Some(&entrance) = self.exits.get(&p) {
                if input.is_some() {
                    return None;
                }
                p = entrance;
            } else if let Some(d) = input {
                if d != belt.d && b.bend(belt) != Some(d) {
                    return None;
                }
                p = p.step(d, -1);
            } else {
                break;
            }
        }
        if self.links.iter().enumerate().any(|(j, l)| j != index && tiles.contains(&l.from.p)) {
            return None;
        }
        let mut changes = Steering::default();
        let mut fed = false;
        for (id, arm) in b.entities.iter().enumerate() {
            let stroke = arm.stroke();
            if stroke.is_some_and(|s| tiles.contains(&s.pickup.tile)) {
                return None;
            }
            let Some(point) = stroke.map(|s| s.drop).or_else(|| arm.ejection()) else {
                continue;
            };
            if !tiles.contains(&point.tile) {
                continue;
            }
            let belt = b.get(point.tile)?;
            fed = true;
            if point.landing(b, belt)? == lane {
                continue;
            }
            let mut other = arm.clone();
            let mirror = arm.attrs["mirror"] != true;
            other.set_mirror(mirror);
            let next = if let Some(swing) = stroke {
                let alt = other.stroke()?;
                if alt.pickup.tile != swing.pickup.tile {
                    return None;
                }
                alt.drop
            } else {
                other.ejection()?
            };
            if next.landing(b, belt)? != lane {
                return None;
            }
            changes.0.push((id, mirror));
        }
        fed.then_some(changes)
    }
}
