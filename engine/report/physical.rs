//! Quantities measured on the realized paths, including occupied tunnel layers.
use super::*;
use std::collections::{BTreeMap, BTreeSet};

fn fed(b: &Board, p: P, d: u8) -> bool {
    b.get(p.step(d, -1)).is_some_and(|e| {
        e.d == d
            && e.attrs["type"] != "input"
            && (e.name.ends_with("belt")
                || e.name.ends_with("splitter")
                || e.name.ends_with("loader"))
    })
}

fn elbow(b: &Board, p: P) -> bool {
    let mut links = [0, 0];
    for d in [N, E, S, W] {
        if b.get(p.step(d, 1)).is_some_and(|e| match e.name.as_str() {
            "pipe" | FLUID => true,
            "pipe-to-ground" => e.d == (d + 2) % 4,
            _ => false,
        }) {
            links[(d % 2) as usize] += 1;
        }
    }
    links == [1, 1]
}

pub(crate) fn transport(b: &Board, m: &mut Value) {
    let (mut belts, mut pipes) = (0, 0);
    let (mut handling, mut buffers, mut surface) = (0, 0, 0);
    let (mut turns, mut bends, mut short, mut shallow) = (0, 0, 0, 0);
    let (mut inline, mut opposing, mut filters) = (0, 0, 0);
    for e in &b.entities {
        let name = e.name.as_str();
        if name.ends_with("belt") {
            surface += e.size.area();
            belts += 1;
            let sides = [1, 3]
                .into_iter()
                .filter(|off| fed(b, e.pos, (e.d + off) % 4))
                .count();
            if name.ends_with("transport-belt") {
                match (sides, fed(b, e.pos, e.d)) {
                    (1, false) => turns += 1,
                    (1, true) => inline += 1,
                    (2, _) => opposing += 1,
                    _ => (),
                }
            } else if name.ends_with("underground-belt") {
                filters += sides;
            }
        } else if name.ends_with("splitter") {
            surface += e.size.area();
            belts += 2;
        } else if matches!(name, "pipe" | "pipe-to-ground" | "overflow-valve" | "pump") {
            surface += e.size.area();
            pipes += e.size.area();
            bends += i32::from(name == "pipe" && elbow(b, e.pos));
        } else if name.ends_with("inserter") || name == HEAT {
            handling += e.size.area();
        } else if name.ends_with("-chest") || name == "storage-tank" {
            buffers += e.size.area();
        }
    }
    for t in &b.tunnels {
        let length = t.a.distance(t.b);
        let hidden = (length - 1).max(0);
        if t.layer == 3 {
            pipes += hidden;
            shallow += i32::from(2 * length < 10);
        } else {
            belts += hidden;
            let tier = b
                .get(t.a)
                .and_then(|e| e.name.strip_suffix("-underground-belt"))
                .unwrap_or("basic");
            short += i32::from(data().belts.get(tier).is_some_and(|r| 2 * length < r.reach));
        }
    }
    m["turns"] = json!(turns + bends);
    m["inline_merges"] = json!(inline);
    m["opposed_merges"] = json!(opposing);
    m["lane_filters"] = json!(filters);
    m["belt_turns"] = json!(turns);
    m["pipe_turns"] = json!(bends);
    m["short_belts"] = json!(short);
    m["short_pipes"] = json!(shallow);
    m["belt_tiles"] = json!(belts);
    m["pipe_tiles"] = json!(pipes);
    m["routing_tiles"] = json!(belts + pipes);
    // Count a tunnel by span, even when its surface footprint is only two ends.
    let logistics = belts + pipes + handling + buffers;
    m["buffer_tiles"] = json!(buffers);
    m["logistics_tiles"] = json!(logistics);
    if let Some(area) = m["area"].as_i64() {
        m["compact"] = json!(area + i64::from(logistics));
        if let Some(used) = m["used"].as_i64() {
            let body = used - i64::from(surface);
            m["non_routing_tiles"] = json!(body);
            m["non_routing_occupancy"] = json!(body as f64 / area.max(1) as f64);
        }
    }
}

