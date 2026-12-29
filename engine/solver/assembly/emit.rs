//! Executable witnesses for banks incident to a common discharge track.
//! The lane at a drop depends on the physical side of the hand. Two
//! products on opposite lanes can leave through a filtered splitter.
use super::{
    faces::{Domain, Track},
    *,
};
use crate::{
    board::{BeltTier, Pin, E, TURBO},
    synthesis::Block,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Program {
    pub rows: Vec<(String, usize)>,
    pub phase: usize,
    #[serde(skip_serializing_if="Option::is_none")]
    pub pattern:Option<usize>,
    pub faces: Vec<usize>,
    pub side: bool,
    pub offset: i32,
    pub lanes: usize,
    pub pads: Vec<usize>,
    pub weave: bool,
    #[serde(skip_serializing_if="Vec::is_empty")]
    pub(super) contacts: Vec<Vec<Binding>>,
}

/// A replay identifies physical contacts, independently of the order in
/// which additional inserter models and geometric alternatives are found.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub(super) struct Binding {
    items:Vec<String>,
    feed:bool,
    side:u8,
    base:i32,
    track:i32,
    arm:String,
    count:usize,
}

impl Binding {
    fn of(t:&Track)->Self{
        let c=t.contact;
        Self {items:t.cargo.iter().map(|q|q.item.clone()).collect(),
            feed:t.cargo[0].feed,side:c.side,base:c.base,track:c.track,
            arm:c.hand.name.into(),count:c.count}
    }
}

struct Row {
    step: usize,
    tracks: Vec<Track>,
    width: i32,
    height: i32,
    count: usize,
    runs: f64,
}

impl Row {
    fn from(
        plan: &Plan,
        hands: &[Hand],
        program:&Program,
        index:usize,
        q:f64,
    ) -> Answer<Self> {
        let (name,n)=&program.rows[index];
        let name=name.as_str();
        let n=*n;
        let phase=program.faces.get(index).copied().unwrap_or(0);
        let binding=program.contacts.get(index).map(Vec::as_slice);
        let d=if (index==0)^program.side {S}else{N};
        let side=(program.rows.len()==2).then_some(d);
        let mut owners = plan
            .processes
            .iter()
            .enumerate()
            .filter(|(_, op)| op.outputs.contains_key(name));
        let (step, op) = owners.next().ok_or("没有对应的生产工序")?;
        if owners.next().is_some()
            || op.outputs.len() != 1
            || op.inputs.keys().any(|k| data().is_fluid(k))
            || data().is_fluid(name)
            || data().machines[&op.machine]
                .vector_to_place_result
                .is_some()
        {
            return Err(format!("不能把 {name} 的端口全部接到直带"));
        }
        let mut work = op.clone();
        work.runs_s = q / op.outputs[name];
        let required = (0..=super::catalog::upper_beacons(&work))
            .map(|v|count(&work,v)).min().unwrap();
        let count = if n == 0 { count(&work,0) } else { n };
        let size = data().machines[&op.machine].size_at(N);
        if count < required
            || count > crate::fabric::GRID_TILES as usize / size.area() as usize
            || q > data().belt_rate(name) * 0.5 + EPS
        {
            return Err(format!("{name} 的单排工作量与出口负载不匹配"));
        }
        let mut line = Domain::new(&work, hands, count);
        let mut forms = BTreeMap::new();
        line.enumerate(|tracks| {
            if side.is_some_and(|d|!faces::exposed(tracks,d)){
                return;
            }
            if binding.is_some_and(|pins|!tracks.iter().map(Binding::of).eq(pins.iter().cloned())) {
                return;
            }
            let slots = tracks.iter().map(|r| r.contact.count).sum::<usize>();
            let distance = tracks.iter().map(|r| r.contact.hand.reach).sum::<i32>();
            let key = tracks
                .iter()
                .map(|r| {
                    (
                        r.contact.side,
                        r.contact.track,
                        r.contact.base,
                        r.cargo.iter().map(|c| c.item.clone()).collect::<Vec<_>>(),
                    )
                })
                .collect::<Vec<_>>();
            let price = (faces::depth(tracks,N)+faces::depth(tracks,S), slots, distance, tracks.len());
            forms
                .entry(key)
                .or_insert_with(Vec::new)
                .push((price, tracks.to_vec()));
        });
        // Geometry and interchangeable hardware have independent indices.
        // Adding an arm to one face cannot change the phase of another face.
        let mut geometry=forms.into_values().collect::<Vec<_>>();
        if geometry.is_empty() {
            return Err(format!("{name} 的供料臂与出料臂没有兼容的接触面"));
        }
        for group in &mut geometry {
            group.sort_by_key(|v|v.0);
        }
        geometry.sort_by_key(|g|g[0].0);
        let hardware=phase / geometry.len();
        let mut choices=geometry.swap_remove(phase % geometry.len());
        let (_,tracks)=choices.swap_remove(hardware % choices.len());
        Ok(Self {
            step,
            tracks,
            width: size.0,
            height: size.1,
            count,
            runs: work.runs_s,
        })
    }

