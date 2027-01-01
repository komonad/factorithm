//! Physical separation of working sites. The two-tile perimeter accommodates
//! an arm and a belt. Routing and auxiliary infrastructure never reset depth.
use super::{data, json, rectangle, Board, Entity, Plan, Value, P};
use std::collections::BTreeMap;

/// Each material is counted once per physical inlet, including a belt
/// carrying two distinct materials. A gap separates two consecutive runs.
pub(super) fn inlet_gaps(b: &Board) -> (usize, usize, usize) {
    let mut rows = BTreeMap::<&str, Vec<i32>>::new();
    for (point, key, out) in &b.ports {
        if *out || data().is_fluid(key) {
            continue;
        }
        if let Some(lanes) = b.get(*point).and_then(Entity::lane_items) {
            for item in lanes {
                rows.entry(item).or_default().push(point.1);
            }
        } else {
            for item in key.split('|') {
                rows.entry(item).or_default().push(point.1);
            }
        }
    }
    let mut breaks = 0;
    let mut gaps = 0;
    let mut travel = 0;
    for positions in rows.values_mut() {
        positions.sort_unstable();
        positions.dedup();
        // After subtracting the index, a consecutive interval becomes a
        // single point. Its median minimizes the required lateral travel.
        let mid = positions.len() / 2;
        let origin = positions[mid] - mid as i32;
        travel += positions
            .iter()
            .enumerate()
            .map(|(i, y)| y.abs_diff(origin + i as i32) as usize)
            .sum::<usize>();
        for pair in positions.windows(2) {
            let width = pair[1].abs_diff(pair[0]).saturating_sub(1) as usize;
            breaks += usize::from(width > 0);
            gaps += width;
        }
    }
    (breaks, gaps, travel)
}

#[derive(Default)]
pub(crate) struct Clearance {
    pub tiles: usize,
    pub depth: usize,
    pub largest: i32,
    pub interior: i32,
    pub edge_recess: usize,
    pub edges: [usize; 4],
    pub detached: usize,
    pub corner: P,
    pub size: P,
}

pub(crate) fn clearance(b: &Board, lo: P, hi: P) -> Clearance {
    scan(b, lo, hi, |_, _| {})
}

/// Half-open spans in the production bounding frame, one triple per run.
pub(crate) fn edge_rows(b: &Board, lo: P, hi: P) -> Vec<[usize; 3]> {
    let mut rows = Vec::<[usize; 3]>::new();
    scan(b, lo, hi, |x, y| {
        if let Some(last) = rows.last_mut().filter(|v| v[0] == y && v[2] == x) {
            last[2] += 1;
        } else {
            rows.push([y, x, x + 1]);
        }
    });
    rows
}

fn scan(b: &Board, lo: P, hi: P, record: impl FnMut(usize, usize)) -> Clearance {
    let P(w, h) = hi - lo;
    let mut result = Clearance::default();
    if w <= 0 || h <= 0 {
        return result;
    }
    let stride = w as usize + 2;
    let mut d = vec![w + h + 1; stride * (h as usize + 2)];
    let index = |p: P| ((p.1 - lo.1 + 1) as usize) * stride + (p.0 - lo.0 + 1) as usize;
    let mut sides = vec![(i32::MAX, i32::MIN); h as usize];
    let mut ends = vec![(i32::MAX, i32::MIN); w as usize];
    let mut any = false;
    for e in b
        .entities
        .iter()
        .filter(|e| e.production_site() && !e.external())
    {
        for p in e.tiles().filter(|p| (*p - lo).inside(P(w, h))) {
            d[index(p)] = 0;
            let span = &mut sides[(p.1 - lo.1) as usize];
            *span = (span.0.min(p.0), span.1.max(p.0));
            let span = &mut ends[(p.0 - lo.0) as usize];
            *span = (span.0.min(p.1), span.1.max(p.1));
            any = true;
        }
    }
    if !any {
        return result;
    }
    // Two chamfer sweeps give the exact Chebyshev distance to any footprint.
    for y in 1..=h as usize {
        for i in y * stride + 1..=y * stride + w as usize {
            let j = i - stride;
            d[i] = d[i].min(1 + d[i - 1].min(d[j - 1]).min(d[j]).min(d[j + 1]));
        }
    }
    for y in (1..=h as usize).rev() {
        for i in (y * stride + 1..=y * stride + w as usize).rev() {
            let j = i + stride;
            d[i] = d[i].min(1 + d[i + 1].min(d[j - 1]).min(d[j]).min(d[j + 1]));
            if d[i] > 2 {
                result.tiles += 1;
                result.depth += (d[i] - 2) as usize;
            }
        }
    }
    if result.tiles > 0 {
        result.detached = components(&d, stride);
        (result.edge_recess, result.edges) = perimeter(&d, stride, &sides, &ends, record);
        let (corner, size) = rectangle(lo, hi, |p| d[index(p)] > 2);
        result.largest = size.area();
        // Only production footprints establish the ends of an internal
        // gap. A relay, buffer or beacon cannot close it by itself.
        result.interior = rectangle(lo, hi, |p| {
            let (a, z) = sides[(p.1 - lo.1) as usize];
            let (u, v) = ends[(p.0 - lo.0) as usize];
            d[index(p)] > 2 && ((a < p.0 && p.0 < z) || (u < p.1 && p.1 < v))
        })
        .1
        .area();
        result.corner = corner - lo;
        result.size = size;
    }
    result
}

