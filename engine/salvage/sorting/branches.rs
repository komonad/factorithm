//! A filter has two outputs. The consumer may stop taking the selected
//! product while the other output still supplies a different recipe.
use super::*;
use crate::catalog::Rates;
use crate::plan::Process;
use crate::recovery::pairs::Machine;
use crate::salvage::{
    production::{Branch, Network},
    Role,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(in crate::salvage) enum Path {
    Through,
    Overflow,
    Processor,
    Extract,
    Collector,
}

#[derive(Clone, Debug, Serialize)]
pub(in crate::salvage) struct Choice {
    pub item: String,
    pub path: Path,
    pub origins: usize,
    pub displaced: usize,
    pub draw: f64,
    pub spare: f64,
    pub lane_load: f64,
    pub transfer: f64,
}

/// The remaining items use both lanes of the through belt. The selected
/// product rejoins on one lane, so its surplus has to fit that lane alone.
fn lane_load(remaining: &Rates, item: &str) -> f64 {
    (remaining.values().sum::<f64>() + remaining.get(item).copied().unwrap_or_default()) * 0.5
}

fn paths(
    name: &str,
    role: &Role,
    residual: &Rates,
    branch: Option<(&Process, Branch)>,
) -> Vec<Choice> {
    let Role::Tap {
        arrivals_s,
        draw_s,
        hands,
        kind,
        ..
    } = *role
    else {
        return vec![];
    };
    let lane = crate::salvage::production::lane_rate();
    let left = residual.get(name).copied().unwrap_or_default();
    let load = lane_load(residual, name);
    if kind == "filter"
        || draw_s <= EPS
        || left <= EPS
        || load > lane + EPS
        || !crate::inserters::allowed(BULK)
    {
        return vec![];
    }
    let transfer = crate::inserters::transfer(BULK, name, crate::inserters::tiers().primary());
    let mut options = Vec::new();
    let mut admit = |path| {
        options.push(Choice {
            item: name.to_owned(),
            path,
            origins: 1,
            displaced: hands as usize,
            draw: draw_s,
            spare: left,
            lane_load: load / lane,
            transfer,
        })
    };
    // A single normal grab already fits a draw of this size. Moving the
    // processor can still eliminate both a transfer arm and its feed belt.
    if hands != 1 {
        if draw_s <= transfer + EPS && draw_s < arrivals_s * crate::salvage::distribution::MIN_DRAW
        {
            admit(Path::Through)
        }
        // The belt-transfer calibration ends a single loaded lane at
        // pickup. A continuously fed turn can have both lanes available.
        // Record its load relative to that calibration for validation.
        let ceiling = throughput(BULK, "feed-running").min(throughput(BULK, "extract"));
        if left <= ceiling + EPS && transfer > EPS && draw_s <= lane + EPS {
            admit(Path::Overflow)
        }
    }
    if let Some((op, info)) = branch {
        if op.outputs.len() == 1
            && info.sides == 1
            && info.rate + EPS >= draw_s
            && draw_s * op.outputs.values().sum::<f64>() <= lane + EPS
        {
            admit(Path::Processor)
        }
    }
    options
}

mod extraction;

/// Only the origin of the common belt has a free incoming face. A
/// filter there can use both lanes. Intermediate rows keep their arms
/// and can keep passing co-products when the collector backs up.
fn collector(rows: &std::collections::BTreeMap<Vec<usize>, Outlet>, item: &str) -> Option<Choice> {
    if rows.len() < 2 {
        return None;
    }
    let mut draw = 0.;
    let mut peak = 0.;
    let mut displaced = usize::MAX;
    for row in rows.values() {
        let (_, tap, role) = row.sorter.as_ref()?.0.iter().find(|(k, _, _)| k == item)?;
        let Tap::Group(n) = *tap else { return None };
        let Role::Tap {
            arrivals_s, draw_s, ..
        } = **role
        else {
            return None;
        };
        // Any planned surplus needs its own spill route. A filter
        // alone would eventually stop the entire mixed input belt.
        if row.residue.available.get(item).copied().unwrap_or_default() > EPS
            || draw_s <= EPS
            || n < 2
        {
            return None;
        }
        draw += draw_s;
        peak += arrivals_s;
        displaced = displaced.min(n as usize);
    }
    let lane = crate::salvage::production::lane_rate();
    (peak <= lane + EPS).then(|| Choice {
        item: item.into(),
        path: Path::Collector,
        origins: rows.len(),
        displaced,
        draw,
        spare: 0.,
        lane_load: peak / lane,
        transfer: lane,
    })
}

/// Preserve the relative order of neighboring taps when the inlet of
/// a shared belt is selected after its consumer positions are known.
pub(in crate::salvage) fn at_origin(sorter: &Sorter, selections: &Map<Path>) -> Answer<Sorter> {
    let mut result = sorter.clone();
    for (item, path) in selections {
        if *path != Path::Collector {
            continue;
        }
        let (_, tap, role) = result
            .0
            .iter_mut()
            .find(|(k, _, _)| k == item)
            .ok_or_else(|| format!("汇流带起点缺少分拣口 · {item}"))?;
        let Role::Tap {
            kind,
            arrivals_s,
            capture_s,
            hands,
            ..
        } = std::sync::Arc::make_mut(role)
        else {
            return Err("缺少分拣口流量记录".into());
        };
        if !matches!(*tap, Tap::Group(_)) {
            return Err(format!("汇流带起点没有并行取料位 · {item}"));
        }
        *tap = Tap::Drain;
        *kind = "filter";
        *capture_s = *arrivals_s;
        *hands = 0;
    }
    Ok(result)
}

pub(in crate::salvage) fn collectors(
    rows: &std::collections::BTreeMap<Vec<usize>, Outlet>,
    banks: usize,
) -> Vec<Choice> {
    let Some(sorter) = rows
        .first_key_value()
        .and_then(|(_, row)| row.sorter.as_ref())
    else {
        return vec![];
    };
    if rows.len() != banks {
        return vec![];
    }
    sorter
        .0
        .iter()
        .filter_map(|(item, _, _)| collector(rows, item))
        .collect()
}

/// A product shared between rows changes owners as a single decision.
/// Every participating row must support the requested discharge.
pub(in crate::salvage) fn choices(
    rows: &std::collections::BTreeMap<Vec<usize>, Outlet>,
    net: &Network<'_>,
    branches: &[Branch],
    banks: usize,
) -> Vec<Choice> {
    let mut counts = Map::<usize>::new();
    let mut items = std::collections::BTreeMap::<(String, Path), Choice>::new();
    for row in rows.values() {
        let Some(sorter) = &row.sorter else { continue };
        for (name, _, role) in &sorter.0 {
            *counts.entry(name.clone()).or_default() += 1;
            let branch = net
                .branches
                .iter()
                .zip(branches)
                .find_map(|(&(input, op), &facts)| {
                    (input == name
                        && op
                            .outputs
                            .keys()
                            .all(|k| net.factory.inputs_s.contains_key(k)))
                    .then_some((op, facts))
                });
            let take = extraction::contract(name, role, row, net, branches, banks);
            for c in paths(name, role, &row.residue.available, branch)
                .into_iter()
                .chain(take.map(|c| c.choice))
            {
                items
                    .entry((name.clone(), c.path))
                    .and_modify(|q| {
                        q.origins += 1;
                        q.displaced += c.displaced;
                        q.draw += c.draw;
                        q.spare += c.spare;
                        q.lane_load = q.lane_load.max(c.lane_load);
                    })
                    .or_insert(c);
            }
        }
    }
    items
        .into_values()
        .filter(|c| counts[&c.item] == c.origins)
        .chain(collectors(rows, banks))
        .collect()
}

pub(in crate::salvage) fn apply(
    rows: &mut std::collections::BTreeMap<Vec<usize>, Outlet>,
    net: &Network<'_>,
    branches: &[Branch],
    selections: &Map<Path>,
    banks: usize,
) -> Answer<()> {
    let domain = choices(rows, net, branches, banks);
    for (item, path) in selections {
        if !domain.iter().any(|v| v.item == *item && v.path == *path) {
            return Err(format!("分流支路缺少可用的进出料能力 · {item}"));
        }
    }
    for row in rows.values_mut() {
        let mut surcharge = 0.;
        for (item, &path) in selections {
            if path == Path::Extract {
                surcharge += extraction::prepare(row, item, net, branches, banks)?;
            }
        }
        if surcharge > EPS {
            extraction::fit_burst(
                &mut row.residue.peak,
                &row.residue.available,
                2. * crate::salvage::production::lane_rate(),
            )?;
        }
        let Some(sorter) = &mut row.sorter else {
            continue;
        };
        let mut lane = row.residue.available.values().sum::<f64>() * 0.5 + surcharge;
        for (item, kind, role) in &mut sorter.0 {
            let Some(&path) = selections.get(item) else {
                continue;
            };
            if matches!(path, Path::Extract | Path::Collector) {
                continue;
            }
            lane += row.residue.available.get(item).copied().unwrap_or_default() * 0.5;
            let Role::Tap {
                kind: label,
                hands,
                capture_s,
                arrivals_s,
                ..
            } = std::sync::Arc::make_mut(role)
            else {
                return Err("分流支路缺少流量记录".into());
            };
            *kind = Tap::Split(path);
            *hands = 1;
            *capture_s = *arrivals_s;
            *label = match path {
                Path::Extract | Path::Collector => unreachable!(),
                Path::Through => "through",
                Path::Overflow => "overflow",
                Path::Processor => {
                    let (op, branch) = net
                        .branches
                        .iter()
                        .zip(branches)
                        .find_map(|(&(input, op), &facts)| (input == item).then_some((op, facts)))
                        .ok_or("分流口缺少回收工序")?;
                    *hands = branch.contacts;
                    let output = op
                        .outputs
                        .first_key_value()
                        .ok_or("回收配方缺少产物")?
                        .0
                        .clone();
                    sorter.1.insert(
                        item.clone(),
                        Station {
                            op: op.clone(),
                            hands: branch.contacts,
                            output,
                        },
                    );
                    "processor"
                }
            };
        }
        if lane > crate::salvage::production::lane_rate() + EPS {
            return Err("分流余料合并后超过单车道容量".into());
        }
        sorter.0.sort_by_key(|(_, kind, _)| *kind);
    }
    Ok(())
}

/// Fit a recycler to the feed arm drops. Enumerate both chutes on every
/// face and keep the outlet whose next tile is also open.
fn processor(b: &mut Board, op: &Process, lead: P, d: u8, hands: i32, exits: &Map<P>) -> Answer<P> {
    let leads = exits
        .values()
        .map(|p| p.step(d, 1))
        .collect::<BTreeSet<_>>();
    let drops = (0..hands)
        .map(|j| lead.step(E, j).step(d, 2))
        .collect::<BTreeSet<_>>();
    let anchor = *drops.first().ok_or("分流口缺少进料臂")?;
    let mut best = None;
    for dir in 0..4 {
        let sample = Machine::outlets(P::default(), dir)
            .next()
            .ok_or("没有可用的回收机出料方向")?;
        for tile in sample.footprint() {
            for m in Machine::outlets(anchor - tile, dir) {
                let body = m.footprint().collect::<BTreeSet<_>>();
                let out = m.drop_tile();
                let lane_side = |p: P| if d == N { lead.1 - p.1 } else { p.1 - lead.1 };
                let free = |p: &P| {
                    lane_side(*p) >= 2
                        && !leads.contains(p)
                        && b.get(*p).is_none()
                        && !b.reserved.contains(p)
                };
                if !drops.is_subset(&body)
                    || !body.iter().all(free)
                    || !free(&out)
                    || !free(&out.step(d, 1))
                    || body.contains(&out.step(d, 1))
                {
                    continue;
                }
                let depth = body
                    .iter()
                    .map(|p| lane_side(*p))
                    .max()
                    .unwrap()
                    .max(lane_side(out));
                let span = body
                    .iter()
                    .map(|p| (p.0 - lead.0).abs())
                    .max()
                    .unwrap()
                    .max((out.0 - lead.0).abs());
                let key = (depth, span, out.distance(lead), m);
                if best.is_none_or(|v| key < v) {
                    best = Some(key)
                }
            }
        }
    }
    best.ok_or("分流口附近没有可直连的回收机位置")?
        .3
        .process(b, op)
}

pub(super) fn place(
    sorter: &Sorter,
    b: &mut Board,
    p: P,
    d: u8,
    item: &str,
    path: Path,
    role: &std::sync::Arc<Role>,
    exits: &Map<P>,
) -> Answer<(P, String, P)> {
    if path == Path::Extract {
        return extraction::place(sorter, b, p, d, item, role);
    }
    let selector = b.add(
        crate::salvage::junction::SPLITTER,
        p + P(0, i32::from(d == S)),
        E,
        json!({
            "output_priority":if d==N{"left"}else{"right"},
            "filter":{"name":item,"quality":"normal","comparator":"="}
        }),
    )?;
    b.entities[selector].recovery = Some(role.clone());
    let lead = p.step(E, 1).step(d, 1);
    let (output, port, span) = match path {
        Path::Extract | Path::Collector => unreachable!(),
        Path::Overflow => {
            b.belt(lead, d)?;
            let sense = b.belt(lead.step(d, 1), d)?;
            b.tag(lead.step(d, 1), item);
            b.entities[sense].attrs["control_behavior"] =
                json!({"circuit_read_hand_contents":true,"circuit_contents_read_mode":1});
            // One full lane holds four items on a single-layer tile.
            let arm=b.add(BULK,lead.step(E,1),E^2,json!({"control_behavior":{
                "circuit_enabled":true,"circuit_condition":{"first_signal":{"type":"item","name":item},
                    "comparator":">","constant":3}}}))?;
            b.tag(lead.step(E, 1), item);
            b.wire(sense, arm, 1);
            (item.to_owned(), lead.step(d, 2), 3)
        }
        Path::Processor | Path::Through => {
            let (output, port, hands) = if path == Path::Processor {
                let station = sorter.1.get(item).ok_or("分流口缺少回收工序")?;
                let out = processor(b, &station.op, lead, d, station.hands, exits)?;
                (station.output.clone(), out, station.hands)
            } else {
                (item.to_owned(), lead.step(d, 2), 1)
            };
            for j in 0..hands {
                let at = lead.step(E, j);
                b.belt(at, E)?;
                b.tag(at, item);
                b.add(BULK, at.step(d, 1), d ^ 2, json!({}))?;
                b.tag(at.step(d, 1), item);
            }
            (output, port, hands + 1)
        }
    };
    let bend = lead.step(E, span - 1);
    b.tag(lead, item);
    b.belt(bend, d ^ 2)?;
    b.tag(bend, item);
    for x in 1..=span {
        b.belt(p.step(E, x), E)?;
    }
    b.belt(port, d)?;
    b.tag(port, &output);
    Ok((p.step(E, span + 1), output, port))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::for_layout;
    use crate::salvage::sorting::Mode;

    fn load(item: &str, draw: f64, hands: i32) -> Role {
        Role::Tap {
            item: item.into(),
            kind: "parallel",
            draw_s: draw,
            arrivals_s: 8.,
            hands,
            capture_s: 4.,
        }
    }

    #[test]
    fn collector_requires_shared_ownership_and_no_planned_overflow() -> Answer<()> {
        use std::collections::BTreeMap;
        for key in ["stone", "iron-plate", "copper-plate"] {
            let outlet = |available: f64| {
                let mut row = Outlet::new(
                    Rates::from([(key.into(), 1.)]),
                    Rates::from([(key.into(), available)]),
                    true,
                );
                row.divert(Mode::Parallel, key, 0.8, false);
                row
            };
            let mut rows = BTreeMap::from([(vec![0], outlet(0.8))]);
            assert!(collector(&rows, key).is_none());
            rows.insert(vec![1], outlet(0.9));
            assert!(collector(&rows, key).is_none());
            rows.insert(vec![1], outlet(0.8));
            let choice = collector(&rows, key).expect("all of the mean supply has a destination");
            assert_eq!(choice.origins, 2);
            assert!(choice.displaced >= 2);
            let sorter = rows[&vec![0]].sorter.as_ref().unwrap();
            let head = at_origin(sorter, &Map::from([(key.into(), Path::Collector)]))?;
            assert!(matches!(sorter.0[0].1, Tap::Group(_)));
            assert_eq!(head.0[0].1, Tap::Drain);
            let mut board = Board::default();
            let mut out = Map::new();
            head.place(&mut board, P(0, 0), N, &mut out)?;
            assert_eq!(out[key], P(1, -2));
            assert_eq!(
                board
                    .entities
                    .iter()
                    .filter(|e| e.name.ends_with("splitter"))
                    .count(),
                1
            );
            assert!(!board.entities.iter().any(|e| e.stroke().is_some()));
        }
        Ok(())
    }

    #[test]
    fn spare_lane_and_draw_select_the_contact_independently_of_item_name() {
        for name in ["iron-plate", "copper-plate", "stone"] {
            let role = load(name, 2., 2);
            let mut rest = Rates::from([(name.into(), 6.)]);
            let options = paths(name, &role, &rest, None);
            assert!(options.iter().any(|c| c.path == Path::Through));
            assert!(options.iter().any(|c| c.path == Path::Overflow));
            let easy = load(name, 0.1, 1);
            assert!(paths(name, &easy, &rest, None).is_empty());
            rest.insert(
                "coal".into(),
                2. * crate::salvage::production::lane_rate() - 10.,
            );
            assert!(paths(name, &role, &rest, None).is_empty());
        }
    }

    #[test]
    fn the_filter_has_one_open_tail_and_one_owner_on_either_side() -> Answer<()> {
        for d in [N, S] {
            for path in [Path::Through, Path::Overflow] {
                let k = "copper-plate";
                let mut s = Sorter::default();
                s.0.push((
                    k.to_owned(),
                    Tap::Split(path),
                    std::sync::Arc::new(load(k, 2., 1)),
                ));
                let mut outputs = Map::new();
                let mut b = Board::default();
                let end = s.place(&mut b, P(0, 0), d, &mut outputs)?;
                assert_eq!(outputs.len(), 1);
                assert_eq!(b.get(outputs[k]).unwrap().d, d);
                assert_eq!(
                    b.entities
                        .iter()
                        .filter(|e| e.name.ends_with("splitter"))
                        .count(),
                    1
                );
                assert_eq!(b.entities.iter().filter(|e| e.name == BULK).count(), 1);
                assert!(b.get(end).is_none());
                assert!(b.get(outputs[k].step(d, 1)).is_none());
                for x in 1..end.0 {
                    assert_eq!(b.get(P(x, 0)).unwrap().d, E);
                }
                assert_eq!(b.get(P(end.0 - 1, 0).step(d, 1)).unwrap().d, d ^ 2);
                assert_eq!(b.wires.len(), usize::from(path == Path::Overflow));
                let arm = b
                    .entities
                    .iter()
                    .find(|e| e.name == BULK)
                    .unwrap()
                    .stroke()
                    .unwrap();
                assert!(b.get(arm.pickup.tile).unwrap().name.ends_with("belt"));
                assert!(b.get(arm.drop.tile).unwrap().name.ends_with("belt"));
            }
        }
        Ok(())
    }

    #[test]
    fn inline_conversion_exposes_the_product_and_preserves_unused_feed() -> Answer<()> {
        let job = Job::parse(include_str!("../../../examples/fulgora-recovery-1.json"))?;
        let plan = for_layout(&job)?;
        let net = Network::new(&plan)?;
        let branches = net
            .branches
            .iter()
            .map(|(_, op)| Branch::size(op, op.runs_s))
            .collect::<Vec<_>>();
        let &(input, op) = net
            .branches
            .iter()
            .find(|(_, op)| op.outputs.len() == 1)
            .unwrap();
        let output = op.outputs.first_key_value().unwrap().0;
        let rate = op.runs_s;
        let mut lane = Outlet::new(
            Rates::from([(input.into(), rate * 3.)]),
            Rates::from([(input.into(), rate * 2.)]),
            true,
        );
        lane.divert(Mode::Parallel, input, rate, false);
        let mut rows = std::collections::BTreeMap::from([(vec![0], lane)]);
        assert!(apply(
            &mut rows,
            &net,
            &branches,
            &Map::from([("stone".into(), Path::Processor)]),
            1
        )
        .is_err());
        apply(
            &mut rows,
            &net,
            &branches,
            &Map::from([(input.into(), Path::Processor)]),
            1,
        )?;
        let row = rows.first_key_value().unwrap().1;
        assert!((row.residue.available[input] - rate).abs() < EPS);
        for d in [N, S] {
            let mut b = Board::default();
            let mut exits = Map::new();
            row.sorter
                .as_ref()
                .unwrap()
                .place(&mut b, P(0, 0), d, &mut exits)?;
            assert!(exits.contains_key(output) && !exits.contains_key(input));
            let arm = b
                .entities
                .iter()
                .find(|e| e.name == BULK)
                .unwrap()
                .stroke()
                .unwrap();
            let machine = b.get(arm.drop.tile).unwrap();
            assert_eq!(machine.recipe, op.recipe);
            assert_eq!(machine.recycler_drop(), exits[output]);
        }
        Ok(())
    }
}
