//! A saturated discharge lane can miss a slot while its last inserter is swinging.
//! Reserve both paths at the same terminal so a replay can change just one connection.

use crate::board::*;
use crate::catalog::data;
use crate::cell::Cell;
use crate::plan::{Answer, Job, Plan, EPS};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tail {
    pub drop: P,
    pub forward: u8,
    pub toward: u8,
}

impl Tail {
    fn point(self, x: i32, y: i32) -> P {
        self.drop.step(self.forward, x).step(self.toward, y)
    }

    pub fn channel(self) -> impl Iterator<Item = P> {
        (-1..=1).map(move |i| self.point(i, 1))
    }

    pub fn shift(self, by: P) -> Self {
        Self {
            drop: self.drop + by,
            ..self
        }
    }

    // When a pipe or a second pickup occupies the machine face, take the
    // through lane under the last drop. The spur approaches the same lane
    // from its outside edge and can wait for a gap independently of the hand.
    fn outside(b: &Board, pin: Pin) -> Option<(Self, i32)> {
        let forward = pin.d;
        let toward = [(forward + 1) % 4, (forward + 3) % 4]
            .into_iter()
            .find(|&d| {
                b.get(pin.p.step(d, 1))
                    .is_some_and(|e| e.name.ends_with("inserter") && e.d == d)
            })?;
        let t = Self {
            drop: pin.p,
            forward,
            toward,
        };
        let tier = BeltTier::by_layer(1)?;
        let end = b.get(t.drop)?;
        let entrance = if end.name == tier.underground {
            b.tunnels
                .iter()
                .find(|u| u.b == t.drop && u.d == t.forward && u.layer == 1)?
                .a
        } else {
            if !(-1..=0).all(|x| {
                b.get(t.point(x, 0)).is_some_and(|e| {
                    e.name == TURBO && e.d == t.forward && e.attrs.get("control_behavior").is_none()
                })
            }) {
                return None;
            }
            t.point(-1, 0)
        };
        let free = |p| b.get(p).is_none() && !b.reserved.contains(&p);
        // The first open pair beyond the next fluid socket can carry the
        // underground exit and the side load. Its distance consumes reach.
        for span in 1..=tier.routing_reach() - entrance.distance(t.drop) {
            if !(0..=span + 1).all(|x| free(t.point(x, -1))) {
                break;
            }
            if !(span..=span + 2).all(|x| free(t.point(x, 0))) {
                continue;
            }
            if b.tunnels.iter().any(|u| {
                u.layer == 1
                    && u.d % 2 == forward % 2
                    && (0..=span).any(|x| {
                        let p = t.point(x, 0);
                        p != t.drop && (p == u.a || p == u.b) || u.inside().any(|v| v == p)
                    })
            }) {
                continue;
            }
            return Some((t, span));
        }
        None
    }

    fn spill(self, b: &mut Board, k: &str, span: i32) -> Answer<Pin> {
        let exit = self.point(span, 0);
        if let Some(u) = b
            .tunnels
            .iter_mut()
            .find(|u| u.b == self.drop && u.layer == 1 && u.d == self.forward)
        {
            u.b = exit;
            let idx = b.occ.remove(&self.drop).unwrap();
            b.entities[idx].pos = exit;
            b.occ.insert(exit, idx);
            b.belt(self.drop, self.toward ^ 2)?;
            b.tag(self.drop, k);
        } else {
            let inlet = self.point(-1, 0);
            b.remove_unwired(&[inlet].into_iter().collect());
            b.underground(inlet, exit, self.forward, 1)?;
            b.tag(inlet, k);
            b.tag(exit, k);
            let j = b.occ[&self.drop];
            b.entities[j].d = self.toward ^ 2;
        }
        let end = self.point(span + 1, 0);
        b.belt(end, self.forward)?;
        b.tag(end, k);
        for x in 0..=span + 1 {
            let p = self.point(x, -1);
            b.belt(
                p,
                if x == span + 1 {
                    self.toward
                } else {
                    self.forward
                },
            )?;
            b.tag(p, k);
        }
        Ok(Pin::new(end, self.forward))
    }

    pub(crate) fn inside(self, b: &mut Board, item: &str) -> Answer<Pin> {
        let t = self;
        let target = Pin::new(t.point(2, 1), t.forward);
        let old = [-2, -1, 0].map(|x| t.point(x, 0));
        b.remove_unwired(&old.into_iter().collect());
        b.belt(old[0], t.toward)?;
        b.belt(t.point(-2, 1), t.forward)?;
        b.underground(t.point(-1, 1), t.point(1, 1), t.forward, 1)?;
        b.reserved.insert(t.point(-1, 0));
        b.belt(target.p, t.forward)?;
        for x in 0..=2 {
            b.belt(t.point(x, 0), if x == 2 { t.toward } else { t.forward })?;
        }
        for (x, y) in [
            (-2, 0),
            (-2, 1),
            (-1, 1),
            (1, 1),
            (2, 1),
            (0, 0),
            (1, 0),
            (2, 0),
        ] {
            b.tag(t.point(x, y), item);
        }

        Ok(target)
    }

