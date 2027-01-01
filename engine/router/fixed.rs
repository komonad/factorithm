//! Independent belt streams between fixed handoff tiles. The terrain mask
//! applies to mouths and surface belts. Underground runs can cross gaps.
use super::{Edge, Net, Request, Solution};
use crate::belts::Tiers;
use crate::board::{BeltTier, P};
use crate::exchange;
use crate::plan::Answer;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Problem {
    cells: Vec<[i32; 2]>,
    tiers: Vec<String>,
    links: Vec<Link>,
    attempts: Option<usize>,
    rounds: Option<usize>,
    #[serde(default)]
    trace: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Link {
    item: String,
    from: [i32; 2],
    to: [i32; 2],
    departure: u8,
    arrival: u8,
}

#[derive(Serialize)]
struct Belt<'a> {
    name: &'static str,
    item: &'a str,
    x: i32,
    y: i32,
    direction: u8,
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    role: Option<&'static str>,
}

impl Belt<'_> {
    fn blueprint_row(&self, index: usize) -> Value {
        let mut row = json!({
            "entity_number": index+1, "name": self.name, "direction": self.direction,
            "position": {"x": f64::from(self.x) + 0.5, "y": f64::from(self.y) + 0.5}
        });
        if let Some(role) = self.role {
            row["type"] = json!(role);
        }
        row
    }
}

#[derive(Serialize)]
struct Frame<'a> {
    round: usize,
    conflicts: Vec<([i32; 2], usize, i32)>,
    entities: Vec<Belt<'a>>,
}

struct Grid {
    origin: P,
    width: i32,
    height: i32,
    tiers: Tiers,
}

impl Grid {
    fn tile(&self, id: usize) -> [i32; 2] {
        let P(x, y) = self.origin + P(id as i32 % self.width, id as i32 / self.width);
        [x, y]
    }

    fn entities<'a, 'r>(
        &self,
        links: &'a [Link],
        paths: impl Iterator<Item = &'r [Edge]>,
    ) -> Vec<Belt<'a>> {
        let mut entities = Vec::new();
        for (link, path) in links.iter().zip(paths) {
            for edge in path {
                let (tier, dir) = if edge.kind >= 13 {
                    (
                        self.tiers.secondary().expect("auxiliary belt"),
                        edge.kind - 13,
                    )
                } else {
                    (self.tiers.primary(), edge.kind % 4)
                };
                let mut place = |id, role: Option<&'static str>| {
                    let [x, y] = self.tile(id);
                    entities.push(Belt {
                        name: if role.is_none() {
                            tier.ground
                        } else {
                            tier.underground
                        },
                        x,
                        y,
                        direction: (dir * 4) as u8,
                        role,
                        item: &link.item,
                    });
                };
                if edge.kind < 4 {
                    place(edge.from, None)
                } else {
                    place(edge.from, Some("input"));
                    place(edge.to, Some("output"));
                }
            }
        }
        entities
    }
}

fn point([x, y]: [i32; 2]) -> P {
    P(x, y)
}

/// Solve a fixed belt problem supplied as JSON. Endpoints identify the first
/// and last belt tile. Directions count clockwise from north, starting at 0.
/// A successful response includes a Factorio blueprint exchange string.
pub fn route_belts(input: &str) -> Answer<String> {
    let job: Problem = serde_json::from_str(input).map_err(|e| format!("固定布线输入无效 {e}"))?;
    let allowed = job
        .tiers
        .iter()
        .map(|name| BeltTier::by_key(name).ok_or_else(|| format!("传送带等级无效 {name}")))
        .collect::<Answer<Vec<_>>>()?;
    if allowed.is_empty() || job.links.is_empty() || job.cells.is_empty() {
        return Err("需要可建地块、带型和线路".into());
    }
    let tiers = Tiers::from_tiers(allowed);
    if tiers.iter().count() != job.tiers.len() {
        return Err("传送带等级重复".into());
    }
    let (grid, request) = job.grid(tiers)?;
    crate::inserters::with_tiers(tiers, || job.route(grid, request))
}

