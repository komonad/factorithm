//! Downstream feeds pass all earlier banks. A crossing lane must remain
//! open through every bank in that prefix, including the intervening turns.
use super::{path, Block, Rack, E, P};
use std::cmp::Reverse;

#[derive(Clone)]
struct Prefix {
    chain: Vec<usize>,
    clear: Vec<bool>,
    gap: usize,
    room: usize,
}

fn candidates(blocks: &[Block], rows: i32, pitch: i32) -> Vec<(Vec<usize>, i32)> {
    let n = blocks.len();
    let reach = blocks
        .iter()
        .map(|b| {
            let width = b.board.bounds().1 .0 + 4;
            (0..rows)
                .flat_map(|i| (1 - pitch..pitch).map(move |d| i * pitch + d))
                .map(|y| path(&b.board, P(-2, y), width, E).is_some())
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let middle = (pitch - 1) / 2;
    let mut best = Vec::new();
    for above in 0..pitch {
        let access = reach
            .iter()
            .map(|table| {
                table
                    .chunks((2 * pitch - 1) as usize)
                    .flat_map(|row| {
                        (-above..pitch - above)
                            .filter(|&d| d != 0)
                            .map(|d| row[(d + pitch - 1) as usize])
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>();
        let mut beam = vec![Prefix {
            chain: Vec::new(),
            clear: vec![true; access[0].len()],
            gap: 0,
            room: 0,
        }];
        for depth in 0..n {
            let mut expand = Vec::new();
            let left = n - depth - 1;
            for state in &beam {
                let mut distinct = std::collections::BTreeSet::new();
                for (i, open) in access.iter().enumerate() {
                    if state.chain.contains(&i)
                        || !distinct.insert((open, blocks[i].board.bounds()))
                    {
                        continue;
                    }
                    let mut next = state.clone();
                    next.chain.push(i);
                    for (ok, &can_cross) in next.clear.iter_mut().zip(open) {
                        *ok &= can_cross;
                    }
                    for lanes in next.clear.chunks((pitch - 1) as usize) {
                        let width = lanes.iter().filter(|&&p| p).count();
                        next.gap += left.saturating_sub(width);
                        next.room += width * left;
                    }
                    expand.push(next);
                }
            }
            expand.sort_by_key(|p| (p.gap, Reverse(p.room)));
            expand.truncate(6);
            beam = expand;
        }
        for p in beam {
            best.push((
                p.gap,
                Reverse(p.room),
                above.abs_diff(middle),
                p.chain,
                above,
            ));
        }
    }
    best.sort();
    best.into_iter()
        .map(|(_, _, _, order, above)| (order, above))
        .collect()
}

impl Rack {
    pub(in crate::salvage) fn reorder(
        blocks: &mut Vec<Block>,
        rows: i32,
        pitch: i32,
        feed: &str,
    ) -> Option<(Self, Vec<i32>)> {
        if blocks.len() < 2 || pitch < 2 {
            return None;
        }
        let middle = (pitch - 1) / 2;
        for (order, above) in candidates(blocks, rows, pitch)
            .into_iter()
            .take(2 * pitch as usize)
        {
            if [middle, 0, pitch - 1].contains(&above) && order.iter().copied().eq(0..blocks.len())
            {
                continue;
            }
            let Ok(rack) = Self::in_band(blocks, &order, rows, pitch, feed, above) else {
                continue;
            };
            let mut pool = std::mem::take(blocks);
            *blocks = order
                .iter()
                .map(|&i| std::mem::take(&mut pool[i]))
                .collect();
            let retry = [middle, 0, pitch - 1]
                .into_iter()
                .filter(|&side| side != above)
                .collect();
            return Some((rack, retry));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn solid_bank_moves_after_the_final_crossing() {
        let mut blocks = vec![Block::default(), Block::default()];
        for b in &mut blocks {
            b.board.belt(P(0, 0), E).unwrap();
        }
        for y in [-2, -1, 1, 2] {
            for x in 0..20 {
                blocks[0]
                    .board
                    .add("steel-chest", P(x, y), 0, serde_json::json!({}))
                    .unwrap();
            }
        }
        assert!(Rack::pack(&blocks, &[0, 1], 1, 3, "scrap").is_err());
        let (rack, _) = Rack::reorder(&mut blocks, 1, 3, "scrap").unwrap();
        assert_eq!(blocks[0].board.entities.len(), 1);
        assert_eq!(rack.slots.len(), 2);
    }
}
