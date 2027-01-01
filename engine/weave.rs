//! Schedule two belt tiers on one row of tiles. A hand needs an exposed belt
//! tile or tunnel mouth inside the X interval of its own machine.

use crate::board::{Board, E, EXPRESS, P, TURBO};
use crate::catalog::data;
use crate::plan::Answer;
use serde_json::json;
use std::collections::BTreeMap;

mod access;
mod row;
pub(crate) use access::{collect, feed, pads};
pub(crate) use row::Front;

pub(crate) const DORMANT: i32 = -1;
/// Distance from the second belt's first underground mouth to the first pickup window.
pub(crate) const LEAD: i32 = 3;
pub(crate) const ENDED: i32 = -2;
const GAP: u8 = 0;
const BELT: u8 = 1;
const IN: u8 = 2;
const OUT: u8 = 3;

fn moves(age: i32, limit: i32) -> Vec<(u8, i32)> {
    if age == ENDED {
        return vec![(GAP, ENDED)];
    }
    if age == DORMANT {
        return vec![(GAP, DORMANT), (BELT, 0), (IN, 1)];
    }
    if age == 0 {
        return vec![(GAP, ENDED), (BELT, 0), (IN, 1)];
    }
    let mut options = Vec::new();
    if age >= 2 {
        options.push((OUT, 0));
    }
    if age < limit {
        options.push((GAP, age + 1));
    }
    options
}

type State = (i32, i32, usize, usize);
type Cost = (usize, usize, Vec<u8>);

/// The interval endpoints are inclusive. Each window requires at least the
/// requested number of exposed tiles for each of the two independent belts.
pub(crate) fn schedule_windows(
    left: i32,
    right: i32,
    windows: &[(i32, i32, usize, usize)],
    initial: [i32; 2],
    through: Option<usize>,
) -> Option<Vec<u8>> {
    schedule_access(left, right, windows, initial, through, |_| (true, true))
}

/// The belt surface and the adjacent inserter tile are independent resources.
/// An underground mouth exposes a belt tile. A buried span exposes neither.
pub(crate) fn schedule_access(
    left: i32,
    right: i32,
    windows: &[(i32, i32, usize, usize)],
    initial: [i32; 2],
    through: Option<usize>,
    access: impl FnMut(i32) -> (bool, bool),
) -> Option<Vec<u8>> {
    schedule(
        left,
        right,
        windows,
        initial,
        through,
        Boundary::Free,
        access,
    )
}

enum Boundary {
    Free,
    Split(i32),
    SideInlet(i32),
}

/// The secondary track starts with a turn at its rightmost surface tile.
/// The primary track must continue to the facing outlet on its own tier.
pub(crate) fn returning(
    left: i32,
    right: i32,
    windows: &[(i32, i32, usize, usize)],
    turn: i32,
    access: impl FnMut(i32) -> (bool, bool),
) -> Option<Vec<u8>> {
    schedule(
        left,
        right,
        windows,
        [DORMANT; 2],
        Some(0),
        Boundary::SideInlet(turn),
        access,
    )
}

