//! A worker applies the job's inserter choices only while building one candidate.
use crate::board::{BULK, STACK};
use crate::plan::Answer;
use serde::{de::Error, Deserialize, Deserializer};
use std::cell::Cell;

const KINDS: [&str; 6] = [
    "inserter",
    "fast-inserter",
    BULK,
    STACK,
    super::LONG,
    "burner-inserter",
];

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct Allowed(u8, Option<(usize, usize, u8)>);

/// The last belt capacity research also adds one item to ordinary hands.
pub(crate) fn capacities(level: u8, layers: u8) -> Answer<(usize, usize)> {
    let bulk = [2, 3, 4, 5, 6, 8, 10, 12]
        .get(level as usize)
        .copied()
        .ok_or("inserter_capacity_level 需要 0 至 7 的整数")?;
    if !(1..=4).contains(&layers) {
        return Err("belt_stack_size 需要 1 至 4 的整数".into());
    }
    if layers == 4 && level < 7 {
        return Err("四层堆叠需要机械臂运量加成 7 级".into());
    }
    Ok((
        1 + usize::from(level >= 2) + usize::from(level >= 7) + usize::from(layers == 4),
        bulk,
    ))
}

fn bit(name: &str) -> Option<u8> {
    KINDS.iter().position(|&k| k == name).map(|i| 1 << i)
}

impl<'de> Deserialize<'de> for Allowed {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let names = Vec::<String>::deserialize(d)
            .map_err(|_| D::Error::custom("inserters 应为机械臂名称数组"))?;
        if names.is_empty() {
            return Err(D::Error::custom("inserters 至少需要一种机械臂"));
        }
        let mut mask = 0;
        for name in names {
            let flag = bit(&name)
                .ok_or_else(|| D::Error::custom(format!("inserters 包含未知机械臂 {name}")))?;
            if mask & flag != 0 {
                return Err(D::Error::custom(format!("inserters 中的机械臂重复 {name}")));
            }
            mask |= flag;
        }
        Ok(Self(mask, None))
    }
}

impl Allowed {
    const ALL: u8 = (1 << KINDS.len()) - 1;

    pub(crate) fn resolve(&mut self, game: &str, level: Option<u8>, layers: u8) -> Answer<()> {
        let stack = bit(STACK).unwrap();
        let (ordinary, bulk) = capacities(level.unwrap_or(7), layers)?;
        self.1 = Some((ordinary, bulk, layers));
        if game == "base" && self.0 & stack != 0 {
            return Err("纯本体没有堆叠机械臂，请从 inserters 中移除 stack-inserter".to_owned());
        }
        if layers == 1 && self.0 & stack != 0 {
            return Err("堆叠机械臂需要至少两层堆叠科技".into());
        }
        if self.0 == 0 {
            self.0 = if layers == 1 {
                Self::ALL & !stack
            } else {
                Self::ALL
            };
        }
        Ok(())
    }

    pub(crate) fn contains(self, name: &str) -> bool {
        self.0 == 0 || self.0 == Self::ALL || bit(name).is_some_and(|flag| self.0 & flag != 0)
    }

    pub(crate) fn restriction(self) -> Option<Vec<&'static str>> {
        (self.0 != 0 && self.0 != Self::ALL).then(|| {
            KINDS
                .into_iter()
                .filter(|&name| self.contains(name))
                .collect()
        })
    }

    pub(crate) fn issue(self, cold: bool, solids: bool) -> Option<&'static str> {
        if cold && !self.contains("burner-inserter") {
            return Some("低温地表启动供热塔需要热能机械臂，请在 inserters 中加入 burner-inserter");
        }
        if solids
            && ![BULK, STACK, "fast-inserter", "inserter"]
                .iter()
                .any(|name| self.contains(name))
        {
            return Some("固体生产线需要单格电动机械臂，请在 inserters 中至少选择电力、高速、集装或堆叠机械臂之一");
        }
        None
    }

    pub(crate) fn scope<R>(self, f: impl FnOnce() -> R) -> R {
        struct Restore(Allowed);
        impl Drop for Restore {
            fn drop(&mut self) {
                ACTIVE.set(self.0);
            }
        }
        let _restore = Restore(ACTIVE.replace(self));
        f()
    }
}

thread_local! {
    static ACTIVE: Cell<Allowed> = const { Cell::new(Allowed(Allowed::ALL, None)) };
}

pub(crate) fn hand_capacity(arm: &str) -> usize {
    let (standard, bulk, _) = ACTIVE.get().1.unwrap_or((4, 12, 4));
    match arm {
        STACK => bulk + 4,
        BULK => bulk,
        _ => standard,
    }
}

