use super::*;

pub(super) struct ProcessRows<'a> {
    pub primary: Block,
    medium: Recipe<'a>,
    count: i32,
    folded: bool,
    choice: Shape,
    balance: Recipe<'a>,
    feed: &'a str,
    other: &'a str,
    terminal: Recipe<'a>,
    source: Recipe<'a>,
}

impl<'a> ProcessRows<'a> {
    pub fn derive(plan: &'a Plan, a: &Assembly, use_: f64, choice: &Shape) -> Answer<Self> {
        let primary = plan
            .processes
            .iter()
            .position(|op| op.outputs.len() > 1 && op.outputs.contains_key(a.direct.fluid))
            .ok_or("缺少共用的多流体产线")?;
        let op = &plan.processes[primary];
        let n = (op.runs_s / (op.capacity(0) * use_) - EPS).ceil() as usize;
        let primary = headers::row(plan, primary, n, S, choice.mirror, choice.outer)
            .ok_or("多流体排缺少联通的供料面")?;
        let lookup = |k: &str| {
            plan.processes
                .iter()
                .enumerate()
                .find(|(_, p)| p.outputs.len() == 1 && p.outputs.contains_key(k))
                .and_then(|(id, _)| Recipe::at(plan, id))
                .ok_or_else(|| format!("缺少 {k} 的独立工序"))
        };
        let medium = lookup(a.direct.fluid)?;
        let (_, [cofeed]) = a.supply.inputs::<1, 1>().ok_or("共用供料工序缺少流体")?;
        let balance = lookup(cofeed)?;
        let feed = op
            .inputs
            .keys()
            .find(|k| medium.op.inputs.contains_key(*k))
            .ok_or("缺少共用流体入口")?;
        let other = op
            .inputs
            .keys()
            .find(|k| *k != feed)
            .ok_or("多流体排缺少另一条入口")?;
        let terminal = lookup(a.chain.fluid)?;
        let ([component, aux], [_]) = terminal.inputs().ok_or("末端供液原料不匹配")?;
        let source = lookup(component)?;
        require(
            aux == a.chain.second
                && balance.op.inputs.contains_key(medium.product)
                && source.inputs::<0, 2>().is_some()
                && [terminal, source, balance]
                    .iter()
                    .all(|r| r.min_width(1, use_) == 1),
            "辅助供液需要分排",
        )?;
        Ok(Self {
            primary,
            medium,
            count: medium.min_width(1, use_),
            folded: choice.inlet == Inlet::Crossed,
            choice: *choice,
            balance,
            feed,
            other,
            terminal,
            source,
        })
    }
    pub fn width(&self) -> i32 {
        self.start() + self.primary.cell.size.0 - 5
    }
    pub fn height(&self) -> i32 {
        self.primary.cell.size.1
    }
    fn start(&self) -> i32 {
        if self.folded {
            6 + 3 * ((self.count + 1) / 2)
        } else {
            7 + 3 * self.count + 2
        }
    }

    pub fn draw(&self, b: &mut Board, plan: &Plan, align: &Alignment, origin: P) -> Answer<()> {
        let row = &self.primary.cell;
        let edge = if self.folded {
            (align.edge + 3 - row.size.0).max(self.start())
        } else {
            self.start()
        };
        if self.choice.shared_edge {
            let phase = (origin.0 + 1 - edge).rem_euclid(3);
            let tuned = headers::interleaved(
                plan,
                row.step,
                row.count,
                S,
                self.choice.mirror,
                self.choice.outer,
                Some(phase),
            )
            .ok_or("供液排缺少共带引出窗口")?
            .cell;
            b.append(&tuned.board, P(edge, 0) - tuned.origin)?;
        } else {
            b.append(&row.board, P(edge, 0) - row.origin)?;
        }
        let swap = self.choice.swap;
        b.port(P(0, 0), if swap { self.other } else { self.feed }, false)?;
        b.port(P(0, 2), if swap { self.feed } else { self.other }, false)?;
        let mid = self.height() - 4;
        let paired = self.folded && self.choice.opposed;
        let limit = if paired {
            (self.count + 1) / 2
        } else {
            self.count
        };
        let width = 3 * limit;
        let space = edge - width - 1;
        let left = if !self.folded {
            7
        } else {
            require(space >= 3, "辅助供液区缺少安装位置")?;
            (edge - width - i32::from(self.choice.gap)).max(4)
        };
        let center = if self.folded {
            P(
                (left - 2).clamp(2, 2 + i32::from(self.choice.interior) * 2),
                mid,
            )
        } else {
            P(4, mid)
        };
        let y = if paired { mid - 2 } else { mid + 2 };
        let flip = self.choice.reverse;
        for i in 0..self.count {
            let d = if !paired || i < limit { N } else { S };
            let pos = P(left + 1 + 3 * (i % limit), y).step(d, 2);
            self.medium
                .place(b, plan, pos, d, (i % 2 == 0) ^ (d == S) ^ flip)?;
        }
        let out = P(left, y);
        span(b, self.medium.product, out, out.step(E, width - 1))?;
        rows::oriented_machine(b, plan, self.balance.id, center, N, false, true)
            .ok_or("平衡工序与管网相交")?;
        if align.side_transfer {
            let terminal = P(align.first + 4, align.top + 18);
            long(b, terminal.step(W, 2), W)?;
            short(b, terminal.step(N, 2), N, false)?;
            self.terminal.place(b, plan, terminal, N, false)?;
            self.source.place(b, plan, terminal.step(N, 4), N, false)?;
            return Ok(());
        }
        let terminal = P(align.strand + 1, align.top + 15);
        short(b, terminal.step(E, 2), E, false)?;
        long(b, terminal + P(-1, 2), S)?;
        self.terminal.place(b, plan, terminal, N, false)?;
        self.source.place(b, plan, terminal.step(E, 4), N, false)?;
        Ok(())
    }
}
