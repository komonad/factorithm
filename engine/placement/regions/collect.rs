//! Two opposing streams can sideload onto the two independent lanes of an
//! output. Adjacent columns share the same underground crossing.
use super::*;

pub(super) fn belt(b: &mut Board, k: &str, x: i32, y: i32, d: u8) -> Answer<()> {
    let p = P(x, y);
    b.belt(p, d)?;
    b.tag(p, k);
    Ok(())
}

fn east(b: &mut Board, k: &str, start: i32, end: i32, y: i32, columns: &[i32]) -> Answer<()> {
    let reach = crate::inserters::tiers().primary().reach();
    let columns = columns
        .iter()
        .copied()
        .filter(|&x| start <= x && x < end && b.get(P(x, y)).is_some())
        .collect::<Vec<_>>();
    let mut x = start;
    let mut i = 0;
    while i < columns.len() {
        let entry = columns[i] - 1;
        if entry < x {
            return Err(format!("{k} 地下入口缺少空间"));
        }
        for at in x..entry {
            belt(b, k, at, y, E)?;
        }
        let mut j = i;
        while j + 1 < columns.len() && columns[j + 1] + 1 - entry <= reach {
            j += 1;
        }
        while j + 1 < columns.len() && columns[j + 1] - columns[j] < 3 {
            if i == j {
                return Err(format!("{k} 地下连接超出跨度"));
            }
            j -= 1;
        }
        let exit = columns[j] + 1;
        if exit >= end {
            return Err(format!("{k} 地下出口缺少空间"));
        }
        let a = P(entry, y);
        let z = P(exit, y);
        b.underground(a, z, E, 1)?;
        b.tag(a, k);
        b.tag(z, k);
        x = exit + 1;
        i = j + 1;
    }
    for at in x..end {
        belt(b, k, at, y, E)?;
    }
    Ok(())
}

struct Item {
    k: String,
    y: i32,
    loads: Vec<(i32, i32)>,
}

pub(super) struct Runs {
    items: Vec<Item>,
    offsets: Vec<i32>,
}

impl Runs {
    pub fn new(panel: &Tile, plan: &Plan, n: i32) -> Answer<Self> {
        let mut pins = panel
            .pins
            .iter()
            .filter(|(_, _, out)| *out)
            .collect::<Vec<_>>();
        pins.sort_by_key(|(p, _, _)| p.1);
        let mut seen = BTreeSet::new();
        let mut items = Vec::new();
        let mut offsets = Vec::new();
        let span = crate::inserters::tiers().primary().reach() / 2;
        for (index, (p, k, _)) in pins.into_iter().enumerate() {
            let rate = *plan.outputs_s.get(k).ok_or("分区出现额外出口")? / n as f64;
            if !seen.insert(k) || rate <= 0. || p.0 + 1 != panel.size.0 {
                return Err(format!("{k} 分区成品无法汇合"));
            }
            let per = (data().belt_rate(k) * 0.5 / rate + crate::plan::EPS)
                .floor()
                .min(n as f64) as i32;
            if per < 1 || n % 2 != 0 {
                return Err(format!("{k} 分区的成品单道超载"));
            }
            let mut loads = Vec::new();
            let mut a = 0;
            while a < n {
                let z = n.min(a + 2 * per);
                loads.push((a, z));
                a = z;
            }
            let i = index as i32;
            offsets.push(2 * i + i / span);
            items.push(Item {
                k: k.clone(),
                y: p.1,
                loads,
            });
        }
        if seen.len() != plan.outputs_s.len() {
            return Err("分区缺少成品出口".into());
        }
        Ok(Self { items, offsets })
    }
    pub fn room(&self) -> i32 {
        self.offsets.last().map_or(0,|x|4+x)
    }
    pub fn build(
        &self,
        b: &mut Board,
        panel: &Tile,
        size: P,
        pitch: i32,
        prefix: i32,
    ) -> Answer<()> {
        let from = prefix + panel.size.0 - 1;
        let xs = self
            .offsets
            .iter()
            .map(|dx| from + 1 + dx)
            .collect::<Vec<_>>();
        let mut used = BTreeSet::new();
        for item in &self.items {
            for &(a, z) in &item.loads {
                for i in a..z {
                    used.insert(item.y + i * pitch);
                }
            }
        }
        let mut merges = Vec::new();
        for (v, &x) in self.items.iter().zip(&xs) {
            for &(a, z) in &v.loads {
                let first = v.y + a * pitch;
                let last = v.y + (z - 1) * pitch;
                let top = (first + last - pitch) / 2;
                let y = (top + 1..top + pitch)
                    .filter(|q| !used.contains(q))
                    .min_by_key(|&q| q.abs_diff(top + pitch / 2))
                    .ok_or("成品汇入道空间不足")?;
                used.insert(y);
                merges.push((x, &v.k, y));
                for row in first..=last {
                    belt(
                        b,
                        &v.k,
                        x,
                        row,
                        if row < y {
                            S
                        } else if row > y {
                            N
                        } else {
                            E
                        },
                    )?;
                }
            }
        }
        for (v, &x) in self.items.iter().zip(&xs) {
            for &(a, z) in &v.loads {
                for i in a..z {
                    east(b, &v.k, from, x, v.y + i * pitch, &xs)?;
                }
            }
        }
        for (x, k, y) in merges {
            east(b, k, x + 1, size.0 - 2, y, &xs)?;
            belt(b, k, size.0 - 2, y, E)?;
            b.port(P(size.0 - 1, y), k, true)?;
        }
        Ok(())
    }
}
