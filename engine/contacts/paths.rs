//! Physical transport paths on a placed board. Each belt has two lane nodes.
//! A transfer through an inventory or arm loses its incoming lane identity.
//! Cargo annotations describe intent, so only physical filters constrain edges.
pub(super) mod circuits;
use super::{Lane, Point};
use crate::board::{Board, BeltTier, Entity, P, LOAD};
use crate::catalog::data;
use crate::inserters;

const SIDES: [Lane; 2] = [Lane::Left, Lane::Right];

#[derive(Clone, Copy)]
struct Edge<'a> {
    target: usize,
    gate: Option<(&'a str, bool)>,
}

fn line(id: usize, lane: Lane) -> usize {
    2 * id + lane as usize
}

fn belt(e: &Entity) -> bool {
    e.name == LOAD || BeltTier::component(&e.name).is_some()
}

fn splitter_gate(e: &Entity, p: P) -> Option<(&str, bool)> {
    let filter = &e.attrs["filter"];
    let item = filter["name"].as_str().or_else(||filter.as_str())?;
    let priority = match e.attrs["output_priority"].as_str()? {
        "left" => true,
        "right" => false,
        _ => return None,
    };
    let left = e.tiles().any(|q| q == p.step((e.d + 1) % 4, 1));
    Some((item, priority == left))
}

pub(crate) struct Paths<'a> {
    b: &'a Board,
    filters:circuits::Filters<'a>,
    next: Vec<Vec<Edge<'a>>>,
    seen: Vec<u32>,
    generation: u32,
    stack: Vec<usize>,
}

impl<'a> Paths<'a> {
    pub(crate) fn new(b: &'a Board) -> Self {
        let mut result = Self {
            b,
            filters:circuits::Filters::new(b),
            next: vec![vec![]; 2*b.entities.len()],
            seen: vec![0; 2*b.entities.len()],
            generation: 0,
            stack: vec![],
        };
        for tunnel in b.tunnels.iter().filter(|t| t.layer != 3) {
            if let (Some(&a), Some(&z)) = (b.occ.get(&tunnel.a), b.occ.get(&tunnel.b)) {
                for side in SIDES {
                    result.link(line(a,side),line(z,side),None);
                }
            }
        }
        for (id,e) in b.entities.iter().enumerate() {
            if e.emits_belt() {
                for p in e.tiles() {
                    let Some(&j) = b.occ.get(&p.step(e.d, 1)) else {continue};
                    let gate = if e.name.ends_with("splitter") {splitter_gate(e,p)} else {None};
                    for side in SIDES {
                        if let Some(lane) = b.entrance(&b.entities[j], e.d, side) {
                            result.link(line(id,side),line(j,lane),gate);
                        }
                    }
                }
            } else if let Some(stroke) = e.stroke() {
                if let Some(&src)=b.occ.get(&stroke.pickup.tile) {
                    let source=&b.entities[src];
                    if belt(source) {
                        for side in SIDES { result.link(line(src,side),2*id,None); }
                    } else if source.transfer_inventory() {
                        result.link(2*src,2*id,None);
                    }
                }
                result.drop(id,stroke.drop);
            } else if let Some(point) = e.ejection() {
                result.drop(id,point);
            }
        }
        result
    }

    pub(crate) fn permits(&self,id:usize,item:&str)->bool {
        self.filters.permits(id,&self.b.entities[id],item)
    }

