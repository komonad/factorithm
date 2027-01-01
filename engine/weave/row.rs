//! A row is a path through the possible orientations of a machine. The edge
//! between adjacent stations accounts for their footprints and fluid ports.
use super::*;
use crate::board::{N, S, W};
use crate::geometry::{circuits, oriented_sockets, Socket};
use crate::plan::Process;
use std::cmp::Reverse;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Pose {
    rotation: u8,
    mirror: bool,
}

struct State {
    pose: Pose,
    ports: Vec<Socket>,
}

fn poses(op: &Process) -> Answer<Vec<State>> {
    let mut states = Vec::<State>::new();
    for mirror in [false, true] {
        for rotation in 0..4 {
            let mut ports = oriented_sockets(&op.machine, &op.recipe, rotation, mirror)?;
            ports.sort_by_key(|p| (p.direction, p.dx, p.dy));
            // Permutations of ports on the same fluid box are interchangeable.
            if states.iter().any(|s| {
                s.ports.iter().zip(&ports).all(|(a, z)| {
                    (a.dx, a.dy, a.direction, a.inlet, a.bidirectional, &a.fluid)
                        == (z.dx, z.dy, z.direction, z.inlet, z.bidirectional, &z.fluid)
                })
            }) {
                continue;
            }
            states.push(State {
                pose: Pose { rotation, mirror },
                ports,
            });
        }
    }
    Ok(states)
}

impl State {
    fn shared(&self, p: &Socket) -> bool {
        p.bidirectional && self.ports.iter().any(|q| {
            q.bidirectional && q != p && q.inlet == p.inlet && q.fluid == p.fluid
        })
    }

    fn outlet_beyond(&self, p: &Socket) -> bool {
        self.ports
            .iter()
            .any(|q| q.bidirectional && q.fluid == p.fluid && q.inlet == p.inlet && q.direction != p.direction)
    }

    fn matches(&self, other: &Self, side: u8) -> bool {
        self.ports.iter().filter(|p| p.direction == side).all(|p| {
            self.shared(p)
                && other.ports.iter().any(|q| {
                    q.direction == side ^ 2
                        && q.dy == p.dy
                        && q.fluid == p.fluid
                        && q.inlet == p.inlet
                        && other.shared(q)
                        && (self.outlet_beyond(p) || other.outlet_beyond(q))
                })
        })
    }

    fn step(&self, other: &Self, size: i32) -> Edge {
        let mate = self.matches(other, E) && other.matches(self, W);
        // Alternating fluids along a service face require a break in the pipe
        // run even if the machines share their other fluid box directly.
        let breaks = [N, S]
            .into_iter()
            .filter(|&side| {
                let last = self
                    .ports
                    .iter()
                    .rfind(|p| p.primary && p.direction == side);
                let first = other
                    .ports
                    .iter()
                    .find(|p| p.primary && p.direction == side);
                last.zip(first).is_some_and(|(a, b)| a.fluid != b.fluid)
            })
            .count();
        // With three empty columns, opposite sockets have independent pipe
        // tiles separated by a dry tile. No larger gap is required locally.
        for gap in 0..=3 {
            if gap == 0 && !mate {
                continue;
            }
            let mut joins = 0;
            let pitch = size + gap;
            let mut legal = true;
            for p in &self.ports {
                for q in &other.ports {
                    let dist = P(p.dx, p.dy).distance(P(q.dx + pitch, q.dy));
                    if p.fluid != q.fluid && dist <= i32::from(p.primary && q.primary) {
                        legal = false;
                    }
                    if p.direction == E && q.direction == W && p.dy == q.dy && p.fluid == q.fluid {
                        joins += match gap {
                            0 => 2,
                            1 => 1,
                            _ => 0,
                        };
                    }
                }
            }
            if legal {
                return Edge {
                    pitch,
                    joins,
                    breaks,
                };
            }
        }
        unreachable!("separated machine sockets always admit a dry tile")
    }
}