/// Two sites belong to the same cluster when their two-tile operating
/// margins touch. Count only actual footprints outside the largest cluster.
fn components(distance: &[i32], stride: usize) -> usize {
    let mut seen = vec![false; distance.len()];
    let mut stack = Vec::new();
    let mut total = 0;
    let mut largest = 0;
    for (i, &d) in distance.iter().enumerate() {
        if d != 0 || seen[i] {
            continue;
        }
        let mut count = 0;
        seen[i] = true;
        stack.push(i);
        while let Some(j) = stack.pop() {
            count += usize::from(distance[j] == 0);
            for row in [j - stride, j, j + stride] {
                for k in row - 1..=row + 1 {
                    if distance[k] <= 2 && !seen[k] {
                        seen[k] = true;
                        stack.push(k);
                    }
                }
            }
        }
        largest = largest.max(count);
        total += count;
    }
    total - largest
}

/// For every point along an edge, find the largest square touching
/// that edge and containing the point. A deep narrow aisle contributes
/// only its opening. Every maximal rectangle is swept once.
fn square_depths(heights: &[usize]) -> Vec<usize> {
    let n = heights.len();
    let mut ranges = vec![Vec::new(); n];
    let mut stack = Vec::<(usize, usize)>::new();
    for (i, h) in heights.iter().copied().chain([0]).enumerate() {
        let mut start = i;
        while stack.last().is_some_and(|&(_, z)| z > h) {
            let (left, z) = stack.pop().unwrap();
            ranges[left].push((z.min(i - left), i));
            start = left;
        }
        if h > 0 && stack.last().is_none_or(|&(_, z)| z < h) {
            stack.push((start, h));
        }
    }
    let mut pending = std::collections::BinaryHeap::new();
    ranges
        .into_iter()
        .enumerate()
        .map(|(i, row)| {
            pending.extend(row);
            while pending.peek().is_some_and(|&(_, end)| end <= i) {
                pending.pop();
            }
            pending.peek().map_or(0, |&(z, _)| z)
        })
        .collect()
}

