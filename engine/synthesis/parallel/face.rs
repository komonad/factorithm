use super::*;

/// Two large feeds run on the outside. The inner tracks share the
/// low-volume pair of ingredients and collect product in the opposite gap.
pub(super) struct Pair<'a> {
    pub station: Recipe<'a>,
    pub bulk: &'a str,
    pub mixed: [&'a str; 2],
    pub columns: i32,
}

impl<'a> Pair<'a> {
    pub fn derive(station: Recipe<'a>, util: f64, repeat: i32) -> Option<Self> {
        let ([bulk, a, z], []) = station.inputs()?;
        let columns = station.min_width(2 * repeat, util);
        let fraction = repeat as f64;
        let rate = |k: &str| inserters::belt(k).speed(data());
        if station.need(bulk) > 2. * fraction * rate(bulk) + EPS
            || [a, z]
                .iter()
                .any(|k| station.need(k) > fraction * rate(k) * 0.5 + EPS)
            || station.yield_ * station.op.runs_s > fraction * rate(station.product) + EPS
        {
            return None;
        }
        Some(Self {
            station,
            bulk,
            mixed: [a, z],
            columns,
        })
    }

    pub fn width(&self) -> i32 {
        self.columns * 3
    }

    pub fn draw(&self, b: &mut Board, plan: &Plan, corner: P, reversed: bool) -> Answer<PairPorts> {
        self.offset(b, plan, corner, reversed, 0)
    }

    pub fn offset(
        &self,
        b: &mut Board,
        plan: &Plan,
        corner: P,
        reversed: bool,
        shift: i32,
    ) -> Answer<PairPorts> {
        require((0..=1).contains(&shift), "供料面错位超出抓取范围")?;
        let at = |x, y: i32| corner + P(x, if reversed { -y } else { y });
        let d = if reversed { N } else { S };
        let heavy = self.station.need(self.bulk) / (2 * self.columns) as f64;
        let limit = inserters::belt_service(
            "inserter",
            self.bulk,
            true,
            inserters::hand_capacity("inserter"),
        );
        for (y,face,start) in [(1,d,shift),(12,d^2,0)]{
            let centers=(0..self.columns).map(|i|at(start+3*i+1,y)).collect::<Vec<_>>();
            let first=corner.0+start;
            for p in track::pivots(b,&centers,first,first+self.width()-2)?{
                short(b,p,face^2,heavy>limit*0.7)?;
            }
        }
        for x in (0..self.width()).step_by(3) {
            for (y, face) in [(3, d), (10, d ^ 2)] {
                let pos = at(x + 1 + if face == d { shift } else { 0 }, y);
                self.station.place(b, plan, pos, N, false)?;
                let pickup = pos.step(face, 2).step(W, 1);
                let drop = pickup.step(E, 2);
                if face == d {
                    short(b, pickup, face, false)?;
                    long(b, drop, face ^ 2)?;
                } else {
                    long(b, pickup, face)?;
                    short(b, drop, face ^ 2, false)?;
                }
            }
        }
        straight(b, at(shift, 0), at(self.width() - 2 + shift, 0))?;
        for y in [6, 13] {
            straight(b, at(0, y), at(self.width() - 2, y))?;
        }
        straight(b, at(2, 7), at(self.width() - 1 + shift, 7))?;
        Ok(PairPorts {
            bulk: [at(shift, 0), at(0, 13)],
            mixed: at(0, 6),
            out: at(self.width() - 1 + shift, 7),
        })
    }
}

pub(super) struct PairPorts {
    pub bulk: [P; 2],
    pub mixed: P,
    pub out: P,
}

/// A liquid-only intermediate fits between two consumers using the same
/// fluid. A long hand reaches through each header to the adjacent row.
pub(super) struct Center<'a> {
    pub product: Recipe<'a>,
    pub middle: Recipe<'a>,
    pub fluid: &'a str,
    pub columns: i32,
}
impl<'a> Center<'a> {
    pub fn derive(plan: &'a Plan, product: Recipe<'a>, util: f64) -> Option<Self> {
        let ([feed], [fluid]) = product.inputs()?;
        let middle = Recipe::source(plan, feed)?;
        let ([], [other]) = middle.inputs()?;
        let columns = product.min_width(2, util).max(middle.min_width(1, util));
        if other != fluid
            || product.need(feed) / (2 * columns) as f64
                > inserters::throughput(inserters::LONG, "direct") * 0.93
            || product.op.runs_s * product.yield_
                > inserters::belt(product.product).speed(data()) + EPS
        {
            return None;
        }
        Some(Self {
            product,
            middle,
            fluid,
            columns,
        })
    }
    pub fn width(&self) -> i32 {
        self.columns * 3
    }

    pub fn draw(&self, b: &mut Board, plan: &Plan, corner: P) -> Answer<[P; 2]> {
        let width = self.width();
        let mut outs = [P::default(); 2];
        for (index, d) in [N, S].into_iter().enumerate() {
            let center = corner + P(0, 8);
            let edge = center.step(d, 8);
            let y = if d == N { 2 } else { 3 };
            let start = center.step(d, y);
            span(b, self.fluid, start, start.step(E, width - 1))?;
            outs[index] = edge.step(E, width - 1);
            let centers = (0..self.columns)
                .map(|i| edge.step(E, 3 * i + 1))
                .collect::<Vec<_>>();
            let start = [centers[0], edge, edge.step(E, 2)]
                .into_iter()
                .find(|&p| b.get(p).is_none())
                .ok_or("产品端没有抓取格")?;
            let drops = track::service(b, start, outs[index], &centers)?;
            for i in 0..self.columns {
                let mid = center.step(E, 3 * i + 1);
                if index == 0 {
                    self.middle.place(b, plan, mid, N, false)?;
                }
                self.product.place(b, plan, mid.step(d, 5), d ^ 2, false)?;
                short(b, drops[i as usize].step(d, -1), d ^ 2, false)?;
            }
            // Both machines own the full width of the direct transfer.
            // Binding the fluid sockets first removes occupied pivots.
            let pivots=(0..self.columns).map(|i|
                center.step(E,3*i+1).step(d,if d==N{3}else{2})
            ).collect::<Vec<_>>();
            for p in track::pivots(b,&pivots,center.0,center.0+width-1)?{
                long(b,p,d^2)?;
            }
        }
        Ok(outs)
    }
}

pub(super) fn collector(b: &mut Board, [upper, lower]: [P; 2], exit: P) -> Answer<()> {
    require(
        upper.0 == lower.0 && upper.1 < exit.1 && lower.1 < exit.1,
        "收集带缺少合流空间",
    )?;
    let top = upper.step(E, 1);
    let end = P(top.0, exit.1);
    path(b, &[top, end, exit], E)?;
    Ok(())
}