#[derive(Clone, Copy)]
struct Edge {
    pitch: i32,
    joins: usize,
    breaks: usize,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct Front {
    stations: Vec<(i32, Pose)>,
    crossings: Vec<String>,
}

#[derive(Clone, Copy, Default)]
struct Cost {
    width: i32,
    joins: usize,
    breaks: usize,
    changes: usize,
}

impl Cost {
    fn key(self, share: bool) -> (Reverse<usize>, i32, Reverse<usize>, usize, usize) {
        (
            Reverse(if share { self.joins } else { 0 }),
            self.width,
            Reverse(self.joins),
            self.breaks,
            self.changes,
        )
    }
}

/// The last orientation determines all legal extensions. Keep a predecessor
/// for every terminal orientation so a change of side survives backtracking.
fn paths(states: &[State], size: i32, count: usize) -> Vec<(Front, usize)> {
    let edges = states
        .iter()
        .map(|s| states.iter().map(|t| s.step(t, size)).collect::<Vec<_>>())
        .collect::<Vec<_>>();
    let mut result = Vec::new();
    for share in [false, true] {
        let mut costs = vec![Cost::default(); states.len()];
        let mut history = Vec::new();
        for _ in 1..count {
            let (next, prev): (Vec<Cost>, Vec<usize>) = (0..states.len())
                .map(|j| {
                    costs
                        .iter()
                        .enumerate()
                        .map(|(i, c)| {
                            let e = edges[i][j];
                            (
                                Cost {
                                    width: c.width + e.pitch,
                                    joins: c.joins + e.joins,
                                    breaks: c.breaks + e.breaks,
                                    changes: c.changes + usize::from(i != j),
                                },
                                i,
                            )
                        })
                        .min_by_key(|(c, _)| c.key(share))
                        .unwrap()
                })
                .unzip();
            costs = next;
            history.push(prev);
        }
        for (end, cost) in costs.iter().enumerate() {
            let mut i = end;
            let mut x = cost.width;
            let mut stations = vec![(x, states[i].pose)];
            for prev in history.iter().rev() {
                let j = prev[i];
                x -= edges[j][i].pitch;
                i = j;
                stations.push((x, states[i].pose));
            }
            stations.reverse();
            let front = Front {
                stations,
                crossings: Vec::new(),
            };
            let candidate = (front, cost.joins);
            if !result.contains(&candidate) {
                result.push(candidate);
            }
        }
    }
    // A uniform pose can leave an entire service face open, even if its
    // shortest predecessor has more local connections on the same footprint.
    for (i, state) in states.iter().enumerate() {
        let pitch = edges[i][i].pitch;
        let front = Front {
            stations: (0..count as i32).map(|x| (x * pitch, state.pose)).collect(),
            crossings: Vec::new(),
        };
        let candidate = (front, edges[i][i].joins * (count - 1));
        if !result.contains(&candidate) {
            result.push(candidate);
        }
    }
    result
}

impl Front {
    /// The uniform pose occupies slot zero. The next pose maximizes
    /// matched sockets while retaining every remaining orientation.
    pub(crate) const MOST_JOINED: usize = 1;

    pub fn uniform(rotation: u8, pitch: i32, count: usize) -> Self {
        Self {
            stations: (0..count as i32)
                .map(|i| {
                    (
                        i * pitch,
                        Pose {
                            rotation,
                            mirror: false,
                        },
                    )
                })
                .collect(),
            crossings: Vec::new(),
        }
    }

    /// Keep a fixed transfer pitch while pairing lateral fluid sockets.
    /// Mirroring across the row makes each gap serve a single fluid.
    pub fn lateral(op: &Process, pitch: i32, count: usize) -> Option<Self> {
        let size = data().machines[&op.machine].size;
        let states = poses(op).ok()?;
        let wet = |s: &&State| !s.ports.is_empty()
            && s.ports.iter().all(|p| matches!(p.direction, E | W));
        let (a, b) = states.iter().filter(wet).flat_map(|a| {
            states.iter().filter(wet).map(move |b| (a,b))
        }).filter_map(|(a,b)| {
            let first = a.step(b,size);
            let second = b.step(a,size);
            if count > 1 && (first.pitch > pitch || second.pitch > pitch) {
                return None;
            }
            Some((first.joins + second.joins, a.pose, b.pose))
        }).min_by_key(|&(joins, a, b)| (Reverse(joins), a, b)).map(|(_,a,b)| (a,b))?;
        Some(Self {
            stations: (0..count).map(|j| (j as i32 * pitch, [a,b][j%2])).collect(),
            crossings: Vec::new(),
        })
    }

    pub fn separate_groups(&mut self, machines: usize, extra: i32) {
        for (i, station) in self.stations.iter_mut().enumerate() {
            station.0 += (i / machines) as i32 * extra;
        }
    }

