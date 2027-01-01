use crate::catalog::{data, label, Rates};
use crate::plan::Plan;
use serde_json::Value;
use std::collections::BTreeSet;

pub(super) fn inputs(plan: &Plan, heating: &Value) -> Rates {
    let mut inputs = plan.inputs_s.clone();
    if let Some(fuel) = heating["fuel"]
        .as_str()
        .filter(|_| heating["self_fueled"] != true)
    {
        *inputs.entry(fuel.into()).or_default() +=
            heating["fuel_per_s"].as_f64().unwrap_or_default();
    }
    inputs
}

fn per_minute(rate: f64) -> String {
    let n = rate * 60.;
    if n > 0. && n < 0.001 {
        return format!("{n:.3e}");
    }
    format!("{n:.3}")
        .trim_end_matches('0')
        .trim_end_matches('.')
        .to_owned()
}

fn connections(ports: &[Value], role: &str, item: &str, tier: &str) -> String {
    let mut n = 0;
    let mut layers = Vec::new();
    for port in ports
        .iter()
        .filter(|p| p["role"] == role && (p["item"] == item || p["lanes"][1]==item))
    {
        n += 1;
        if let Some(limit) = port["stack_limit"].as_u64() {
            layers.push(limit);
        }
    }
    if n == 0 {
        return String::new();
    }
    if data().is_fluid(item) {
        return format!(" · {n} 个管口");
    }
    let belt = match tier {
        "basic" => "黄带",
        "fast" => "红带",
        "express" => "蓝带",
        "turbo" => "绿带",
        _ => "传送带",
    };
    let single=ports.iter().find(|p|p["role"]==role&&p["lanes"].as_array().is_some_and(|pair|pair.iter().any(|v|v==item)));
    let mut text=if let Some(p)=single.filter(|_|n==1){
        let lane=if p["lanes"][0]==item{"左"}else{"右"};
        format!(" · {belt}{lane}车道")
    }else{format!(" · {n} 条{belt}")};
    layers.sort_unstable();
    layers.dedup();
    if let [limit] = layers[..] {
        text.push_str(&format!("（最多 {limit} 层）"));
    } else if !layers.is_empty() {
        text.push_str("（分口堆叠）");
    }
    text
}

pub(super) fn usage(
    plan: &Plan,
    inputs: &Rates,
    ports: &[Value],
    heating: &Value,
    stock: Option<&Value>,
) -> String {
    let surface = match plan.surface.as_str() {
        "nauvis" => "新地星",
        "vulcanus" => "祝融星",
        "fulgora" => "雷神星",
        "gleba" => "句芒星",
        "aquilo" => "玄冥星",
        "space-platform" => "太空平台",
        other => other,
    };
    let mut lines = vec![format!("{surface} · 每分钟")];
    for (heading, role, rates, tier) in [
        ("输入（预计）", "input", inputs, plan.belts.input.tier),
        (
            "输出（目标）",
            "output",
            &plan.outputs_s,
            plan.belts.output.tier,
        ),
    ] {
        lines.push(heading.into());
        for (item, &rate) in rates {
            let kind = if data().is_fluid(item) {
                "fluid"
            } else {
                "item"
            };
            lines.push(format!(
                "[{kind}={item}] {} {}{}",
                label(item),
                per_minute(rate),
                connections(ports, role, item, tier)
            ));
        }
    }
    if let (Some(fuel), Some(count)) = (heating["fuel"].as_str(), heating["seed"].as_u64()) {
        if count > 0 {
            lines.push(format!(
                "冷启动备料  [item={fuel}] {} × {count}",
                label(fuel)
            ));
        }
    }
    if let Some(stock) = stock {
        lines.push(format!("启动时向每台离心机放入 [item=uranium-235] 铀-235 × {}，共 {} 个。回流库存充足后自动出料。",stock["per_machine"],stock["total"]));
    }
    if plan.surface == "vulcanus" && plan.recycle_s.contains_key("stone") {
        lines.push(format!(
            "副产石矿就地回收，预计每分钟 {} 块。",
            per_minute(plan.recycle_s["stone"])
        ));
    }
    if plan.surface == "vulcanus" && plan.recycle_s.contains_key("landfill") {
        lines.push(format!(
            "副产石矿制成填埋材料后就地回收，预计每分钟 {} 份。",
            per_minute(plan.recycle_s["landfill"])
        ));
    }
    if plan.fluid_void_s.contains_key("molten-copper") {
        lines.push(format!(
            "熔融铜管网读数超过 {} 时启泵。切配方铸造机用于清空余液，请勿送入固体原料。",
            plan.melt_threshold
        ));
    }
    if let Some(level) = plan.inserter_capacity_level {
        let stacks = match plan.belt_stack_size.unwrap_or(1) {
            1 => "传送带单层输送",
            2 => "堆叠机械臂 · 传送带最多两层",
            3 => "传送带运量 1 级 · 最多三层",
            _ => "传送带运量 2 级 · 最多四层",
        };
        lines.push(format!("机械臂运量加成 {level} 级 · {stacks}"));
    }
    let tech = plan
        .processes
        .iter()
        .filter_map(|op| data().bonus.get(&op.recipe).map(|(key, _)| key))
        .collect::<BTreeSet<_>>()
        .into_iter()
        .filter_map(|key| {
            let level = plan.levels.get(key)?;
            let name = if key == "asteroid" {
                "星岩处理"
            } else {
                label(key)
            };
            Some(format!("{name} {level} 级"))
        })
        .collect::<Vec<_>>();
    if !tech.is_empty() {
        lines.push(format!("生产力科技  {}", tech.join(" · ")));
    }
    lines.push("由 Factorithm 生成 · https://factorithm.pages.dev/".into());
    lines.join("\n")
}
