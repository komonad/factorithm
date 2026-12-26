//! The finite-window yield of a branch depends on the banks feeding that
//! branch. Other banks may discard the same ingredient at their overflow.
use super::production::Network;
use crate::{
    catalog::data,
    linear::scalar,
    plan::{Process, EPS},
};

#[derive(Clone, Copy, Debug)]
pub(super) struct Yield {
    pub mean: f64,
    pub variance: f64,
}

impl Yield {
    fn per_craft(op: &Process, item: &str) -> Self {
        let recipe = &data().recipes[&op.recipe];
        let p = scalar(&recipe.chance(item));
        let f = recipe
            .extra_count_fraction
            .as_ref()
            .and_then(|v| v[item].as_f64())
            .unwrap_or_default();
        let n = recipe
            .outputs
            .iter()
            .find(|(k, _)| k == item)
            .map_or(0., |(_, n)| *n)
            + f;
        let mean = op.outputs[item];
        // Productivity grants extra rolls. A shared roll affects covariance
        // between products, but each individual product has this marginal.
        let per_roll = f * (1. - f) + (1. - p) * n * n;
        Self {
            mean,
            variance: if n > EPS { mean / n * per_roll } else { 0. },
        }
    }

    fn through(self, child: Self) -> Self {
        Self {
            mean: self.mean * child.mean,
            variance: self.mean * child.variance + self.variance * child.mean * child.mean,
        }
    }

    pub fn span(self, crafts: f64) -> (f64, f64) {
        (self.mean * crafts, (self.variance * crafts).sqrt())
    }
}

impl Network<'_> {
    pub(super) fn margins<'a>(
        &'a self,
        feed: &str,
        branch: &'a Process,
    ) -> Vec<(&'a str, Yield, f64)> {
        let parent = Yield::per_craft(self.root, feed);
        branch
            .outputs
            .keys()
            .filter_map(|k| {
                let need = *self.factory.inputs_s.get(k)?;
                Some((
                    k.as_str(),
                    parent.through(Yield::per_craft(branch, k)),
                    need,
                ))
            })
            .collect()
    }

    pub(super) fn collectors(
        &self,
        feed: &str,
        branch: &Process,
        banks: std::ops::RangeInclusive<usize>,
        rate: f64,
        seconds: f64,
    ) -> usize {
        let demands = self.margins(feed, branch);
        let max = *banks.end();
        // Two deviations price a reserve without declaring a smaller set
        // infeasible. Use every available source if the reserve cannot fit.
        banks
            .into_iter()
            .find(|&n| {
                demands.iter().all(|(_, y, need)| {
                    let (mean, sd) = y.span(n as f64 * rate * seconds);
                    mean - 2. * sd + EPS >= need * seconds
                })
            })
            .unwrap_or(max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn random_count_at_both_stages_compounds_the_variance() {
        let inlet = Yield {
            mean: 0.01,
            variance: 0.0099,
        };
        let out = Yield {
            mean: 1.25,
            variance: 0.1875,
        };
        let (mean, sd) = inlet.through(out).span(16000.);
        assert!((mean - 200.).abs() < EPS);
        assert!((sd * sd - 277.5).abs() < EPS);
    }
}
