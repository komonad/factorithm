//! Three consecutive production rows share the two transfer faces.
//! An even terminal count lets each opposing pair share a fluid socket.
use super::*;

pub(super) struct Chain<'a> {
    pub product: Recipe<'a>,
    pub middle: Recipe<'a>,
    pub source: Recipe<'a>,
    pub minor: &'a str,
    pub fluid: &'a str,
    pub first: &'a str,
    pub second: &'a str,
    pub group: i32,
    pub banks: i32,
    pub inset: bool,
    pub single: bool,
    pub under_feed: bool,
    pub cut: Option<i32>,
}

#[derive(Debug)]
pub(super) struct Ports {
    pub source: Vec<P>,
    pub middle: P,
    pub minor: P,
    pub out: P,
}

impl<'a> Chain<'a> {
    pub fn derive(plan: &'a Plan, product: Recipe<'a>, util: f64) -> Option<Self> {
        let ([major, minor], [fluid]) = product.inputs()?;
        let middle = Recipe::source(plan, major)?;
        let ([component, second], []) = middle.inputs()?;
        let source = Recipe::source(plan, component)?;
        let ([first], []) = source.inputs()?;
        if ![first, second]
            .iter()
            .all(|&k| plan.inputs_s.contains_key(k))
        {
            return None;
        }
        let second_rate = product.need(major) / middle.yield_;
        let first_rate = second_rate * middle.op.inputs[component] / source.yield_;
        let group = (1..=20).find(|&i| {
            product.min_width(4, util) <= i
                && middle.op.capacity(0) * util * (4 * i) as f64 + EPS >= second_rate
                && source.op.capacity(0) * util * (4 * (i + 1)) as f64 + EPS >= first_rate
        })?;
        if first_rate * source.op.inputs[first] > 4. * inserters::belt(first).speed(data()) + EPS
            || second_rate * middle.op.inputs[second]
                > 2. * inserters::belt(second).speed(data()) + EPS
            || product.need(minor) > inserters::belt(minor).speed(data()) + EPS
            || product.op.runs_s * product.yield_
                > inserters::belt(product.product).speed(data()) + EPS
        {
            return None;
        }
        Some(Self {
            product,
            middle,
            source,
            minor,
            fluid,
            first,
            second,
            group,
            banks: 2,
            inset: false,
            single: false,
            under_feed: false,
            cut: None,
        })
    }

    pub fn width(&self) -> i32 {
        ((2 * self.group + self.banks) * 3).max(self.group * 7)
    }

    pub fn raw(&self) -> (f64, f64) {
        let mid = self.product.need(self.middle.product) / self.middle.yield_;
        let first = mid * self.middle.op.inputs[self.source.product] / self.source.yield_;
        (
            first * self.source.op.inputs[self.first],
            mid * self.middle.op.inputs[self.second],
        )
    }

    /// The two outer feeds are independent. Their inner neighbours can
    /// share a splitter when the sum of both tails fits on one belt.
    pub fn divide(&mut self) {
        if self.single || self.banks != 2 {
            return;
        }
        let rate = self.raw().0;
        let capacity = inserters::belt(self.first).speed(data());
        let count = 2 * self.group + self.banks;
        let per = rate / (2 * count) as f64;
        self.cut = (count / 2..count).find(|&cut| {
            per * cut as f64 <= capacity + EPS && 2. * per * (count - cut) as f64 <= capacity + EPS
        });
    }

    pub fn pack(&mut self, utilization: f64) {
        let middle = self.product.need(self.middle.product) / self.middle.yield_;
        let runs = middle * self.middle.op.inputs[self.source.product] / self.source.yield_;
        if self.source.op.capacity(0) * utilization * (2 * (2 * self.group + 1)) as f64 + EPS
            >= runs
        {
            self.banks = 1;
            if self.columns().is_none() {
                self.banks = 2;
            }
        }
        self.single = runs * self.source.op.inputs[self.first]
            <= 2. * inserters::belt(self.first).speed(data()) + EPS;
        self.inset = true;
    }

    pub fn height(&self) -> i32 {
        35 - 2 * i32::from(self.single || self.under_feed)
    }
    fn terminal(&self, j: i32) -> i32 {
        let offset = (self.width() - 7 * self.group) / 2;
        offset + 7 * (j / 2) + 4 * (j % 2)
    }

    /// A sparse middle machine intersects two consecutive supply machines.
    /// Nondecreasing displacements keep both transfer arms on the assigned
    /// producers and leave an overlapping column on the opposite face.
    fn columns(&self) -> Option<Vec<i32>> {
        let mut ans = vec![];
        let n = 2 * self.group / self.banks;
        for batch in 0..self.banks {
            let offset = batch * (self.width() - 3 * (n + 1));
            let choice = (0..=n)
                .filter_map(|cut| {
                    let start = (0..n)
                        .map(|i| offset + 3 * i + 1 + i32::from(i >= cut))
                        .collect::<Vec<_>>();
                    let gaps = start
                        .iter()
                        .enumerate()
                        .map(|(i, &x)| (x - self.terminal(batch * n + i as i32)).abs())
                        .collect::<Vec<_>>();
                    let far = *gaps.iter().max()?;
                    (far < 3).then_some((
                        (
                            cut != 0 && cut != n,
                            far,
                            gaps.iter().sum::<i32>(),
                            (cut - (batch * n)).abs(),
                        ),
                        start,
                    ))
                })
                .min_by_key(|(k, _)| *k)?;
            ans.extend(choice.1);
        }
        Some(ans)
    }