fn schedule(
    left: i32,
    right: i32,
    windows: &[(i32, i32, usize, usize)],
    initial: [i32; 2],
    through: Option<usize>,
    boundary: Boundary,
    mut access: impl FnMut(i32) -> (bool, bool),
) -> Option<Vec<u8>> {
    if left > right
        || through.is_some_and(|i| i >= 2)
        || windows.windows(2).any(|a| a[0].1 >= a[1].0)
        || windows
            .iter()
            .any(|&(a, z, n, m)| a < left || a > z || z > right || n + m > (z - a + 1) as usize)
    {
        return None;
    }
    let mut states = BTreeMap::from([(
        (initial[0], initial[1], 0usize, 0usize),
        (0, 0, Vec::<u8>::new()),
    )]);
    let tiers = crate::inserters::tiers();
    let primary = tiers.primary().reach();
    let aux = tiers.secondary();
    let secondary = aux.map_or(primary, |t| t.reach());
    let mut ranges = windows.iter().peekable();
    for x in left..=right {
        let (surface_free, arm_free) = access(x);
        let current = ranges.peek().copied().copied();
        let start = current.filter(|w| w.0 == x);
        let end = current.is_some_and(|w| w.1 == x);
        if end {
            ranges.next();
        }
        let mut next = BTreeMap::<State, Cost>::new();
        for ((a, b, n, m), (pairs, surface, path)) in states {
            let [n, m] = start.map_or([n, m], |w| [w.2, w.3]);
            for (i, u) in moves(a, primary) {
                // The last tile before an opposed feed must be exposed.
                // A tunnel across this boundary would join the two inlets.
                if matches!(boundary,Boundary::Split(cut) if cut==x+1) && u != 0 {
                    continue;
                }
                for (j, v) in moves(b, secondary) {
                    if let Boundary::SideInlet(turn) = boundary {
                        if x == turn && j != BELT || x > turn && j != GAP {
                            continue;
                        }
                    }
                    if aux.is_none() && u > 0 && v > 0 {
                        continue;
                    }
                    if (i != GAP && j != GAP) || (!surface_free && (i != GAP || j != GAP)) {
                        continue;
                    }
                    let left = n.saturating_sub(usize::from(arm_free && i != GAP));
                    let right = m.saturating_sub(usize::from(arm_free && j != GAP));
                    if (left > 0 && u == ENDED) || (right > 0 && v == ENDED) {
                        continue;
                    }
                    if end && left + right > 0 || through.is_some_and(|i| [u, v][i] == ENDED) {
                        continue;
                    }
                    let mut steps = path.clone();
                    steps.push(i + 4 * j);
                    let value = (
                        pairs + usize::from(i == IN || j == IN),
                        surface + usize::from(i != GAP || j != GAP),
                        steps,
                    );
                    let slot = next
                        .entry((u, v, left, right))
                        .or_insert_with(|| value.clone());
                    if value < *slot {
                        *slot = value;
                    }
                }
            }
        }
        states = next;
    }
    states
        .into_iter()
        .filter(|((a, b, n, m), _)| {
            *a <= 0 && *b <= 0 && *n + *m == 0 && through.is_none_or(|i| [*a, *b][i] == 0)
        })
        .map(|(_, cost)| cost)
        .min()
        .map(|(_, _, path)| path)
}

pub fn build(
    b: &mut Board,
    front: &Front,
    size: i32,
    hands: [usize; 2],
    lead: i32,
) -> Answer<[Vec<i32>; 2]> {
    let windows = front.windows(size, hands);
    let path = schedule_access(0, front.width(size) - 1, &windows, [0, lead], None, |x| {
        (b.get(P(x, -2)).is_none(), b.get(P(x, -1)).is_none())
    })
    .ok_or("带子交织无法提供足够的机械臂接触面")?;
    materialize(b, 0, -2, &path, [0, lead], [E, E])
}

pub(crate) fn materialize(
    b: &mut Board,
    left: i32,
    y: i32,
    path: &[u8],
    initial: [i32; 2],
    directions: [u8; 2],
) -> Answer<[Vec<i32>; 2]> {
    draw(b, left, y, path, initial, |_| directions)
}

/// The first belt serves disjoint pickup windows from each end. The
/// second may tunnel straight across the meeting point of the first.
pub(crate) fn opposed_feed(
    b: &mut Board,
    left: i32,
    y: i32,
    windows: &[(i32, i32, usize, usize)],
    split: usize,
) -> Option<[Vec<i32>; 2]> {
    if split == 0 {
        return None;
    }
    let cut = windows.get(split)?.0;
    let right = windows.last()?.1;
    let initial = [
        0,
        if windows.iter().any(|w| w.3 > 0) {
            LEAD
        } else {
            ENDED
        },
    ];
    let path = schedule(
        left,
        right,
        windows,
        initial,
        Some(0),
        Boundary::Split(cut),
        |x| (b.get(P(x, y)).is_none(), b.get(P(x, y + 1)).is_none()),
    )?;
    draw(b, left, y, &path, initial, |x| {
        [if x < cut { E } else { crate::board::W }, E]
    })
    .ok()
}

