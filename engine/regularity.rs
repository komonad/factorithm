//! Geometric measurements for substation grids and contiguous equipment rows.
//! Coordinates are integer half-tiles, independent of the blueprint origin.

use crate::board::{Board, BEACON, P, POLE};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) mod arms;
mod cover;
mod runs;
mod periods;
pub(crate) use periods::periods;

const REACH: i32 = 2 * 18;
const PITCH: i32 = 2 * 3;

// Each beacon contributes one point for itself. The remaining points are
// ordered pairs on contiguous straight runs, so crossings count only once.
pub(crate) fn run_score(sites: &BTreeSet<P>, pitch: i32) -> (i64, i64) {
    let mut score = sites.len() as i64;
    let mut longest = 0;
    for &p in sites {
        for step in [P(pitch, 0), P(0, pitch)] {
            if sites.contains(&(p - step)) {
                continue;
            }
            let n = 1 + reach(sites, p, step);
            score += n * (n - 1);
            longest = longest.max(n);
        }
    }
    (score, longest)
}

fn reach(sites: &BTreeSet<P>, mut p: P, step: P) -> i64 {
    let mut n = 0;
    while sites.contains(&(p + step)) {
        n += 1;
        p = p + step;
    }
    n
}

/// Marginal score at a single site on the tile grid. Filling a gap
/// connects all pairs across it, including the two new endpoints.
pub(crate) fn join_gain(sites: &BTreeSet<P>, p: P) -> i64 {
    let mut gain = 1;
    for step in [P(3, 0), P(0, 3)] {
        let a = reach(sites, p, step);
        let b = reach(sites, p, P(-step.0, -step.1));
        gain += 2 * (a + b + a * b);
    }
    gain
}

#[derive(Default)]
struct Layout {
    stations: BTreeMap<u64, P>,
    arms: BTreeSet<(P, u8)>,
    long: BTreeSet<P>,
    machines: Vec<(P, P)>,
    beacons: BTreeSet<P>,
    wires: BTreeSet<(u64, u64)>,
}

impl Layout {
    fn arm(&mut self, p: P, name: &str, d: u8) {
        self.arms.insert((p, d));
        if name == crate::inserters::LONG {
            self.long.insert(p);
        }
    }
    fn insert(&mut self, id: u64, name: &str, p: P) {
        match name {
            POLE => {
                self.stations.insert(id, p);
            }
            BEACON => {
                self.beacons.insert(p);
            }
            _ => {}
        }
    }

    fn connect(&mut self, [a, ac, b, bc]: [u64; 4]) {
        if ac == 5
            && bc == 5
            && a != b
            && self.stations.contains_key(&a)
            && self.stations.contains_key(&b)
        {
            self.wires.insert((a.min(b), a.max(b)));
        }
    }

    fn summarize(&self) -> Value {
        let mut columns = BTreeSet::new();
        let mut rows = BTreeSet::new();
        let mut along_x = BTreeSet::new();
        let mut along_y = BTreeSet::new();
        for &p in self.stations.values() {
            columns.insert(p.0);
            rows.insert(p.1);
            along_x.insert(p);
            along_y.insert(P(p.1, p.0));
        }
        let nearby = |axis: &BTreeSet<P>, P(x, y): P| {
            axis.range(P(x, y - REACH)..=P(x, y + REACH))
                .nth(1)
                .is_some()
        };
        let both = along_x
            .iter()
            .filter(|&&p| nearby(&along_x, p) && nearby(&along_y, P(p.1, p.0)))
            .count();
        let straight = self
            .wires
            .iter()
            .filter(|(a, b)| {
                let p = self.stations[a];
                let q = self.stations[b];
                p.0 == q.0 || p.1 == q.1
            })
            .count();

        let mut row = BTreeSet::new();
        let mut centers = 0;
        for &p in &self.beacons {
            let mut interior = false;
            for step in [P(PITCH, 0), P(0, PITCH)] {
                if self.beacons.contains(&(p - step)) && self.beacons.contains(&(p + step)) {
                    row.extend([p - step, p, p + step]);
                    interior = true;
                }
            }
            centers += usize::from(interior);
        }
        let arms = runs::arms(&self.arms);
        let pairs = arms.pairs;
        let machines = runs::machines(self);
        let towers = self
            .beacons
            .iter()
            .map(|&p| (p, P(3, 3)))
            .collect::<Vec<_>>();
        let periodic=periods(&self.beacons);
        let (score, longest) = run_score(&self.beacons, PITCH);
        json!({"arm_pairs":pairs, "unpaired_arms":self.arms.len()-pairs*2,
               "machine_lines":cover::count(&self.machines,3),"beacon_lines":cover::count(&towers,0),
               "substations":self.stations.len(),"two_axes":both,
               "grid_columns":columns.len(),"grid_rows":rows.len(),
               "power_links":self.wires.len(),"axial_links":straight,
               "beacons":self.beacons.len(),"interior":centers,"in_run":row.len(),
               "periodic_centers":periodic.centers,"breaks":periodic.breaks(self.beacons.len()),
               "supported_beacons":periodic.supported,
               "periodic_links":periodic.links,"periodic_sites":periodic.sites,"longest_periodic_run":periodic.longest,
               "run_score":score,"longest_run":longest,
               "machine_run_score":machines.score,"longest_machine_run":machines.longest,
               "arm_run_score":arms.score,"longest_arm_run":arms.longest})
    }
}