impl Problem {
    fn grid(&self, tiers: Tiers) -> Answer<(Grid, Request)> {
        let rounds = self.rounds.unwrap_or(200);
        let attempts = self.attempts.unwrap_or(8);
        if !(1..=10000).contains(&rounds) || !(1..=10000).contains(&attempts) {
            return Err("搜索轮数无效".into());
        }
        let bound = |axis: usize| -> Answer<(i32, i32)> {
            let lo = self.cells.iter().map(|p| p[axis]).min().unwrap();
            let hi = self.cells.iter().map(|p| p[axis]).max().unwrap();
            if lo < -1_000_000 || hi > 1_000_000 {
                return Err("地块坐标超出范围".into());
            }
            Ok((lo - 1, hi - lo + 3))
        };
        let (x, width) = bound(0)?;
        let (y, height) = bound(1)?;
        crate::fabric::check_grid(P(width, height))?;
        let origin = P(x, y);
        let cells = self
            .cells
            .iter()
            .copied()
            .map(point)
            .collect::<BTreeSet<_>>();
        let mut req = Request {
            w: width as usize,
            h: height as usize,
            rounds,
            compact: true,
            ..Default::default()
        };
        for i in 0..width * height {
            if !cells.contains(&(origin + P(i % width, i / width))) {
                req.blocked.insert(i as usize);
            }
        }
        let idx = |p: P| (p - origin).index(width);
        let aux = usize::from(tiers.secondary().is_some()) * 8;
        let mut occupied = BTreeSet::new();
        for link in &self.links {
            if link.item.trim().is_empty() {
                return Err("交接物品不能为空".into());
            }
            let from = point(link.from);
            let to = point(link.to);
            if link.departure > 3
                || link.arrival > 3
                || !cells.contains(&from)
                || !cells.contains(&to)
                || !occupied.insert(from)
                || (from != to && !occupied.insert(to))
            {
                return Err(format!("无效或重复的交接点 {from:?} → {to:?}"));
            }
            let a = from.step(link.departure ^ 2, 1);
            let z = to.step(link.arrival, 1);
            for p in [a, z] {
                if cells.contains(&p) || !occupied.insert(p) {
                    return Err(format!("交接机械臂位置被占用 {p:?}"));
                }
            }
            req.nets.push(Net::Belt(
                idx(a),
                link.departure as usize,
                idx(z),
                link.arrival as usize | aux,
            ));
        }
        Ok((
            Grid {
                origin,
                width,
                height,
                tiers,
            },
            req,
        ))
    }

