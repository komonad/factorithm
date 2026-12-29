//! Reconstruct a production port from its actual customers. A private
//! terminal strip has no internal predecessor at its input, no internal
//! successor at its output, and no unaccounted hand or automatic drop.
use super::*;

#[derive(Clone,Copy)]
struct Port {
    output:bool,
    id:usize,
}

impl Port {
    fn flow(self,c:&Cell)->&Flow{
        if self.output{&c.outputs[self.id]}else{&c.inputs[self.id]}
    }

    fn strip(self,c:&Cell)->Option<(BTreeSet<P>,P)>{
        let b=&c.board;
        let f=self.flow(c);
        let mut removed=BTreeSet::new();
        let mut p=f.pin.p;
        let mut prev=None;
        loop {
            let e=b.get(p)?;
            if !removed.insert(p) || !e.name.ends_with("transport-belt")
                || e.cargo.iter().any(|name|name!=&f.name)
                || e.attrs.get("control_behavior").is_some()
                || b.tails.iter().any(|t|t.channel().any(|q|q==p) || t.drop==p)
            {return None}
            let mut sources=(0..4).filter(|&d|d!=e.d^2 && b.feeds_belt(p.step(d,-1),d)).map(|d|p.step(d,-1));
            let before=sources.next();
            if sources.next().is_some(){return None}
            let after=p.step(e.d,1);
            let to=b.get(after).is_some_and(|t|BeltTier::component(&t.name).is_some()).then_some(after);
            let (next,back)=if self.output{(before,to)}else{(to,before)};
            if back!=prev {return None}
            let Some(q)=next else{break};
            prev=Some(p);
            p=q;
        }
        if c.inputs.iter().chain(&c.outputs).any(|g| !std::ptr::eq(f,g) && removed.contains(&g.pin.p)){return None}
        let mut owner=None;
        let mut arms=vec![];
        for e in &b.entities {
            if e.ejection().is_some_and(|point|removed.contains(&point.tile)){return None}
            let Some(s)=e.stroke()else{continue};
            let (at,other)=if self.output{(s.drop.tile,s.pickup.tile)}else{(s.pickup.tile,s.drop.tile)};
            if removed.contains(&other){return None}
            if !removed.contains(&at){continue}
            let host=b.get(other)?;
            let recipe=data().recipes.get(&host.recipe)?;
            let material=if self.output{&recipe.outputs}else{&recipe.inputs};
            if !material.iter().any(|(k,_)|k==&f.name)
                || host.attrs["control_behavior"]["set_recipe"]==true
                || e.attrs.get("control_behavior").is_some()
                || e.attrs["use_filters"]==true
                || owner.is_some_and(|p|p!=host.pos)
                || e.cargo.iter().any(|k|k!=&f.name)
                || data().inserters[&e.name].burner {return None}
            owner=Some(host.pos);
            arms.push(e.pos);
        }
        removed.extend(arms);
        if b.wires.iter().any(|&[a,_,z,_]|[a,z].iter().any(|&i|removed.contains(&b.entities[i-1].pos))) {
            return None
        }
        Some((removed,owner?))
    }

