//! A manufacturing graph, its candidate physical implementations and the
//! connecting nets share a coordinate system. Entity construction and
//! routing check the selected assignment before it can enter the archive.
#[cfg(not(target_arch = "wasm32"))]
pub mod backend;
pub(crate) mod assembly;
pub(crate) mod assignment;
mod permutation;
pub(crate) mod domain;
pub(crate) mod finite;
pub(crate) mod floor;
mod packing;
pub(crate) mod nesting;
pub(crate) mod pressure;
pub(crate) mod throughput;
mod region;
pub(crate) use region::displacement;
pub(crate) mod shift;
mod support;

#[derive(Clone)]
pub(crate) struct Components(Vec<usize>);

impl Components {
    pub(crate) fn new(n: usize) -> Self {
        Self((0..n).collect())
    }

    pub(crate) fn root(&mut self, mut i: usize) -> usize {
        while self.0[i] != i {
            self.0[i] = self.0[self.0[i]];
            i = self.0[i];
        }
        i
    }

    pub(crate) fn join(&mut self, a: usize, b: usize) {
        let x = self.root(a);
        let y = self.root(b);
        self.0[x] = y;
    }

    pub(crate) fn merge(&mut self, members: &[usize]) {
        if let Some((&head, tail)) = members.split_first() {
            for &i in tail {
                self.join(i, head);
            }
        }
    }
}