/// Recipe identities are available on the planned board, including furnaces
/// whose recipe is selected by their inputs in the game.
pub(crate) fn output_arms(b: &Board) -> (usize, usize) {
    let mut drops = BTreeSet::new();
    for e in &b.entities {
        if e.name.ends_with("inserter") {
            let arm = (e.pos + e.pos + P(1, 1), e.d);
            let reach = if e.name == crate::inserters::LONG {
                2
            } else {
                1
            };
            if b.get(e.pos.step(e.d, reach))
                .is_some_and(|m| !m.recipe.is_empty())
                && b.get(e.pos.step(e.d, -reach))
                    .is_some_and(|t| crate::board::BeltTier::component(&t.name).is_some())
            {
                drops.insert(arm);
            }
        }
    }
    let pairs = runs::arms(&drops).pairs;
    (pairs, drops.len() - 2 * pairs)
}

pub(crate) fn from_board(b: &Board) -> Value {
    let mut layout = Layout::default();
    for (i, e) in b.entities.iter().enumerate() {
        if e.name.ends_with("inserter") {
            layout.arm(e.pos + e.pos + P(1, 1), &e.name, e.d);
        } else if matches!(e.name.as_str(), POLE | BEACON) {
            let (x, y) = e.center();
            layout.insert((i + 1) as u64, &e.name, P((x * 2.) as i32, (y * 2.) as i32));
        } else if !e.recipe.is_empty() || crate::catalog::data().machines.contains_key(&e.name) {
            let (x, y) = e.center();
            layout
                .machines
                .push((P((x * 2.) as i32, (y * 2.) as i32), e.size));
        }
    }
    for &w in &b.wires {
        layout.connect(w.map(|v| v as u64));
    }
    layout.summarize()
}