    pub fn starts(&self) -> impl Iterator<Item = i32> + '_ {
        self.stations.iter().map(|s| s.0)
    }

    pub fn width(&self, size: i32) -> i32 {
        self.stations.last().unwrap().0 + size
    }

    pub fn windows(&self, size: i32, hands: [usize; 2]) -> Vec<(i32, i32, usize, usize)> {
        self.starts()
            .map(|x| (x, x + size - 1, hands[0], hands[1]))
            .collect()
    }

    pub fn variants(self, op: &Process, trial: usize) -> Answer<Vec<Self>> {
        let size = data().machines[&op.machine].size;
        let count = self.stations.len();
        if count == 1 {
            return Ok(vec![self]);
        }
        let states = poses(op)?;
        let mut choices = Vec::new();
        for (front, joins) in paths(&states, size, count) {
            let mut fluids = Vec::new();
            for s in &states {
                if !front.stations.iter().any(|&(_, pose)| pose == s.pose) {
                    continue;
                }
                for p in &s.ports {
                    if p.primary && matches!(p.direction, N | S) && !fluids.contains(&p.fluid) {
                        fluids.push(p.fluid.clone())
                    }
                }
            }
            let first = choices.len();
            choices.push((front, joins));
            for fluid in fluids {
                for j in first..choices.len() {
                    let mut next = choices[j].0.clone();
                    next.crossings.push(fluid.clone());
                    choices.push((next, joins));
                }
            }
        }
        choices.retain(|(a, _)| *a != self);
        choices.sort_by_cached_key(|(a, _)| {
            let wet = a
                .stations
                .iter()
                .map(|&(_, p)| {
                    states
                        .iter()
                        .find(|s| s.pose == p)
                        .unwrap()
                        .ports
                        .iter()
                        .filter(|q| q.primary && matches!(q.direction, N | S))
                        .count()
                })
                .sum::<usize>();
            (
                a.width(size),
                wet,
                a.crossings.len(),
                a.stations.iter().filter(|(_, p)| p.mirror).count(),
            )
        });
        // An opposed pair can share one pipe tile even when a quarter turn
        // would give a narrower row with two independent supply branches.
        if let Some((best, _)) = choices
            .iter()
            .enumerate()
            .min_by_key(|(_, (_, n))| Reverse(*n))
        {
            choices[..=best].rotate_right(1);
        }
        let mut choices: Vec<_> = choices.into_iter().map(|(front, _)| front).collect();
        choices.insert(0, self);
        let i = trial % choices.len();
        choices.rotate_left(i);
        Ok(choices)
    }