    fn length(&self) -> i32 {
        self.width * self.count as i32
    }
    fn outlet(&self) -> &Track {
        self.tracks.iter().find(|t| !t.cargo[0].feed).unwrap()
    }
    fn delta(&self, d: u8, n: i32) -> i32 {
        // An even footprint has its origin on the south side of the
        // center line. The north and south edge offsets differ by one.
        if d==S {(self.height-1)/2+n} else {-self.height/2-n}
    }

    fn mount(
        &self,
        plan: &Plan,
        b: &mut Block,
        x: i32,
        index: usize,
        pr: &Program,
    ) -> Answer<(i32, i32)> {
        let out = &self.outlet().contact;
        let y = -self.delta(out.side, out.track);
        for m in 0..self.count {
            b.machine(
                plan,
                self.step,
                P(x + self.width * m as i32 + self.width / 2, y),
                N,
                self.runs / self.count as f64,
            )?;
        }
        let mut bases = BTreeMap::<(u8, i32), usize>::new();
        let mut endpoints = (i32::MAX, i32::MIN);
        let mut feeds = 0;
        for t in &self.tracks {
            let c = t.contact;
            let feed = t.cargo[0].feed;
            let allocated = bases.entry((c.side, c.base)).or_default();
            let hand = y + self.delta(c.side, c.base);
            let at = y + self.delta(c.side, c.track);
            let mut first = i32::MAX;
            let mut last = i32::MIN;
            for m in 0..self.count {
                let mut anchors = Vec::with_capacity(c.count);
                for k in 0..c.count {
                    let pattern = pr.pattern.unwrap_or_else(||pr.phase / (1 + self.tracks.len()));
                    let offset =
                        (*allocated + k + pattern % self.width as usize + (pattern % 2) * m)
                            % self.width as usize;
                    let p = P(x + self.width * m as i32 + offset as i32, hand);
                    let d = if feed { c.side } else { c.side ^ 2 };
                    let id = b.cell.board.add(c.hand.name, p, d, json!({}))?;
                    let stroke = b.cell.board.entities[id]
                        .stroke()
                        .ok_or("机械臂缺少几何数据")?;
                    let (contact, tile) = if feed {
                        (stroke.drop.tile, stroke.pickup.tile)
                    } else {
                        (stroke.pickup.tile, stroke.drop.tile)
                    };
                    if tile != P(p.0, at)
                        || b.cell
                            .board
                            .get(contact)
                            .is_none_or(|e| e.recipe != plan.processes[self.step].recipe)
                    {
                        return Err("机械臂未连接到目标端口".into());
                    }
                    for cargo in &t.cargo {
                        b.cell.board.tag(p, &cargo.item);
                    }
                    first = first.min(p.0);
                    last = last.max(p.0);
                    anchors.push(p);
                }
                if c.count < self.width as usize {
                    let left = x + self.width * m as i32;
                    let slots = (left..left + self.width).map(|q| P(q, hand)).collect();
                    b.cell.board.hands.push((anchors, slots));
                }
            }
            *allocated += c.count;
            if !feed {
                endpoints = (first, last);
                continue;
            }
            let pad = pr.pads.get(index).copied().unwrap_or(0);
            if pad > crate::fabric::GRID_TILES as usize {
                return Err("入口超出布线网格".into());
            }
            let head = x - 1 - pad as i32 - feeds;
            let p = P(head, at);
            for i in head..=last {
                b.cell.board.belt(P(i, at), E)?;
                for c in &t.cargo {
                    b.cell.board.tag(P(i, at), &c.item);
                }
            }
            for (i, c) in t.cargo.iter().enumerate() {
                let d = if t.cargo.len() == 1 {
                    E
                } else if (i ^ ((pr.lanes >> index) & 1)) == 0 {
                    S
                } else {
                    N
                };
                b.inlet(
                    &c.item,
                    c.rate,
                    Pin::new(p, d),
                    c.rate > data().belt_rate(&c.item) * 0.5 + EPS,
                );
            }
            feeds += 1;
        }
        Ok(endpoints)
    }
}

