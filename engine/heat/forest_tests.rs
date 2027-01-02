use super::*;
use crate::board::{E, S};

fn line(x: i32) -> Answer<Board> {
    let mut b = Board::default();
    b.add(TOWER, P(3, 5), N, json!({}))?;
    for i in 5..=x {
        b.add(HEAT, P(i, 5), N, json!({}))?;
    }
    Ok(b)
}

fn served(b: &Board, p: P) -> bool {
    square(p, 3).any(|q| {
        b.get(q)
            .is_some_and(|e| matches!(e.name.as_str(), TOWER | HEAT))
    })
}

#[test]
fn a_common_contact_replaces_two_independent_branches() -> Answer<()> {
    let base = line(8)?;
    let mut b = base.clone();
    for side in [-1, 1] {
        b.add(HEAT, P(8, 5 + side), N, json!({}))?;
        for x in 8..=18 {
            b.add(HEAT, P(x, 5 + 2 * side), N, json!({}))?;
        }
        b.pipe(P(19, 5 + side), "water")?;
    }
    refine(&mut b, &base, P(22, 10))?;
    assert_eq!(b.entities.iter().filter(|e| e.name == HEAT).count(), 14);
    assert!(served(&b, P(19, 4)) && served(&b, P(19, 6)));
    for x in 5..=18 {
        assert_eq!(b.get(P(x, 5)).unwrap().name, HEAT);
    }
    Ok(())
}

#[test]
fn fixed_ignition_pipes_and_clearance_survive_reconnection() -> Answer<()> {
    let mut base = line(7)?;
    base.heat_clearance.insert(P(8, 5));
    let mut b = base.clone();
    for x in 7..=14 {
        b.add(HEAT, P(x, 6), N, json!({}))?;
    }
    b.pipe(P(15, 5), "water")?;
    refine(&mut b, &base, P(18, 9))?;
    assert!(served(&b, P(15, 5)));
    assert!(b.get(P(8, 5)).is_none());
    for x in 5..=7 {
        assert_eq!(b.get(P(x, 5)).unwrap().name, HEAT);
    }
    Ok(())
}

#[test]
fn a_clear_span_returns_to_heated_surface_belts_on_both_tiers() -> Answer<()> {
    let base = line(11)?;
    for (layer, name) in [(1, TURBO), (7, EXPRESS)] {
        let mut b = base.clone();
        b.underground(P(6, 4), P(10, 4), E, layer)?;
        b.tag(P(6, 4), "iron-plate");
        b.tag(P(10, 4), "iron-plate");
        b.add(HEAT, P(8, 4), N, json!({}))?;
        refine(&mut b, &base, P(14, 9))?;
        assert!(b.tunnels.is_empty());
        for x in 6..=10 {
            let p = P(x, 4);
            let e = b.get(p).unwrap();
            assert_eq!((&*e.name, e.d), (name, E));
            assert_eq!(e.cargo, ["iron-plate"]);
            assert!(served(&b, p));
        }
    }
    Ok(())
}

#[test]
fn newly_exposed_belt_tiles_receive_real_contacts() -> Answer<()> {
    let mut base = line(6)?;
    for x in 6..=10 {
        base.add(HEAT, P(x, 6), N, json!({}))?;
    }
    base.add(HEAT, P(10, 5), N, json!({}))?;
    let mut b = base.clone();
    b.underground(P(6, 4), P(10, 4), E, 1)?;
    for y in [4, 5] {
        b.add(HEAT, P(8, y), N, json!({}))?;
    }
    refine(&mut b, &base, P(14, 9))?;
    assert!(b.tunnels.is_empty());
    assert!((6..=10).all(|x| served(&b, P(x, 4))));
    Ok(())
}

#[test]
fn a_side_feed_cannot_enter_a_new_surface_span() -> Answer<()> {
    let base = line(11)?;
    let mut b = base.clone();
    b.underground(P(6, 4), P(10, 4), E, 1)?;
    b.add(HEAT, P(8, 4), N, json!({}))?;
    b.belt(P(8, 3), S)?;
    refine(&mut b, &base, P(14, 9))?;
    assert_eq!(b.tunnels.len(), 1);
    assert!(b.tunnels[0]
        .inside()
        .any(|p| b.get(p).is_some_and(|e| e.name == HEAT)));
    assert!(served(&b, P(8, 3)));
    Ok(())
}

fn assert_consistent(grid: &Grid, f: &Forest) {
    let active = f.depth.iter().map(|&d| d > 0).collect::<Vec<_>>();
    let replay = grid.connected(&active);
    assert_eq!(replay.depth, f.depth);
    assert_eq!(replay.cover, f.cover);
    assert!(!f.cover.contains(&0));
    assert!(grid.tiles.iter().zip(active).all(|(t, on)| !t.fixed || on));
}

#[test]
fn two_short_private_stems_share_one_new_contact() -> Answer<()> {
    let base = line(6)?;
    let mut b = base.clone();
    for y in [4, 6] {
        for x in 6..=7 {
            b.add(HEAT, P(x, y), N, json!({}))?;
        }
        b.pipe(P(8, y), "water")?;
    }
    let (mut grid, mut f) = Grid::build(&b, &base, P(12, 9));
    grid.prune(&mut f);
    assert!(grid.segments(&f).is_empty());
    assert_eq!(f.score().1, 6);
    let best = grid.polish(f);
    assert_consistent(&grid, &best);
    assert_eq!(best.score().1, 3);
    assert_eq!(best.depth[P(7, 5).index(12)], 3);
    Ok(())
}