/// Opposite open ends describe a through aisle. Directional counts can
/// overlap at corners, so the aggregate uses their union.
fn perimeter(
    d: &[i32],
    stride: usize,
    rows: &[(i32, i32)],
    cols: &[(i32, i32)],
    mut record: impl FnMut(usize, usize),
) -> (usize, [usize; 4]) {
    let occupied = |&(a, z): &(i32, i32)| a <= z;
    let (x0, x1) = (
        cols.iter().position(occupied).unwrap(),
        cols.iter().rposition(occupied).unwrap(),
    );
    let (y0, y1) = (
        rows.iter().position(occupied).unwrap(),
        rows.iter().rposition(occupied).unwrap(),
    );
    let mut horizontal = vec![(usize::MAX, 0); rows.len()];
    let mut vertical = vec![(usize::MAX, 0); cols.len()];
    let at = |x, y| (y + 1) * stride + x + 1;
    for y in y0..=y1 {
        for x in x0..=x1 {
            if d[at(x, y)] <= 2 {
                horizontal[y].0 = horizontal[y].0.min(x);
                horizontal[y].1 = x;
                vertical[x].0 = vertical[x].0.min(y);
                vertical[x].1 = y;
            }
        }
    }
    let caps = |pairs: &[(usize, usize)], lo, hi| {
        let mut front = Vec::new();
        let mut back = Vec::new();
        for &(a, z) in pairs {
            front.push(if a <= z { a - lo } else { 0 });
            back.push(if a <= z { hi - z } else { 0 });
        }
        (square_depths(&front), square_depths(&back))
    };
    let (north, south) = caps(&vertical, y0, y1);
    let (west, east) = caps(&horizontal, x0, x1);
    // A continuous operating strip has the same depth along most of an
    // edge. Measure only the extra setback from that edge's median line.
    let baseline = |profile: &[usize]| {
        let mut sorted = profile.to_vec();
        let middle = (sorted.len() - 1) / 2;
        *sorted.select_nth_unstable(middle).1
    };
    let t = baseline(&north[x0..=x1]);
    let b = baseline(&south[x0..=x1]);
    let l = baseline(&west[y0..=y1]);
    let r = baseline(&east[y0..=y1]);
    let mut exposed = [0; 4];
    let mut union = 0;
    for y in y0..=y1 {
        for x in x0..=x1 {
            let hits = [
                (t..north[x]).contains(&(y - y0)),
                (r..east[y]).contains(&(x1 - x)),
                (b..south[x]).contains(&(y1 - y)),
                (l..west[y]).contains(&(x - x0)),
            ];
            if hits.contains(&true) {
                union += 1;
                record(x, y);
            }
            for (n, hit) in exposed.iter_mut().zip(hits) {
                *n += usize::from(hit);
            }
        }
    }
    (union, exposed)
}

pub(super) fn measure(b: &Board, lo: P, hi: P, m: &mut Value) {
    let gap = clearance(b, lo, hi);
    m["remote_tiles"] = json!(gap.tiles);
    m["remote_depth"] = json!(gap.depth);
    m["largest_remote_area"] = json!(gap.largest);
    m["production_gap"] = json!(gap.interior);
    m["edge_recess_tiles"] = json!(gap.edge_recess);
    m["edge_recess_by_side"] = json!(gap.edges);
    m["detached_site_tiles"] = json!(gap.detached);
    m["remote_rectangle"] = json!([gap.corner.0, gap.corner.1, gap.size.0, gap.size.1]);
}

#[derive(Default)]
struct Ends<'a> {
    supply: Vec<&'a Entity>,
    demand: Vec<&'a Entity>,
}

fn separation(a: &Entity, b: &Entity) -> i32 {
    let axis = |x: i32, n: i32, y: i32, m: i32| {
        let x = x - n / 2;
        let y = y - m / 2;
        (x - y - m).max(y - x - n).max(0)
    };
    axis(a.pos.0, a.size.0, b.pos.0, b.size.0) + axis(a.pos.1, a.size.1, b.pos.1, b.size.1)
}

impl Ends<'_> {
    /// Each endpoint needs at least one counterpart. A shared trunk may
    /// serve multiple endpoints, so this measures separation, not wire length.
    fn span(&self) -> (i64, i32, usize, [P; 2]) {
        let mut sum = 0i64;
        let mut longest = -1;
        let mut endpoints = [P::default(); 2];
        let mut count = 0;
        for (side, (ends, others)) in [(&self.supply, &self.demand), (&self.demand, &self.supply)]
            .into_iter()
            .enumerate()
        {
            for &a in ends {
                let Some((d, z)) = others
                    .iter()
                    .filter(|&&z| z.pos != a.pos)
                    .map(|z| (separation(a, z), z.pos))
                    .min()
                else {
                    continue;
                };
                sum += i64::from(d);
                if d > longest {
                    longest = d;
                    endpoints[side] = a.pos;
                    endpoints[1 - side] = z;
                }
                count += 1;
            }
        }
        (sum, longest, count, endpoints)
    }
}

