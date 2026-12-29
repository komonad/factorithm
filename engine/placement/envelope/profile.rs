//! Each prefix and suffix encloses its pins. At the current coordinates,
//! one of these two intervals witnesses each side of the orthogonal hull.
//! Pricing that witness gives a tight upper bound for the next displacement.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct Pin {
    pub group: usize,
    pub left: i32,
    pub right: i32,
}

pub(super) struct Profile {
    rows: Vec<Vec<Pin>>,
    first: i32,
}

impl Profile {
    pub fn new(b: &Board, axis: Axis, groups: &[usize]) -> Self {
        let (lo,hi) = b.bounds();
        let base = axis.other(lo);
        let mut rows = vec![vec![];axis.other(hi-lo) as usize];
        for (i,e) in b.entities.iter().enumerate() {
            if e.external() || e.name == POWER { continue }
            let start = axis.other(e.pos) - axis.other(e.size)/2 - base;
            let left = axis.along(e.pos) - axis.along(e.size)/2;
            let right = left + axis.along(e.size) - 1;
            let pin = Pin {group:groups[i], left, right};
            for v in start..start+axis.other(e.size) {
                rows[v as usize].push(pin);
            }
        }
        Self::from_rows(rows,base)
    }

    pub fn from_rows(mut rows:Vec<Vec<Pin>>,base:i32) -> Self {
        let start = rows.iter().position(|r|!r.is_empty()).unwrap_or(0);
        rows.drain(..start);
        while rows.last().is_some_and(Vec::is_empty) { rows.pop(); }
        Self { rows, first: base + start as i32 }
    }

    pub fn variables(&self) -> usize { 4*self.rows.len() }

    fn scan(&self, g: &mut Cut, origin: usize, reverse: bool) -> Vec<Edges> {
        let mut edges: Vec<Edges> = Vec::with_capacity(self.rows.len());
        for rank in 0..self.rows.len() {
            let index = if reverse {self.rows.len()-1-rank} else {rank};
            let row = &self.rows[index];
            let mut l = row.iter().map(|p|p.left).min().unwrap_or(i32::MAX);
            let mut r = row.iter().map(|p|p.right).max().unwrap_or(i32::MIN);
            let a = origin+2*rank;
            let z = a+1;
            if let Some(prev) = edges.last() {
                l = l.min(prev.l);
                r = r.max(prev.r);
                g.separate(a,prev.a,prev.l-l);
                g.separate(prev.z,z,r-prev.r);
            }
            for &pin in row {
                g.separate(a,pin.group,pin.left-l);
                g.separate(pin.group,z,r-pin.right);
            }
            edges.push(Edges {l,r,a,z});
        }
        if reverse { edges.reverse(); }
        edges
    }

    pub fn constrain(&self, g:&mut Cut, first:usize, radius:i32, density:bool, price:i64) -> Option<Edges> {
        let front = self.scan(g,first,false);
        let back = self.scan(g,first+2*self.rows.len(),true);
        let limits = *front.last()?;
        g.restrict(limits.a,0,radius);
        g.restrict(limits.z,-radius,0);
        let box_price = if density { price*(1 + 4*i64::from(radius)*self.rows.len() as i64) } else {price/4};
        g.price(limits.a, -box_price);
        g.price(limits.z, box_price);
        for (i,(f,b)) in front.iter().zip(&back).enumerate() {
            if f.l.max(b.l) > f.r.min(b.r) {
                // An empty row between disconnected pieces has zero area.
                continue;
            }
            let toward_start = 2*i < self.rows.len();
            let left = if f.l>b.l || (f.l==b.l && toward_start) { f.a } else { b.a };
            let right = if f.r<b.r || (f.r==b.r && toward_start) { f.z } else { b.z };
            g.price(left, -price);
            g.price(right, price);
        }
        Some(limits)
    }

    pub fn cross(&self) -> (i32,i32) {
        (self.first,self.first+self.rows.len() as i32)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Edges {
    pub l:i32,
    pub r:i32,
    pub a:usize,
    pub z:usize,
}