// A clear n x n pad at (x,y) covers all n rows of its footprint. Mark
// horizontal intervals with a difference array so overlapping pads count once.
fn pads(b: &Board, lo: P, hi: P, side: i32) -> (usize, usize) {
    let P(w, h) = hi - lo;
    if w < side || h < side {
        return (0, 0);
    }
    let mut heights = vec![0; w as usize];
    let mut delta = vec![0i32; ((w + 1) * h) as usize];
    for y in 0..h {
        let mut run = 0;
        for x in 0..w {
            let height = &mut heights[x as usize];
            *height = if b
                .get(lo + P(x, y))
                .is_some_and(|e| !e.external() && e.name != POWER)
            {
                0
            } else {
                *height + 1
            };
            run = if *height >= side { run + 1 } else { 0 };
            if run >= side {
                for row in y + 1 - side..=y {
                    delta[P(x + 1 - side, row).index(w + 1)] += 1;
                    delta[P(x + 1, row).index(w + 1)] -= 1;
                }
            }
        }
    }
    let (mut total, mut inlet) = (0, 0);
    for line in delta.chunks_exact((w + 1) as usize) {
        let mut n = 0;
        for (x, &d) in line.iter().enumerate() {
            n += d;
            if n > 0 {
                total += 1;
                inlet += usize::from(x < ((w + 2) / 3) as usize);
            }
        }
    }
    (total, inlet)
}

// A row occupies the horizontal interval from the first beacon's left
// edge to the last beacon's right edge, with at most a one-tile gap.
pub(crate) fn parallel(sites: &BTreeSet<P>) -> i32 {
    let mut rows = BTreeMap::<i32, Vec<(i32, i32)>>::new();
    for &P(x, y) in sites {
        let runs = rows.entry(y).or_default();
        if let Some(last) = runs.last_mut().filter(|pair| x - pair.1 <= 2) {
            last.1 = x + 2;
        } else {
            runs.push((x - 1, x + 2));
        }
    }
    let mut overlap = 0;
    for (&y, runs) in &rows {
        for (_, adjacent) in rows.range(y + 3..=y + 5) {
            for &(x, end) in runs {
                for &(u, v) in adjacent {
                    let span = end.min(v) - x.max(u);
                    if span >= 6 {
                        overlap += span;
                    }
                }
            }
        }
    }
    overlap
}