fn measure_nets(b: &Board, extra: BTreeMap<&str, (Vec<&str>, Vec<&str>)>, m: &mut Value) {
    let mut nets = BTreeMap::<&str, Ends>::new();
    for e in &b.entities {
        if e.external() {
            continue;
        }
        if let Some((inputs, outputs)) = e.attrs["tags"]["factorithm_node"]
            .as_str()
            .and_then(|id| extra.get(id))
        {
            for &k in inputs {
                nets.entry(k).or_default().demand.push(e);
            }
            for &k in outputs {
                nets.entry(k).or_default().supply.push(e);
            }
        } else if let Some(recipe) = data().recipes.get(&e.recipe) {
            for (k, _) in &recipe.inputs {
                nets.entry(k).or_default().demand.push(e);
            }
            for (k, _) in &recipe.outputs {
                nets.entry(k).or_default().supply.push(e);
            }
        }
    }
    let mut total = 0i64;
    let mut max = 0;
    let mut count = 0;
    let mut spans = Vec::new();
    for (name, net) in nets {
        if crate::plan::nodes::utility(name) || net.supply.is_empty() || net.demand.is_empty() {
            continue;
        }
        let (sum, longest, n, endpoints) = net.span();
        if n == 0 {
            continue;
        }
        total += sum;
        max = max.max(longest);
        count += n;
        spans.push((longest, sum, name, endpoints));
    }
    spans.sort_unstable_by(|a, b| b.cmp(a));
    m["process_span"] = json!(0.5 * total as f64);
    m["max_process_gap"] = json!(max);
    m["mean_process_gap"] = json!(total as f64 / count.max(1) as f64);
    m["distant_processes"] = json!(spans
        .into_iter()
        .take(5)
        .map(|(d, _, k, [a, z])| (k, d, b.occ[&a], b.occ[&z]))
        .collect::<Vec<_>>());
}

pub(crate) fn flows(b: &Board, p: &Plan, m: &mut Value) {
    if p.nodes.iter().any(|n| n.details["deposit"].is_string()) {
        if let Ok(fields) = crate::plan::nodes::fields::planned(b, p) {
            m["mining_exclusions"] = json!(fields.exclusions);
        }
    }
    let extra = p
        .nodes
        .iter()
        .map(|n| {
            (
                n.id.as_str(),
                (
                    n.inputs_s.keys().map(String::as_str).collect(),
                    n.outputs_s.keys().map(String::as_str).collect(),
                ),
            )
        })
        .collect();
    measure_nets(b, extra, m)
}

pub(crate) fn archived(b: &Board, layout: &Value, m: &mut Value) {
    fn names(row: &Value) -> Vec<&str> {
        row.as_object()
            .into_iter()
            .flat_map(|v| v.keys().map(String::as_str))
            .collect()
    }
    if let Some(groups) = layout["nodes"].as_array() {
        if let Ok(fields) = crate::plan::nodes::fields::allocate(b, |e| {
            let id = e.attrs["tags"]["factorithm_node"].as_str()?;
            groups.iter().find(|n| n["id"] == id)?["details"]["deposit"].as_str()
        }) {
            m["mining_exclusions"] = json!(fields.exclusions);
        }
    }
    let extra = layout["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|n| {
            Some((
                n["id"].as_str()?,
                (names(&n["inputs_s"]), names(&n["outputs_s"])),
            ))
        })
        .collect();
    measure_nets(b, extra, m)
}

#[derive(serde::Serialize)]
pub(super) struct Terms {
    footprint: f64,
    outline: f64,
    alignment: f64,
    terrain: f64,
    handling: f64,
    intake: f64,
    separation: f64,
    clearance: f64,
    receiver_gaps: f64,
    interior: f64,
    equipment_clearance: f64,
    return_routes: f64,
    edge_recess: f64,
    route_gaps: f64,
    detached: f64,
    row_mismatch: f64,
    beacon_disorder: f64,
    pattern: f64,
    construction: f64,
    reserve: f64,
}

impl Terms {
    pub(super) fn total(&self) -> f64 {
        self.footprint
            + self.outline
            + self.alignment
            + self.terrain
            + self.handling
            + self.intake
            + self.separation
            + self.clearance
            + self.receiver_gaps
            + self.interior
            + self.equipment_clearance
            + self.return_routes
            + self.edge_recess
            + self.route_gaps
            + self.detached
            + self.row_mismatch
            + self.beacon_disorder
            + self.pattern
            + self.construction
            + self.reserve
    }
}