fn draw(
    b: &mut Board,
    left: i32,
    y: i32,
    path: &[u8],
    initial: [i32; 2],
    directions: impl Fn(i32) -> [u8; 2],
) -> Answer<[Vec<i32>; 2]> {
    let mut exposed = [Vec::new(), Vec::new()];
    let mut starts = initial.map(|age| (age > 0).then_some(left - age));
    for (x, &code) in path.iter().enumerate() {
        let x = left + x as i32;
        for (i, kind) in [code % 4, code / 4].into_iter().enumerate() {
            let p = P(x, y);
            let d = directions(x)[i];
            if kind != GAP {
                exposed[i].push(x);
            }
            match kind {
                IN => starts[i] = Some(x),
                OUT => {
                    let from = starts[i].take().ok_or("地下带缺少入口")?;
                    let (a, z) = if d == E {
                        (P(from, y), p)
                    } else {
                        (p, P(from, y))
                    };
                    b.underground(a, z, d, if i == 0 { 1 } else { 7 })?;
                }
                BELT => {
                    b.add(if i == 0 { TURBO } else { EXPRESS }, p, d, json!({}))?;
                }
                _ => {}
            }
        }
    }
    if starts.iter().any(Option::is_some) {
        return Err("地下带缺少出口".into());
    }
    Ok(exposed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opposing_inlets_terminate_on_their_own_side_of_the_cut() {
        use crate::board::W;
        let front = Front::uniform(0, 4, 6);
        for second in [0, 1] {
            let mut board = Board::default();
            let windows = front.windows(4, [1, second]);
            let [first, other] = opposed_feed(&mut board, 0, -2, &windows, 3).unwrap();
            assert!(first.contains(&11) && first.contains(&12));
            for x in first {
                assert_eq!(board.get(P(x, -2)).unwrap().d, if x < 12 { E } else { W });
            }
            assert_eq!(other.is_empty(), second == 0);
            assert!(other.iter().all(|&x| board.get(P(x, -2)).unwrap().d == E));
            let spans = |layer| {
                board
                    .tunnels
                    .iter()
                    .any(|t| t.layer == layer && t.a.0.min(t.b.0) < 12 && t.a.0.max(t.b.0) >= 12)
            };
            assert!(!spans(1));
            assert_eq!(spans(7), second == 1);
        }
    }

    #[test]
    fn both_pickup_groups_need_a_reachable_boundary() {
        let windows = Front::uniform(0, 4, 6).windows(4, [1, 1]);
        let mut b = Board::default();
        assert!(opposed_feed(&mut b, 0, -2, &windows, 0).is_none());
        assert!(opposed_feed(&mut b, 0, -2, &windows, windows.len()).is_none());
        b.pipe(P(11, -2), "water").unwrap();
        assert!(opposed_feed(&mut b, 0, -2, &windows, 3).is_none());
        assert_eq!(b.entities.len(), 1);
    }

    #[test]
    fn buried_belt_skips_obstacles_and_reserves_reachable_hands() {
        let path = schedule_access(
            0,
            5,
            &[(0, 2, 1, 0), (3, 5, 1, 0)],
            [0, ENDED],
            Some(0),
            |x| (x != 2 && x != 3, x == 1 || x == 5),
        )
        .unwrap();
        assert_ne!(path[1], GAP);
        assert_eq!(&path[2..=3], &[GAP, GAP]);
        assert_ne!(path[5], GAP);
        assert!(
            schedule_access(0, 3, &[(1, 2, 1, 0)], [0, ENDED], Some(0), |x| (
                x != 1,
                x == 1
            ))
            .is_none()
        );
    }

    #[test]
    fn disjoint_mouths_cover_each_machine() {
        assert!(build(
            &mut Board::default(),
            &Front::uniform(0, 3, 1),
            3,
            [2, 2],
            3
        )
        .is_err());
        let mut b = Board::default();
        let tracks = build(&mut b, &Front::uniform(0, 3, 5), 3, [1, 1], 3).unwrap();
        for x in (0..15).step_by(3) {
            for t in &tracks {
                assert!(t.iter().any(|i| (x..x + 3).contains(i)));
            }
        }
        assert!(tracks[0].iter().all(|p| !tracks[1].contains(p)));
    }
}
