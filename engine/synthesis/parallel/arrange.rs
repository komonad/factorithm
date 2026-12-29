use super::{
    chain::Chain,
    face::{Center, Pair},
    *,
};
mod feed;
mod wet;

pub(super) struct Floor {
    pub b: Board,
    pub size: P,
    pub links: Vec<fabric::Link>,
    pub details: Value,
}

impl Floor {
    fn new(w: i32, h: i32, details: Value) -> Answer<Self> {
        let size = P(w, h);
        fabric::check_grid(size)?;
        Ok(Self {
            b: Board::default(),
            size,
            links: vec![],
            details,
        })
    }
    fn output(&mut self, p: P, k: &str) -> Answer<()> {
        let exit = P(self.size.0 - 1, p.1);
        require(p.0 < exit.0, "输送带超出边界")?;
        if exit.0 > p.0 + 1 {
            straight(&mut self.b, p.step(E, 1), exit.step(W, 1))?;
        }
        self.b.port(exit, k, true)?;
        Ok(())
    }
}

fn separate(plan: &Plan, job: &Job, op: Recipe) -> Answer<Floor> {
    if let Some(row) =
        Center::derive(plan, op, job.utilization).filter(|_| plan.processes.len() == 2)
    {
        require(plan.inputs_s.contains_key(row.fluid), "缺少流体入口")?;
        let mut floor = Floor::new(row.width() + 5, 18, json!({"opposed":row.columns}))?;
        let b = &mut floor.b;
        let outs = row.draw(b, plan, P(1, 0))?;
        b.port(P(0, 6), row.fluid, false)?;
        let end = outs[1] + P(2, 1);
        face::collector(b, outs, end)?;
        floor.output(end, op.product)?;
        return Ok(floor);
    }
    let row = Pair::derive(op, job.utilization, 1)
        .filter(|_| plan.processes.len() == 1)
        .ok_or("没有可对合的生产面")?;
    let mut floor = Floor::new(row.width() + 6, 14, json!({"paired":row.columns}))?;
    let b = &mut floor.b;
    let ports = row.draw(b, plan, P(4, 0), false)?;
    for (y, item) in [
        (0, row.bulk),
        (1, row.bulk),
        (5, row.mixed[0]),
        (7, row.mixed[1]),
    ] {
        b.port(P(0, y), item, false)?;
    }
    straight(b, P(1, 0), ports.bulk[0].step(W, 1))?;
    straight(b, P(1, 1), P(1, 3))?;
    under(b, P(1, 4), P(1, 8))?;
    path(b, &[P(1, 9), P(1, 13), ports.bulk[1].step(W, 1)], E)?;
    for (y, d) in [(5, S), (7, N)] {
        path(b, &[P(1, y), P(3, y)], d)?;
    }
    b.belt(ports.mixed.step(W, 1), E)?;
    floor.output(ports.out, op.product)?;
    Ok(floor)
}

struct Assembly<'a> {
    direct: Center<'a>,
    shared: Pair<'a>,
    chain: Chain<'a>,
    component: Pair<'a>,
    supply: Recipe<'a>,
    resource: &'a str,
    ingredient: &'a str,
    groups: i32,
    spools: i32,
    producers: i32,
}

impl<'a> Assembly<'a> {
    fn derive(plan: &'a Plan, use_: f64) -> Option<Self> {
        let outputs = plan
            .outputs_s
            .keys()
            .map(|k| Recipe::source(plan, k))
            .collect::<Option<Vec<_>>>()?;
        let direct = outputs
            .iter()
            .find_map(|&r| Center::derive(plan, r, use_))?;
        let shared = outputs.iter().find_map(|&r| Pair::derive(r, use_, 1))?;
        let chain = outputs.iter().find_map(|&r| Chain::derive(plan, r, use_))?;
        let component = Pair::derive(Recipe::source(plan, chain.minor)?, use_, 2)?;
        let common = shared
            .mixed
            .into_iter()
            .find(|k| component.mixed.contains(k))?;
        let supply = Recipe::source(plan, common)?;
        let ([resource], [_]) = supply.inputs()?;
        let ingredient = shared.mixed.into_iter().find(|&k| k != common)?;
        if shared.bulk != chain.first
            || component.bulk != chain.source.product
            || !component.mixed.contains(&chain.middle.product)
            || ![resource, ingredient]
                .into_iter()
                .all(|k| plan.inputs_s.contains_key(k))
        {
            return None;
        }
        let branch = component.station.need(chain.middle.product);
        let groups = ((branch / (2. * chain.middle.capacity() * use_)).max(
            branch * chain.middle.op.inputs[chain.source.product]
                / chain.middle.yield_
                / (3. * chain.source.capacity() * use_),
        ) - EPS)
            .ceil() as i32;
        let spools = (component.station.need(chain.source.product)
            / (2. * chain.source.capacity() * use_)
            - EPS)
            .ceil() as i32;
        let producers = supply.min_width(2, use_);
        Some(Self {
            direct,
            shared,
            chain,
            component,
            supply,
            resource,
            ingredient,
            groups,
            spools,
            producers,
        })
    }
}