    fn link(&mut self, src:usize, target:usize, gate:Option<(&'a str,bool)>) {
        self.next[src].push(Edge{target,gate});
    }

    fn drop(&mut self, id: usize, point: Point) {
        let Some(&dst) = self.b.occ.get(&point.tile) else {return};
        let target=&self.b.entities[dst];
        if target.transfer_inventory() {
            self.link(2*id,2*dst,None);
        } else if let Some(lane) = point.landing(self.b,target) {
            self.link(2*id,line(dst,lane),None);
        } else if belt(target) {
            // Uncalibrated contact geometry gets both lanes in the relaxation.
            for lane in SIDES {self.link(2*id,line(dst,lane),None);}
        }
    }

    pub(crate) fn connections(&self,item:&str,heights:&[[u8;2]],mut visit:impl FnMut(usize,usize)){
        let active=|s:usize|heights[s/2][s%2]>0;
        for (source,edges) in self.next.iter().enumerate(){
            if !active(source){continue;}
            for e in edges {
                if active(e.target) && e.gate.is_none_or(|(k,allow)|(item==k)==allow){
                    visit(source,e.target);
                }
            }
        }
    }

    pub(crate) fn walk(&mut self,item:&str,sources:&[usize],mut visit:impl FnMut(usize, Lane)) {
        self.generation=self.generation.wrapping_add(1);
        if self.generation==0 {self.seen.fill(0); self.generation=1;}
        for &id in sources {
            self.stack.push(2*id);
            if belt(&self.b.entities[id]) {self.stack.push(2*id+1);}
        }
        while let Some(state)=self.stack.pop() {
            if self.seen[state]==self.generation {continue;}
            self.seen[state]=self.generation;
            let host=&self.b.entities[state/2];
            if host.shared_inventory() && !host.stores(item) {continue;}
            if host.name.ends_with("inserter") && !self.permits(state/2,item) {continue;}
            visit(state/2,SIDES[state%2]);
            for edge in &self.next[state] {
                if edge.gate.is_none_or(|(k,allow)| (item==k)==allow) {
                    self.stack.push(edge.target);
                }
            }
        }
    }

    /// Upper bound for each lane measured in items per belt position.
    /// A transfer by hand creates a new stack. A bend, splitter or tunnel
    /// preserves the stack carried by the incoming belt.
    pub(crate) fn layers(&self, item:&str, inputs:&[usize], drops:impl Iterator<Item=usize>, input_layers:usize)->Vec<[u8;2]>{
        let mut layers=vec![[0;2];self.b.entities.len()];
        let mut pending=Vec::new();
        let maximum=inserters::stack_height().min(data().stack(item)) as u8;
        for &id in inputs {
            let items=self.b.entities[id].lane_items();
            for lane in SIDES {
                if items.is_none_or(|pair|pair[lane as usize]==item) {
                    pending.push((line(id,lane),input_layers as u8));
                }
            }
        }
        // Unknown automatic discharge heights retain the technology bound.
        for id in drops {pending.push((2*id,maximum));}
        while let Some((state,mut height))=pending.pop(){
            let host=&self.b.entities[state/2];
            if host.shared_inventory() && !host.stores(item) {continue;}
            if host.name.ends_with("inserter") {
                if !self.permits(state/2,item){continue;}
                height=if host.name==crate::board::STACK {
                    ["belt_stack_size_override","override_stack_size"].iter()
                        .filter_map(|&key|host.attrs[key].as_u64().filter(|&v|v>0))
                        .fold(maximum,|h,n|u64::from(h).min(n)as u8)
                }else{1};
            }
            let current=&mut layers[state/2][state%2];
            if *current>=height {continue;}
            *current=height;
            for edge in &self.next[state] {
                if edge.gate.is_none_or(|(k,allow)|(item==k)==allow){
                    pending.push((edge.target,height));
                }
            }
        }
        layers
    }

    fn sources(&self)->std::collections::BTreeMap<&'a str,Vec<usize>> {
        let b=self.b;
        let mut starts=std::collections::BTreeMap::<&str,Vec<usize>>::new();
        for (p,item,out) in &b.ports {
            if !*out {
                if let Some(&id)=b.occ.get(p) {
                    if let Some(pair)=b.entities[id].lane_items(){
                        for k in std::collections::BTreeSet::from(pair){starts.entry(k).or_default().push(id);}
                    }else{starts.entry(item).or_default().push(id);}
                }
            }
        }
        let db=data();
        for (id,e) in b.entities.iter().enumerate() {
            let machine=if let Some(stroke)=e.stroke() {
                b.get(stroke.pickup.tile)
            } else if e.ejection().is_some() {
                Some(e)
            } else {None};
            if let Some(item)=machine.and_then(|e|e.attrs["tags"]["product"].as_str()){
                if !db.is_fluid(item){starts.entry(item).or_default().push(id);}
            }
            if let Some(recipe)=machine.and_then(|m|db.recipes.get(&m.recipe)) {
                for (item,_) in &recipe.outputs {
                    if !db.is_fluid(item) {
                        starts.entry(item).or_default().push(id);
                    }
                }
            }
        }
        starts
    }