    pub(crate) fn find(b: &Board, pin: Pin) -> Option<Self> {
        let forward = pin.d;
        for toward in [(forward + 1) % 4, (forward + 3) % 4] {
            let t = Self {
                drop: pin.p,
                forward,
                toward,
            };
            if !b
                .get(t.point(0, 1))
                .is_some_and(|e| e.name.ends_with("inserter") && e.d == toward)
            {
                continue;
            }
            if !(-2..=0).all(|x| {
                b.get(t.point(x, 0)).is_some_and(|e| {
                    e.name == TURBO && e.d == forward && e.attrs.get("control_behavior").is_none()
                })
            }) {
                continue;
            }
            if [-2, -1, 1, 2]
                .into_iter()
                .any(|x| b.get(t.point(x, 1)).is_some())
                || [1, 2].into_iter().any(|x| b.get(t.point(x, 0)).is_some())
            {
                continue;
            }
            if b.tunnels.iter().any(|u| {
                u.layer == 1
                    && u.d % 2 == forward % 2
                    && u.inside().any(|p| t.channel().any(|q| q == p))
            }) {
                continue;
            }
            return Some(t);
        }
        None
    }
}

/// Reserve the final merge in the row footprint before the neighboring
/// blocks are packed. A straight belt can reuse this footprint at delivery.
pub(crate) fn stage(g: &mut crate::synthesis::Graph, job: &Job, plan: &Plan) -> Answer<()> {
    if job.discharge == "straight" || data().heating.contains(&plan.surface) {
        return Ok(());
    }
    for block in &mut g.blocks {
        if block.kind != "row"
            || !block.details["bridge"].is_null()
            || block.details["count"].as_u64().unwrap_or(0) < 2
            || !block.cell.board.wires.is_empty()
        {
            continue;
        }
        let Some(flow) = block
            .cell
            .outputs
            .iter_mut()
            .find(|v| plan.outputs_s.contains_key(&v.name))
        else {
            continue;
        };
        if flow.rate + EPS < data().belt_rate(&flow.name) * 0.5 {
            continue;
        }
        let b = &mut block.cell.board;
        let t = if let Some(t) = Tail::find(b, flow.pin).filter(|t| b.get(t.point(3, 1)).is_none())
        {
            flow.pin = t.inside(b, &flow.name)?;
            t
        } else if let Some((t, span)) = Tail::outside(b, flow.pin) {
            flow.pin = t.spill(b, &flow.name, span)?;
            t
        } else {
            continue;
        };
        let q = t.point(0, 1);
        block.details["buffer"] = serde_json::json!([q.0, q.1]);
        let (lo, hi) = b.bounds();
        block.cell.origin = lo;
        block.cell.size = hi - lo;
    }
    Ok(())
}

pub fn prepare(cells: &mut [Cell], plan: &Plan, job: &Job) -> Answer<()> {
    if job.discharge == "straight" || data().heating.contains(&plan.surface) {
        return Ok(());
    }
    for cell in cells {
        for flow in &mut cell.outputs {
            if !plan.outputs_s.contains_key(&flow.name)
                || flow.rate + EPS < data().belt_rate(&flow.name) * 0.5
            {
                continue;
            }
            let b = &mut cell.board;
            let Some(t) = Tail::find(b, flow.pin) else {
                continue;
            };
            let end = Pin::new(t.point(2, 1), t.forward);
            if b.get(end.next()).is_some() || b.reserved.contains(&end.next()) {
                continue;
            }
            b.reserved.remove(&flow.pin.next());
            b.reserved.insert(end.next());
            b.reserved.extend([-2, -1, 1].map(|x| t.point(x, 1)));
            for (p, d) in [
                (t.point(1, 0), t.forward),
                (t.point(2, 0), t.toward),
                (end.p, end.d),
            ] {
                b.belt(p, d)?;
                b.tag(p, &flow.name);
            }
            b.tails.push(t);
            flow.pin = end;
            let (lo, hi) = b.bounds();
            cell.origin = lo;
            cell.size = hi - lo;
        }
    }
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
mod priority;
#[cfg(not(target_arch = "wasm32"))]
mod replay;
#[cfg(not(target_arch = "wasm32"))]
mod stall;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use replay::repair;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