/// Counts use the normal substation's reach, including on layouts with upgraded poles.
/// Only copper connections explicitly recorded between substations enter the wire counts.
pub fn measure(blueprint: &Value) -> Result<Value, String> {
    let mut layout = Layout::default();
    let entities = blueprint["entities"].as_array().ok_or("缺少蓝图实体数组")?;
    for e in entities {
        let name = e["name"].as_str().ok_or("蓝图实体缺少名称")?;
        let machine = crate::catalog::data().machines.contains_key(name) || e["recipe"].is_string();
        if !matches!(name, POLE | BEACON) && !name.ends_with("inserter") && !machine {
            continue;
        }
        let id = e["entity_number"].as_u64().ok_or("缺少实体编号")?;
        let coord = |key: &str| -> Result<i32, String> {
            let raw = e["position"][key].as_f64().ok_or("缺少实体坐标")? * 2.;
            if raw.fract() != 0. || raw.abs() > (i32::MAX - REACH) as f64 {
                return Err("实体坐标不在半格网格内".into());
            }
            Ok(raw as i32)
        };
        let p = P(coord("x")?, coord("y")?);
        let d = (e["direction"].as_u64().unwrap_or(0) / 4) as u8;
        if name.ends_with("inserter") {
            layout.arm(p, name, d);
        } else if machine {
            layout.machines.push((p, crate::board::dimensions(name, d)));
        }
        layout.insert(id, name, p);
    }
    if let Some(wires) = blueprint.get("wires") {
        for w in wires.as_array().ok_or("导线记录格式错误")? {
            layout.connect(serde_json::from_value(w.clone()).map_err(|_| "导线端点格式错误")?);
        }
    }
    Ok(layout.summarize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_reach_and_deduplication() {
        let mut layout = Layout::default();
        for (i, p) in [P(0, 0), P(36, 0), P(0, -36), P(36, 38)]
            .into_iter()
            .enumerate()
        {
            layout.insert(i as u64 + 1, POLE, p);
        }
        for wire in [
            [1, 5, 2, 5],
            [2, 5, 1, 5],
            [1, 1, 3, 1],
            [2, 5, 3, 5],
            [2, 5, 5, 5],
        ] {
            layout.connect(wire);
        }
        let value = layout.summarize();
        assert_eq!(value["two_axes"], 1);
        assert_eq!(value["power_links"], 2);
        assert_eq!(value["axial_links"], 1);
    }

    #[test]
    fn beacon_cross_has_one_interior_and_five_members() {
        let mut b = Board::default();
        for p in [P(0, 0), P(0, -3), P(0, 3), P(3, 0), P(-3, 0), P(6, 1)] {
            b.beacon(p).unwrap();
        }
        let summary = from_board(&b);
        assert_eq!(summary["interior"], 1);
        assert_eq!(summary["in_run"], 5);
        assert_eq!(summary["run_score"], 3 * 3 + 3 * 3 - 1 + 1);
        assert_eq!(summary["longest_run"], 3);
    }

    #[test]
    fn paired_order_counts_include_bridges_in_both_directions() {
        for d in [crate::board::E, crate::board::S] {
            let p = |i| P(-19, 10).step(d, 3 * i);
            let mut sites = (0..9).filter(|&i| i != 4).map(p).collect::<BTreeSet<_>>();
            assert_eq!(run_score(&sites, 3), (32, 4));
            sites.remove(&p(8));
            assert_eq!(join_gain(&sites, p(4)), 64 - 25);
            sites.insert(p(4));
            assert_eq!(run_score(&sites, 3), (64, 8));
            let mut board = Board::default();
            for &q in &sites {
                board.beacon(q).unwrap();
            }
            assert_eq!(from_board(&board)["run_score"], 64);
        }
    }

    #[test]
    fn aligned_mixed_footprints_count_once_and_require_real_contacts() {
        for reverse in [true, false] {
            let tr = |p: P| if reverse { P(p.1, p.0) } else { p };
            let mut a = Layout::default();
            // A common upper edge spans three different footprint sizes.
            for (x, size) in [(3, 3), (9, 3), (16, 4), (25, 5)] {
                a.machines.push((tr(P(x, size)), P(size, size)));
            }
            assert_eq!(a.summarize()["machine_run_score"], 16);
            a.machines.push((tr(P(35, 3)), P(3, 3)));
            assert_eq!(a.summarize()["machine_run_score"], 17);
            a.arm(tr(P(31, 3)), "inserter", if reverse { 0 } else { 1 });
            assert_eq!(a.summarize()["machine_run_score"], 25);
            assert_eq!(a.summarize()["longest_machine_run"], 5);
        }
    }

    #[test]
    fn arm_runs_require_parallel_service_on_one_face() {
        let mut a = Layout::default();
        for i in 0..8 {
            a.arm(P(1 + 2 * i, 3), "inserter", if i < 4 { 0 } else { 2 });
        }
        assert_eq!(a.summarize()["arm_run_score"], 32);
        assert_eq!(a.summarize()["arm_pairs"], 4);
        a.arms.clear();
        for i in 0..8 {
            a.arm(P(3, 1 + 2 * i), "bulk-inserter", 1);
        }
        let m = a.summarize();
        assert_eq!(m["arm_run_score"], 64);
        assert_eq!(m["longest_arm_run"], 8);
        assert_eq!(m["arm_pairs"], 4);
        a.arm(P(5, 1), "bulk-inserter", 1);
        assert_eq!(a.summarize()["arm_run_score"], 65);
    }

    #[test]
    fn archived_geometry() {
        let v = crate::exchange::decode(include_str!("../docs/figures/compact.txt")).unwrap();
        let summary = measure(&v["blueprint"]).unwrap();
        assert_eq!(summary["axial_links"], 9);
        assert_eq!(summary["power_links"], 74);
        assert_eq!(summary["in_run"], 244);
        assert_eq!(summary["beacons"], 411);
    }
}