/// The two distribution trunks flank a common raw input bundle.
/// Width is the intersection of the lower bounds of all stacked faces.
struct Alignment {
    edge: i32,
    top: i32,
    first: i32,
    branch: i32,
    strand: i32,
    clearance: i32,
    share_inputs: bool,
    side_transfer: bool,
    shared_edge: bool,
}

impl Alignment {
    fn solve(a: &Assembly, wet: &wet::ProcessRows, choice: &Shape) -> Self {
        let packed = a.chain.inset;
        let narrow = choice.inlet == Inlet::Crossed;
        let extra = i32::from(choice.extra_track);
        let first = if narrow {
            3
        } else if packed {
            5 + extra
        } else {
            6 + extra
        };
        let clearance = if packed { 3 } else { 4 };
        let arm = if packed {
            3 + i32::from(choice.shoulder)
        } else {
            5
        };
        let branch = first + if narrow { 1 + extra } else { 2 };
        let strand = branch + 1;
        let side_transfer = choice.side_transfer && narrow;
        let preparation = if side_transfer {
            // The rear face needs a splitter and an isolated lane after its last pickup.
            (first + 7 + 3 * a.producers + 1)
                .max(strand + 6 * a.spools + 6)
                .max(first + 2 + 9 * a.groups)
        } else {
            (strand + (3 * a.spools).max(5) + 3 + 3 * a.producers).max(first + 9 * a.groups)
        };
        let outer = wet
            .width()
            .max(strand + arm + a.component.width() + clearance + a.chain.width())
            .max(preparation + a.direct.width())
            .max(strand + 3 * a.spools + 6 + a.shared.width());
        Self {
            edge: outer,
            top: wet.height() - i32::from(choice.shared_edge),
            shared_edge: choice.shared_edge,
            first,
            branch,
            strand,
            clearance,
            share_inputs: choice.share_inputs && narrow,
            side_transfer,
        }
    }
}

pub(super) fn kinds(plan: &Plan, use_: f64) -> Option<bool> {
    if plan.outputs_s.len() == 1 {
        let step = Recipe::source(plan, plan.outputs_s.first_key_value()?.0)?;
        return (plan.processes.len() == 1 && Pair::derive(step, use_, 1).is_some()
            || plan.processes.len() == 2 && Center::derive(plan, step, use_).is_some())
        .then_some(false);
    }
    let mut a = Assembly::derive(plan, use_)?;
    a.chain.pack(use_);
    Some(!a.chain.single && a.chain.banks == 2)
}

pub(super) fn assemble(job: &Job, plan: &Plan, choice: &Shape) -> Answer<Floor> {
    if let Some((k, _)) = plan
        .outputs_s
        .first_key_value()
        .filter(|_| plan.outputs_s.len() == 1)
    {
        return separate(plan, job, Recipe::source(plan, k).ok_or("产物有多个来源")?);
    }
    let mut a = Assembly::derive(plan, job.utilization).ok_or("无法对合生产面")?;
    let fluids = wet::ProcessRows::derive(plan, &a, job.utilization, choice)?;
    if choice.inlet != Inlet::Separate {
        a.chain.pack(job.utilization);
        a.chain.under_feed = choice.buried_feed && !a.chain.single && a.chain.banks == 2;
    }
    let align = Alignment::solve(&a, &fluids, choice);
    if align.share_inputs {
        a.chain.divide();
    }
    let edge = align.edge;
    let center = P(edge - a.direct.width(), align.top);
    let paired = P(edge + 1 - a.shared.width(), center.1 + 17);
    let last = P(edge - a.chain.width(), paired.1 + 14);
    let mut floor = Floor::new(
        if a.chain.inset {
            (edge + 2).max(fluids.width() + 4) + 2
        } else {
            edge + 6
        },
        last.1 + a.chain.height(),
        json!({
            "direct":a.direct.columns, "shared":a.shared.columns, "cascade":a.chain.group,
            "auxiliary":a.component.columns, "inputs":[a.groups,a.spools,a.producers],
            "headers":fluids.primary.cell.count,"supply_groups":a.chain.banks,
            "paired_inputs":!a.chain.single,"buried_feed":a.chain.under_feed
        }),
    )?;
    let b = &mut floor.b;
    if align.shared_edge {
        fluids.draw(b, plan, &align, center)?;
    }
    let mut direct = a.direct.draw(b, plan, center)?;
    let collector = edge + 1;
    for p in &mut direct {
        if b.get(p.step(E, 2)).is_some() {
            b.belt(p.step(E, 1), S)?;
            *p = p.step(S, 1);
        }
        b.belt(p.step(E, 1), E)?;
    }
    let pair = a.shared.draw(b, plan, paired, false)?;
    let outlet = P(collector + 1, pair.out.1 - 1);
    face::collector(b, direct.map(|p| p.step(E, 1)), outlet)?;
    let (contacts, finish) = a
        .chain
        .draw(b, plan, last, usize::from(choice.reserve_hands))?;
    let supplies = feed::secondary(b, plan, &a, &contacts, &align, center, paired)?;
    feed::distribute(b, plan, &a, &align, &contacts, &pair, supplies)?;
    if !align.shared_edge {
        fluids.draw(b, plan, &align, center)?;
    }
    floor.output(finish, a.chain.product.product)?;
    floor.output(pair.out, a.shared.station.product)?;
    floor.output(outlet, a.direct.product.product)?;
    Ok(floor)
}
