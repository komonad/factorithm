//! Single-material handoffs. Inventory size bounds the transient backlog,
//! while the incident edges carry equal rates at steady state.
use crate::board::{Board, Entity, N, P};
use crate::catalog::data;
use crate::plan::{Answer,EPS};
use crate::inserters;
use serde_json::{json,Value};

pub(crate) const CHEST:&str="steel-chest";

#[derive(Clone, Copy, Debug)]
pub(crate) struct Buffer<'a> {
    pub item: &'a str,
    pub open: usize,
}

/// The single exposed tile can be a belt or a chest. Compare two complete
/// swings on each medium, including the time spent unloading and repicking.
/// Rates only select extra topologies. Actual poses and service are checked
/// independently for every incident edge.
pub(crate) fn bottleneck(item:&str,duty:f64,peak:f64,total:f64)->bool{
    let db=data();
    let mut belt=0f64;
    let mut inventory=0f64;
    for (arm,proto) in &db.inserters {
        if !inserters::allowed(arm) || proto.burner {continue}
        let capacity=inserters::hand_capacity(arm);
        let fraction=db.stack(item).min(capacity) as f64 / capacity as f64;
        let rate=|mode:&str|inserters::throughput(arm,mode)*fraction;
        inventory=inventory.max(rate("relay-inventory").min(rate("direct")));
        for tier in inserters::tiers().iter() {
            belt=belt.max(rate(&format!("relay-{}",tier.key)));
        }
    }
    peak<=inventory*duty+EPS
        && (peak>belt*duty+EPS || total>db.belt_rate(item)+EPS)
}

impl<'a> Buffer<'a> {
    pub(crate) fn new(item:&'a str, surface:&str, burst:usize)->Option<Self>{
        let db=data();
        if db.is_fluid(item) {return None}
        let open=burst.max(1).div_ceil(db.inventory_stack(item)?);
        (open<=db.steel_chest_slots && db.allowed(CHEST,surface)).then_some(Self{item,open})
    }

    pub(crate) fn install(self, board:&mut Board, p:P)->Answer<()> {
        let capacity=data().steel_chest_slots;
        if self.open==0 || self.open>capacity {return Err("中转箱开放格数超出容量".into())}
        board.add(CHEST,p,N,bar(self.open))?;
        board.tag(p,self.item);
        Ok(())
    }
}

/// Blueprint bars count open slots. LuaInventory.set_bar takes the
/// one-based index of the first closed slot.
pub(crate) fn bar(open:usize)->Value {
    if (1..data().steel_chest_slots).contains(&open) {json!({"bar":open})}else{json!({})}
}

/// Mixed inventories share slots. Budget a partly filled stack for every
/// material before rounding up the remaining working stock.
pub(crate) fn working_stock<'a>(stock:impl IntoIterator<Item=(&'a str,usize)>)->Value{
    let mut slots=0;
    for (item,n) in stock {
        let Some(stack)=data().inventory_stack(item)else{return json!({})};
        slots+=n.max(1).div_ceil(stack);
    }
    bar(slots)
}

impl Entity {
    pub(crate) fn open_slots(&self)->Option<usize> {
        if self.name!=CHEST {return None}
        let max=data().steel_chest_slots;
        match self.attrs.get("bar"){
            None=>Some(max),
            Some(v)=>usize::try_from(v.as_u64()?).ok().filter(|&n|n<=max)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_transfer_bottleneck_opens_a_relay(){
        assert!(!bottleneck("copper-cable",1.,3.,6.));
        assert!(!bottleneck("iron-plate",1.,80.,180.));
        assert!(bottleneck("iron-plate",1.,100.,100.));
        assert!(bottleneck("iron-plate",1.,76.,304.));
        assert!(!bottleneck("iron-plate",1.,150.,150.));
    }

    #[test]
    fn inventory_bar_reserves_whole_stacks() {
        let mut b=Board::default();
        for (x,qty,n) in [(0,1,1),(1,100,1),(2,101,2),(3,4800,48)] {
            let p=P(x,0);
            Buffer::new("iron-plate","nauvis",qty).unwrap().install(&mut b,p).unwrap();
            assert_eq!(b.get(p).unwrap().open_slots(),Some(n));
        }
        assert!(Buffer::new("iron-plate","nauvis",4801).is_none());
        assert!(Buffer::new("water","nauvis",1).is_none());
    }
}
