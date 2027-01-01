//! Resource placement is conditional on the map. A deposit supporting one drill
//! must not introduce another mineable product into a neighbouring drill.
use super::{data, Answer, Device};
use crate::board::{Board, Entity, P};
use std::collections::BTreeMap;

struct Mine<'a> {
    entity: &'a Entity,
    device: &'static Device,
    deposit: &'a str,
    radius: f64,
}
impl Mine<'_> {
    fn reaches(&self, p: P) -> bool {
        let (x, y) = self.entity.center();
        (x - p.0 as f64 - 0.5)
            .abs()
            .max((y - p.1 as f64 - 0.5).abs())
            <= self.radius
    }
}

#[derive(Default)]
pub(crate) struct Fields {
    pub deposits: BTreeMap<P, P>,
    pub exclusions: usize,
}

pub(crate) fn allocate<'a>(
    b: &'a Board,
    mut deposit: impl FnMut(&'a Entity) -> Option<&'a str>,
) -> Answer<Fields> {
    let mut mines = Vec::new();
    let db = data();
    for e in &b.entities {
        let Some(name) = deposit(e) else { continue };
        let grade = e.attrs["quality"].as_str().unwrap_or("normal");
        let device = db.devices.get(&e.name).ok_or("未知采矿设备")?;
        let radius = *device.mining_radius.get(grade).ok_or("缺少采矿范围")?;
        mines.push(Mine {
            entity: e,
            device,
            deposit: name,
            radius,
        });
    }
    let mut out = Fields::default();
    for m in &mines {
        let other = &db.deposits.get(m.deposit).ok_or("未知资源地块")?.category;
        let foreign = mines
            .iter()
            .filter(|n| {
                n.deposit != m.deposit
                    && n.device.resource_categories.contains(other)
                    && n.entity.pos.distance(m.entity.pos)
                        <= 2 * n.radius.ceil() as i32 + m.entity.size.0 + m.entity.size.1
            })
            .collect::<Vec<_>>();
        let center = m.entity.pos;
        let mut choices = Vec::new();
        for p in m.entity.tiles().filter(|&p| m.reaches(p)) {
            if foreign.iter().any(|n| n.reaches(p)) {
                out.exclusions += 1;
                continue;
            }
            choices.push((p.distance(center), p));
        }
        let Some((_, point)) = choices.into_iter().min() else {
            return Err(format!(
                "{} {center:?} 没有独立的 {} 采矿地块",
                m.entity.name, m.deposit
            ));
        };
        out.deposits.insert(center, point);
    }
    Ok(out)
}

pub(crate) fn planned(b: &Board, p: &super::super::Plan) -> Answer<Fields> {
    allocate(b, |e| {
        let id = e.attrs["tags"]["factorithm_node"].as_str()?;
        p.nodes.iter().find(|n| n.id == id)?.details["deposit"].as_str()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::board::N;
    use serde_json::json;
    fn mine(b: &mut Board, at: P, ore: &str) {
        b.add("big-mining-drill", at, N, json!({"tags":{"resource":ore}}))
            .unwrap();
    }
    fn fields(b: &Board) -> Answer<Fields> {
        allocate(b, |e| e.attrs["tags"]["resource"].as_str())
    }

    #[test]
    fn only_foreign_products_restrict_patch_area() {
        let mut b = Board::default();
        mine(&mut b, P(0, 0), "coal");
        mine(&mut b, P(6, 0), "tungsten-ore");
        let f = fields(&b).unwrap();
        assert_eq!(f.exclusions, 30);
        assert_eq!(f.deposits[&P(0, 0)], P(-1, 0));
        assert_eq!(f.deposits[&P(6, 0)], P(7, 0));
        b.entities[1].attrs["tags"]["resource"] = json!("coal");
        assert_eq!(fields(&b).unwrap().exclusions, 0);
        assert_eq!(fields(&b).unwrap().deposits[&P(6, 0)], P(6, 0));
    }

    #[test]
    fn a_patch_exposed_on_both_sides_is_rejected() {
        let mut b = Board::default();
        for x in [-6, 6] {
            mine(&mut b, P(x, 0), "coal");
        }
        mine(&mut b, P(0, 0), "calcite");
        assert!(fields(&b).is_err());
    }
}