    /// At a two-sided junction each incoming conveyor must sustain one
    /// complete output lane. If its last tile has no spare carrying capacity,
    /// a gap between inserter swings cannot be filled at that junction.
    pub(crate) fn saturated_feeds(board: &'a Board, plan: &crate::plan::Plan) -> usize {
        let db = data();
        let mut paths = None;
        let mut count = 0;
        for (item, &rate) in &plan.outputs_s {
            if db.is_fluid(item) || !plan.belts.output.stacked {
                continue;
            }
            let sinks: Vec<_> = board
                .ports
                .iter()
                .filter(|(_, k, out)| *out && k == item)
                .map(|v| v.0)
                .collect();
            if sinks.is_empty() {
                continue;
            }
            let need = rate / (2 * sinks.len()) as f64;
            let mut heights = None;
            for p in sinks {
                let Some(e) = board.get(p).filter(|e| e.name == LOAD) else {
                    continue;
                };
                let d = e.d;
                let mut tap = p.step(d, -1);
                while board.feeds_belt(tap, d)
                    && board
                        .get(tap)
                        .is_some_and(|e| e.name.ends_with("transport-belt"))
                {
                    let back = board.feeds_belt(tap.step(d, -1), d);
                    let [a, z] = [(d + 1) % 4, (d + 3) % 4].map(|turn| {
                        let q = tap.step(turn, -1);
                        board.feeds_belt(q, turn).then_some(q)
                    });
                    if back && a.is_none() && z.is_none() {
                        tap = tap.step(d, -1);
                        continue;
                    }
                    let (Some(a), Some(z), false) = (a, z, back) else {
                        break;
                    };
                    let paths = paths.get_or_insert_with(|| Self::new(board));
                    let heights = heights.get_or_insert_with(|| {
                        let sources = paths.sources();
                        let (raw, drops): (Vec<_>, Vec<_>) = sources
                            .get(item.as_str())
                            .into_iter()
                            .flatten()
                            .copied()
                            .partition(|&id| board.entities[id].name == LOAD);
                        paths.layers(
                            item,
                            &raw,
                            drops.into_iter(),
                            plan.belts.input.layers(db, item),
                        )
                    });
                    for q in [a, z] {
                        let id = board.occ[&q];
                        let Some(tier) = BeltTier::by_name(&board.entities[id].name) else {
                            continue;
                        };
                        let speed = db.belts[tier.key].speed * 240.;
                        let supply = heights[id].iter().map(|&n| f64::from(n)).sum::<f64>() * speed;
                        count += usize::from(supply <= need + crate::plan::EPS);
                    }
                    break;
                }
            }
        }
        count
    }

    /// Each item transport output is measured independently of recipe rates.
    #[cfg(not(target_arch="wasm32"))]
    pub(crate) fn outlets(&self,plan:&crate::plan::Plan)->Vec<serde_json::Value>{
        let mut result=Vec::new();
        let starts=self.sources();
        let side=plan.belts.output;
        for (name,rate) in &plan.outputs_s{
            let sinks=self.b.ports.iter().filter(|(_,item,out)|*out && item==name)
                .filter_map(|(p,_,_)|self.b.occ.get(p).copied()).collect::<Vec<_>>();
            if sinks.is_empty() || data().is_fluid(name) {continue;}
            let (inputs,drops):(Vec<_>,Vec<_>)=starts.get(name.as_str()).into_iter().flatten().copied()
                .partition(|&id|self.b.entities[id].name==LOAD);
            let layers=self.layers(name,&inputs,drops.into_iter(),plan.belts.input.layers(data(),name));
            let rate=rate / sinks.len() as f64;
            for id in sinks {
                let height=layers[id].map(|n|usize::from(n).min(side.layers(data(),name)));
                let cap=height.iter().sum::<usize>() as f64*side.speed(data())/2.;
                let P(x,y)=self.b.entities[id].pos;
                result.push(serde_json::json!({"item":name,"tile":[x,y],"layers":height,
                    "capacity_s":cap,"required_s":rate,"deficit_s":(rate-cap).max(0.)}));
            }
        }
        result
    }

