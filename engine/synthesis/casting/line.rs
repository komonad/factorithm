//! A row of presses can share its solid inlet and collection belt when
//! both sets of taps are collinear. Fluid mouths remain on the surface.
use super::*;
use crate::synthesis::spans::cuts;

pub(super) fn partition(units: &[Block], trial: usize, limit: i32) -> Option<Vec<Block>> {
    let widths = units
        .iter()
        .map(|u| u.cell.size.0 as usize)
        .collect::<Vec<_>>();
    let mut start = 0;
    let mut blocks = Vec::new();
    for end in cuts(&widths, trial % 2, limit as usize)? {
        blocks.push(join(&units[start..end], trial)?);
        start = end;
    }
    Some(blocks)
}

pub(super) fn join(units: &[Block], trial: usize) -> Option<Block> {
    let lead = &units.first()?.cell;
    let feed = lead.inputs.first()?;
    let exit = lead.outputs.first()?;
    let mut result = Block::new("press", lead.step);
    let mut pickups = BTreeSet::new();
    let mut drops = BTreeSet::new();
    let mut supply = 0.;
    let mut rate = 0.;
    let mut left = 0;
    for block in units {
        let c = &block.cell;
        let [a] = c.inputs.as_slice() else {
            return None;
        };
        let [z] = c.outputs.as_slice() else {
            return None;
        };
        if a.name != feed.name
            || z.name != exit.name
            || a.pin.p.1 != feed.pin.p.1
            || z.pin.p.1 != exit.pin.p.1
        {
            return None;
        }
        let delta = P(left - c.origin.0, 0);
        let mut body = c.board.clone();
        let mut remove = BTreeSet::new();
        for e in &body.entities {
            if BeltTier::by_name(&e.name).is_some() {
                remove.insert(e.pos);
            }
            let Some(arm) = e.stroke() else { continue };
            if arm.pickup.tile.1 == a.pin.p.1
                && body
                    .get(arm.pickup.tile)
                    .is_some_and(|v| v.name.ends_with("belt"))
            {
                pickups.insert(arm.pickup.tile.0 + delta.0);
            }
            if arm.drop.tile == z.pin.p {
                drops.insert(z.pin.p.0 + delta.0);
            }
        }
        body.remove_unwired(&remove);
        result.cell.board.append(&body, delta).ok()?;
        for mut service in c.services.iter().cloned() {
            for p in &mut service.centers {
                *p = *p + delta;
            }
            result.cell.services.push(service);
        }
        supply += a.rate;
        rate += z.rate;
        left += c.size.0 + (trial % 2) as i32;
    }
    if supply > data().belt_rate(&feed.name) + EPS
        || rate > data().belt_rate(&exit.name) * 0.5 + EPS
    {
        return None;
    }
    let b = &mut result.cell.board;
    let pin = rows::trunk::run(b, &feed.name, feed.pin.p.1, *pickups.first()?, &pickups)?;
    let y = exit.pin.p.1;
    rows::trunk::run(b, &exit.name, y, *drops.first()?, &drops)?;
    let last = *drops.last()?;
    b.reserved.remove(&P(last + 1, y));
    result.inlet(
        &feed.name,
        supply,
        pin,
        supply > data().belt_rate(&feed.name) * 0.5,
    );
    result.outlet(&exit.name, rate, Pin::new(P(last, y), E));
    result.finish().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_breaks_include_clearance_and_balance_indivisible_work_cells() {
        assert_eq!(cuts(&[10; 7], 1, 32).unwrap(), [2, 4, 7]);
        assert_eq!(cuts(&[10; 7], 0, 40).unwrap(), [3, 7]);
        assert!(cuts(&[10, 12], 0, 11).is_none());
    }
}
