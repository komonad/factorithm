//! Discrete routing choices are part of replay. Dimensions, hand slots
//! and repeat counts are derived again for the active material rates.
use super::*;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Inlet {
    #[default]
    Separate,
    Paired,
    Crossed,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Ord, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Through {
    #[default]
    Independent,
    FromNorth,
    FromSouth,
}

impl Through {
    fn independent(&self) -> bool {
        *self == Self::Independent
    }

    pub(super) fn alternatives(plan: &Plan, outlet: usize) -> &'static [Self] {
        let op = &plan.processes[outlet];
        let sockets = crate::geometry::oriented_sockets(&op.machine, &op.recipe, E, false)
            .unwrap_or_default();
        if crate::geometry::opposed_inlet(&sockets, Some(N)) {
            &[Self::Independent, Self::FromNorth, Self::FromSouth]
        } else {
            &[Self::Independent]
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Shape {
    pub inlet: Inlet,
    pub buried_feed: bool,
    pub share_inputs: bool,
    pub side_transfer: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub paired_return: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub service_gap: bool,
    pub shared_edge: bool,
    pub extra_track: bool,
    pub shoulder: u8,
    pub reserve_hands: bool,
    pub mirror: bool,
    pub outer: bool,
    pub reverse: bool,
    pub gap: u8,
    pub interior: bool,
    pub opposed: bool,
    pub swap: bool,
    pub recessed: bool,
    pub double_header: bool,
    #[serde(skip_serializing_if = "Through::independent")]
    pub through: Through,
    pub stack_layers: u8,
    pub side_pickup: bool,
    pub side_output: bool,
    pub folded_feed: bool,
    pub overlap: u8,
    pub interleave: bool,
    pub inset_merge: bool,
    pub side_feed: bool,
    pub dual_side_feed: bool,
    pub capacity_reserve_percent: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nesting: Option<super::refining::Choice>,
}

impl Shape {
    pub(super) fn parse(v: &Value) -> Answer<Self> {
        let mut settings = v.clone();
        if let Some(flow) = settings
            .get_mut("nesting")
            .and_then(Value::as_object_mut)
            .and_then(|k| k.remove("through"))
        {
            if settings.get("through").is_some_and(|v| v != &flow) {
                return Err("供液侧设置冲突".into());
            }
            settings["through"] = flow;
        }
        let value: Self = serde_json::from_value(settings)
            .map_err(|e| format!("floor.parallel_rows 结构无效 {e}"))?;
        if value.service_gap && value.nesting.is_some() {
            return Err("独立生产排的建造间隙与组件嵌合冲突".into());
        }
        if !value.double_header && !value.through.independent() {
            return Err("单侧贯通需要相向的两排设备".into());
        }
        if value.gap > 2 || value.shoulder > 2 {
            return Err("供液排与分支排的附加间距需要 0 到 2 格".into());
        }
        if value.overlap > 3 {
            return Err("生产排交叠量超出范围".into());
        }
        if value.dual_side_feed
            && (!value.side_feed || !value.side_output || value.nesting.is_none())
        {
            return Err("双侧取料需要成对的铸造入口".into());
        }
        if value.stack_layers > 4 {
            return Err("每次出料应为 1 到 4 叠".into());
        }
        if let Some(choice) = value.nesting {
            choice.validate(&value)?;
        }
        Ok(value)
    }
}

pub(crate) fn validate(v: &Value) -> Answer<()> {
    Shape::parse(v).map(drop)
}

pub(crate) fn offers(
    job: &Job,
    plan: &Plan,
    round: usize,
    surveys: &mut Vec<Value>,
) -> Vec<(usize, Job)> {
    if !job.floor.is_empty()
        || !job.design.is_empty()
        || !job.allocation.is_empty()
        || !job.layout_search.is_empty()
        || !job.beacons && job.placement != crate::plan::PlacementMode::Adaptive
        || job.discharge != "adaptive"
    {
        return vec![];
    }
    if job.beacons {
        if round != 0 || !manifold::eligible(job, plan) {
            return vec![];
        }
        let choices = job
            .inserters
            .scope(|| {
                job.quality.build(job.modules, || {
                    inserters::supply(plan, || Ok(manifold::options(job, plan, surveys)))
                })
            })
            .unwrap_or_default();
        let mut result = Vec::new();
        let can_resize = !job.power.contains_key("pole") && job.grid_alignment() != "strict";
        for mut shape in choices {
            if job.first_route.is_some() && can_resize {
                if let Some(pose) = shape.nesting.as_mut().filter(|p| p.probe_small()) {
                    pose.medium_grid = true;
                }
            }
            let mut cfg = job.clone();
            cfg.floor.insert("parallel_rows".into(), json!(shape));
            result.push((result.len(), cfg.clone()));
            if let Some(mut nesting) = shape.nesting.filter(|k| can_resize && !k.medium_grid && k.probe_small()) {
                nesting.medium_grid = true;
                let variant = Shape {
                    nesting: Some(nesting),
                    ..shape
                };
                cfg.floor.insert("parallel_rows".into(), json!(variant));
                result.push((result.len(), cfg));
            }
        }
        return result;
    }
    if !eligible(job, plan) {
        return vec![];
    }
    let kind = job
        .inserters
        .scope(|| {
            job.quality.build(job.modules, || {
                inserters::supply(plan, || Ok(arrange::kinds(plan, job.utilization)))
            })
        })
        .ok()
        .flatten();
    let Some(through) = kind else {
        return vec![];
    };
    let mut out = vec![];
    let mut append = |id: usize, shape: Shape| {
        let mut cfg = job.clone();
        cfg.floor.insert("parallel_rows".into(), json!(shape));
        out.push((id, cfg));
    };
    if plan.outputs_s.len() == 1 {
        if round == 0 {
            append(0, Shape::default());
        }
        return out;
    }

    // A narrow interface may cover several styles at one width. Keep a
    // separate admission slot per feed count and per arrangement of the
    // liquid processors, so an inexpensive solution cannot stop the search
    // for an alternative of smaller depth.
    let base = Shape {
        inlet: Inlet::Crossed,
        interior: round % 3 != 2,
        extra_track: round % 5 == 4,
        shoulder: (round % 3) as u8,
        reserve_hands: round % 4 == 3,
        outer: round / 2 % 2 == 1,
        swap: round / 4 % 2 == 1,
        ..Shape::default()
    };
    for buried_feed in [true, false] {
        if buried_feed && !through {
            continue;
        }
        for side_transfer in [true, false] {
            for opposed in [true, false] {
                let id = usize::from(opposed)
                    + 2 * usize::from(buried_feed)
                    + 4 * usize::from(side_transfer);
                for reverse in [round % 2 == 0, round % 2 != 0] {
                    for gap in [1, 2] {
                        for mirror in [!opposed, opposed] {
                            let shape = Shape {
                                opposed,
                                mirror,
                                reverse,
                                buried_feed,
                                gap,
                                side_transfer,
                                shoulder: if side_transfer && round <= 1 {
                                    0
                                } else {
                                    base.shoulder
                                },
                                ..base
                            };
                            append(
                                id,
                                Shape {
                                    share_inputs: true,
                                    ..shape
                                },
                            );
                            if side_transfer && through {
                                append(8 + id, shape);
                            }
                        }
                    }
                }
            }
        }
        for mirror in [true, false] {
            append(
                16 + usize::from(buried_feed),
                Shape {
                    inlet: Inlet::Paired,
                    mirror,
                    buried_feed,
                    ..base
                },
            );
        }
    }
    for mirror in [false, true] {
        append(
            18,
            Shape {
                inlet: Inlet::Separate,
                mirror,
                ..base
            },
        );
    }
    out
}

/// Trial one pose per inlet family before widening the route search.
pub(crate) fn opening(cfg: &Job, plan: &Plan, round: usize) -> Vec<(usize, Job)> {
    let mut shapes = offers(cfg, plan, round, &mut Vec::new());
    // Independent and lane-paired inlets have fewer junctions to negotiate.
    if cfg.beacons {
        shapes.truncate(10);
        return shapes;
    }
    shapes.sort_by_key(|(_, shape)| {
        let rows = &shape.floor["parallel_rows"];
        (
            rows["inlet"] == "crossed",
            rows["side_transfer"] == true,
            rows["buried_feed"] == true,
            rows["gap"] == 1,
        )
    });
    let mut families = std::collections::BTreeSet::new();
    shapes.retain(|(kind, _)| families.insert(*kind));
    shapes
}
