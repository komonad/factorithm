//! A trial can reach the same negotiated grid through independent changes
//! to recipe grouping, lane order and equipment. Results include the merge
//! instructions needed to replay the negotiation on a fresh board.
use super::{Request, Solution};
use std::cell::RefCell;
use std::collections::HashMap;

thread_local!{
    static CURRENT:RefCell<Option<Table>>=const{RefCell::new(None)};
}

// Each simultaneous worker owns a table. Eviction changes only recomputation.
const CAP:usize=8*1024*1024;

#[derive(Hash,PartialEq,Eq)]
struct Key{
    request: Request,
    reach: [i32; 3],
    stack:bool,
    long:bool,
}

#[derive(Default)]
struct Table{
    rows:HashMap<Key,Solution>,
    bytes:usize,
    hits:usize,
    misses:usize,
}

pub(crate) struct Batch(Option<Table>);

pub(crate) fn batch()->Batch{
    Batch(CURRENT.with(|t|t.replace(Some(Table::default()))))
}

impl Drop for Batch {
    fn drop(&mut self) {
        let _table=CURRENT.with(|t|t.replace(self.0.take()));
        #[cfg(not(target_arch="wasm32"))]
        if let Some(t)=_table.filter(|_|std::env::var_os("FBG_LAYOUT_TIMING").is_some()){
            eprintln!("{{\"reused_routes\":{},\"computed_routes\":{}}}",t.hits,t.misses);
        }
    }
}

pub(crate) fn solve(request: Request) -> Solution {
    if !CURRENT.with(|t| t.borrow().is_some()) {
        return super::negotiate(&request);
    }
    let tiers = crate::inserters::tiers();
    let key = Key {
        request,
        reach: [
            tiers.primary().reach(),
            tiers.secondary().map_or(0, |t| t.reach()),
            crate::catalog::data().pipe_reach,
        ],
        stack: crate::inserters::allowed(crate::board::STACK),
        long: crate::inserters::allowed(crate::inserters::LONG),
    };
    let hit = CURRENT.with(|store| {
        let mut slot = store.borrow_mut();
        let table = slot.as_mut()?;
        let entry = table.rows.get(&key)?;
        table.hits += 1;
        Some(entry.clone())
    });
    if let Some(v) = hit {
        return v;
    }
    let out = super::negotiate(&key.request);
    let bytes = std::mem::size_of::<Key>() - std::mem::size_of::<Request>() + key.request.bytes() + out.bytes();
    CURRENT.with(|store| {
        let mut slot = store.borrow_mut();
        let table = slot.as_mut().unwrap();
        table.misses += 1;
        if bytes > CAP {return;}
        if table.bytes + bytes > CAP {
            table.rows.clear();
            table.bytes = 0;
        }
        table.rows.insert(key, out.clone());
        table.bytes += bytes;
    });
    out
}
