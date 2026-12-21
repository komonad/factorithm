//! A straight row accepts the same pickups from either end. Changing
//! direction moves the interface and exchanges tunnel mouths in place.
use super::{estimate, Block, Graph, Origin, Pin, P};
use crate::board::{E, W};
use crate::placement::topology::Path;
use serde_json::json;

#[derive(Clone)]
struct Change {
    ports: Vec<usize>,
    input: bool,
    from: P,
    to: P,
    d: u8,
    extend: bool,
}
impl Change {
    fn find(b: &Block, input: bool, port: usize) -> Option<Self> {
        let c = &b.cell;
        let board = &c.board;
        let flows = if input { &c.inputs } else { &c.outputs };
        let opposite = if input { &c.outputs } else { &c.inputs };
        let from = flows[port].pin.p;
        if b.quarter_turns != 0
            || !matches!(b.kind, "row" | "transfer")
            || b.details["switch"] == true
            || opposite.iter().any(|f| f.pin.p.1 == from.1)
            || board.tails.iter().any(|t| t.drop.1 == from.1)
        {
            return None;
        }
        let ports = flows
            .iter()
            .enumerate()
            .filter_map(|(i, f)| (f.pin.p.1 == from.1).then_some(i))
            .collect::<Vec<_>>();
        if ports
            .iter()
            .any(|&i| flows[i].pin.p != from || flows[i].pin.arrivals != 0)
        {
            return None;
        }
        let e = board.get(from)?;
        let d = e.d;
        if !matches!(d, E | W) || !e.name.ends_with("transport-belt") {
            return None;
        }
        let mixed = ports.len() == 2 && input;
        if mixed {
            let (a, z) = (flows[ports[0]].pin.d, flows[ports[1]].pin.d);
            if a % 2 != 0 || a ^ 2 != z {
                return None;
            }
        } else if ports.len() != 1 || flows[port].pin.d != d {
            return None;
        }
        let along = if input { d } else { d ^ 2 };
        let mut last = from;
        let mut seen = 0;
        loop {
            let tile = board.get(last)?;
            if !tile.name.ends_with("belt")
                || tile.d != d
                || tile.attrs.get("control_behavior").is_some()
            {
                return None;
            }
            seen += 1;
            if tile.name.ends_with("underground-belt") {
                let tunnel = board.tunnels.iter().find(|t| {
                    t.layer != 3 && t.d == d && if input { t.a == last } else { t.b == last }
                })?;
                last = if input { tunnel.b } else { tunnel.a };
                seen += 1;
            }
            let next = last.step(along, 1);
            if !board.get(next).is_some_and(|e| e.name.ends_with("belt")) {
                break;
            }
            last = next;
        }
        if from.distance(last) < 3
            || board
                .entities
                .iter()
                .filter(|e| e.pos.1 == from.1 && e.name.ends_with("belt"))
                .count()
                != seen
            || !board.get(last)?.name.ends_with("transport-belt")
        {
            return None;
        }
        let clear = |p: P| !board.occ.contains_key(&p) && !board.reserved.contains(&p);
        let both = |p: P| [P(p.0, p.1 - 1), P(p.0, p.1 + 1)].into_iter().all(clear);
        let extend = mixed && !both(last);
        let to = if extend { last.step(along, 1) } else { last };
        if (extend && (board.occ.contains_key(&to) || !both(to)))
            || (!mixed && !clear(to.step(along, 1)) && !board.reserved.contains(&to.step(along, 1)))
        {
            return None;
        }
        if !input && board.reserved.contains(&to.step(along, 1)) {
            return None;
        }
        Some(Self {
            ports,
            input,
            from,
            to,
            d,
            extend,
        })
    }
    fn new_pin(&self, pin: Pin) -> Pin {
        Pin::new(self.to, if pin.d % 2 == 1 { pin.d ^ 2 } else { pin.d })
    }
    fn apply(&self, b: &mut Block) -> Option<()> {
        let c = &mut b.cell;
        let board = &mut c.board;
        let flows = if self.input {
            &mut c.inputs
        } else {
            &mut c.outputs
        };
        if self.input {
            board.reserved.remove(&self.to);
            board.reserved.remove(&self.to.step(self.d, 1));
            board.reserved.insert(self.from.step(self.d, -1));
        }
        for tile in board
            .entities
            .iter_mut()
            .filter(|e| e.pos.1 == self.from.1 && e.name.ends_with("belt"))
        {
            tile.d ^= 2;
            if tile.name.ends_with("underground-belt") {
                tile.attrs["type"] = if tile.attrs["type"] == "input" {
                    json!("output")
                } else {
                    json!("input")
                };
            }
        }
        for t in board
            .tunnels
            .iter_mut()
            .filter(|t| t.layer != 3 && t.a.1 == self.from.1 && t.d == self.d)
        {
            std::mem::swap(&mut t.a, &mut t.b);
            t.d ^= 2;
        }
        if self.extend {
            let tier = board.get(self.from)?.name.clone();
            board.add(&tier, self.to, self.d ^ 2, json!({})).ok()?;
            for &j in &self.ports {
                board.tag(self.to, &flows[j].name);
            }
        }
        for &j in &self.ports {
            flows[j].pin = self.new_pin(flows[j].pin);
        }
        let (lo, hi) = board.bounds();
        c.origin = lo;
        c.size = hi - lo;
        Some(())
    }
}

