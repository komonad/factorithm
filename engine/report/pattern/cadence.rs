//! Detect a translation shared by multiple processes. The production sites
//! determine the pitch so a long transport trunk cannot establish it alone.
use super::{percent, Board, Entity, BEACON, P};
use serde_json::{json, Value};
use std::collections::BTreeMap;

#[derive(Default)]
struct Vote {
    edges: usize,
    roles: usize,
    last: Option<usize>,
}

#[derive(Default, Clone, Copy)]
struct Count {
    total: usize,
    aligned: usize,
}

impl Count {
    fn register(&mut self, matched: bool) {
        self.total += 1;
        self.aligned += usize::from(matched);
    }

    fn fraction(&self) -> Option<f64> {
        (self.total > 0).then(|| self.aligned as f64 / self.total as f64)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Pattern {
    Translate(P),
    // Twice the position of the axis, measured from the grid origin.
    Reflect { horizontal: bool, axis: i32 },
}

impl Pattern {
    fn matches(self, b: &Board, e: &Entity) -> bool {
        let at = |p: P, direction: u8| {
            b.get(p).is_some_and(|peer| {
                peer.pos == p
                    && peer.name == e.name
                    && peer.recipe == e.recipe
                    && peer.d == direction
                    && peer.size == e.size
                    && peer.attrs["type"] == e.attrs["type"]
            })
        };
        match self {
            Pattern::Translate(p) => at(e.pos + p, e.d) || at(e.pos - p, e.d),
            Pattern::Reflect { horizontal, axis } => {
                let p = if horizontal {
                    P(e.pos.0, axis - e.pos.1 - e.size.1 % 2)
                } else {
                    P(axis - e.pos.0 - e.size.0 % 2, e.pos.1)
                };
                at(p, reflected_direction(e, horizontal))
            }
        }
    }

    fn span(self) -> i32 {
        match self {
            Self::Translate(P(x, y)) => x + y,
            Self::Reflect { .. } => 0,
        }
    }
}

fn reflected_direction(e: &Entity, horizontal: bool) -> u8 {
    if matches!(
        e.name.as_str(),
        BEACON | "pipe" | "rocket-silo" | "solar-panel" | "accumulator" | "lab" | "biolab"
    ) {
        e.d
    } else if horizontal {
        (6 - e.d) % 4
    } else {
        (4 - e.d) % 4
    }
}

fn count(b: &Board, groups: &[Vec<&Entity>], pattern: Pattern) -> [Count; 5] {
    let mut result = [Count::default(); 5];
    for e in groups.iter().flatten() {
        result[0].register(pattern.matches(b, e));
    }
    for e in &b.entities {
        let role = match e.name.as_str() {
            name if name.ends_with("inserter") => 1,
            BEACON => 2,
            "pipe" | "pipe-to-ground" | "pump" | "overflow-valve" => 3,
            name if name.ends_with("belt") || name.ends_with("splitter") => 4,
            _ => continue,
        };
        result[role].register(pattern.matches(b, e));
    }
    result
}

fn candidates(groups: &[Vec<&Entity>]) -> BTreeMap<Pattern, Vote> {
    let mut votes = BTreeMap::<Pattern, Vote>::new();
    for (index, group) in groups.iter().enumerate() {
        let mut register = |pattern| {
            let v = votes.entry(pattern).or_default();
            v.edges += 1;
            if v.last != Some(index) {
                v.roles += 1;
                v.last = Some(index);
            }
        };
        for vertical in [false, true] {
            let mut rows = BTreeMap::<i32, Vec<(i32, u8)>>::new();
            for e in group {
                let P(x, y) = e.pos;
                let (axis, along, size) = if vertical {
                    (x, y, e.size.1)
                } else {
                    (y, x, e.size.0)
                };
                let row = rows.entry(axis).or_default();
                for &(prev, d) in row.iter() {
                    if e.d == d {
                        let delta = (along - prev).abs();
                        register(Pattern::Translate(if vertical {
                            P(0, delta)
                        } else {
                            P(delta, 0)
                        }));
                    }
                    if reflected_direction(e, vertical) == d {
                        register(Pattern::Reflect {
                            horizontal: vertical,
                            axis: along + prev + size % 2,
                        });
                    }
                }
                row.push((along, e.d));
            }
        }
    }
    votes
}

fn groups(b: &Board) -> Vec<Vec<&Entity>> {
    let mut processes = BTreeMap::new();
    for e in b
        .entities
        .iter()
        .filter(|e| !e.external() && e.name != BEACON && e.production_site())
    {
        processes
            .entry((&e.name, &e.recipe, e.size))
            .or_insert_with(Vec::new)
            .push(e);
    }
    processes.into_values().filter(|g| g.len() > 1).collect()
}

fn strongest(votes: &BTreeMap<Pattern, Vote>, reflection: bool) -> Vec<Pattern> {
    let mut best = [0; 2];
    let mut options = [Vec::new(), Vec::new()];
    for (&pattern, v) in votes {
        if v.roles < 2 {
            continue;
        }
        let index = match pattern {
            Pattern::Translate(P(x, _)) if !reflection => usize::from(x == 0),
            Pattern::Reflect { horizontal, .. } if reflection => usize::from(horizontal),
            _ => continue,
        };
        if v.edges > best[index] {
            best[index] = v.edges;
            options[index].clear();
        }
        if v.edges == best[index] {
            options[index].push(pattern);
        }
    }
    options.into_iter().flatten().collect()
}

fn choose(
    b: &Board,
    groups: &[Vec<&Entity>],
    options: Vec<Pattern>,
) -> Option<(f64, Pattern, [Count; 5])> {
    // Pick a pitch independently on each axis, then compare all active
    // layers. Parallel supply trunks can favour the shorter workshop row.
    options
        .into_iter()
        .map(|pattern| {
            let counts = count(b, groups, pattern);
            let active = counts.iter().filter_map(Count::fraction);
            let quality = active.clone().sum::<f64>() / active.count() as f64;
            (quality, pattern, counts)
        })
        .max_by(|a, b| {
            a.0.total_cmp(&b.0)
                .then_with(|| b.1.span().cmp(&a.1.span()))
        })
}

/// Return each pair of compatible pad centers once. Fixed points are
/// symmetric in the report, but cannot earn a pair bonus in allocation.
pub(crate) fn pad_pairs(b: &Board, sites: impl Iterator<Item = P>) -> Vec<(P, P)> {
    let groups = groups(b);
    if groups.len() < 2 {
        return Vec::new();
    }
    let votes = candidates(&groups);
    let mut options = strongest(&votes, false);
    options.extend(strongest(&votes, true));
    let Some((_, pattern, _)) = choose(b, &groups, options) else {
        return Vec::new();
    };
    let sites = sites.collect::<std::collections::BTreeSet<_>>();
    sites
        .iter()
        .filter_map(|&p| {
            let q = match pattern {
                Pattern::Translate(d) => p + d,
                Pattern::Reflect {
                    horizontal: true,
                    axis,
                } => P(p.0, axis - p.1 - 1),
                Pattern::Reflect {
                    horizontal: false,
                    axis,
                } => P(axis - p.0 - 1, p.1),
            };
            (p < q && (p.0.abs_diff(q.0) >= 3 || p.1.abs_diff(q.1) >= 3) && sites.contains(&q))
                .then_some((p, q))
        })
        .collect()
}

/// A machine row can repeat at its own pitch, including alternating
/// doublets. Count each unmatched auxiliary footprint once, even where
/// neighbouring machines share a beacon or a pickup.
pub(super) fn local(b: &Board, rows: &[super::Pair], m: &mut Value) {
    let mut neighbours = BTreeMap::<usize, Vec<usize>>::new();
    for &[i, j] in rows {
        let (a, z) = (&b.entities[i], &b.entities[j]);
        if !a.production_site() || a.name != z.name || a.recipe != z.recipe {
            continue;
        }
        neighbours.entry(i).or_default().push(j);
        neighbours.entry(j).or_default().push(i);
    }
    let mut peers = vec![0u8; b.entities.len()];
    for (&id, adjacent) in &neighbours {
        let a = &b.entities[id];
        let mut patterns = Vec::new();
        for &next in adjacent {
            let z = &b.entities[next];
            let delta = z.pos - a.pos;
            let horizontal = delta.0 == 0;
            let axis = if horizontal {
                z.pos.1 + a.pos.1 + a.size.1 % 2
            } else {
                z.pos.0 + a.pos.0 + a.size.0 % 2
            };
            patterns.push(Pattern::Translate(delta));
            patterns.push(Pattern::Reflect { horizontal, axis });
            for &other in &neighbours[&next] {
                let p = b.entities[other].pos - a.pos;
                if other != id && (p.0 == 0 || p.1 == 0) {
                    patterns.push(Pattern::Translate(p));
                }
            }
        }
        let origin = a.pos - P(a.size.0 / 2, a.size.1 / 2);
        let margin = P(4, 4);
        for p in crate::board::rect(origin - margin, origin + a.size + margin) {
            let Some(&i) = b.occ.get(&p) else { continue };
            if peers[i] == 2 {
                continue;
            }
            let e = &b.entities[i];
            if e.pos != p || e.external() {
                continue;
            }
            let relevant = match e.name.as_str() {
                BEACON | "pipe" | "pipe-to-ground" | "pump" | "overflow-valve" => true,
                name => {
                    name.ends_with("inserter")
                        || name.ends_with("belt")
                        || name.ends_with("splitter")
                }
            };
            if relevant {
                let repeated = patterns.iter().any(|&pattern| {
                    if let Pattern::Reflect { horizontal, axis } = pattern {
                        let center = super::center(e);
                        if axis == (if horizontal { center.1 } else { center.0 }) {
                            return false;
                        }
                    }
                    pattern.matches(b, e)
                });
                peers[i] = 1 + u8::from(repeated);
            }
        }
    }
    let (mut total, mut missing) = (0, 0);
    for (e, state) in b.entities.iter().zip(peers) {
        if state > 0 {
            total += e.size.area();
        }
        if state == 1 {
            missing += e.size.area();
        }
    }
    m["row_detail_tiles"] = json!(total);
    m["row_mismatch_tiles"] = json!(missing);
}

pub(super) fn measure(b: &Board, m: &mut Value) {
    let groups = groups(b);
    if groups.len() < 2 {
        return;
    }
    let area = groups.iter().flatten().map(|e| e.size.area()).sum::<i32>();
    let votes = candidates(&groups);
    for (prefix, reflection) in [("repeat", false), ("mirror", true)] {
        let options = strongest(&votes, reflection);
        let Some((quality, pattern, counts)) = choose(b, &groups, options) else {
            m[if reflection {
                "mirror_axis"
            } else {
                "repeat_pitch"
            }] = Value::Null;
            m[format!("{prefix}_layers")] = json!({});
            m[format!("{prefix}_score")] = json!(0.);
            m[format!("{prefix}_loss")] = json!(area as f64);
            continue;
        };
        match pattern {
            Pattern::Translate(P(x, y)) => m["repeat_pitch"] = json!([x, y]),
            Pattern::Reflect { horizontal, axis } => {
                let lo = b.body_bounds().unwrap().0;
                let (name, offset) = if horizontal { ("y", lo.1) } else { ("x", lo.0) };
                m["mirror_axis"] = json!([name, axis as f64 / 2. - offset as f64]);
            }
        }
        m[format!("{prefix}_score")] = json!(percent(quality));
        m[format!("{prefix}_loss")] = json!((area as f64 * (1. - quality) * 100.).round() / 100.);
        let mut layers = json!({});
        for (key, value) in ["sites", "arms", "beacons", "pipes", "belts"]
            .into_iter()
            .zip(counts)
        {
            if let Some(q) = value.fraction() {
                layers[key] =
                    json!({"matched":value.aligned,"total":value.total,"coverage":percent(q)});
            }
        }
        m[format!("{prefix}_layers")] = layers;
    }
}