pub(super) fn stack_height() -> usize {
    ACTIVE.get().1.map_or(4, |(_, _, n)| usize::from(n))
}

pub(crate) fn allowed(name: &str) -> bool {
    ACTIVE.get().contains(name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::Job;
    use serde_json::json;

    #[test]
    fn capacity_profiles_do_not_leak_between_jobs() {
        let job = Job::parse(r#"{"inserter_capacity_level":2,"belt_stack_size":1}"#).unwrap();
        assert!(!job.belts.input.stacked && !job.belts.output.stacked);
        let arm = "fast-inserter";
        let peak = crate::inserters::throughput(arm, "direct");
        job.inserters.scope(|| {
            assert!(!allowed(STACK));
            assert_eq!(hand_capacity(arm), 2);
            assert_eq!(hand_capacity(BULK), 4);
            assert_eq!(crate::inserters::throughput(arm, "direct"), peak / 2.);
        });
        assert_eq!(hand_capacity(arm), 4);
        assert_eq!(hand_capacity(BULK), 12);
        for input in [
            r#"{"inserter_capacity_level":8}"#,
            r#"{"inserter_capacity_level":2,"belt_stack_size":4}"#,
            r#"{"belt_stack_size":1,"inserters":["stack-inserter"]}"#,
            r#"{"belt_stack_size":1,"belts":{"input":{"stacked":true}}}"#,
            r#"{"game":"base","belt_stack_size":2}"#,
        ] {
            assert!(Job::parse(input).is_err());
        }
    }

    #[test]
    fn belt_research_and_hand_research_have_separate_limits() {
        for (level, layers, ordinary, bulk) in [
            (0, 2, 1, 2),
            (2, 2, 2, 4),
            (6, 3, 2, 10),
            (7, 3, 3, 12),
            (7, 4, 4, 12),
        ] {
            let job = Job::parse(
                &json!({"inserter_capacity_level":level, "belt_stack_size":layers,
                "inserters":["stack-inserter","bulk-inserter"]})
                .to_string(),
            )
            .unwrap();
            job.inserters.scope(|| {
                assert!(allowed(STACK));
                assert_eq!(hand_capacity(STACK), bulk + 4);
                assert_eq!(hand_capacity(BULK), bulk);
                assert_eq!(hand_capacity("fast-inserter"), ordinary);
                assert_eq!(
                    job.belts.input.rate(crate::catalog::data(), "iron-plate"),
                    60. * layers as f64
                );
                let (batch, _) = crate::inserters::discharge(1000., 100);
                assert!(batch <= bulk + 4 && batch.is_multiple_of(layers));
            });
        }
        let limited =
            Job::parse(r#"{"inserter_capacity_level":2,"inserters":["stack-inserter"]}"#).unwrap();
        assert_eq!(limited.belt_stack_size, Some(3));
    }

    #[test]
    fn inserter_names_are_checked_against_the_game_profile() {
        for names in [
            json!(null),
            json!("inserter"),
            json!([]),
            json!(["fast"]),
            json!(["inserter", "inserter"]),
        ] {
            let err = Job::parse(&json!({"inserters":names}).to_string()).unwrap_err();
            assert!(err.contains("inserters"), "{err}");
        }
        let base = Job::parse(r#"{"game":"base"}"#).unwrap();
        assert!(!base.inserters.contains(STACK));
        assert!(base.inserters.contains(BULK));
        let err = Job::parse(r#"{"game":"base","inserters":["stack-inserter"]}"#).unwrap_err();
        assert!(err.contains(STACK));
        let all = Job::parse(&json!({"inserters":KINDS}).to_string()).unwrap();
        assert_eq!(all.inserters, Job::parse("{}").unwrap().inserters);
    }

    #[test]
    fn building_a_restricted_candidate_restores_the_enclosing_choices() {
        let a = Job::parse(r#"{"inserters":["bulk-inserter"]}"#).unwrap();
        let b = Job::parse(r#"{"inserters":["fast-inserter","stack-inserter"]}"#).unwrap();
        a.inserters.scope(|| {
            assert!(allowed(BULK) && !allowed(STACK));
            assert!(!crate::inserters::long_feed(1., 50));
            b.inserters
                .scope(|| assert!(!allowed(BULK) && allowed(STACK)));
            assert!(allowed(BULK) && !allowed(STACK));
        });
        assert!(allowed(BULK) && allowed(STACK));
    }
}
