//! A terminal can stay with the general synthesizer, form an independent
//! row, split its population, or share a discharge with another product.
//! Index disjoint sets of such choices without materializing their product.
use super::*;

struct Groups {
    masks:Vec<u64>,
    by_item:Vec<Vec<usize>>,
    sizes:BTreeMap<u64,u64>,
}

impl Groups {
    fn new(catalog:&Catalog)->Option<Self> {
        let names=catalog.products();
        // The memoized count is exponential in distinct products. Large
        // instances still use the disjoint greedy sampler below.
        if names.len()>16 {return None;}
        let mut masks=Vec::new();
        let mut by_item=vec![vec![];names.len()];
        for i in 0..catalog.options(){
            let mut mask=0;
            for name in catalog.items(i) {
                let j=names[name];
                if mask&(1<<j)==0 {
                    by_item[j].push(i);
                    mask|=1<<j;
                }
            }
            masks.push(mask);
        }
        let mut groups=Self{masks,by_item,sizes:BTreeMap::from([(0,1)])};
        groups.count(groups.all())?;
        Some(groups)
    }

    fn all(&self)->u64{(1<<self.by_item.len())-1}

    fn count(&mut self, mask:u64)->Option<u64>{
        if let Some(&n)=self.sizes.get(&mask){return Some(n);}
        let i=mask.trailing_zeros() as usize;
        let mut total=self.count(mask&(mask-1))?;
        for j in 0..self.by_item[i].len() {
            let taken=self.masks[self.by_item[i][j]];
            if mask&taken==taken {
                total=total.checked_add(self.count(mask^taken)?)?;
            }
        }
        self.sizes.insert(mask,total);
        Some(total)
    }

    fn at(&self,mut ordinal:u64)->Vec<usize>{
        let mut state=self.all();
        let mut choices=Vec::new();
        while state!=0 {
            let i=state.trailing_zeros() as usize;
            let skip=self.sizes[&(state&(state-1))];
            if ordinal<skip {
                state&=state-1;
                continue;
            }
            ordinal-=skip;
            for &k in &self.by_item[i] {
                let taken=self.masks[k];
                if state&taken!=taken {continue;}
                let count=self.sizes[&(state^taken)];
                if ordinal<count {
                    choices.push(k);
                    state^=taken;
                    break;
                }
                ordinal-=count;
            }
        }
        choices
    }
}

impl Catalog {
    fn items(&self,i:usize)->Vec<&str>{
        if let Some(f)=self.families.get(i){
            vec![&f.rows[0].0,&f.rows[1].0]
        }else{vec![&self.eligible[i-self.len()].item]}
    }

    fn products(&self)->BTreeMap<&str,usize> {
        let mut names=BTreeMap::new();
        for i in 0..self.options(){
            for name in self.items(i){
                let j=names.len();
                names.entry(name).or_insert(j);
            }
        }
        names
    }

    pub(crate) fn options(&self)->usize{ self.len()+self.eligible.len() }

    /// Excludes the empty selection. The count precedes geometric,
    /// joint capacity and routing checks.
    #[cfg(not(target_arch="wasm32"))]
    pub(crate) fn groups(&self)->Option<u64>{
        Groups::new(self).map(|g|g.sizes[&g.all()]-1)
    }

    pub(crate) fn sample(&self,seed:u32,round:usize)->Vec<Program>{
        if self.options()==0 {return vec![];}
        let mut random=crate::solver::assembly::placement::mix(seed);
        let indices=if let Some(g)=Groups::new(self){
            let n=g.sizes[&g.all()]-1;
            let mut stride=(u64::from(random)%n).max(1);
            loop {
                let (mut a,mut b)=(n,stride);
                while b!=0{(a,b)=(b,a%b);}
                if a==1{break;}
                stride+=1;
            }
            let offset=(u128::from(seed)+u128::from(stride)*round as u128)%u128::from(n);
            g.at(1+offset as u64)
        }else{
            let mut order=(0..self.options()).collect::<Vec<_>>();
            let mut seen=std::collections::BTreeSet::new();
            random=random.wrapping_add(round as u32);
            order.sort_by_key(|&i| crate::solver::assembly::placement::mix(random^(i as u32)));
            order.retain(|&i|{
                let names=self.items(i);
                if names.iter().any(|k|seen.contains(k)){return false;}
                seen.extend(names);
                true
            });
            order
        };
        indices.into_iter().enumerate().map(|(position,index)|{
            self.choice(index,round.wrapping_add(position))
        }).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    #[test]
    fn all_nonempty_disjoint_selections_are_indexed_once()->Answer<()>{
        let job=Job::parse(include_str!("../../../../examples/early-trio.json"))?;
        let plan=crate::plan::for_layout(&job)?;
        job.inserters.scope(||job.quality.build(job.modules,||inserters::dispatch(&job,&plan,||{
            let catalog=Catalog::new(&plan);
            let g=Groups::new(&catalog).unwrap();
            let mut seen=BTreeSet::new();
            for i in 0..g.sizes[&g.all()] {
                let mut subset=g.at(i);
                let mut occupied=0;
                for &item in &subset {
                    assert_eq!(occupied&g.masks[item],0);
                    occupied|=g.masks[item];
                }
                subset.sort_unstable();
                assert!(seen.insert(subset));
            }
            fn walk(masks:&[u64],occupied:u64)->usize{
                1+masks.iter().enumerate().filter(|(_,m)|occupied&**m==0)
                    .map(|(i,m)|walk(&masks[i+1..],occupied|*m)).sum::<usize>()
            }
            assert_eq!(walk(&g.masks,0),seen.len());
            assert_eq!(catalog.groups(),Some(seen.len() as u64-1));
            Ok(())
        })))
    }
}
