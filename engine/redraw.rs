//! Reconnect unbranched runs while preserving both end contacts and all non-route entities.
use crate::{board::*, exchange, plan::Answer};
use serde_json::json;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, BinaryHeap};

fn direction(p: P, q: P) -> u8 {
    (0..4).find(|&d| p.step(d, 1) == q).unwrap()
}
fn bends(path: &[P]) -> usize {
    path.windows(3)
        .filter(|a| direction(a[0], a[1]) != direction(a[1], a[2]))
        .count()
}

struct Grid {
    lo: P,
    hi: P,
    at: BTreeMap<P, usize>,
    fixed: BTreeSet<P>,
}

impl Grid {
    fn inside(&self, p: P) -> bool {
        (p - self.lo).inside(self.hi - self.lo)
    }
    fn path(&self, old: &[P], pipe: bool) -> Option<Vec<P>> {
        let start = old[1];
        let goal = old[old.len() - 2];
        let vacant: BTreeSet<_> = old[1..old.len() - 1].iter().copied().collect();
        let enter = direction(old[0], start);
        let leave = direction(goal, *old.last()?);
        let mut heap = BinaryHeap::from([Reverse((0usize, 0usize, start, enter))]);
        let mut dist = BTreeMap::from([((start, enter), (0, 0))]);
        let mut via = BTreeMap::new();
        let mut best = None;
        while let Some(Reverse((steps, turns, p, d))) = heap.pop() {
            if dist[&(p, d)] != (steps, turns) {
                continue;
            }
            if steps + 3 > old.len() || best.is_some_and(|(n, _, _)| steps > n) {
                break;
            }
            if p == goal {
                if d != leave ^ 2 {
                    let key = (steps, turns + usize::from(d != leave), d);
                    if best.is_none_or(|s| key < s) {
                        best = Some(key);
                    }
                }
                continue;
            }
            for nd in 0..4 {
                if nd == d ^ 2 {
                    continue;
                }
                let q = p.step(nd, 1);
                if !self.inside(q)
                    || self.fixed.contains(&q)
                    || self.at.contains_key(&q) && !vacant.contains(&q)
                {
                    continue;
                }
                if pipe
                    && !vacant.contains(&q)
                    && q.neighbors()
                        .iter()
                        .any(|p| self.at.contains_key(p) && !vacant.contains(p))
                {
                    continue;
                }
                let cost = (steps + 1, turns + usize::from(d != nd));
                if dist.get(&(q, nd)).is_some_and(|v| *v <= cost) {
                    continue;
                }
                dist.insert((q, nd), cost);
                via.insert((q, nd), (p, d));
                heap.push(Reverse((cost.0, cost.1, q, nd)));
            }
        }
        let (n, t, d) = best?;
        if (n + 3, t) >= (old.len(), bends(old)) {
            return None;
        }
        let mut k = (goal, d);
        let mut out = vec![*old.last()?, goal];
        while k != (start, enter) {
            k = via[&k];
            out.push(k.0);
        }
        out.push(old[0]);
        out.reverse();
        let unique = out.iter().copied().collect::<BTreeSet<_>>();
        if unique.len() != out.len() {
            return None;
        }
        if pipe
            && out[1..out.len() - 1]
                .iter()
                .any(|p| p.neighbors().iter().filter(|q| unique.contains(q)).count() != 2)
        {
            return None;
        }
        Some(out)
    }
}