    fn face(
        &self,
        b: &mut Board,
        plan: &Plan,
        corner: P,
        down: u8,
        variant: usize,
    ) -> Answer<Ports> {
        let at = |x, y| corner.step(E, x).step(down, y);
        let width = self.width();
        let n = 2 * self.group / self.banks;
        let pitch = 3 * (n + 1);
        let transfer = self.cut.map_or(pitch, |count| 3 * count);
        let cols = self.columns().ok_or("直插生产排之间没有可用的重合列")?;
        let share =
            self.product.need(self.middle.product) / self.middle.yield_ / (4 * self.group) as f64;
        let stop = (self.banks - 1) * (width - pitch) + pitch - 2;
        let mut centers=Vec::new();
        for index in 0..self.banks {
            let a = index * (width - pitch);
            for i in 0..=n {
                let x = a + 3 * i + 1;
                self.source.place(b, plan, at(x, 4), N, false)?;
                centers.push(at(x,2));
            }
        }
        let split=centers.partition_point(|p|p.0<corner.0+transfer);
        for (row,first,last,long_reach) in [
            (&centers[..split],0,transfer-2,!self.single && !self.under_feed),
            (&centers[split..],transfer+i32::from(self.under_feed),stop,false)
        ]{
            if row.is_empty(){continue;}
            for p in track::pivots(b,row,corner.0+first,corner.0+last)?{
                if long_reach {long(b,p,down^2)?;}else{short(b,p,down^2,true)?;}
            }
        }
        if self.under_feed {
            straight(b, at(0, 1), at(transfer - 2, 1))?;
            track::cross(b, at(0, 2), at(transfer - 1, 2), E)?;
            b.belt(at(transfer, 2), down ^ 2)?;
            straight(b, at(transfer, 1), at(stop, 1))?;
        } else {
            if !self.single {
                straight(b, at(0, 0), at(transfer - 2, 0))?;
            }
            straight(b, at(0, 1), at(stop, 1))?;
        }
        let mut last = 0;
        for (j, x) in cols.into_iter().enumerate() {
            self.middle.place(b, plan, at(x + 1, 8), N, false)?;
            let i = j as i32 % n;
            for (col, weight) in [(x, n - i), (x + 2, i + 1)] {
                let rate = share * self.middle.op.inputs[self.source.product] * weight as f64
                    / (n + 1) as f64;
                let cap = inserters::throughput("inserter", "direct");
                let arm = short(
                    b,
                    at(col, 6),
                    down ^ 2,
                    rate > cap * 0.93 || (variant % 2 == 1 && rate > cap * 0.66),
                )?;
                let e = &mut b.entities[arm];
                if weight == 1
                    && n >= 3
                    && inserters::hand_capacity(&e.name) > 1
                    && rate * 2. < inserters::throughput(&e.name, "direct")
                {
                    e.attrs["override_stack_size"] = json!(1);
                }
            }
            let start = self.terminal(j as i32);
            let lo = x.max(start);
            let hi = x.min(start) + 2;
            require(lo <= hi, "中间排和末排没有直插窗口")?;
            let contact = (lo + hi + 1) / 2;
            let feed = if contact == x { x + 2 } else { x };
            long(b, at(contact, 10), down ^ 2)?;
            short(b, at(feed, 10), down, true)?;
            last = last.max(feed);
            let inward = if j % 2 == 0 { E } else { W };
            let center = at(start + 1, 13);
            self.product.place(b, plan, center, inward, false)?;
            let socket = center.step(inward, 2);
            require(
                b.get(socket).is_some_and(|e| e.name == "pipe")
                    && b.pipes[self.fluid].contains(&socket),
                "共管窗口没有相向管口",
            )?;
            short(b, at(start + 1, 15), down, false)?;
            short(b, at(start + 1, 15).step(inward, 1), down ^ 2, false)?;
        }
        straight(b, at(0, 11), at(last, 11))?;
        let mut cursor = 0;
        for j in 0..self.group {
            let col = self.terminal(2 * j) + 3;
            landing(b, self.fluid, at(col, 14), down, 2)?;
            straight(b, at(cursor, 16), at(col - 2, 16))?;
            under(b, at(col - 1, 16), at(col + 1, 16))?;
            cursor = col + 2;
        }
        let end = if self.inset {
            self.terminal(2 * self.group - 1) + 2
        } else {
            width
        };
        straight(b, at(cursor, 16), at(end - 1, 16))?;
        let exit = at(end, 16);
        let priority = if down == S { "right" } else { "left" };
        let anchor = if down == S { exit } else { exit.step(S, 1) };
        b.add(BeltTier::ALL[0].splitter,anchor,E,json!({"filter":{"name":self.product.product,"quality":"normal","comparator":"="},"output_priority":priority}))?;
        let out = if self.inset {
            exit
        } else {
            b.belt(exit.step(E, 1), E)?;
            exit.step(E, 1)
        };
        Ok(Ports {
            source: if self.under_feed {
                vec![at(0, 1), at(0, 2)]
            } else {
                (i32::from(self.single)..=1).map(|y| at(0, y)).collect()
            },
            middle: at(0, 11),
            minor: at(0, 16),
            out,
        })
    }

    pub fn draw(
        &self,
        b: &mut Board,
        plan: &Plan,
        start: P,
        variant: usize,
    ) -> Answer<([Ports; 2], P)> {
        let line = start.step(S, self.height() / 2);
        let top = self.face(b, plan, line.step(N, 17), S, variant)?;
        let bottom = self.face(b, plan, line.step(S, 17), N, variant)?;
        span(
            b,
            self.fluid,
            line,
            line.step(E, self.terminal(2 * (self.group - 1)) + 3),
        )?;
        let center = top.out + P(1, 1);
        let start = center.step(N, if self.inset { 1 } else { 2 });
        path(b, &[start, center, center.step(E, 1)], E)?;
        b.belt(center.step(S, 1), N)?;
        Ok(([top, bottom], center.step(E, 1)))
    }
}