/// All spatial terms use tiles. If a remote tile is d layers past the
/// working perimeter on average, charge d/(1+d) of the remote area.
/// The penalty grows with depth and cannot exceed the affected footprint.
pub(super) fn terms(m: &Value) -> Terms {
    let get = |key: &str| m[key].as_f64().unwrap_or(0.);
    let idle = get("remote_tiles");
    let depth = get("remote_depth");
    let aligned = get("alignment");
    let credit = if aligned <= 10. {
        aligned
    } else {
        20. - 100. / aligned
    };
    // Area plus squared half-difference equals squared mean side.
    // Shortening either side always improves this term, including on strips.
    let delta = (get("width") - get("height")) * 0.5;
    Terms {
        footprint: get("area"),
        outline: delta * delta,
        alignment: -0.01 * get("area") * credit,
        terrain: get("mining_exclusions"),
        handling: m["logistics_tiles"]
            .as_f64()
            .unwrap_or_else(|| get("routing_tiles") + get("arms")),
        intake: get("input_gather_length"),
        separation: get("process_span"),
        clearance: idle * depth / (idle + depth).max(1.),
        receiver_gaps: get("receiver_gap_tiles"),
        interior: get("production_gap"),
        equipment_clearance: m["production_clearance_3"].as_f64()
            .unwrap_or_else(|| get("site_gap_tiles")) + get("site_gap_depth")
            + get("largest_site_gap").max(get("largest_remote_area")),
        return_routes: get("belt_backtrack"),
        edge_recess: get("edge_recess_tiles"),
        route_gaps: get("route_gap_tiles")+get("longest_route_gap"),
        detached: get("detached_site_tiles"),
        row_mismatch: get("row_mismatch_tiles"),
        // A missing continuation occupies a 3×3 pad. A skewed pair
        // exposes a strip with the width of its transverse offset.
        beacon_disorder: get("beacon_disorder_area"),
        pattern: get("pattern_loss")
            + get("repeat_loss").min(m["mirror_loss"].as_f64().unwrap_or(f64::INFINITY)),
        construction: 0.009 * get("cost_index"),
        reserve: get("reserve_cost"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{E, N, POLE};
    use crate::report::{metrics, score};

    fn add(b: &mut Board, x: i32, y: i32) {
        b.add("assembling-machine-2", P(x, y), N, json!({}))
            .unwrap();
    }

    #[test]
    fn mixed_inputs_count_each_material_in_its_own_interval() {
        let mut b = Board::default();
        b.ports.extend([
            (P(0, 2), "iron-plate|copper-plate".into(), false),
            (P(0, 1), "iron-plate".into(), false),
            (P(0, 4), "iron-plate".into(), false),
            (P(0, 5), "copper-plate".into(), false),
            (P(10, 3), "iron-plate".into(), true),
        ]);
        assert_eq!(inlet_gaps(&b), (2, 3, 3));
        b.ports[2].0 .1 = 3;
        b.ports[3].0 .1 = 1;
        assert_eq!(inlet_gaps(&b), (0, 0, 0));
    }

    #[test]
    fn consecutive_ports_minimize_travel_on_both_lanes() {
        let mut b = Board::default();
        for y in [1, 2, 7, 8] {
            b.port(P(0, y), "iron-plate|copper-plate", false).unwrap();
        }
        assert_eq!(inlet_gaps(&b), (2, 8, 16));
    }

    fn rank(m: &Value) -> f64 {
        score(m, "balanced").unwrap()
    }

    #[test]
    fn moving_a_consumer_away_from_its_source_changes_cost_at_fixed_density() {
        let mut b = Board::default();
        for x in [0, 5, 15] {
            add(&mut b, x, 0);
        }
        let roles = json!({"nodes":[
            {"id":"a","outputs_s":{"iron-plate":2.}},
            {"id":"b","inputs_s":{"iron-plate":2.}}
        ]});
        let measure = |b: &mut Board, id: usize| {
            b.entities[0].attrs["tags"] = json!({"factorithm_node":"a"});
            b.entities[id].attrs["tags"] = json!({"factorithm_node":"b"});
            let mut m = metrics(b);
            archived(b, &roles, &mut m);
            m
        };
        let near = measure(&mut b.clone(), 1);
        let far = measure(&mut b, 2);
        for k in [
            "area",
            "logistics_tiles",
            "pattern_score",
            "remote_depth",
            "pattern_loss",
        ] {
            assert_eq!(near[k], far[k]);
        }
        assert_eq!(near["max_process_gap"], 2);
        assert_eq!(far["max_process_gap"], 12);
        assert_eq!(near["process_span"], 2.);
        assert_eq!(rank(&far) - rank(&near), 10.);
    }

    #[test]
    fn a_routed_corner_is_still_remote_from_production() {
        let mut b = Board::default();
        for (x, y) in [(0, 0), (0, 10), (12, 10)] {
            add(&mut b, x, y);
        }
        let before = metrics(&b);
        for x in 3..=12 {
            b.belt(P(x, 0), E).unwrap();
        }
        b.add(POLE, P(10, 4), N, json!({})).unwrap();
        let filled = metrics(&b);
        assert_eq!(filled["area"], before["area"]);
        assert!(filled["occupancy"].as_f64() > before["occupancy"].as_f64());
        for k in [
            "remote_tiles",
            "remote_depth",
            "largest_remote_area",
            "pattern_loss",
        ] {
            assert_eq!(filled[k], before[k]);
        }
        assert!(rank(&filled) > rank(&before));
        assert!(filled["largest_remote_area"].as_i64().unwrap() >= 60);
    }

    #[test]
    fn boundary_squares_match_exhaustive_windows_and_clip_narrow_aisles() {
        for mut code in 0..4096 {
            let heights = [(); 6].map(|_| {
                let h = code % 4;
                code /= 4;
                h
            });
            let mut expected = [0; 6];
            for i in 0..heights.len() {
                for z in i + 1..=heights.len() {
                    let side = (z - i).min(*heights[i..z].iter().min().unwrap());
                    for value in &mut expected[i..z] {
                        *value = side.max(*value);
                    }
                }
            }
            assert_eq!(square_depths(&heights), expected);
        }
        assert_eq!(square_depths(&[0, 130, 130, 130, 0]), [0, 3, 3, 3, 0]);
    }

    #[test]
    fn a_setback_has_the_same_cost_on_every_side() {
        let mut b = Board::default();
        for x in [0, 5, 10, 15, 20] {
            add(&mut b, x, 6);
        }
        for x in [5, 10, 15] {
            add(&mut b, x, 0);
        }
        let m = metrics(&b);
        let area = m["edge_recess_tiles"].as_u64().unwrap();
        assert!(area > 0);
        let mut edges: [usize; 4] =
            serde_json::from_value(m["edge_recess_by_side"].clone()).unwrap();
        assert!(edges[0] > 0);
        assert_eq!(edges[2], 0);
        assert_eq!(edges[1], edges[3]);
        assert!(edges.iter().all(|&n| n as u64 <= area));
        assert!(area < edges.iter().sum::<usize>() as u64);
        let (lo, hi) = b.bounds();
        let spans = edge_rows(&b, lo, hi);
        assert_eq!(
            spans.iter().map(|p| p[2] - p[1]).sum::<usize>() as u64,
            area
        );
        assert_eq!(m["detached_site_tiles"], 0);
        for _ in 0..4 {
            b.rotate_cw();
            let rotated = metrics(&b);
            edges.rotate_right(1);
            assert_eq!(rotated["edge_recess_by_side"], json!(edges));
            assert_eq!(rotated["edge_recess_tiles"], area);
            assert_eq!(rotated["detached_site_tiles"], 0);
        }
        for x in [0, 20] {
            add(&mut b, x, 0);
        }
        assert_eq!(metrics(&b)["edge_recess_tiles"], 0);
    }

    #[test]
    fn neighbours_on_an_island_do_not_hide_its_distance_to_the_main_group() {
        let mut b = Board::default();
        for x in [0, 5, 10, 23, 28] {
            add(&mut b, x, 0);
        }
        let before = metrics(&b);
        assert_eq!(before["detached_site_tiles"], 18);
        assert_eq!(before["edge_recess_tiles"], 0);
        b.beacon(P(15, 0)).unwrap();
        b.add("steel-chest", P(20, 0), N, json!({})).unwrap();
        let after = metrics(&b);
        assert_eq!(after["detached_site_tiles"], before["detached_site_tiles"]);
        assert_eq!(after["edge_recess_tiles"], before["edge_recess_tiles"]);
    }

    #[test]
    fn equal_pitch_wins_inside_the_same_bounds() {
        let row = |x| {
            let mut b = Board::default();
            for a in [0, x, 10] {
                add(&mut b, a, 1);
            }
            metrics(&b)
        };
        let even = row(5);
        let uneven = row(4);
        for k in ["area", "cost_index", "remote_depth", "routing_tiles"] {
            assert_eq!(even[k], uneven[k]);
        }
        assert_eq!(even["pattern_loss"], 0.);
        assert!(rank(&even) < rank(&uneven));
    }

    #[test]
    fn towers_and_empty_chests_cannot_disguise_an_isolated_site() {
        let mut b = Board::default();
        for x in [1, 19] {
            add(&mut b, x, 1);
        }
        let a = metrics(&b);
        b.beacon(P(7, 1)).unwrap();
        b.add("steel-chest", P(14, 1), N, json!({})).unwrap();
        let z = metrics(&b);
        assert_eq!(a["remote_depth"], z["remote_depth"]);
        assert_eq!(a["production_gap"], z["production_gap"]);
        assert!(a["production_gap"].as_i64().unwrap() > 0);
        assert_eq!(a["pattern_loss"], z["pattern_loss"]);
        assert!(rank(&a) < rank(&z));
    }

    #[test]
    fn moving_a_transport_edge_reveals_clearance_beyond_the_equipment_hull() {
        let mut near = Board::default();
        add(&mut near, 1, 1);
        add(&mut near, 1, 6);
        near.belt(P(4, 3), E).unwrap();
        let mut far = near.clone();
        far.belt(P(8, 3), E).unwrap();
        let a = metrics(&near);
        let b = metrics(&far);
        assert_eq!(a["site_gap_tiles"], b["site_gap_tiles"]);
        assert_eq!(b["production_clearance_3"], 4 * 6);
        assert_eq!(a["production_clearance_3"], 0);
        far.belt(P(6, 5), E).unwrap();
        let c = metrics(&far);
        assert_eq!(c["production_clearance_3"], b["production_clearance_3"]);
        assert!(rank(&c) >= rank(&b));
    }

    #[test]
    fn grade_independent_geometry_includes_the_entire_device_footprint() {
        let mut b = Board::default();
        for x in [0, 13] {
            b.add(
                "rocket-silo",
                P(x, 0),
                N,
                json!({"tags":{"factorithm_node":"sink"}}),
            )
            .unwrap();
        }
        let mut m = metrics(&b);
        assert_eq!(m["machine_tiles"], 162);
        assert_eq!(m["remote_tiles"], 0);
        assert_eq!(m["pattern_opportunity"], 162);
        assert_eq!(m["axis_coverage"], 100.);
        b.add(
            "big-mining-drill",
            P(-15, 8),
            E,
            json!({"tags":{"factorithm_node":"mine"}}),
        )
        .unwrap();
        m = metrics(&b);
        for _ in 0..4 {
            b.rotate_cw();
            let rotated = metrics(&b);
            for k in [
                "remote_depth",
                "remote_tiles",
                "largest_remote_area",
                "pattern_loss",
                "machine_tiles",
            ] {
                assert_eq!(m[k], rotated[k]);
            }
            assert_eq!(rank(&m), rank(&rotated));
        }
    }

    #[test]
    fn all_orientations_and_clipped_envelopes_match_explicit_distance() {
        let mut b = Board::default();
        for (x, y) in [(3, 8), (4, -5), (4, 0), (12, 4), (22, 6)] {
            add(&mut b, x, y);
        }
        for _ in 0..4 {
            for (lo, hi) in [(P(-27, -25), P(27, 25)), (P(-8, -7), P(9, 14))] {
                let points = b
                    .entities
                    .iter()
                    .flat_map(Entity::tiles)
                    .filter(|&p| (p - lo).inside(hi - lo))
                    .collect::<Vec<_>>();
                let mut cost = 0usize;
                for x in lo.0..hi.0 {
                    for y in lo.1..hi.1 {
                        let d = points
                            .iter()
                            .map(|&P(i, j)| (x - i).abs().max((y - j).abs()))
                            .min()
                            .unwrap();
                        cost += (d - 2).max(0) as usize;
                    }
                }
                assert_eq!(clearance(&b, lo, hi).depth, cost);
            }
            b.rotate_cw();
        }
    }

    #[test]
    fn envelope_prefers_compact_shapes_without_rewarding_empty_padding() {
        let price = |w: i32, h: i32| terms(&json!({"width":w,"height":h,"area":w*h})).total();
        assert!(price(30, 40) < price(15, 80));
        assert_eq!(price(30, 40), price(40, 30));
        for w in 1..64 {
            assert!(price(w, 120) < price(w + 1, 120));
        }
    }

    #[test]
    fn concentrated_void_has_a_higher_charge_for_the_same_remote_area() {
        let shallow = json!({"remote_depth":20,"remote_tiles":20});
        let deep = json!({"remote_depth":45,"remote_tiles":20});
        assert!(terms(&shallow).clearance < terms(&deep).clearance);
        assert!(terms(&deep).clearance < 20.);
    }
}