fn beacons(b: &Board, m: &mut Value) {
    let sites = b
        .entities
        .iter()
        .filter(|e| e.name == BEACON)
        .map(|e| e.pos)
        .collect::<BTreeSet<_>>();
    let mut reflected = BTreeSet::new();
    let mut lines = BTreeMap::<P, [bool; 4]>::new();
    let mut contacts = crate::towers::sharing::Contacts::new();
    for e in b
        .entities
        .iter()
        .filter(|e| data().machines.contains_key(&e.name))
    {
        let start = e.pos - P(e.size.0 / 2, e.size.1 / 2);
        let (x, y) = e.center();
        for p in rect(start - P(4, 4), start + e.size + P(4, 4)) {
            if sites.contains(&p) {
                contacts.entry(p).or_default().push(e);
                if crate::towers::reflections(e, p).any(|q| sites.contains(&q)) {
                    reflected.insert(p);
                }
                let r = lines.entry(p).or_default();
                let (dx, dy) = (x - p.0 as f64 - 0.5, y - p.1 as f64 - 0.5);
                r[0] |= dy <= -3.;
                r[1] |= dy >= 3.;
                r[2] |= dx <= -3.;
                r[3] |= dx >= 3.;
            }
        }
    }
    let (mut joins, mut stagger, mut touching) = (0, 0, 0);
    for &p in &sites {
        for distance in 3..=5 {
            for offset in -2..=2 {
                for q in [p + P(distance, offset), p + P(offset, distance)] {
                    if sites.contains(&q) {
                        if offset == 0 {
                            joins += 1;
                            touching += i32::from(distance == 3);
                        } else {
                            stagger += 1;
                        }
                    }
                }
            }
        }
    }
    let bands = crate::towers::sharing::bands(&contacts);
    m["double_beacon_span"] = json!(bands.iter().map(|r| r.span()).sum::<i32>());
    m["double_beacon_score"] = json!(
        bands
            .iter()
            .map(|r| i64::from(r.span()).pow(2))
            .sum::<i64>() as f64
            / 9.
    );
    m["reflected_beacons"] = json!(reflected.len());
    m["beacon_irregularity"] = m["regularity"]["breaks"].clone();
    m["beacon_joins"] = json!(joins);
    m["beacons_in_rows"] = m["regularity"]["in_run"].clone();
    m["beacon_run_score"] = m["regularity"]["run_score"].clone();
    m["longest_beacon_run"] = m["regularity"]["longest_run"].clone();
    m["beacon_touching"] = json!(touching);
    m["beacon_stagger"] = json!(stagger);
    m["beacon_periodic_links"]=m["regularity"]["periodic_links"].clone();
    m["beacon_periodic_sites"]=m["regularity"]["periodic_sites"].clone();
    m["longest_periodic_run"]=m["regularity"]["longest_periodic_run"].clone();
    m["parallel_columns"] = json!(parallel(&sites));
    m["across_rows"] = json!(lines.values().filter(|r| r[0] && r[1]).count());
    m["across_columns"] = json!(lines.values().filter(|r| r[2] && r[3]).count());
}

fn power(b: &Board, m: &mut Value, platform: bool) {
    let mut xs = BTreeSet::new();
    let mut ys = BTreeSet::new();
    let mut poles = 0;
    let mut ports = Vec::new();
    for e in &b.entities {
        if e.name == POLE || e.name.ends_with("electric-pole") {
            xs.insert(e.pos.0);
            ys.insert(e.pos.1);
            poles += 1;
        } else if e.name == "roboport" {
            ports.push(e.pos);
        }
    }
    m["poles"] = json!(poles);
    m["pole_axes"] = json!(xs.len() + ys.len());
    m["pole_columns"] = json!(xs.len());
    m["pole_rows"] = json!(ys.len());
    let (lo, hi) = b.bounds();
    let uncovered = |radius: i32| {
        if ports.is_empty() {
            return (hi - lo).area() as usize;
        }
        rect(lo, hi)
            .filter(|&p| {
                !ports.iter().any(|&q| {
                    let P(x, y) = p - q;
                    (-radius..radius).contains(&x) && (-radius..radius).contains(&y)
                })
            })
            .count()
    };
    m["construction_missing"] = json!(if platform { 0 } else { uncovered(55) });
    m["logistics_missing"] = json!(uncovered(25));
}

