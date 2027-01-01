//! Use face overlaps to recover the repeat period and the row offsets.
//! All x coordinates are left edges, including even-sided machines.
use super::*;
use chains::Chain;

fn sizes(plan:&Plan, a:&Allocation)->Option<Vec<i32>> {
    a.units.iter().map(|u| {
        let machine=&plan.processes[u.step].machine;
        let P(w,h)=dimensions(machine,N);
        (w==h && w>0).then_some(w)
    }).collect()
}

fn interval(width:i32, next:i32, hands:usize)->Option<(i32,i32)>{
    let k=i32::try_from(hands).ok()?;
    (k<=width.min(next)).then_some((k-next,width-k))
}

pub(super) fn place(plan:&Plan,policy:&Policy,path:&Chain,a:&Allocation,
                     choice:Choice) -> Option<(Vec<P>,i32)> {
    let Choice{span,space,inset,branch,..}=choice;
    let n=a.outputs/2/branch;
    let w=sizes(plan,a)?;
    let base=a.outputs+(path.path.len()-1)*2*n;
    let root=w[base];
    if w[base..].iter().any(|&h|h!=root){return None}
    let mut coords=vec![P(0,0);w.len()];
    let reach=|i:usize| {
        let u=&a.units[i];
        let r=a.edges.iter().find(|e|e.src==i)?.rate;
        pose::needed(&u.item,r,policy,false)
    };
    let end=base-2*n;
    let (min,max)=interval(root,w[end],reach(base)?)?;
    let staggered=path.roots.len()>1;
    let mut pitch=0;
    let mut starts=if staggered {
        let (second,_)=interval(root,w[end],reach(base+1)?)?;
        let dx=max-inset;
        pitch=dx-second;
        if pitch<root || pitch<w[end] { return None }
        vec![dx]
    } else if span==1 {
        vec![max-inset]
    } else if span==2 {
        vec![min+inset,max-inset]
    } else {return None};
    let mut left=0;
    let mut right=root;
    let mut y=root;
    let mut rows=vec![];
    for j in (0..path.path.len()).rev(){
        let i=if j==0 {0} else {a.outputs+(j-1)*2*n};
        let size=w[i];
        if i<end {
            let prev=if j==0 {a.outputs} else {i+2*n};
            let (lo,hi)=interval(w[prev],size,reach(prev)?)?;
            if j==0 && branch==2 {
                starts=starts.iter().flat_map(|&x|[x+lo,x+hi]).collect();
            } else {
                for (k,x) in starts.iter_mut().enumerate() {
                    let outer=if k==0 && span>1 {lo}else{hi};
                    *x+=if a.units[i].feed.is_empty(){(lo+hi)/2}else{outer};
                }
            }
        }
        if starts.windows(2).any(|p| p[1]-p[0]<size){return None}
        left=left.min(*starts.first()?);
        right=right.max(*starts.last()?+size);
        y+=1;
        rows.push((i,starts.clone(),y));
        y+=size;
    }
    if !staggered {pitch=right-left+space;}
    for (i,c) in coords[base..].iter_mut().enumerate(){
        *c=P((i as i32)*pitch+root/2,root/2);
    }
    for (first,xs,y) in rows {
        let side=w[first];
        let n=if first==0 {n*branch}else{n};
        for i in 0..n {
            let x=(i/xs.len()) as i32*pitch+xs[i%xs.len()]+side/2;
            coords[first+i]=P(x,root-y-side+side/2);
            coords[first+n+i]=P(x,y+side/2);
        }
    }
    Some((coords,pitch))
}
