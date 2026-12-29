//! The visible span is measured at the machines. Belt leads and pipe
//! mouths are separate clearance constraints at either end of a face.
use super::*;
use crate::synthesis::Block;
use std::collections::BTreeSet;

#[derive(Debug, Clone, Copy)]
pub(super) struct Face {
    pub id:usize,
    pub code:u8,
    pub width:i32,
    pub left:i32,
    pub size:P,
    pub side:i32,
    pub count:usize,
}

impl Face {
    pub fn read(id:usize, block:&Block, code:u8)->Option<Self>{
        let cell=&block.cell;
        let mut centers=cell.services.iter().flat_map(|s|&s.centers).copied().collect::<Vec<_>>();
        centers.sort_unstable();
        let first=*centers.first()?;
        let side=cell.board.get(first)?.size.0;
        if centers.iter().any(|&p|p.1!=first.1 || cell.board.get(p).is_none_or(|e|e.size!=P(side,side))){
            return None;
        }
        let left=first.0-side/2-cell.origin.0;
        let width=centers.last()?.0-first.0+side;
        Some(Self{id,code,width,left,size:cell.size,side,count:centers.len()})
    }

    pub fn slack(self)->i32 {self.width-self.count as i32*self.side}

    fn shoulder(self,other:Self)->i32{
        self.size.0-self.left-self.width+other.left
    }
}

#[derive(Clone)]
struct Band {
    members: Vec<Face>,
    unused: i32,
}

impl Band{
    fn make(faces:&[Face],mask:usize,span:i32,g:&Graph)->Option<Self>{
        if mask==0{return None;}
        let mut ids=faces.iter().enumerate().filter(|(i,_)|mask&(1<<i)!=0)
            .map(|(_,f)|f.id).collect::<BTreeSet<_>>();
        let mut members=Vec::new();
        let mut unused=span;
        while !ids.is_empty(){
            let id=*ids.iter().find(|&&id|!g.edges.iter().any(|(a,z)|z.owner==id && ids.contains(&a.owner)))?;
            ids.remove(&id);
            let face=*faces.iter().find(|f|f.id==id)?;
            unused-=face.width;
            if unused<0 || members.first().is_some_and(|f:&Face|f.size.1!=face.size.1 || f.side!=face.side) {
                return None;
            }
            members.push(face);
        }
        let shoulders=members.windows(2).map(|p|p[0].shoulder(p[1])).sum::<i32>();
        (unused>=shoulders).then_some(Self{members,unused})
    }

    fn place(&self,at:P,moves:&mut Vec<Move>)->i32{
        let mut x=at.0;
        let count=self.members.len();
        let gap=self.unused-self.members.windows(2).map(|p|p[0].shoulder(p[1])).sum::<i32>();
        for (i,&part) in self.members.iter().enumerate(){
            let offset=if count==1{gap/2}else{i as i32*gap/(count-1)as i32};
            moves.push(Move{id:part.id,code:part.code,at:P(x+offset-part.left,at.1)});
            x+=part.width;
            if let Some(next)=self.members.get(i+1){x+=part.shoulder(*next);}
        }
        self.members[0].size.1
    }
}

/// Each partition covers every work face once. The squared slack breaks
/// ties between packings of the same height in favour of equal spans.
fn partition(faces:&[Face],span:i32,pitch:i32,g:&Graph)->Option<Vec<Band>>{
    let states=1usize<<faces.len();
    let choices=(0..states).map(|mask|Band::make(faces,mask,span,g)).collect::<Vec<_>>();
    let mut dp=vec![(i32::MAX,i64::MAX,0);states];
    dp[0]=(0,0,0);
    for all in 1..states{
        let first=1<<all.trailing_zeros();
        let mut next=all;
        while next>0{
            if next&first!=0{
                if let Some(row)=&choices[next]{
                    let (height,cost,_)=dp[all^next];
                    if height!=i32::MAX{
                        dp[all]=dp[all].min((height+row.members[0].size.1+pitch,
                            cost+i64::from(row.unused).pow(2),next));
                    }
                }
            }
            next=(next-1)&all;
        }
    }
    let mut pending=states-1;
    let mut rows=Vec::new();
    while pending!=0 {
        let next=dp[pending].2;
        if next==0{return None;}
        rows.push(choices[next].as_ref()?.clone());
        pending^=next;
    }
    Some(rows)
}

fn permutations(order:&mut[usize],pos:usize,out:&mut Vec<Vec<usize>>){
    if pos==order.len(){out.push(order.to_vec());return;}
    for i in pos..order.len() {
        order.swap(i,pos);
        permutations(order,pos+1,out);
        order.swap(i,pos);
    }
}

pub(super) fn layouts(faces:&[Face],g:&Graph,pitch:i32)->Vec<Proposal>{
    let Some(span)=faces.iter().map(|f|f.width).max()else{return vec![];};
    let Some(rows)=partition(faces,span,pitch,g)else{return vec![];};
    if !(2..=5).contains(&rows.len()){return vec![];}
    let origin=1+pitch.max(rows.iter().map(|r|r.members[0].left).max().unwrap());
    let exit=g.blocks.iter().filter(|b|b.kind=="goal").map(|b|b.cell.size.0).max().unwrap_or(1);
    let mut orders=Vec::new();
    let mut ids=(0..rows.len()).collect::<Vec<_>>();
    permutations(&mut ids,0,&mut orders);
    let mut result=Vec::new();
    for order in orders {
        let mut y=pitch;
        let mut changes=Vec::new();
        let mut bands=vec![pitch/2];
        for id in order{
            y+=rows[id].place(P(origin,y),&mut changes);
            bands.push(y+pitch/2);
            y+=pitch;
        }
        changes.sort_unstable_by_key(|m|m.id);
        let edge=changes.iter().map(|m|m.at.0+faces.iter().find(|f|f.id==m.id).unwrap().size.0).max().unwrap();
        let size=P(edge+exit.max(pitch+1),y);
        let n=span/pitch;
        let start=origin+(span-1-n*pitch).div_euclid(2);
        let pads=bands.iter().flat_map(|&y|(0..=n).map(move|x|P(start+x*pitch,y))).collect();
        result.push(Proposal{size,changes,pads,cost:0});
    }
    result
}