    /// Propagate the actual inputs and products once per distinct item.
    /// A pickup is a possible withdrawal, so the downstream path stays open.
    pub(crate) fn streams(&mut self) -> Vec<[Vec<&'a str>;2]> {
        let b=self.b;
        let starts=self.sources();
        let mut lanes=vec![<[Vec<&str>;2]>::default();b.entities.len()];
        for (item,sources) in starts {
            self.walk(item,&sources,|id,side|lanes[id][side as usize].push(item));
        }
        lanes
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{BULK, E, N, S, W};
    use serde_json::json;

    fn reached(b:&Board, start:usize, item:&str) -> Vec<(usize, Lane)> {
        let mut hits=vec![];
        Paths::new(b).walk(item,&[start],|id,l|hits.push((id,l)));
        hits
    }

    #[test]
    fn a_loader_cannot_send_items_back_up_a_merge() {
        let mut b=Board::default();
        let left=b.port(P(0,1),"coal",false).unwrap();
        let right=b.port(P(0,3),"iron-ore",false).unwrap();
        let s=b.belt(P(1,1),S).unwrap();
        let n=b.belt(P(1,3),N).unwrap();
        b.belt(P(1,2),E).unwrap();
        b.belt(P(2,2),S).unwrap();
        b.underground(P(2,3),P(2,6),S,1).unwrap();
        let end=b.belt(P(2,7),W).unwrap();
        for _ in 0..4 {
            for (src,blocked,item,lane) in [(left,n,"coal",Lane::Left),(right,s,"iron-ore",Lane::Right)] {
                let ids=reached(&b,src,item);
                assert!(!ids.iter().any(|&(id,_)|id==blocked));
                assert_eq!(ids.into_iter().filter(|&(id,_)|id==end).collect::<Vec<_>>(),[(end,lane)]);
            }
            assert_eq!(Paths::new(&b).streams()[end],[vec!["coal"],vec!["iron-ore"]]);
            b.clockwise();
        }
    }

    #[test]
    fn filter_output_is_relative_to_the_splitter_heading() {
        for priority in ["left","right"] {
            let mut b=Board::default();
            let src=b.belt(P(1,2),E).unwrap();
            b.add("turbo-splitter",P(2,3),E,json!({"filter":{"name":"coal"},"output_priority":priority})).unwrap();
            let out=[b.belt(P(3,2),E).unwrap(),b.belt(P(3,3),E).unwrap()];
            for _ in 0..4 {
                for item in ["coal","iron-ore"] {
                    let ids=reached(&b,src,item);
                    let index=usize::from((priority=="left")!=(item=="coal"));
                    assert!(ids.iter().any(|&(id,_)|id==out[index]));
                    assert!(!ids.iter().any(|&(id,_)|id==out[index^1]));
                }
                b.clockwise();
            }
        }
    }

    #[test]
    fn a_filtered_relay_changes_the_landing_lane() {
        let mut b=Board::default();
        let src=b.port(P(0,0),"iron-plate",false).unwrap();
        b.add(BULK,P(1,0),W,json!({})).unwrap();
        b.add("steel-chest",P(2,0),N,json!({"bar":1})).unwrap();
        b.add("long-handed-inserter",P(4,0),W,json!({"use_filters":true, "filters":[{"name":"iron-plate"}]})).unwrap();
        let dst=b.belt(P(6,0),S).unwrap();
        for _ in 0..4 {
            assert!(reached(&b,src,"iron-plate").contains(&(dst,Lane::Left)));
            assert!(!reached(&b,src,"copper-plate").iter().any(|&(id,_)|id==dst));
            assert_eq!(Paths::new(&b).streams()[dst],[vec!["iron-plate"],vec![]]);
            b.clockwise();
        }
    }

    #[test]
    fn opposite_discharge_hands_set_independent_lane_heights() {
        use crate::board::STACK;
        let mut b=Board::default();
        let long=b.add(inserters::LONG,P(1,-2),N,json!({})).unwrap();
        let stack=b.add(STACK,P(2,1),S,json!({"belt_stack_size_override":3})).unwrap();
        for x in 1..=2 {b.belt(P(x,0),E).unwrap();}
        b.underground(P(3,0),P(6,0),E,1).unwrap();
        let meter=b.port(P(7,0),"iron-plate",true).unwrap();
        for _ in 0..4 {
            let check=|ids:Vec<usize>|{
                let mut levels=Paths::new(&b).layers("iron-plate",&[],ids.into_iter(),4)[meter];
                levels.sort_unstable();
                levels
            };
            assert_eq!(check(vec![long,stack]),[1,3]);
            assert_eq!(check(vec![long]),[0,1]);
            b.clockwise();
        }
    }

    #[test]
    fn a_chute_has_one_lane_even_when_the_target_is_a_tunnel() {
        for mirror in [false,true] {
            let mut b=Board::default();
            let src=b.add("recycler",P(4,6),N,json!({"mirror":mirror})).unwrap();
            let p=b.entities[src].recycler_drop();
            let lane=if mirror {Lane::Left} else {Lane::Right};
            let z=p.step(N,3);
            b.underground(p,z,N,1).unwrap();
            let end=b.occ[&z];
            for _ in 0..4 {
                let ids=reached(&b,src,"iron-plate");
                assert_eq!(ids.into_iter().filter(|&(id,_)|id==end).collect::<Vec<_>>(),[(end,lane)]);
                b.clockwise();
            }
        }
    }
}
