//! Batch the x positions of a footprint into 128-bit words. A body blocks
//! any other contact. A launch clearance blocks only another body.
use crate::board::P;
use crate::solver::floor::{Footprint, Shape};

#[derive(Clone,Copy,Default)]
struct Word {
    body:u128,
    used:u128,
}

#[derive(Clone)]
pub(super) struct Grid {
    size:P,
    stride:usize,
    rows:Vec<Word>,
}

impl Grid {
    pub fn new(size:P)->Self {
        // The end sentinel lets a shifted read span two consecutive words.
        let stride=(size.0 as usize).div_ceil(128)+1;
        Self{size,stride,rows:vec![Word::default();stride*size.1 as usize]}
    }
    #[inline]
    fn blocked(&self,x:usize,y:usize,body:bool)->u128 {
        let i=y*self.stride+x/128;
        let s=x%128;
        let read=|q:Word|if body{q.used}else{q.body};
        let bits=read(self.rows[i]) >> s;
        if s==0 {bits} else {bits | read(self.rows[i+1])<<(128-s)}
    }
    pub(super) fn used(&self,p:P)->bool {
        !p.inside(self.size) || self.blocked(p.0 as usize,p.1 as usize,true)&1!=0
    }

    pub(super) fn dimensions(&self)->P {self.size}

    fn mark(&mut self,p:P,body:bool){
        debug_assert!(p.inside(self.size));
        let cell=&mut self.rows[p.1 as usize*self.stride+p.0 as usize/128];
        let bit=1u128<<(p.0%128);
        cell.used|=bit;
        if body {cell.body|=bit;}
    }
}

pub(super) struct Mask {
    pub lo:P,
    pub size:P,
    pub body_area:i32,
    pub body_size:P,
    pub footprint:Footprint,
    pixels:Vec<(usize,usize,bool)>,
}

impl Mask {
    pub fn new(shape:&Shape)->Self {
        Self::read(shape,Footprint::new(shape))
    }

    pub fn flexible(shape:&Shape)->Self {
        Self::read(shape,Footprint::with_clearances(shape,&shape.fixed_clearances()))
    }

    fn read(shape:&Shape,footprint:Footprint)->Self {
        let (lo,size,tiles)=footprint.raster();
        let pixels=tiles.iter().enumerate().filter(|(_,v)|**v!=0)
            .map(|(i,&v)|(i%size.0 as usize,i/size.0 as usize,v==2)).collect::<Vec<_>>();
        let body_area=pixels.iter().filter(|(_,_,body)|*body).count() as i32;
        Self{lo,size,body_area,body_size:shape.size,footprint,pixels}
    }

    pub fn reserve(&self,grid:&mut Grid,at:P,rect:bool){
        let start=at+self.lo;
        if rect {
            for p in crate::board::rect(start,start+self.size){grid.mark(p,true);}
        } else {
            for &(x,y,body) in &self.pixels {
                grid.mark(start+P(x as i32,y as i32),body);
            }
        }
    }

    /// The body is inside the production rectangle. A launch can touch
    /// either terminal column. Positions are returned in anchor coordinates.
    pub fn positions(&self,grid:&Grid,rect:bool,reserve:i32,mut visit:impl FnMut(P)){
        self.scan(grid, rect, reserve, |p|{visit(p);false});
    }

    pub fn fits(&self, grid:&Grid, reserve:i32)->bool {
        self.scan(grid,false,reserve,|_|true)
    }

