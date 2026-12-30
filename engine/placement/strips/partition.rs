//! Partition whole production cells while the widths of the strips are
//! still free. A wire that fans out in one strip crosses its boundary once.
use super::{BTreeMap, BTreeSet, Core, Settings, Topology};
use crate::placement::topology::Origin;

#[derive(Default)]
struct Net {
    pins: BTreeSet<usize>,
    external: bool,
}

fn connections(t: &Topology, settings: &Settings) -> Vec<Net> {
    let mut nets = BTreeMap::<&str, Net>::new();
    for &id in &t.shelves {
        for material in t.g.blocks[id].cell.board.terminals.keys() {
            nets.entry(material).or_default().pins.insert(id);
        }
    }
    for path in &t.paths {
        let flow = t.g.sink(path.end);
        let net = nets.entry(&flow.name).or_default();
        net.pins.insert(path.end.owner);
        match path.start {
            Origin::Local(e) => {
                net.pins.insert(e.owner);
            }
            Origin::External(e) => {
                net.external |= settings.supplies.ports.contains_key(&t.g.sink(e).name);
            }
        }
    }
    for &p in &t.g.supply {
        nets.entry(&t.g.source(p).name)
            .or_default()
            .pins
            .insert(p.owner);
    }
    nets.into_values()
        .filter(|n| n.external || n.pins.len() > 1)
        .collect()
}

/// A northbound intermediate outlet runs away from the incoming edge.
/// Putting its consumer closer to the edge forces a return across the
/// same strips. Count the excursions from actual pin directions.
#[derive(Default)]
struct Layers {
    forward: Vec<(usize, usize)>,
    incoming: BTreeSet<usize>,
    finished: BTreeSet<usize>,
    classes: Vec<BTreeSet<usize>>,
}

impl Layers {
    fn new(t: &Topology, f: &Settings) -> Self {
        if f.supplies.lateral || f.supplies.ports.is_empty() {
            return Self::default();
        }
        let mut model = Self::default();
        let mut owners = BTreeMap::<&str, BTreeSet<usize>>::new();
        for &p in &t.g.supply {
            let flow = t.g.source(p);
            if flow.pin.d == crate::board::N {
                owners.entry(&flow.name).or_default().insert(p.owner);
                model.incoming.insert(p.owner);
            }
        }
        let mut edges = BTreeSet::new();
        for path in &t.paths {
            let to = path.end.owner;
            match path.start {
                Origin::External(e) => {
                    if let Some(producers) = owners.get(t.g.sink(e).name.as_str()) {
                        if producers.len() == 1 {
                            edges.insert((*producers.first().unwrap(), to));
                        }
                    }
                }
                Origin::Local(p) => {
                    edges.insert((p.owner, to));
                }
            }
        }
        model.forward = edges.into_iter().collect();
        let mut types = BTreeMap::<&str, BTreeSet<usize>>::new();
        for &id in &t.shelves {
            if t.demand[id].exit > 0. {
                model.finished.insert(id);
            }
            for e in &t.g.blocks[id].cell.board.entities {
                if !e.recipe.is_empty() {
                    types.entry(&e.name).or_default().insert(id);
                }
            }
        }
        model.classes = types.into_values().filter(|ids| ids.len() > 1).collect();
        model
    }