pub(crate) fn compile(plan: &Plan, pr: &Program, rates: &BTreeMap<String, f64>) -> Answer<Block> {
    if pr.rows.is_empty() || pr.rows.len() > 2 {
        return Err("共用出料带需要一侧或两侧的生产排".into());
    }
    if !pr.contacts.is_empty() && pr.contacts.len()!=pr.rows.len() {
        return Err("生产排数与接触面组数不一致".into());
    }
    let paired = pr.rows.len() == 2;
    let hands = super::hands();
    let mut totals = BTreeMap::<&str, usize>::new();
    for (k, n) in &pr.rows {
        if *n > crate::fabric::GRID_TILES as usize {
            return Err("排内设备数超过可用网格".into());
        }
        *totals.entry(k).or_default() += (*n).max(1);
    }
    let mut rows = vec![];
    for (i, (k, n)) in pr.rows.iter().enumerate() {
        let q = rates.get(k).ok_or("生产排没有待供应的需求")? * (*n).max(1) as f64
            / totals[k.as_str()] as f64;
        rows.push(Row::from(plan,&hands,pr,i,q)?);
    }
    let mut b = Block::new("assembly", rows[0].step);

    let (mut start, mut end) = (i32::MAX, i32::MIN);
    if paired && (pr.offset >= rows[0].length() || pr.offset <= -rows[1].length()) {
        return Err("共带生产排没有重叠区间".into());
    }
    for (i, row) in rows.iter().enumerate() {
        let left = if i == 0 { 0 } else { pr.offset };
        let (head, tail) = row.mount(plan, &mut b, left, i, pr)?;
        start = start.min(head);
        end = end.max(tail);
    }
    let products = rows
        .iter()
        .map(|r| &r.outlet().cargo[0])
        .collect::<Vec<_>>();
    let filter = products.len() == 2 && products[0].item != products[1].item;
    if pr.weave {
        escape(&mut b)?;
    }
    if filter {
        let y = if pr.side { -1 } else { 1 };
        if let Some(x) = b
            .cell
            .board
            .occ
            .keys()
            .filter(|p| p.1 == y)
            .map(|p| p.0)
            .max()
        {
            end = end.max(x + 1);
        }
    }
    for x in start..=end {
        b.cell.board.belt(P(x, 0), E)?;
        for cargo in &products {
            b.cell.board.tag(P(x, 0), &cargo.item);
        }
    }
    if filter {
        let side = if pr.side { -1 } else { 1 };
        let x = end + 1;
        let anchor = P(x, side.max(0));
        let splitter = BeltTier::by_name(TURBO).ok_or("缺少分流器")?.splitter;
        let priority = if side > 0 { "left" } else { "right" };
        b.cell.board.add(
            splitter,
            anchor,
            E,
            json!({"output_priority":priority,
            "filter":{"name":products[0].item,"quality":"normal","comparator":"="}}),
        )?;
        for (i, c) in products.iter().enumerate() {
            let p = P(x + 1, if i == 0 { 0 } else { side });
            if i == 1 && b.cell.board.get(P(x - 1, p.1)).is_some() {
                return Err("分流器第二入口与进料带相连".into());
            }
            b.cell.board.tag(anchor, &c.item);
            b.cell.board.belt(p, E)?;
            b.outlet(&c.item, c.rate, Pin::new(p, E));
        }
    } else {
        let total = products.iter().map(|c| c.rate).sum();
        b.outlet(&products[0].item, total, Pin::new(P(end, 0), E));
    }
    // The first and last machines can have a partial belt across the face.
    // Bind alternative pivots before another production row touches this cell.
    b.cell.board.hands = crate::fabric::hand_pools(&b.cell.board);
    let mut resolved=pr.clone();
    resolved.contacts=rows.iter().map(|r|r.tracks.iter().map(Binding::of).collect()).collect();
    b.details = json!({"item":products[0].item,"assembly":resolved});
    b.finish()
}

/// Two opposing mixed inputs can need the same middle row. The stream
/// reaching the more distant junction passes under the nearer approach.
fn escape(b: &mut Block) -> Answer<()> {
    let mut inside = b
        .cell
        .inputs
        .iter()
        .enumerate()
        .filter_map(|(i, f)| {
            let q = f.pin.before();
            (q.1 == 0 && f.pin.d % 2 == 0).then_some((q, i))
        })
        .collect::<Vec<_>>();
    inside.sort_unstable();
    let &[(p, a), (q, z)] = inside.as_slice() else {
        return Err("共用通道缺少两个侧向入口".into());
    };
    let first = &b.cell.inputs[a];
    let other = &b.cell.inputs[z];
    let tier = BeltTier::by_name(TURBO).ok_or("缺少地下带")?;
    if first.pin.d != other.pin.d ^ 2 || q.0 - p.0 < 2 {
        return Err("侧向入口之间没有地下带出口".into());
    }
    let board = &mut b.cell.board;
    for (pos, leg) in [(p, first), (q, other)] {
        board.belt(pos, leg.pin.d)?;
        board.tag(pos, &leg.name);
    }
    let (start, last) = (p.step(E, -1), q.step(E, -1));
    board.underground(start, last, E, tier.layer)?;
    for tile in [start, last] {
        board.tag(tile, &other.name);
    }
    let pin = Pin::new(start.step(E, -1), E);
    board.belt(pin.p, E)?;
    board.tag(pin.p, &other.name);
    b.cell.inputs[z].pin = pin;
    b.cell.inputs[a].pin.p = p;
    Ok(())
}