    fn scan(&self,grid:&Grid,rect:bool,reserve:i32,mut accept:impl FnMut(P)->bool)->bool{
        let s=grid.size;
        let begin=if rect {1+reserve} else {(1+reserve+self.lo.0).max(0)};
        let end=if rect {s.0-self.size.0-1}
            else {(s.0-self.size.0).min(s.0-self.body_size.0-1+self.lo.0)};
        if begin>end || self.size.1>s.1 {return false;}
        for y in 0..=(s.1-self.size.1)as usize{
            for x in (begin as usize..=end as usize).step_by(128) {
                let n=(end as usize+1-x).min(128);
                let mut slots=u128::MAX>>(128-n);
                if rect {
                    for dy in y..y+self.size.1 as usize {
                        let mut dx=0;
                        while dx<self.size.0 as usize && slots!=0 {
                            let width=(self.size.0 as usize-dx).min(128);
                            let mut bits=grid.blocked(x+dx,dy,true);
                            let mut spill=if x+dx+128<s.0 as usize {grid.blocked(x+dx+128,dy,true)} else {0};
                            let mut length=1;
                            // A run of n forbidden offsets doubles by
                            // translating its union by n positions.
                            while length<width {
                                let step=length.min(width-length);
                                bits|=bits>>step | spill<<(128-step);
                                spill|=spill>>step;
                                length+=step;
                            }
                            slots&=!bits;
                            dx+=width;
                        }
                        if slots==0 {break;}
                    }
                } else {
                    for &(dx,dy,body) in &self.pixels {
                        slots &= !grid.blocked(x+dx,y+dy,body);
                        if slots==0 {break;}
                    }
                }
                while slots!=0 {
                    let px=x+slots.trailing_zeros() as usize;
                    slots&=slots-1;
                    if accept(P(px as i32,y as i32)-self.lo){return true;}
                }
            }
        }
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn shape(size:P, body:Vec<P>, clear:Vec<P>)->Shape {
        Shape{size,body,clear,..Shape::default()}
    }

    fn stencil(mut code:usize)->Shape {
        let mut body=vec![P(0,0)];
        let mut clear=vec![];
        for p in [P(-1,0),P(1,0),P(1,1),P(2,1)]{
            match code%3 {
                1=>clear.push(p),
                2 if p.0==1=>body.push(p),
                2=>clear.push(P(0,p.1+1)),
                _=>{}
            }
            code/=3;
        }
        shape(P(2,2),body,clear)
    }

    #[test]
    fn all_small_masks_match_the_placement_checker() {
        let size=P(9,6);
        let at=P(3,2);
        let patterns=(0..81).map(stencil).collect::<Vec<_>>();
        let masks=patterns.iter().map(Mask::new).collect::<Vec<_>>();
        for left in &masks {
            let mut grid=Grid::new(size);
            left.reserve(&mut grid,at,false);
            for (right,form) in masks.iter().zip(&patterns) {
                let mut seen=BTreeSet::new();
                right.positions(&grid,false,0,|p| {assert!(seen.insert(p));});
                for p in crate::board::rect(P::default(),size){
                    let expected=right.footprint.fits_boundary(p,form,size)
                        && !left.footprint.overlaps(&right.footprint,p-at);
                    assert_eq!(seen.contains(&p),expected,"{p:?} {:?} {:?}",form.body,form.clear);
                }
            }
        }
    }

    #[test]
    fn launches_can_share_space_and_coincide_with_loaders(){
        let left=Mask::new(&shape(P(1,1),vec![P(0,0)],vec![P(1,0)]));
        let right=Mask::new(&shape(P(1,1),vec![P(0,0)],vec![P(-1,0)]));
        let mut grid=Grid::new(P(8,4));
        left.reserve(&mut grid,P(2,2),false);
        let mut seen=BTreeSet::new();
        right.positions(&grid,false,0,|p|{seen.insert(p);});
        assert!(seen.contains(&P(1,2)));
        assert!(!seen.contains(&P(3,2)));
        assert!(seen.contains(&P(4,2)));
        let mut seen=BTreeSet::new();
        left.positions(&grid,false,0,|p|{seen.insert(p);});
        assert!(seen.contains(&P(6,2)));
    }

    #[test]
    fn deferring_a_junction_keeps_independent_guards(){
        use crate::board::{Pin,N,S};
        let mut s=shape(P(2,1),vec![P(0,0),P(1,0)],vec![P(0,-1),P(0,1),P(0,1)]);
        s.inputs=vec![Pin::new(P(0,0),N),Pin::new(P(0,0),S)];
        assert_eq!(Mask::new(&s).size,P(2,3));
        let turn=Mask::flexible(&s);
        assert_eq!((turn.lo,turn.size),(P(0,0),P(2,2)));
        let mut grid=Grid::new(P(5,2));
        turn.reserve(&mut grid,P(2,0),false);
        assert!(grid.used(P(2,1)));
    }

    #[test]
    fn wide_boxes_and_sparse_shapes_cross_word_boundaries(){
        for width in [17,126,129,258,388] {
            let grid_size=P(width,4);
            let mut grid=Grid::new(grid_size);
            let taken=[1,2,7,66,128,190,257,303];
            for &x in &taken {
                if x<width {grid.mark(P(x,1),true);}
            }
            for n in [1,2,3,6,7,8,11,16,31,32,57,98,127,128,129,130,256,260] {
                let mask=Mask::new(&shape(P(n,1),(0..n).map(|i|P(i,0)).collect(),vec![]));
                for rect in [true,false]{
                    let mut actual=vec![];
                    mask.positions(&grid,rect,0,|p|actual.push(p));
                    let expected=(0..4).flat_map(|y|(1..width-n).map(move |x|P(x,y)))
                        .filter(|p|p.1!=1 || !taken.iter().any(|x|(p.0..p.0+n).contains(x))).collect::<Vec<_>>();
                    assert_eq!(actual,expected,"width {width} span {n} rect {rect}");
                }
            }
        }
    }
}