    fn travel(&self, labels: &[usize], mid: &[i64]) -> i64 {
        let rows = mid.len() - 1;
        let y = |id: usize| mid[labels[id]];
        let mut travel = 0;
        for &(a, b) in &self.forward {
            if labels[a] < rows && labels[b] < rows {
                travel += 2 * (y(b) - y(a)).max(0);
            }
        }
        for &id in &self.incoming {
            if labels[id] < rows {
                travel += mid[rows - 1] - y(id);
            }
        }
        for &id in &self.finished {
            if labels[id] < rows {
                travel += y(id) - mid[0];
            }
        }
        for ids in &self.classes {
            let mut lo = rows;
            let mut hi = 0;
            for &id in ids {
                if labels[id] < rows {
                    lo = lo.min(labels[id]);
                    hi = hi.max(labels[id]);
                }
            }
            if hi > lo {
                travel += mid[hi] - mid[lo];
            }
        }
        travel
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
struct Cost {
    footprint_and_crossings: i64,
    crossings: i64,
    gaps: i64,
}

struct Problem<'a> {
    rows: usize,
    anchors: Vec<i32>,
    cores: &'a [Core],
    weights: &'a [i32],
    nets: &'a [Net],
    settings: &'a Settings,
    layers: Layers,
}

impl Problem<'_> {
    fn cost(&self, labels: &[usize]) -> Option<Cost> {
        let f = self.settings;
        let mut width = self.anchors.clone();
        let mut height = vec![0; self.rows];
        for (id, &row) in labels.iter().enumerate() {
            if row < self.rows {
                width[row] += self.weights[id];
                height[row] = height[row].max(self.cores[id].height);
            }
        }
        if width.contains(&0) {
            return None;
        }
        let mut edges = Vec::with_capacity(self.rows + 1);
        let mut depth = 0i64;
        for &h in &height {
            let h = i64::from(h.max(1));
            edges.push(depth + h / 2);
            depth += h + i64::from(f.aisle);
        }
        edges.push(depth);
        let span = width.iter().copied().max().unwrap();
        let source_width = if f.supplies.size.0 > 0 && !f.supplies.lateral {
            f.supplies.size.0 + 3
        } else {
            0
        };
        let w = (span - f.gap + 2 * f.border + 8).max(source_width);
        let h = depth + i64::from(f.supplies.size.1 + 2 * f.border - f.aisle);
        let mut gaps = 0i64;
        for (i, &used) in width.iter().enumerate() {
            gaps += i64::from(span - used) * i64::from(height[i]);
        }
        let mut crossings = self.layers.travel(labels, &edges);
        for net in self.nets {
            let mut lo = self.rows;
            let mut hi = if net.external { self.rows } else { 0 };
            for &pin in &net.pins {
                let row = labels[pin];
                if row < self.rows {
                    lo = lo.min(row);
                    hi = hi.max(row);
                }
            }
            if hi > lo {
                crossings += edges[hi] - edges[lo];
            }
        }
        Some(Cost {
            footprint_and_crossings: i64::from(w) * h + crossings,
            crossings,
            gaps,
        })
    }

    // Net fragments move as a unit, including unequal exchanges such as
    // two narrow feeder cells for the wider machine they both supply.
    fn exchange(&self, labels: &mut Vec<usize>, best: &mut Cost) {
        let mut bundles = labels
            .iter()
            .enumerate()
            .filter_map(|(i, &r)| (r < self.rows).then_some((r, vec![i])))
            .collect::<BTreeSet<_>>();
        for net in self.nets {
            let mut by_row = BTreeMap::<usize, Vec<usize>>::new();
            for &pin in &net.pins {
                let row = labels[pin];
                if row < self.rows {
                    by_row.entry(row).or_default().push(pin);
                }
            }
            bundles.extend(by_row);
        }
        let bundles = bundles.into_iter().collect::<Vec<_>>();
        let mut proposal = labels.clone();
        for (i, (from, left)) in bundles.iter().enumerate() {
            for (to, right) in &bundles[i + 1..] {
                if from == to {
                    continue;
                }
                for &id in left {
                    proposal[id] = *to
                }
                for &id in right {
                    proposal[id] = *from
                }
                if let Some(cost) = self.cost(&proposal).filter(|v| *v < *best) {
                    *best = cost;
                    labels.clone_from(&proposal);
                }
                for &id in left {
                    proposal[id] = *from
                }
                for &id in right {
                    proposal[id] = *to
                }
            }
        }
    }