    fn route(&self, grid: Grid, mut req: Request) -> Answer<String> {
        let attempts = self.attempts.unwrap_or(8);
        let mut best = usize::MAX;
        let size = (grid.width * grid.height) as usize;
        for turn in 0..attempts {
            req.seed = turn as u32;
            let mut history = Vec::new();
            // Keep only complete rounds from the successful seed. Tracing
            // leaves the search budget and route prices unchanged.
            let mut budget = 200_000usize;
            let mut truncated = false;
            let mut observe = |round, paths: &[super::Route], slots: &[super::Slot]| {
                if truncated {
                    return;
                }
                let cost = paths.iter().map(|p| p.edges.len()).sum::<usize>();
                if cost > budget {
                    truncated = true;
                    return;
                }
                budget -= cost;
                let conflicts = slots
                    .iter()
                    .enumerate()
                    .filter(|(_, s)| s.usage > 1)
                    .map(|(i, s)| (grid.tile(i % size), i / size, s.usage))
                    .collect();
                let entities = grid.entities(&self.links, paths.iter().map(|r| r.edges.as_slice()));
                history.push(Frame {
                    round,
                    conflicts,
                    entities,
                });
            };
            // Fixed links have neither flexible sockets nor fluid mouths.
            let observer = self
                .trace
                .then_some(&mut observe as &mut super::Observer<'_>);
            match super::trace_grid(&req, false, false, observer) {
                Solution::Routed { paths, rounds, .. } => {
                    let entities = grid.entities(&self.links, paths.iter().map(Vec::as_slice));
                    let body = entities
                        .iter()
                        .enumerate()
                        .map(|(i, e)| e.blueprint_row(i))
                        .collect::<Vec<_>>();
                    let blueprint = exchange::encode(&json!({"blueprint":{
                        "item":"blueprint","entities":body,"version":exchange::BLUEPRINT_VERSION
                    }}));
                    let mut out = json!({"solved":true,"attempt":turn+1,"rounds":rounds,"entities":entities,"blueprint":blueprint});
                    if self.trace {
                        out["history"] = json!(history);
                        out["history_truncated"] = json!(truncated);
                    }
                    return Ok(out.to_string());
                }
                Solution::Conflict { count, .. } => best = best.min(count),
                Solution::Missing(id) => {
                    return Ok(json!({"solved":false,"blocked":self.links[id].item}).to_string())
                }
                Solution::Preview { .. } => return Err("布线只返回了估算".into()),
            }
        }
        Ok(json!({"solved":false,"conflicts":best,"attempts":attempts}).to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(distance: i32) -> Value {
        json!({"tiers":["basic"],"cells":[[-2,4],[distance-2,4]],
            "links":[{"item":"crates","from":[-2,4],"to":[distance-2,4],
                      "departure":1,"arrival":1}]})
    }

    fn evaluate(input: &Value) -> Value {
        serde_json::from_str(&route_belts(&input.to_string()).unwrap()).unwrap()
    }

    #[test]
    fn underground_handoffs_keep_their_world_coordinates_and_roles() {
        let mut input = request(4);
        let result = evaluate(&input);
        assert_eq!(result["solved"], true);
        let doc = exchange::decode(result["blueprint"].as_str().unwrap()).unwrap();
        let rows = doc["blueprint"]["entities"].as_array().unwrap();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0]["position"], json!({"x":-1.5,"y":4.5}));
        assert_eq!(rows[1]["position"], json!({"x":2.5,"y":4.5}));
        assert_eq!(rows[0]["type"], "input");
        assert_eq!(rows[1]["type"], "output");
        assert!(rows
            .iter()
            .all(|e| e["name"] == "underground-belt" && e["direction"] == 4));
        input["trace"] = json!(true);
        let traced = evaluate(&input);
        assert_eq!(traced["blueprint"], result["blueprint"]);
        assert_eq!(traced["history"], json!([]));
        assert_eq!(traced["history_truncated"], false);
    }

    #[test]
    fn permitted_tunnel_lengths_are_local_to_one_problem() {
        let before = crate::inserters::tiers();
        let mut input = request(BeltTier::by_key("basic").unwrap().reach() + 1);
        assert_eq!(evaluate(&input)["solved"], false);
        input["tiers"] = json!(["fast"]);
        let result = evaluate(&input);
        assert_eq!(result["solved"], true);
        assert_eq!(result["entities"][0]["name"], "fast-underground-belt");
        assert_eq!(crate::inserters::tiers(), before);
    }

    #[test]
    fn a_single_tile_is_a_valid_handoff_for_two_distinct_arms() {
        let result = evaluate(&request(0));
        assert_eq!(result["entities"].as_array().unwrap().len(), 1);
        assert_eq!(result["entities"][0]["direction"], 4);
    }

    #[test]
    fn invalid_domains_fail_before_grid_allocation() {
        let mut input = request(4);
        for (field, value) in [
            ("tiers", json!(["basic", "basic"])),
            ("tiers", json!(["ghost"])),
            ("cells", json!([])),
            ("cells", json!([[i32::MIN, 0], [3, 4]])),
            ("cells", json!([[-3, 4], [-2, 4], [2, 4]])),
            ("attempts", json!(0)),
            ("rounds", json!(0)),
        ] {
            let mut invalid = input.clone();
            invalid[field] = value;
            assert!(route_belts(&invalid.to_string()).is_err());
        }
        let copy = input["links"][0].clone();
        input["links"].as_array_mut().unwrap().push(copy);
        assert!(route_belts(&input.to_string()).is_err());
    }
}
