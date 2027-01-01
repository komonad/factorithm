//! Physical routing domains shared by the placement probe and the final negotiation.
//! Every layer uses the same row-major indexing as the routing grid.
use super::{Merge, Edge, Net};
use super::terminals::Domain;
use std::mem::size_of_val;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Costs {
    pub polish: i32,
    pub lock: bool,
    pub branch: bool,
    pub legalize: bool,
    pub pipe_passes: usize,
    pub bend: i32,
    pub preview: bool,
    pub relax: bool,
    pub early_bend: i32,
    pub archive: usize,
    pub hardware: Option<Hardware>,
}

impl Default for Costs {
    fn default() -> Self {
        Self { polish: 30, lock: true, branch: true, legalize: true, pipe_passes: 1, bend: 2,
            preview: false, relax: false, early_bend: 0, archive: 8, hardware: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Hardware {
    pub price: i32,
    pub passes: usize,
    pub extra_pairs: usize,
    pub exchanges: usize,
}

#[derive(Default, Hash, PartialEq, Eq)]
pub(crate) struct Obstacles(Vec<u64>);

impl Obstacles {
    pub fn insert(&mut self, id: usize) {
        let word = id / 64;
        if word >= self.0.len() {
            self.0.resize(word + 1, 0);
        }
        self.0[word] |= 1 << (id % 64);
    }

    pub fn contains(&self, id: usize) -> bool {
        self.0.get(id / 64).is_some_and(|word| word & (1 << (id % 64)) != 0)
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        self.0.iter().enumerate().flat_map(|(i, &bits)| {
            let mut word = bits;
            std::iter::from_fn(move || {
                if word == 0 {return None;}
                let id = 64 * i + word.trailing_zeros() as usize;
                word &= word - 1;
                Some(id)
            })
        })
    }
}

#[derive(Default, Hash, PartialEq, Eq)]
pub(crate) struct Request {
    pub w: usize,
    pub h: usize,
    pub rounds: usize,
    pub seed: u32,
    pub compact: bool,
    pub blocked: Obstacles,
    pub prices: Vec<(usize, i32)>,
    pub nets: Vec<Net>,
    pub domains: Vec<Domain>,
    pub departures: Vec<(usize,u8)>,
    pub hands: Vec<(usize, Vec<usize>)>,
    pub wet: Vec<(usize,usize)>,
    pub costs: Costs,
    pub patience: usize,
    pub reservations: Vec<(usize,bool)>,
    pub sockets: Vec<(usize,u8)>,
    pub headers: Vec<Vec<usize>>,
    /// Occupied interior tiles that lead to an unused face of a connected fluid box.
    pub through: Vec<(usize,u8)>,
    pub merges: Vec<Merge>,
    pub hull: Vec<u8>,
    pub cohesive: bool,
    /// Half-open bounds of the equipment and the price of opening a tile.
    pub outline: Option<([i32;4],i32)>,
}

fn heap<T>(v: &Vec<T>) -> usize {
    v.capacity() * std::mem::size_of::<T>()
}

impl Request {
    pub(super) fn bytes(&self) -> usize {
        size_of_val(self) + heap(&self.blocked.0) + heap(&self.prices) + heap(&self.departures)
            + heap(&self.domains)+self.domains.iter().map(Domain::bytes).sum::<usize>()
            + heap(&self.wet) + heap(&self.reservations) + heap(&self.sockets)
            + heap(&self.through) + heap(&self.headers) + self.headers.iter().map(heap).sum::<usize>()
            + heap(&self.merges) + heap(&self.hull) + heap(&self.nets)
            + self.nets.iter().map(|n|match n {
                Net::Pipe(points) => heap(points),
                _ => 0,
            }).sum::<usize>()
            + heap(&self.hands) + self.hands.iter().map(|(_, slots)|heap(slots)).sum::<usize>()
    }
}

#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) enum Solution {
    Missing(usize),
    Conflict { count: usize, nets: Vec<usize>, resources: Vec<usize> },
    Preview { occupied: Vec<usize>, hot: Vec<usize>, estimates: Vec<[usize;4]>, launches: Vec<[usize;2]> },
    Routed { rounds: usize, paths: Vec<Vec<Edge>>, merges: Vec<Merge>, choices: Vec<(usize,usize,usize)> },
}

impl Solution {
    pub(super) fn bytes(&self) -> usize {
        size_of_val(self) + match self {
            Self::Missing(_) => 0,
            Self::Conflict{nets, resources,..} => heap(nets) + heap(resources),
            Self::Preview{occupied, hot, estimates, launches} => heap(occupied) + heap(hot) + heap(estimates) + heap(launches),
            Self::Routed{paths,merges,choices,..} => heap(choices) + heap(paths) + heap(merges) + paths.iter().map(heap).sum::<usize>(),
        }
    }
}

#[test]
fn resource_masks_cover_word_and_layer_boundaries() {
    let mut set = Obstacles::default();
    for n in [127, 0, 63, 1, 1, 64, 190, 127, 512] {
        set.insert(n);
    }
    assert_eq!(set.iter().collect::<Vec<_>>(), [0, 1, 63, 64, 127, 190, 512]);
    assert_eq!(set.iter().collect::<Vec<_>>(), (0..=600).filter(|&i| set.contains(i)).collect::<Vec<_>>());
}