pub(crate) fn redraw(text: &str, rect: [i32; 4]) -> Answer<String> {
    let mut doc = exchange::decode(text)?;
    let bp = &mut doc["blueprint"];
    let b = crate::import::preview_board(bp)?;
    let (origin, limit) = b.bounds();
    let [x, y, u, v] = rect;
    if x < 0
        || y < 0
        || x >= u
        || y >= v
        || u > (limit - origin).0
        || v > (limit - origin).1
        || i64::from(u - x) * i64::from(v - y) > 16384
    {
        return Err("请选择蓝图内不超过 16384 格的区域".into());
    }
    let mut g = Grid {
        lo: origin + P(x, y),
        hi: origin + P(u, v),
        at: b.occ.iter().map(|(p, i)| (*p, *i)).collect(),
        fixed: BTreeSet::new(),
    };
    let ents = bp["entities"].as_array_mut().ok_or("没有实体")?;
    let wired = b
        .wires
        .iter()
        .flat_map(|w| [w[0] - 1, w[2] - 1])
        .collect::<BTreeSet<_>>();
    let mut candidates = BTreeSet::new();
    let mut pipe_contacts = BTreeSet::new();
    let mut incoming = BTreeMap::<P, Vec<P>>::new();
    let surface = |e: &Entity| BeltTier::by_name(&e.name).is_some_and(|t| t.ground == e.name);
    for (i, e) in b.entities.iter().enumerate() {
        let p = e.pos;
        if surface(e) {
            let end = p.step(e.d, 1);
            incoming.entry(end).or_default().push(p);
            if b.get(end).is_none_or(|dest| dest.name == "pipe") {
                g.fixed.insert(end);
            }
        } else if e.name.ends_with("inserter") {
            let n = if e.name == "long-handed-inserter" {
                2
            } else {
                1
            };
            g.fixed.extend([p.step(e.d, n), p.step(e.d, -n)]);
        } else if e.name != "pipe" {
            for q in e.tiles() {
                if e.name.ends_with("splitter")
                    || e.name.ends_with("underground-belt")
                    || e.name.contains("loader")
                    || e.name == "recycler"
                {
                    g.fixed.extend(q.neighbors());
                } else {
                    pipe_contacts.extend(q.neighbors());
                }
            }
        }
        if !g.inside(p) || (!surface(e) && e.name != "pipe") {
            continue;
        }
        if wired.contains(&i)
            || ents[i].as_object().unwrap().keys().any(|k| {
                !matches!(
                    k.as_str(),
                    "entity_number" | "name" | "direction" | "position" | "quality"
                )
            })
        {
            continue;
        }
        candidates.insert(p);
    }
    let mut links = BTreeMap::new();
    for p in candidates {
        if g.fixed.contains(&p)
            || (pipe_contacts.contains(&p) && b.entities[g.at[&p]].name == "pipe")
        {
            continue;
        }
        let i = g.at[&p];
        let e = &b.entities[i];
        let pair = if e.name == "pipe" {
            let neighbors = p
                .neighbors()
                .into_iter()
                .filter(|&q| b.get(q).is_some_and(|z| z.name == "pipe"))
                .collect::<Vec<_>>();
            let [a, z] = neighbors[..] else { continue };
            [a, z]
        } else {
            let Some([a]) = incoming.get(&p).map(Vec::as_slice) else {
                continue;
            };
            let z = p.step(e.d, 1);
            if !b.get(z).is_some_and(surface)
                || incoming[&z].len() != 1
                || z == *a
                || b.get(z).unwrap().d == e.d ^ 2
            {
                continue;
            }
            [*a, z]
        };
        if pair.iter().all(|q| {
            b.entities[g.at[q]].name == e.name && ents[g.at[q]]["quality"] == ents[i]["quality"]
        }) {
            links.insert(p, pair);
        }
    }
    let mut runs = vec![];
    for (&p, pair) in &links {
        let pipe = b.entities[g.at[&p]].name == "pipe";
        let Some(&a) = pair
            .iter()
            .take(if pipe { 2 } else { 1 })
            .find(|q| !links.contains_key(q))
        else {
            continue;
        };
        let mut path = vec![a];
        let mut here = p;
        while let Some(&[left, right]) = links.get(&here) {
            let next = if left == *path.last().unwrap() {
                right
            } else {
                left
            };
            path.push(here);
            here = next;
            if path.len() > links.len() + 1 {
                return Err("检测到未闭合路径".into());
            }
        }
        path.push(here);
        if path.len() >= 5 && a != here && (!pipe || a < here) && bends(&path) > 1 {
            runs.push((path, pipe));
        }
    }
    runs.sort_by_key(|(r, _)| Reverse(r.len() as i32 - 1 - r[0].distance(*r.last().unwrap())));
    let mut deleted = BTreeSet::<usize>::new();
    let mut saved = [0; 3];
    let mut edits = 0;
    for (old, pipe) in runs.into_iter().take(128) {
        let Some(new) = g.path(&old, pipe) else {
            continue;
        };
        let ids = old[1..old.len() - 1]
            .iter()
            .map(|q| g.at.remove(q).unwrap())
            .collect::<Vec<_>>();
        for (j, &p) in new[1..new.len() - 1].iter().enumerate() {
            let id = ids[j];
            g.at.insert(p, id);
            ents[id]["position"] = json!({"x":p.0 as f64+0.5,"y":p.1 as f64+0.5});
            if !pipe {
                ents[id]["direction"] = json!(direction(p, new[j + 2]) * 4);
            }
        }
        deleted.extend(&ids[new.len() - 2..]);
        saved[usize::from(pipe)] += (old.len() - new.len()) as i32;
        saved[2] += bends(&old) as i32 - bends(&new) as i32;
        edits += 1;
    }
    if edits == 0 {
        return Err("框内没有可缩短或减少转弯的独立地面带、管段。试着把绕路两端一起框入。".into());
    }
    let mut i = 0;
    ents.retain(|_| {
        i += 1;
        !deleted.contains(&(i - 1))
    });
    let mut value = crate::import::inspect(&exchange::encode(&doc))?;
    value["redraw"] = json!({"runs":edits,"belts":saved[0],"pipes":saved[1],"turns":saved[2]});
    Ok(value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    fn detour(name: &str) -> serde_json::Value {
        let pts = [
            (0, 0, E),
            (1, 0, S),
            (1, 1, S),
            (1, 2, E),
            (2, 2, E),
            (3, 2, E),
            (4, 2, E),
            (5, 2, N),
            (5, 1, N),
            (5, 0, E),
            (6, 0, E),
        ];
        let entries=pts.iter().enumerate().map(|(i,&(x,y,d))|json!({"entity_number":10+i,"name":name,"position":{"x":x as f64-9.5,"y":y as f64+4.5},"direction":4*d})).collect::<Vec<_>>();
        json!({"blueprint":{"item":"blueprint","label":"A","entities":entries}})
    }
    #[test]
    fn both_kinds_shorten_without_touching_exterior() {
        for name in ["fast-transport-belt", "pipe"] {
            let old = detour(name);
            let edited: serde_json::Value =
                serde_json::from_str(&redraw(&exchange::encode(&old), [1, 0, 6, 3]).unwrap())
                    .unwrap();
            let doc = exchange::decode(edited["blueprint"].as_str().unwrap()).unwrap();
            let e = &doc["blueprint"]["entities"];
            assert_eq!(e.as_array().unwrap().len(), 7);
            assert_eq!(e[0], old["blueprint"]["entities"][0]);
            assert_eq!(e[6], old["blueprint"]["entities"][10]);
            assert!(e
                .as_array()
                .unwrap()
                .iter()
                .all(|a| a["position"]["y"] == 4.5));
            assert_eq!(doc["blueprint"]["label"], "A");
            assert_eq!(edited["verified"], false);
        }
    }
    #[test]
    fn lock_controls_and_reject_empty_changes() {
        let mut old = detour("transport-belt");
        old["blueprint"]["entities"][5]["control_behavior"] =
            json!({"circuit_read_hand_contents":true});
        assert!(redraw(&exchange::encode(&old), [1, 0, 6, 3]).is_err());
        assert!(redraw(&exchange::encode(&old), [-1, 0, 6, 3]).is_err());
    }
}