    // A pass moves each cell at most once and accepts its best prefix.
    // A wide block can exchange rows with several narrow ones without
    // treating the overfull intermediate row as the final placement.
    fn refine(&self, labels: &mut Vec<usize>) {
        let Some(mut best) = self.cost(labels) else {
            return;
        };
        loop {
            let mut draft = labels.clone();
            let mut locked = vec![false; labels.len()];
            let initial = best;
            loop {
                let mut move_to = None;
                for id in 0..draft.len() {
                    if locked[id] || draft[id] >= self.rows {
                        continue;
                    }
                    let from = draft[id];
                    for to in 0..self.rows {
                        if to == from {
                            continue;
                        }
                        draft[id] = to;
                        if let Some(cost) = self.cost(&draft) {
                            let next = (cost, id, to);
                            if move_to.is_none_or(|v| next < v) {
                                move_to = Some(next)
                            }
                        }
                    }
                    draft[id] = from;
                }
                let Some((cost, id, to)) = move_to else { break };
                draft[id] = to;
                locked[id] = true;
                if cost < best {
                    best = cost;
                    labels.clone_from(&draft);
                }
            }
            self.exchange(labels, &mut best);
            if best == initial {
                break;
            }
        }
    }
}

pub(super) fn align(
    t: &Topology,
    f: &Settings,
    dims: &[Core],
    weights: &[i32],
    fill: &mut [i32],
    bands: &mut [Vec<usize>],
) {
    let rows = bands.len();
    if rows < 2 {
        return;
    }
    let mut labels = vec![rows; dims.len()];
    let mut anchors = fill.to_vec();
    for (row, ids) in bands.iter().enumerate() {
        for &id in ids {
            labels[id] = row;
            anchors[row] -= weights[id];
        }
    }
    let nets = connections(t, f);
    let model = Problem {
        rows,
        anchors,
        cores: dims,
        weights,
        nets: &nets,
        settings: f,
        layers: Layers::new(t, f),
    };
    model.refine(&mut labels);
    fill.copy_from_slice(&model.anchors);
    for row in bands.iter_mut() {
        row.clear()
    }
    for (id, row) in labels.into_iter().enumerate() {
        if row < rows {
            bands[row].push(id);
            fill[row] += weights[id];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn forward_layers_keep_producers_on_the_supply_side() {
        let layers = Layers {
            forward: vec![(0, 1), (1, 2)],
            incoming: BTreeSet::from([0]),
            finished: BTreeSet::from([2]),
            classes: vec![BTreeSet::from([1, 2])],
        };
        let edges = [4, 13, 18];
        assert_eq!(layers.travel(&[1, 0, 0], &edges), 0);
        assert!(layers.travel(&[0, 1, 1], &edges) > layers.travel(&[1, 1, 0], &edges));
        assert_eq!(layers.travel(&[2, 2, 2], &edges), 0);
    }

    #[test]
    fn a_connected_pair_can_trade_places_with_one_wider_block() {
        let job = crate::plan::Job::parse(r#"{"spm":60}"#).unwrap();
        let plan = crate::plan::for_layout(&job).unwrap();
        let mut settings =
            Settings::new(&job, &plan, &crate::synthesis::Graph::default(), 0).unwrap();
        settings.gap = 0;
        let cores = [4, 2, 2, 2, 2, 4].map(|width| Core {
            width,
            height: 4,
            top: 0,
            left: 0,
        });
        let weights = cores.clone().map(|c| c.width);
        let nets = [
            Net {
                pins: BTreeSet::from([0, 5]),
                external: false,
            },
            Net {
                pins: BTreeSet::from([1, 2]),
                external: true,
            },
            Net {
                pins: BTreeSet::from([3, 4]),
                external: true,
            },
        ];
        let problem = Problem {
            rows: 2,
            anchors: vec![0; 2],
            cores: &cores,
            weights: &weights,
            nets: &nets,
            settings: &settings,
            layers: Layers::default(),
        };
        let mut groups = vec![0, 0, 0, 1, 1, 1];
        let initial = problem.cost(&groups).unwrap();
        problem.refine(&mut groups);
        assert!(problem.cost(&groups).unwrap() < initial);
        assert_eq!(groups, [0, 1, 1, 1, 1, 0]);
    }
}
