//! Parallel residue belts share equipment rows. A pair belongs to one
//! belt, while either neighbour can use a beacon in the same column.
use super::*;

#[derive(Clone, Copy)]
struct Cell {
    line: usize,
    column: usize,
    upper: bool,
}

struct Plan {
    rows: Vec<Vec<Cell>>,
    cols: usize,
}

// Each internal band carries the lower face of one line and the upper
// face of the next. Filling the earlier band first leaves the largest
// feasible interval for the next line.
fn fit(counts: &[usize], cols: usize) -> Option<Plan> {
    let mut rows = vec![Vec::new(); counts.len() + 1];
    for (i, &count) in counts.iter().enumerate() {
        let top = count.min(cols - rows[i].len());
        if count - top > cols {
            return None;
        }
        for j in 0..count {
            let upper = j < top;
            let row = &mut rows[i + usize::from(!upper)];
            row.push(Cell { line: i, column: row.len(), upper });
        }
    }
    Some(Plan {rows, cols})
}

fn share(bank:&Bank, towers:&Board, origin:P, upper:bool) -> f64 {
    let mut work=bank.handling;
    for (i,m) in bank.pose.machines.iter().enumerate() {
        let P(x,y)=m.pos;
        let center=origin+if upper {P(bank.pose.size.0-x,1-y)} else {m.pos};
        let hits=crate::towers::coverage_on(towers,center,crate::board::dimensions(RECYCLER,m.direction));
        work=work.max(bank.duty[i][hits.min(2)]);
    }
    work.recip()
}

impl Plan {
    fn render(&self, banks:&[&Bank], ends:&[P], feed:&[&Rates], gap:&[bool],
        reverse:bool, bias:i32, job:&Job) -> Option<Board> {
        let mut towers=Board::default();
        let mut x=ends.iter().map(|p|p.0).max()?;
        let mut xs=Vec::with_capacity(self.cols);
        let size=banks[0].pose.size;
        let mut lines=vec![Vec::new();banks.len()];
        let mut slots=Vec::new();
        for col in 0..self.cols {
            xs.push(x);
            x+=size.0;
            if gap.get(col)==Some(&true) {
                slots.push((x+1,col));
                x+=3;
            }
        }
        for (i,row) in self.rows.iter().enumerate() {
            let flip=reverse && i%2==1;
            let axis=|c:usize| if flip { self.cols-1-c } else { c };
            for &unit in row {
                let pos=P(xs[axis(unit.column)],ends[unit.line].1);
                lines[unit.line].push((pos,unit.upper));
            }
            for &(x,col) in &slots {
                let near=row.get(axis(col)).or_else(||row.get(axis(col+1)))?;
                let low=if i==0 {ends[0].1-size.1+1} else {ends[i-1].1+2};
                let high=if i==ends.len() {ends[i-1].1+size.1-1} else {ends[i].1-2};
                if low>high {return None;}
                let y=match bias {
                    0=>(low+high)/2,
                    1=>low,
                    2=>high,
                    _ if near.upper=>high,
                    _=>low,
                };
                towers.beacon(P(x,y)).ok()?;
            }
        }
        let mut result=Board::default();
        for (i,units) in lines.iter().enumerate() {
            let bank=banks[i];
            let shares=units.iter().map(|&(at,upper)|share(bank,&towers,at,upper)).collect::<Vec<_>>();
            let sum=shares.iter().sum::<f64>();
            if !sum.is_finite() || sum+EPS<1. {return None;}
            let normal=bank.pickups.iter().map(|p|p.feed_s).sum::<f64>();
            let peak=bank.pickups.iter().map(|p|p.peak_s).sum::<f64>();
            let mut last=None;
            for (&(at,upper),fraction) in units.iter().zip(shares) {
                let mut intake=bank.pickups[0];
                intake.feed_s=normal*fraction/sum;
                intake.peak_s=peak*fraction/sum;
                let surge=if job.floor.get("recovery_capacity").is_some_and(|v|v=="envelope") {
                    intake.peak_s
                }else {0.};
                intake.arms=(intake.feed_s.max(surge)/intake.hand_s).ceil().max(1.) as i32;
                if intake.arms>bank.pose.face {return None;}
                last=bank.pickups(upper,intake.arms).map(|v|at.0+v).chain(last).max();
                bank.pair(&mut result,at,upper,feed[i],intake).ok()?;
            }
            for x in ends[i].0..=last? {
                let p=P(x,ends[i].1);
                result.belt(p,E).ok()?;
                for k in feed[i].keys(){result.tag(p,k);}
            }
        }
        result.append(&towers,P::default()).ok()?;
        Some(result)
    }
}

pub(in crate::salvage) fn matrix(
    lines:&[(&Schedule,&Rates)],board:&mut Board,ends:&[P],job:&Job
) -> Option<()> {
    let banks=lines.iter().map(|(s,_)|s.0.straight_bank()).collect::<Option<Vec<_>>>()?;
    let feed=lines.iter().map(|&(_,f)|f).collect::<Vec<_>>();
    let size=banks.first()?.pose.size;
    if banks.len()!=ends.len() || banks.len()<2 || banks.iter().any(|b|b.pose.size!=size)
        || ends.windows(2).any(|r|r[1].1-r[0].1<=size.1) {return None;}
    let counts=banks.iter().map(|b|b.pairs as usize).collect::<Vec<_>>();
    let minimum=counts.iter().sum::<usize>().div_ceil(banks.len()+1);
    let maximum=counts.iter().copied().max()?;
    let mut options=Vec::new();
    for cols in minimum..=maximum {
        let Some(plan)=fit(&counts,cols) else {continue;};
        let mut gaps=vec![vec![false;cols-1]];
        if job.beacons && job.rules().machines[RECYCLER].beacons {
            for phase in [0,1] {
                gaps.push((0..cols-1).map(|i| i%2==phase).collect());
            }
            gaps.push(vec![true;cols-1]);
        }
        gaps.sort();
        gaps.dedup();
        for gap in gaps {
            let n=gap.iter().filter(|&&b|b).count();
            options.push((size.0*cols as i32+3*n as i32,n,cols,gap));
        }
        if plan.rows.iter().any(Vec::is_empty){break;}
    }
    options.sort();
    for (_,_,cols,gap) in options {
        let plan=fit(&counts,cols)?;
        for bias in 0..if gap.contains(&true) {4} else {1} {
            for reverse in [false,true] {
                let Some(b)=job.quality.build(job.modules, || plan.render(&banks,ends,&feed,&gap,reverse,bias,job)) else {continue;};
                if b.occ.keys().any(|p|board.get(*p).is_some()||board.reserved.contains(p)){continue;}
                board.append(&b,P::default()).ok()?;
                return Some(());
            }
        }
    }
    None
}