#[test]
fn a_shortcut_can_reuse_a_deep_live_tail() -> Answer<()> {
    let base = line(6)?;
    let mut b = base.clone();
    for x in 6..=10 {
        b.add(HEAT, P(x, 3), N, json!({}))?;
    }
    for x in [6, 10] {
        b.add(HEAT, P(x, 4), N, json!({}))?;
    }
    for x in 10..=12 {
        b.add(HEAT, P(x, 5), N, json!({}))?;
    }
    b.pipe(P(13, 5), "water")?;
    let (grid, f) = Grid::build(&b, &base, P(16, 9));
    assert_eq!(f.depth[P(12, 5).index(16)], 12);
    let g = &grid.groups[0];
    assert!(grid.bridge(&f, g, 7).is_none());
    let path = grid.bridge(&f, g, 8).unwrap();
    assert_eq!(path, [7, 8, 9].map(|x| P(x, 5).index(16)));
    let mut active = f.depth.iter().map(|&d| d > 0).collect::<Vec<_>>();
    for i in path {
        active[i] = true;
    }
    let mut best = grid.connected(&active);
    grid.prune(&mut best);
    assert_consistent(&grid, &best);
    assert_eq!(best.score().1, 8);
    assert_eq!(best.depth[P(12, 5).index(16)], 8);
    Ok(())
}

#[test]
fn overlapping_cuts_preserve_exact_root_distances_and_contact_counts() -> Answer<()> {
    for period in 3..=7 {
        let base = line(6)?;
        let mut b = base.clone();
        for x in 7..=25 {
            for y in 2..=15 {
                let p = P(x, y);
                if (x + 2 * y) % period == 0 && y != 5 && x != 7 {
                    b.pipe(p, "water")?;
                } else {
                    b.add(HEAT, p, N, json!({}))?;
                }
            }
        }
        let size = P(28, 18);
        let (mut grid, mut f) = Grid::build(&b, &base, size);
        grid.prune(&mut f);
        assert_consistent(&grid, &f);
        let (_, count, peak, sum) = f.score();
        grid.confine(&b, size, &f);
        let best = grid.polish(f);
        assert_consistent(&grid, &best);
        let (_, n, d, s) = best.score();
        assert!(n <= count && d <= peak && n * peak - s <= count * peak - sum);
    }
    Ok(())
}

#[test]
fn a_shared_edge_can_replace_a_parallel_branch_within_the_radius() -> Answer<()> {
    let mut b = line(14)?;
    for x in 5..=17 {
        b.add(HEAT, P(x, 4), N, json!({}))?;
    }
    let size = P(20, 10);
    let (mut grid, mut f) = Grid::build(&b, &Board::default(), size);
    for x in 5..=17 {
        grid.tiles[P(x, 4).index(size.0)].fixed = true;
    }
    let end = P(14, 5).index(size.0);
    grid.tiles[end].fixed = true;
    grid.prune(&mut f);
    let (_, count, peak, _) = f.score();
    let direct = f.depth[end];
    grid.thin_cycles(&mut f);
    assert_consistent(&grid, &f);
    assert!(f.depth[end] > direct && f.score().2 == peak);
    assert_eq!(count - f.score().1, 8);
    Ok(())
}

#[test]
fn adjacent_heaters_connect_their_exposed_ports_without_a_parallel_path() -> Answer<()> {
    let mut b = Board::default();
    let size = P(16, 9);
    for x in [5, 8] {
        b.add(TOWER, P(x, 4), N, json!({}))?;
    }
    for x in [3, 10] {
        b.add(HEAT, P(x, 4), N, json!({}))?;
    }
    let (mut grid, f) = Grid::build(&b, &Board::default(), size);
    grid.link_towers(&b, size);
    assert_eq!(grid.components(&f), 1);
    assert_eq!(f.score().2, 1);
    assert_eq!(super::super::network::Network::trace(&b)?.counts, [2]);
    Ok(())
}

#[test]
fn shared_heat_supply_can_restore_an_entire_surface_corridor() -> Answer<()> {
    let mut b = line(13)?;
    let size = P(18, 10);
    b.underground(P(6, 4), P(12, 4), E, 1)?;
    for x in [7, 10, 11] {
        b.add(HEAT, P(x, 4), N, json!({}))?;
    }
    let (mut grid, mut f) = Grid::build(&b, &Board::default(), size);
    for x in 5..=13 {
        grid.tiles[P(x, 5).index(size.0)].fixed = true;
    }
    grid.corridors(&b, size, &mut f);
    assert_consistent(&grid, &f);
    install(&mut b, size, &f)?;
    assert!(b.tunnels.is_empty());
    for x in 6..=12 {
        assert_eq!(b.get(P(x, 4)).unwrap().name, TURBO);
        assert!(served(&b, P(x, 4)));
    }
    Ok(())
}
