//! Circuit-controlled filters on a static transport graph. A positive signal
//! at any attainable stock level is sufficient for an upper bound.
use crate::{
    board::{Board, Entity},
    catalog::data,
    solver::Components,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Default)]
struct Signals<'a> {
    slots: usize,
    readers: Vec<usize>,
    bias: BTreeMap<&'a str, i64>,
    unknown: bool,
}

impl<'a> Signals<'a> {
    fn read(&mut self, id:usize, e: &'a Entity) {
        let control = &e.attrs["control_behavior"];
        if let Some(slots) = e.open_slots() {
            self.slots = self.slots.saturating_add(slots);
            self.readers.push(id);
        } else if e.name=="recycler" && control["read_contents"]==true {
            // A product stack can be read before the next recycling cycle.
            self.slots=self.slots.saturating_add(1);
            self.readers.push(id);
        } else if e.name == "constant-combinator" {
            if control["is_on"] == false { return; }
            let Some(sections) = control["sections"]["sections"].as_array() else {
                self.unknown = true;
                return;
            };
            for section in sections.iter().filter(|s| s["active"] != false) {
                if section["multiplier"].as_f64().is_some_and(|x|x != 1.) ||
                    section["group"].as_str().is_some_and(|s| !s.is_empty()) {
                    self.unknown = true;
                }
                for rule in section["filters"].as_array().into_iter().flatten() {
                    if rule["type"].as_str().is_some_and(|s|s!="item") ||
                        rule["quality"].as_str().is_some_and(|s|s!="normal") {continue;}
                    if let (Some(key), Some(value)) = (rule["name"].as_str(), rule["count"].as_i64()) {
                        let bias = self.bias.entry(key).or_default();
                        *bias = bias.saturating_add(value);
                    } else {
                        self.unknown = true;
                    }
                }
            }
        } else if !e.name.ends_with("inserter") || control["circuit_read_hand_contents"] == true {
            self.unknown = true;
        }
    }
}

/// Red and green networks are independent even when they meet at one arm.
#[derive(Default)]
pub(crate) struct Filters<'a> {
    inputs: BTreeMap<usize, [usize; 2]>,
    buses: BTreeMap<usize, Signals<'a>>,
}

impl<'a> Filters<'a> {
    pub(crate) fn new(b: &'a Board) -> Self {
        let mut filters = Self::default();
        let controlled = b.entities.iter().enumerate().filter(|(_,e)|
            e.name.ends_with("inserter") && e.attrs["use_filters"] == true &&
            e.attrs["control_behavior"]["circuit_set_filters"] == true
        ).map(|(i,_)|i).collect::<Vec<_>>();
        if controlled.is_empty() {return filters;}
        let mut networks = Components::new(4*b.entities.len());
        let mut pins = BTreeSet::new();
        for &[a,p,z,q] in &b.wires {
            if !(1..=4).contains(&p) || !(1..=4).contains(&q) ||
                !(1..=b.entities.len()).contains(&a) || !(1..=b.entities.len()).contains(&z) {continue;}
            let x=4*(a-1)+p-1;
            let y=4*(z-1)+q-1;
            networks.join(x,y);
            pins.extend([x,y]);
        }
        for id in controlled {
            let pair = [networks.root(4*id),networks.root(4*id+1)];
            for net in pair {filters.buses.entry(net).or_default();}
            filters.inputs.insert(id,pair);
        }
        for pin in pins {
            if let Some(bus)=filters.buses.get_mut(&networks.root(pin)) {
                bus.read(pin/4,&b.entities[pin/4]);
            }
        }
        filters
    }

    pub(crate) fn owns(&self, source:usize, id:usize, hand:&Entity, item:&str)->Option<bool>{
        let nets=self.inputs.get(&id)?;
        let mut readers=Vec::<usize>::new();
        let mut bias=0i64;
        for n in nets {
            let bus=&self.buses[n];
            if bus.unknown || hand.attrs["filter_mode"]=="blacklist" {return None;}
            readers.extend(&bus.readers);
            bias=bias.checked_add(*bus.bias.get(item).unwrap_or(&0))?;
        }
        if readers != [source] {return None;}
        if bias == -i64::from(i32::MAX) { return Some(false); }
        let capacity=crate::inserters::hand_capacity(&hand.name) as i64;
        (bias == 1-capacity && data().inventory_stack(item)? >= capacity as usize).then_some(true)
    }

    pub(crate) fn permits(&self, id:usize, e:&Entity, item:&str)->bool{
        let Some(pair)=self.inputs.get(&id) else{return crate::inserters::permits(e,item)};
        // Unmodelled senders and signal overflow cannot prove an absent path.
        let mut slots=0usize;
        let mut low=0i64;
        for n in pair {
            let s=&self.buses[n];
            if s.unknown{return true}
            slots=slots.saturating_add(s.slots);
            low=low.saturating_add(*s.bias.get(item).unwrap_or(&0));
        }
        let Some(stack)=data().inventory_stack(item) else{return true};
        let high=low.saturating_add(slots.saturating_mul(stack) as i64);
        if low<i64::from(i32::MIN) || high>i64::from(i32::MAX){return true}
        if e.attrs["filter_mode"]=="blacklist" {low<=0}else{high>0}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::{N,P,STACK,W};
    use serde_json::json;
    #[test]
    fn inventory_and_bias_share_only_the_receiving_arm() {
        let mut b=Board::default();
        let bin=b.add("steel-chest",P(0,0),N,json!({"bar":1})).unwrap();
        let arm=b.add(STACK,P(1,0),W,json!({"use_filters":true,
            "control_behavior":{"circuit_set_filters":true}})).unwrap();
        let bias=b.add("constant-combinator",P(0,1),N,json!({"control_behavior":{
            "sections":{"sections":[{"filters":[{"name":"stone","count":-15},
            {"name":"iron-plate","count":-2147483647}]}]}}})).unwrap();
        b.wire(arm,bias,2);
        assert!(!Filters::new(&b).permits(arm,&b.entities[arm],"stone"));
        b.wire(arm,bin,1);
        let f=Filters::new(&b);
        assert!(f.permits(arm,&b.entities[arm],"stone"));
        assert!(!f.permits(arm,&b.entities[arm],"iron-plate"));
        let output=b.belt(P(2,0),N).unwrap();
        let paths=super::super::Paths::new(&b);
        assert!(paths.layers("stone",&[],[bin].into_iter(),1)[output].iter().any(|&h|h>0));
        assert_eq!(paths.layers("iron-plate",&[],[bin].into_iter(),1)[output],[0;2]);
    }
}