    fn alternatives(self,c:&Cell,plan:&Plan,policy:&Policy)->Option<Vec<Cell>>{
        let f=self.flow(c);
        let (removed,center)=self.strip(c)?;
        let host=c.board.get(center)?;
        let width=host.size.0.max(host.size.1) as usize;
        let rate=f.rate;
        let item=f.name.as_str();
        if self.output && rate>data().belt_rate(item)*0.5+EPS {return None}
        let group=if self.output {
            hands::choose("extract",&[(item,rate)],width,policy)?
        }else{
            hands::pickup(&[(item,rate)],width,policy)?
        };
        let request=Request{owner:0,paired:None,item,rate,count:group.hands.len(),
            pickup:(!self.output).then_some(group),lane:None};
        let mut b=c.board.clone();
        b.remove_unwired(&removed);
        b.hands.retain(|(p,_)|!p.iter().any(|x|removed.contains(x)));
        let original=b.reserved.clone();
        let clear=c.inputs.iter().map(|v|(v,v.pin.before())).chain(c.outputs.iter().map(|v|(v,v.pin.next())));
        for (v,p) in clear {
            if !std::ptr::eq(v,f){b.reserved.insert(p);}
        }
        let choices=positions::offers(&b,center,&request,false,policy.variant,policy)?;
        b.reserved=original;
        let mut cells=vec![];
        let mut seen=BTreeSet::new();
        for choice in choices{
            let w=choice.window;
            let pin=if self.output{w.tail}else{w.head};
            if pin==f.pin || seen.contains(&(w.face,choice.service.is_some())) {continue}
            if w.belt().any(|p|(0..4).any(|d|b.feeds_belt(p.step(d,-1),d))){continue}
            let mut board=b.clone();
            let travel=if self.output{w.face}else{w.face^2};
            if let Some(service)=choice.service.as_ref().or(request.pickup.as_ref()) {
                hands::place(&mut board,&choice.pads,travel,service,&[item])?;
            }else{
                hands::transfer(&mut board,&choice.pads,travel,item,rate,policy,Some(plan))?;
            }
            let mut end=w.head.d;
            if !self.output && board.get(w.tail.next()).is_some_and(|e|BeltTier::component(&e.name).is_some()){
                end=w.face^2;
                let q=w.tail.p.step(end,1);
                if board.get(q).is_some_and(|e|BeltTier::component(&e.name).is_some()){continue}
            }
            for p in w.belt(){
                board.belt(p,if p==w.tail.p {end}else{w.head.d}).ok()?;
                board.tag(p,item);
            }
            let (lo,hi)=board.bounds();
            let mut cell=Cell{board,origin:lo,size:hi-lo,inputs:c.inputs.clone(),outputs:c.outputs.clone(),
                services:c.services.clone(),step:c.step,count:c.count,required:c.required};
            if self.output{cell.outputs[self.id].pin=pin;}
            else{cell.inputs[self.id].pin=pin;}
            seen.insert((w.face,choice.service.is_some()));
            cells.push(cell);
        }
        Some(cells)
    }
}

pub(in crate::synthesis) fn terminals(c:&Cell,plan:&Plan,policy:&Policy,limit:usize)->Vec<Cell>{
    let ports=(0..c.inputs.len()).map(|id|Port{output:false,id})
        .chain((0..c.outputs.len()).map(|id|Port{output:true,id}));
    let mut choices=vec![];
    for (index,port) in ports.enumerate() {
        let Some(mut cells)=port.alternatives(c,plan,policy) else{continue};
        cells.sort_by_key(|m|(m.size.area(),m.board.occ.len()));
        let mut kinds=BTreeSet::new();
        for (k,cell) in cells.into_iter().enumerate() {
            let long=cell.board.entities.iter().filter(|e|e.hand_reach().is_some_and(|r|r>1)).count();
            let flow=port.flow(&cell);
            let key=(!kinds.insert(long),k,cell.size.area(),index,flow.pin.p);
            choices.push((key,cell));
        }
    }
    choices.sort_by_key(|v|v.0);
    choices.into_iter().take(limit).map(|v|v.1).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{for_layout,Job};

    #[test]
    fn a_private_feed_can_cross_another_line(){
        let job=Job::parse(r#"{"per_min":{"iron-gear-wheel":60},"raw":["iron-plate"],
            "beacons":false,"machine_modules":false,"inserters":["fast-inserter","long-handed-inserter"]}"#).unwrap();
        let plan=for_layout(&job).unwrap();
        let policy=Policy::new(&job,0).unwrap();
        let mut block=Block::new("row",0);
        let m=block.cell.board.add("assembling-machine-3",P(0,0),N,json!({})).unwrap();
        block.cell.board.entities[m].recipe="iron-gear-wheel".into();
        block.cell.board.add("fast-inserter",P(2,0),E,json!({})).unwrap();
        block.cell.board.belt(P(3,0),S).unwrap();
        block.inlet("iron-plate",2.,Pin::new(P(3,0),S),false);
        for x in -1..=1 {
            block.cell.board.belt(P(x,3),E).unwrap();
            block.cell.board.tag(P(x,3),"copper-plate");
        }
        let cell=block.finish().unwrap().cell;
        let options=job.inserters.scope(||terminals(&cell,&plan,&policy,32));
        let crossed=options.iter().find(|c|c.inputs[0].pin.p.1==4).unwrap();
        let p=crossed.inputs[0].pin.p;
        let hand=crossed.board.get(p.step(N,2)).unwrap();
        let shot=hand.stroke().unwrap();
        assert_eq!(shot.pickup.tile,p);
        assert_eq!(crossed.board.get(shot.drop.tile).unwrap().recipe,"iron-gear-wheel");
        assert_eq!(crossed.board.get(p.step(N,1)).unwrap().cargo,["copper-plate"]);
        assert_eq!(crossed.inputs[0].rate,2.);
    }
}