pub(crate) fn available(b: &Block, input: bool, port: usize) -> Option<Pin> {
    let p = if input {
        b.cell.inputs[port].pin
    } else {
        b.cell.outputs[port].pin
    };
    Change::find(b, input, port).map(|m| m.new_pin(p))
}

pub(super) fn choose(g: &mut Graph, paths: &[Path], order: &[usize], offsets: &[P], width: i32) {
    let mut choices = Vec::new();
    for &i in order {
        let c = &g.blocks[i].cell;
        for (input, len) in [(true, c.inputs.len()), (false, c.outputs.len())] {
            for j in 0..len {
                if let Some(m) = Change::find(&g.blocks[i], input, j).filter(|m| m.ports[0] == j) {
                    choices.push((i, m));
                }
            }
        }
    }
    let mut chosen = vec![false; choices.len()];
    for turn in 0..4 {
        let mut updates = 0;
        for t in 0..choices.len() {
            let index = if turn % 2 == 0 {
                t
            } else {
                choices.len() - 1 - t
            };
            if chosen[index] {
                continue;
            }
            let (i, m) = &choices[index];
            let i = *i;
            let cost = |flip: bool| {
                let mut sum = if flip && m.extend { 1. } else { 0. };
                for p in paths {
                    let z = p.end;
                    let local = match p.start {
                        Origin::Local(a) => Some(a),
                        _ => None,
                    };
                    let sink = m.input && z.owner == i && m.ports.contains(&z.port);
                    let src = !m.input
                        && local.is_some_and(|a| a.owner == i && m.ports.contains(&a.port));
                    if !sink && !src {
                        continue;
                    }
                    let update =
                        |pin, target: bool| if flip && target { m.new_pin(pin) } else { pin };
                    let end = update(g.sink(z).pin, sink).shift(offsets[z.owner]);
                    let dist = if let Some(a) = local {
                        let start = update(g.source(a).pin, src).shift(offsets[a.owner]);
                        let to = if g.blocks[z.owner].kind == "goal" {
                            Pin::new(P(width - 3, start.p.1), E)
                        } else {
                            end
                        };
                        estimate(start, to)
                    } else {
                        end.p.0 + if end.d == W { 7 } else { 0 }
                    };
                    sum += p.direction_weight * f64::from(dist);
                }
                sum
            };
            if cost(true) + 1. >= cost(false) {
                continue;
            }
            let mut block = g.blocks[i].clone();
            if m.apply(&mut block).is_some()
                && !block
                    .cell
                    .board
                    .reserved
                    .iter()
                    .any(|p| block.cell.board.occ.contains_key(p))
            {
                g.blocks[i] = block;
                chosen[index] = true;
                updates += 1;
            }
        }
        if updates == 0 {
            break;
        }
    }
}
