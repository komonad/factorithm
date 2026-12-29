//! A single machine row can feed both lanes on its discharge side.
//! Select the side-load window together with the inserter pads so that
//! every output hand still has a straight receiving belt.
use super::*;
use crate::weave;

pub(in crate::synthesis) struct Collector<'a> {
    pub item: &'a str,
    pub rate: f64,
    pub policy: &'a Policy,
    pub plan: &'a Plan,
    pub width: i32,
    pub y: i32,
}

impl Collector<'_> {
    fn install(&self, board: &mut Board, centers: &[P], cut: usize, x: i32) -> Option<Pin> {
        let y = self.y;
        let mut contacts = [Vec::new(), Vec::new()];
        for (i, center) in centers.iter().enumerate() {
            let start = center.0 - self.width / 2;
            let pads = weave::pads(board, (start..start + self.width).filter(|&u| {
                if i < cut { u < x } else { u > x + 2 }
            }), center.0, y - 1);
            let rate = self.rate / centers.len() as f64;
            let n = hands::transfer(board, &pads, S, self.item, rate, self.policy, Some(self.plan))?;
            contacts[usize::from(i >= cut)].extend(pads[..n].iter().map(|p| p.0));
        }
        let [mut first,mut second] = contacts;
        // The west neighbour fixes the receiving belt's direction. Without it
        // the southbound approach forms a bend and preserves its input lane.
        first.push(x-1);
        second.extend([x+1, x+2]);
        weave::collect(board, y, self.item, first).ok()?;
        let end=weave::collect(board, y, self.item, second).ok()?;
        for (p,d) in [(P(x,y),N),(P(x,y-1),E),(P(x+1,y-1),E),(P(x+2,y-1),S)] {
            board.belt(p,d).ok()?;
            board.tag(p,self.item);
        }
        Some(Pin::new(end, E))
    }

    pub(in crate::synthesis) fn build(&self, block: &mut Block) -> Option<()> {
        let [service] = block.cell.services.as_slice() else {return None;};
        let centers=&service.centers;
        let count=centers.len();
        let lane=(data().belt_rate(self.item)*0.5).min(self.policy.row_limit.unwrap_or(f64::INFINITY));
        let mut choices=Vec::new();
        for cut in 1..count {
            let peak=cut.max(count-cut) as f64 * self.rate / count as f64;
            if peak > lane + EPS {continue;}
            let left=centers[cut-1].0;
            let right=centers[cut].0;
            for x in left-self.width/2+1..=right+(self.width-1)/2-3 {
                if (x..=x+2).any(|u| (self.y-1..=self.y).any(|v| {
                    let p=P(u,v);
                    block.cell.board.occ.contains_key(&p) || block.cell.board.reserved.contains(&p)
                })) {continue;}
                let priority=(cut.abs_diff(count-cut),(left+right-2*(x+1)).abs());
                choices.push((priority,cut,x));
            }
        }
        choices.sort_unstable();
        for (_,cut,x) in choices {
            let mut draft=block.cell.board.clone();
            let Some(out)=self.install(&mut draft,centers,cut,x) else {continue;};
            let mut right=service.clone();
            right.centers=centers[cut..].to_vec();
            right.required*=right.centers.len() as f64/count as f64;
            let first=&mut block.cell.services[0];
            first.centers.truncate(cut);
            first.required-=right.required;
            block.cell.services.push(right);
            block.cell.board=draft;
            block.kind="duplex";
            block.outlet(self.item,self.rate,out);
            return Some(());
        }
        None
    }
}
