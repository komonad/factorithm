export const science = {
  "automation-science-pack": ["#d56a68", "红瓶"],
  "logistic-science-pack": ["#59a16a", "绿瓶"],
  "military-science-pack": ["#79879a", "灰瓶"],
  "chemical-science-pack": ["#4388d1", "蓝瓶"],
  "production-science-pack": ["#945ac8", "紫瓶"],
  "utility-science-pack": ["#bf8b30", "黄瓶"],
  "space-science-pack": ["#798da4", "白瓶"],
  "metallurgic-science-pack": ["#c77d45", "冶金"],
  "agricultural-science-pack": ["#8b9e34", "农业"],
  "electromagnetic-science-pack": ["#b56397", "电磁"],
  "cryogenic-science-pack": ["#369aaf", "低温"],
  "promethium-science-pack": ["#a65a85", "钷素"],
};

const colors = {
  "iron-plate": "#788ba2",
  "copper-plate": "#c57f51",
  "steel-plate": "#78899b",
  "copper-cable": "#be7447",
  "iron-gear-wheel": "#7388a3",
  inserter: "#bf8626",
  "electronic-circuit": "#42997a",
  "advanced-circuit": "#bd5450",
  "processing-unit": "#5674b4",
  "transport-belt": "#727e90",
  "molten-iron": "#bc8138",
  "molten-copper": "#c06640",
  "crude-oil": "#686488",
  "thruster-oxidizer": "#456cc5",
  "thruster-fuel": "#d1814c",
  "tungsten-carbide": "#726292",
  water: "#458ac7",
  "sulfuric-acid": "#939b3b",
};

const abbreviations = {
  "iron-plate": "铁板",
  "copper-plate": "铜板",
  "steel-plate": "钢",
  "iron-stick": "铁棒",
  "fluoroketone-cold": "冷氟酮",
  "fluoroketone-hot": "热氟酮",
  "iron-gear-wheel": "齿轮",
  "transport-belt": "黄带",
  inserter: "黄爪",
  "iron-ore": "铁矿",
  "copper-ore": "铜矿",
  "plastic-bar": "塑料",
  "electronic-circuit": "绿板",
  "advanced-circuit": "红板",
  "processing-unit": "蓝板",
  "low-density-structure": "轻质",
  "flying-robot-frame": "框架",
  "rocket-silo": "发射井",
  "offshore-pump": "泵",
  "molten-iron": "铁液",
  "molten-copper": "铜液",
  "tungsten-carbide": "碳化钨",
  "tungsten-plate": "钨板",
  "rocket-fuel": "火箭燃料",
  "solid-fuel": "固体燃料",
  "sulfuric-acid": "硫酸",
  "sulfur": "硫",
  "heavy-oil": "重油",
  "light-oil": "轻油",
  "petroleum-gas": "石油气",
  "engine-unit": "引擎",
  "electric-engine-unit": "电机",
  "recipe-switch": "切换",
  "thruster-fuel": "燃料",
  "thruster-oxidizer": "氧化剂",
  "electric-furnace": "电炉",
  "productivity-module": "产能",
  "iron-chest": "铁箱",
};

export function pigment(name) {
  return science[name]?.[0] || colors[name] || "#718ba5";
}

export function shortName(name, full) {
  return science[name]?.[1] || abbreviations[name] || full;
}

export function equipmentLabel(name, label) {
  return label(name) + (name.endsWith("-module") ? " 1" : "");
}