pub(super) fn extend(b: &Board, lo: P, hi: P, m: &mut Value, platform: bool) {
    transport(b, m);
    m["manhattan_hull"] = json!(super::hull::area(b, lo, hi));
    let (clear, inlet) = pads(b, lo, hi, 4);
    m["open_area"] = json!(clear);
    m["inlet_open_area"] = json!(inlet);
    let (detours, longest) = detour::measure(b);
    m["belt_backtrack"] = json!(detours);
    m["longest_belt_backtrack"] = json!(longest);
    beacons(b, m);
    power(b, m, platform);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn compact_charges_every_transfer_step_and_ignores_idle_fill() {
        let mut surface = Board::default();
        for x in 0..=6 {
            surface.belt(P(x, 0), E).unwrap();
        }
        surface.belt(P(6, 5), E).unwrap();
        let mut tunnel = Board::default();
        tunnel.underground(P(0, 0), P(6, 0), E, 1).unwrap();
        tunnel.belt(P(6, 5), E).unwrap();
        let before = metrics(&surface);
        let buried = metrics(&tunnel);
        assert_eq!(before["compact"], 42 + 8);
        assert_eq!(before["compact"], buried["compact"]);
        assert_eq!(buried["non_routing_tiles"], 0);
        let mut filled = tunnel.clone();
        filled.add(BEACON, P(3, 3), N, json!({})).unwrap();
        let after = metrics(&filled);
        assert_eq!(after["compact"], buried["compact"]);
        assert!(after["cost_index"].as_f64() > buried["cost_index"].as_f64());
        assert_eq!(after["non_routing_tiles"], 9);
        tunnel.add("steel-chest", P(2, 3), N, json!({})).unwrap();
        tunnel.add(BULK, P(2, 2), S, json!({})).unwrap();
        tunnel.add("storage-tank", P(4, 3), N, json!({})).unwrap();
        let buffered = metrics(&tunnel);
        assert_eq!(buffered["buffer_tiles"], 10);
        assert_eq!(buffered["logistics_tiles"], 19);
        assert_eq!(buffered["compact"], 61);
    }
    #[test]
    fn crossings_on_separate_layers_contribute_to_length() {
        let mut b = Board::default();
        b.underground(P(1, 4), P(6, 4), E, 1).unwrap();
        b.underground(P(3, 3), P(3, 6), S, 3).unwrap();
        let m = metrics(&b);
        assert_eq!(m["belt_tiles"], 6);
        assert_eq!(m["pipe_tiles"], 4);
        assert_eq!(m["routing_tiles"], 10);
        assert_eq!(m["short_belts"], 1);
        assert_eq!(m["short_pipes"], 1);
    }
    #[test]
    fn transport_length_excludes_interfaces_and_counts_inline_equipment() {
        let mut b = Board::default();
        b.add(LOAD, P(0, 1), E, json!({})).unwrap();
        b.add(FLUID, P(0, 5), E, json!({})).unwrap();
        b.add("splitter", P(1, 1), E, json!({})).unwrap();
        b.add("pump", P(2, 5), E, json!({})).unwrap();
        b.add("heat-pipe", P(1, 6), E, json!({})).unwrap();
        let m = metrics(&b);
        assert_eq!(m["belt_tiles"], 2);
        assert_eq!(m["pipe_tiles"], 2);
        assert_eq!(m["routing_tiles"], 4);
        assert_eq!(m["logistics_tiles"], 5);
        assert_eq!(m["non_routing_tiles"], 1);
    }
    #[test]
    fn a_side_feed_is_distinct_from_a_bend() {
        let mut b = Board::default();
        b.belt(P(0, 0), E).unwrap();
        b.belt(P(1, 0), S).unwrap();
        assert_eq!(metrics(&b)["turns"], 1);
        b.belt(P(1, -1), S).unwrap();
        assert_eq!(metrics(&b)["turns"], 0);
        b.pipe(P(3, 0), "water").unwrap();
        b.pipe(P(4, 0), "water").unwrap();
        b.pipe(P(4, 1), "water").unwrap();
        assert_eq!(metrics(&b)["pipe_turns"], 1);
    }
    #[test]
    fn pads_count_the_union_of_buildable_tiles() {
        let mut b = Board::default();
        assert_eq!(pads(&b, P(0, 0), P(6, 5), 4), (30, 10));
        b.belt(P(0, 0), E).unwrap();
        assert_eq!(pads(&b, P(0, 0), P(6, 5), 4), (29, 9));
        b.belt(P(3, 2), E).unwrap();
        assert_eq!(pads(&b, P(0, 0), P(6, 5), 4), (0, 0));
    }
    #[test]
    fn overlapping_rows_can_be_staggered() {
        let sites = [P(1, 1), P(4, 1), P(8, 1), P(2, 5), P(5, 5), P(9, 5)]
            .into_iter()
            .collect();
        assert_eq!(parallel(&sites), 9);
    }
}