    pub fn install(
        &self,
        b: &mut Board,
        op: &Process,
        top: i32,
        all_faces: bool,
    ) -> Answer<Vec<P>> {
        let radius = data().machines[&op.machine].size / 2;
        let mut centers = Vec::new();
        let start = b.entities.len();
        for &(x, pose) in &self.stations {
            let center = P(x + radius, top + radius);
            centers.push(center);
            let id = b.machine(op, center, pose.rotation)?;
            if pose.mirror {
                b.entities[id].attrs["mirror"] = json!(true);
            }
        }
        let groups = circuits(&b.entities[start..])?;
        let mut taps = BTreeMap::<P, usize>::new();
        for g in &groups {
            for m in &g.mouths {
                if b.occ.contains_key(&m.tile) {
                    continue;
                }
                if b.openings
                    .insert(m.tile, g.fluid.clone())
                    .is_some_and(|k| k != g.fluid)
                {
                    return Err(format!("机器管口在 {:?} 使用不同流体", m.tile));
                }
                *taps.entry(m.tile).or_default() += 1;
            }
        }
        for g in groups {
            let selected = g
                .mouths
                .iter()
                .filter(|m| taps.contains_key(&m.tile))
                .min_by_key(|m| {
                    let order = if g.inlet { m.tile.0 } else { -m.tile.0 };
                    // Opposing multi-port boxes can have different primary
                    // sockets on the same edge. One shared pipe feeds both.
                    let connected = b.pipes.get(&g.fluid).is_some_and(|ps| ps.contains(&m.tile));
                    (
                        !connected,
                        Reverse(taps[&m.tile]),
                        g.machines.len() == 1 && !m.primary,
                        order,
                    )
                })
                .ok_or_else(|| format!("{} 管口被相邻机器遮挡", g.fluid))?;
            for m in &g.mouths {
                if (all_faces && taps.contains_key(&m.tile)) || m.tile == selected.tile {
                    b.faces.push((m.tile, m.direction, g.fluid.clone()));
                }
            }
            b.pipe(selected.tile, &g.fluid)?;
            if matches!(selected.direction, N | S) && self.crossings.contains(&g.fluid) {
                b.pipe(selected.tile.step(selected.direction, 1), &g.fluid)?;
            }
        }
        Ok(centers)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{self, Job};

    #[test]
    fn opposing_multi_port_boxes_reuse_the_same_pipe_tile() {
        let job = Job::parse(
            &json!({
                "surface":"fulgora", "per_min":{"holmium-solution":1200},
                "raw":["stone","water","holmium-ore"]
            })
            .to_string(),
        )
        .unwrap();
        let plan = plan::for_layout(&job).unwrap();
        let op = &plan.processes[0];
        let variants = Front::uniform(W, 6, 4).variants(op, 1).unwrap();
        let row = &variants[0];
        let mut board = Board::default();
        row.install(&mut board, op, 0, false).unwrap();
        assert_eq!(row.width(3), 15);
        assert_eq!(board.faces.len(), 8);
        assert_eq!(board.pipes.values().map(Vec::len).sum::<usize>(), 5);
    }

    #[test]
    fn end_fed_row_joins_only_opposing_openings() {
        let job = Job::parse(
            &json!({
                "per_min":{"processing-unit":900},
                "raw":["electronic-circuit", "advanced-circuit", "sulfuric-acid"]
            })
            .to_string(),
        )
        .unwrap();
        let plan = plan::for_layout(&job).unwrap();
        let op = &plan.processes[0];
        let variants = Front::uniform(N, 7, 9).variants(op, 0).unwrap();
        let mut board = Board::default();
        let row = variants
            .iter()
            .find(|f| f.width(4) == 36 && f.stations.iter().all(|(_, p)| p.rotation == N))
            .unwrap();
        assert!(row
            .stations
            .windows(2)
            .all(|s| s[0].1.mirror != s[1].1.mirror));
        row.install(&mut board, op, 0, false).unwrap();
        assert_eq!(board.faces.len(), 1);
        assert_eq!(board.faces[0].0 .0, -1);
        let c = circuits(&board.entities).unwrap();
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].machines.len(), 9);
        assert_eq!(c[0].mouths.len(), 2);
        let mut others = board.entities;
        others[1].attrs["mirror"] = others[0].attrs["mirror"].clone();
        assert_eq!(circuits(&others).unwrap().len(), 3);
    }

    #[test]
    fn opposed_fluids_share_an_accessible_gap_at_fixed_pitch() {
        let job = Job::parse(
            &json!({
                "per_min":{"electromagnetic-science-pack":1200}, "surface":"fulgora",
                "raw":["accumulator","electrolyte","holmium-solution","supercapacitor"]
            }).to_string()
        ).unwrap();
        let plan = plan::for_layout(&job).unwrap();
        let op = &plan.processes[0];
        let front = Front::lateral(op,5,4).unwrap();
        assert_eq!(front.width(4), 19);
        let mut board=Board::default();
        front.install(&mut board,op,0,false).unwrap();
        assert_eq!(board.faces.len(),8);
        assert_eq!(board.pipes.values().map(Vec::len).sum::<usize>(),5);
        assert!(Front::lateral(op,4,4).is_none());
    }

    #[test]
    fn an_enclosed_pair_still_needs_an_external_feed() {
        let job = Job::parse(
            &json!({
                "per_min":{"metallurgic-science-pack":1200}, "surface":"vulcanus",
                "raw":["molten-copper","tungsten-plate","tungsten-carbide"]
            })
            .to_string(),
        )
        .unwrap();
        let plan = plan::for_layout(&job).unwrap();
        let states = poses(&plan.processes[0]).unwrap();
        let lateral = |d| {
            states
                .iter()
                .find(|s| s.ports.iter().all(|p| p.direction == d))
                .unwrap()
        };
        assert!(lateral(E).step(lateral(W), 5).pitch > 5);
        assert_eq!(lateral(N).step(lateral(N), 5).pitch, 5);
    }
}
