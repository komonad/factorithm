# 配置速查

[入门](getting-started.md) · [示例目录](../examples/README.md) · [跨地表配置](network.md)

把生产问题写成 JSON，先用 `factorithm plan 目标.json` 检查物料，再用 `factorithm generate 目标.json -o output/run01` 搜索。日常只需要调整产量、硬约束和排序。没有给出的字段采用 [Job](../engine/plan/job.rs) 的默认值。

## 1. 产物与配方

六种科技包使用相同目标时，写 `{"spm": 14400}`。这里的数值指**每一种**科技包每分钟的数量。多品种或不等产量用下方的形式。

```json
{
  "per_min": {
    "automation-science-pack": 7200,
    "logistic-science-pack": 7200
  }
}
```

物品使用游戏内部名称。`factorithm recipes --produces iron-plate` 查来源，`--uses iron-plate` 查去向。`factorithm plan --target iron-plate=1200` 还可重复加 `--target` 指定其他目标，等效于写一组 `per_min`。数量可用数字或 `"100/3"` 这样的分数。命令行指定目标时整组替换文件中的目标。

| 字段 | 含义 | 默认 |
| --- | --- | --- |
| `game` | `space-age` 或 `base`。纯本体可查配方、计算用量 | `space-age` |
| `surface` | `nauvis`、`vulcanus`、`gleba`、`fulgora`、`aquilo`、`space-platform`。用 [`auto`](production.md#自动选择生产地表) 比较各地的单厂方案。纯本体只有 `nauvis` | `nauvis` |
| `raw` | 允许外供的物品及流体，整个列表替换 | 祝融星、雷神星和玄冥星使用下方的星球预设。其他地表用石头、煤、熔融铁、熔融铜、水、原油。纯本体用铁矿和铜矿替换熔融金属 |
| `molten_copper_overflow` | 祝融星熔融铜管网的启泵读数，1 到 99，设为 0 可禁用 | 70 |
| `expected` | 允许对概率配方按期望值做物料规划 | `false` |
| `byproducts` | 允许额外产物，余量列入 `surplus_s`。能布局时为它们[分配出口](production.md#流体成品出口)并一并验收 | `false` |
| `levels` | 增产科技等级，按配方表中的科技键覆盖 | 太空时代全传说设备各项 10 级。其他品质下蓝板、轻质框架各 1 级，钢材 6 级，其余 0 级 |
| `planner` | `fixed` 使用配方优先次序，`auto` 联合选配方、机器、插件，`milp` 对固定的设备配置求整数台数 | `fixed` |
| `recipes` | 物品名到配方名的映射 | 优先使用可用的铸造配方 |
| `buildings` | 配方名到机器名的映射 | 由配方类别决定，部分化工配方使用低温工厂 |
| `productivity_modules` | 配方名到产能插件数的映射 | 在允许的工序装满可用槽，`auto` 枚举可用数量 |
| `speed_modules` | 配方名到速度插件数的映射，显式指定后余槽留空 | 填满产能插件之外的槽位 |
| `machine_modules` | 生产设备是否允许装插件 | `true` |
| `beacons` | 是否允许放置插件塔 | `true` |
| `inserters` | 允许使用的机械臂实体名列表 | 当前数据集可用的全部类型 |
| `furnace_fuel` | 石炉与钢炉使用的燃料物品 | `coal` |
| `quality` | 按 `machines`、`beacons`、`inserters`、`modules` 设置生产设备、插件塔、机械臂和插件的品质 | 太空时代为传说，纯本体为普通 |
| `quality.heating_towers` | 供热塔品质，计入每座塔的额定供热功率 | 沿用 `quality.machines` |
| `quality.burner_inserters` | 热能机械臂品质，独立控制供热塔的燃料投放臂 | 沿用 `quality.inserters` |
| `modules` | 分别设置机内产能、机内速度、塔内速度插件的等级和品质 | 3 级，品质沿用 `quality.modules` |
| `oil` | 炼油方案优先节约 `crude` 或 `water` | `crude` |
| `input_limits_s` | 各外供原料在稳态计划中的每秒上限，接受非负数或分数字符串，例如 [`"240/11"`](production.md#两条工艺路线的合流) | 无上限 |
| `input_prices`、`build_prices` | 覆盖运行原料权重和建筑单价 | [原料权重](../engine/plan/equipment.rs)、[建筑成本](../engine/report.rs) |

`surface` 决定在哪里生产，`planner` 决定怎样挑选配方和设备。两者可以独立取 `auto`，例如 `factorithm plan examples/steel.json --surface auto --planner auto`。需要给不同地点分配不同的原料、产量或运力时，使用[跨地表任务](network.md)。

单厂任务可以省略 `raw`，或选用完整的星球预设。显式设置 `expected`、`byproducts`、`recycle` 或 `recycle_overflow` 时保留指定的回收策略。

- 祝融星使用方解石、岩浆、硫酸、煤和钨矿。
- 雷神星使用废料和重油，默认按期望产量规划并回收混合余料。未指定工艺规划方式时自动选配方。混合余料回收的均衡目标优先减少外部输入。
- 玄冥星使用氨溶液、氟、锂卤水、原油和进口钬板。低温科技包默认回收多余固体燃料，固体燃料本身是目标时除外。氨制固体燃料默认不装产能插件，可以显式指定设备或插件数量。

[祝融星冶金科技包](../examples/metallurgy-lava.json)使用当地五种原料。炼铁和炼铜副产的石矿先满足本地生产，剩余部分优先按 50 块石矿制成 1 份填埋材料。回收机有 25% 概率返还填埋材料。单机处理能力足够时用短带送回同一台回收机，否则可用两台回收机相向直送。只需从输出端取走科技包。使用当地原料时勾选混合余料回收也会采用这条路线。指定 `"recycle": ["stone"]` 可直接回收石矿。若需要将石矿运出厂区，使用 `"byproducts": true` 并保持出口畅通。

[祝融星四种科技包](../examples/vulcanus-four.json)从岩浆熔炼铁和铜，利用副产石矿制砖和铺轨。按金属需求熔炼时，石矿可能不够。规划器先尝试平衡全部物料，必要时再允许多炼铜，在 `fluid_void_s` 中单列每秒需要清空的熔融铜。指定外供熔融铜或显式配置其他副产物去向时，此分支不会自动启用。

销液单元依赖《太空时代》2.1.25 的切配方行为。两台泵直接读取普通管道的熔融铜信号，读数大于阈值时才向铸造机供液。选择运算器每 tick 从冶金科技包和铸造轻质框架两种配方中随机选择。**不要给这些铸造机添加固体原料**。随机切换的流量随供液和泵品质变化，升级游戏后应重新验收。示例里的 `design.switches` 只控制生产设备是否共用，销液开关由 `molten_copper_overflow` 单独控制。


增产科技的默认值取决于机器、机械臂、供热塔和启用的插件塔与插件的品质。电网和物流设施的品质、插件的型号不影响科技等级。基础版没有这些科技。显式指定的等级优先，例如 `"levels": {"steel-plate": 0, "plastic-bar": 3}` 只改两项。`recipes` 控制生产哪种物料时采用什么配方，`buildings` 和 `productivity_modules` 的键则是配方名，见[钢材路线对照](architecture.md#工艺路线选择)。

同一种物料既能外供也能在本地生产时，把它同时列入 `raw` 和 `recipes`。例如允许铁矿和铁板输入，指定 `"recipes": {"iron-plate": "iron-plate"}`，并设置 `"input_limits_s": {"iron-plate": 40}`。用 `"planner": "auto"` 求解时，本地电炉可以补足超过每秒 40 块的需求。把外供改为定期到货的情况见[两地铁箱工厂](network.md#本地生产与进口合流)。

`inputs_s` 列出每秒外部用量。按配方核算时，用 `processes` 中的速率乘以每次生产的投入量。默认六色 14,400/min 使用低温工厂，每秒约消耗 707.49 煤和 1,933.33 石头。按每带每秒 240 件向上取整，分别需要 3 带和 9 带。更改科技、机器或配方后重新计算。

### 建筑与插件的候选范围

如果几种机器都能做同一配方，可以用 `equipment` 规定允许的组合。下面的工厂每分钟需要 3,600 块绿板。电磁工厂可用 0、3 或 5 个产能插件，三级组装机可用 0 或 4 个。两种机型的余槽都用速度插件。

```json
{
  "per_min": {"electronic-circuit": 3600},
  "raw": ["iron-plate", "copper-cable"],
  "equipment": {
    "electronic-circuit": {
      "electromagnetic-plant": [0, 3, 5],
      "assembling-machine-3": [0, 4]
    }
  },
  "objective": "inputs",
  "attempts": 5
}
```

每种选择都会改变配方的净产出、上游需求和设备速度。求解器先按物料目标排出候选，再把不同机型送入布局搜索。五次尝试可以在这个例子中各试一种配置。选项多于搜索预算时，优先比较不同机型。选择多种配方时，候选数可能随组合数量快速增加。

把数量列表换成 `"all"` 可以枚举该机型的合法产能插件数。只关心机型时，直接写配方到机型列表的映射。指定 `buildings` 或 `productivity_modules` 会进一步缩小允许范围。结果中的 `processes[].machine`、`processes[].prod` 和 `processes[].speed` 给出机型、产能插件数和速度插件数。

### 空槽和插件塔

`beacons: false` 禁止放置插件塔，`machine_modules: false` 禁止在生产设备中装插件。这两个条件相互独立。`towers` 是规划单机产能时的估算覆盖数。

下例给每台生产铁齿轮的组装机 3 型装一枚产能插件和一枚速度插件，另两个槽位留空。把两项数量都设为零即可只让这道工序使用空槽。

```json
{
  "per_min": {"iron-gear-wheel": 240},
  "raw": ["iron-plate"],
  "buildings": {"iron-gear-wheel": "assembling-machine-3"},
  "productivity_modules": {"iron-gear-wheel": 1},
  "speed_modules": {"iron-gear-wheel": 1},
  "beacons": false
}
```

### 机械臂

`inserters` 至少包含一种机械臂。常规单格取放可选电力机械臂 `inserter`、高速机械臂 `fast-inserter` 和集装机械臂 `bulk-inserter`。堆叠机械臂 `stack-inserter` 支持在传送带上堆叠出货。禁用堆叠机械臂时，厂内生产线按单层卸货计算带宽。加长机械臂 `long-handed-inserter` 用于跨带取料或出料，热能机械臂 `burner-inserter` 可给供热塔冷启动供料。机械臂的品质由 `quality.inserters` 控制。热能机械臂可单独设置 `quality.burner_inserters`。

### 传送带与堆叠

`belts.allowed` 限定整张蓝图可用的传送带、地下带和分流器的等级。`input` 与 `output` 分别指定接入外部原料和送出成品的带型。流体走管道，不占传送带名额。

```json
{
  "belts": {
    "allowed": ["basic", "fast", "express"],
    "input": {"tier": "fast", "stacked": true},
    "output": {"tier": "express", "stacked": false}
  }
}
```

| 等级 | 带型 | 双车道单层上限（件/秒） | 四层上限（件/秒） | 地下带端点最大间距（格） |
| --- | --- | ---: | ---: | ---: |
| `basic` | 黄带 | 15 | 60 | 5 |
| `fast` | 红带 | 30 | 120 | 7 |
| `express` | 蓝带 | 45 | 180 | 9 |
| `turbo` | 绿带 | 60 | 240 | 11 |

- 省略 `allowed` 时允许当前游戏的全部带型。列表不能为空或重复。省略 `tier` 时使用允许的最快档，显式选择须在列表中。纯本体的物料规划最高使用蓝带，只支持单层。
- 太空时代默认允许两侧堆叠。单件物品的层数受堆叠数上限限制。允许堆叠进料时，外部供货须有足够的层数和流量。关闭时，永续装载器限制为一层。
- 成品出料还取决于可用机械臂。禁用堆叠机械臂后，成品按单层规划。仅关闭 `output.stacked` 时，中间件仍能用堆叠机械臂。
- `constraints.minimum_input_belts` 按原料分别向上取整。每秒供应 60 块铁矿需要四条单层黄带、一条四层黄带或一条单层绿带。煤另计一条。双料共带时每种物料通常只用一侧车道，实际布线可能无法达到这个下界。

求解器按所选带型限制地下跨度和运输能力。只有一个带型时，不能借助不同等级的地下带交错穿行。布线仍可能因可用路径、机械臂或接口位置受限而失败。参见[钢炉带宽实测](measurement.md#钢炉带宽实测)。

### 相向生产排

以面积为目标或指定 `max_depth` 时，求解器会对部分单工序任务同时求解机器、长短臂、进料带和出料带的位置。设备占地为 2 × 2 或 3 × 3 格，无插件塔和供热需求，输入一至两种固体，输出一种固体。每台机器在同一面取料和出料。两排共用带道时，出料臂分别向两侧车道放货。两格宽的设备可以用单格电杆从地下带上方供电。

- `floor.contacts` 省略时自动与其他布局比较，设为 `true` 只搜索相向共用两条带的方案，设为 `false` 排除这类方案。强制搜索需要加长臂和至少一种可单层出料的短臂。
- `floor.contacts: true` 与 `floor.row_counts: [24]` 一起使用时，每排固定 24 台。直线布局每组有两排或四排。折返布局按每段的每排计数，而不是整条供料带上的机器总数。回放同时记录 `floor.variant`。面积相同且未指定多目标顺序时，优先减少未配对的机器到带出料臂。
- `utilization` 影响计划负荷和预留产能。最小面积布局可以在臂速和带宽允许时使用满负荷的机器。请从 `layout.json` 的 `loads[].fraction` 查看实际设计负荷。
- 固体入口的 `ports[].stack_limit` 表示永续装载器堆叠上限。外供货物需要匹配设计流量和车道分配。单层成品带不限制外部的矿石层数。

#### 进深受限时的折返

在[折返钢炉](../examples/iron-smelting-depth.json)中，60 件/秒的矿带已满。矿石和煤各自先二分，再从相反方向侧装到两条进料带上。每条带的一侧运矿，另一侧运煤。两排机器面对同一组进出带；进料带转到下一段后，只需继续供应尚未取料的机器。铁板从右侧汇入同一出口。

这是一类有界构造，不是任意网格的全局最优解。两种固体各能用一个入口、产品能用一个单层出口、直排受限时，求解器按机器与机械臂负载推算每排台数。在最多 16 段/支的范围内，依次尝试不同段数、每支从哪一端开始，以及出口收集带是否内收。进料方向和出口位置参与最终评分。保持其他条件不变，将 `objective` 从 `area` 改为 `wiring` 可对照更短的走线。见[原生实测](measurement.md#钢炉带宽实测)。

### 燃料炉

石炉和钢炉根据投入的原料自动选择熔炼配方。燃料需求取决于工作功率、热值和有效加工速度，计入生产计划并参与布线。下例由钢炉先将铁矿熔成铁板，再把铁板炼成钢材，两道工序都从同一类外供燃料取煤。

```json
{
  "per_min": {"steel-plate": 60},
  "raw": ["iron-ore", "coal"],
  "buildings": {"iron-plate": "steel-furnace", "steel-plate": "steel-furnace"},
  "furnace_fuel": "coal",
  "quality": {"machines": "normal", "inserters": "normal"}
}
```

### 插件等级与品质

`modules` 中的 `productivity`、`speed` 和 `beacon` 分别指定机内产能、机内速度和塔内速度插件。每项都可省略，也可只写 `tier` 或 `quality`。等级取整数 1、2、3。品质从低到高为 `normal`、`uncommon`、`rare`、`epic`、`legendary`，纯本体只支持 `normal`。

下面的三级组装机装两枚 2 级稀有产能插件，其余两个槽位装 1 级普通速度插件。每座插件塔使用 3 级史诗速度插件。

```json
{
  "per_min": {"iron-gear-wheel": 1200},
  "raw": ["iron-plate"],
  "buildings": {"iron-gear-wheel": "assembling-machine-3"},
  "productivity_modules": {"iron-gear-wheel": 2},
  "modules": {
    "productivity": {"tier": 2, "quality": "rare"},
    "speed": {"tier": 1, "quality": "normal"},
    "beacon": {"tier": 3, "quality": "epic"}
  }
}
```

2 级产能插件的基础增产为 6%，稀有品质乘以 1.6。两枚合计增产 19.2%，所以每秒生产 20 个齿轮需要约 `20 × 2 / 1.192 = 33.56` 块铁板。插件品质提高正向效果，耗电增幅和产能插件的减速按该等级原型计算。塔内速度加成还取决于插件塔的品质和覆盖台数。

造价指数采用[单价表](../resources/prices.json)。1 级和 2 级插件的基础权重按同类 3 级插件的 1/16 和 1/4 估算。`build_prices` 可用物品名覆盖基础权重，或用 `物品名@品质` 指定含品质的最终单价。例如 `"speed-module": 2` 表示 1 级速度插件的基础权重，`"productivity-module-2@rare": 12` 表示 2 级稀有产能插件的最终单价。

## 2. 布局约束

```json
{
  "constraints": {
    "max_interface_width": 78,
    "minimum_input_belts": true,
    "construction": "connected"
  },
  "power": {"pole": "substation", "quality": "normal", "alignment": "adaptive"}
}
```

| 条件 | 解释 |
| --- | --- |
| `max_interface_width` | 接口所在边的长度上限，即纵向格数 |
| `max_depth` | 从输入到输出的横向本体长度上限 |
| `max_area`、`max_aspect_ratio` | 本体包围盒面积上限、长边除以短边的上限 |
| `minimum_input_belts` | 各种固体的输入带数量都等于物料平衡算出的下界 |
| `construction` | `connected` 生成联网的机器人平台并覆盖全部建造区域。`perimeter` 只检查外缘平台能否覆盖内部。省略时不生成平台，也不约束覆盖范围 |
| `heat_network` | 低温地表的供热管连通要求。`connected` 要求所有热源连通，`stackable` 还要求上、下边缘同列有热管，可等宽纵向拼接。省略时，自产燃料的工厂在可布线时合并热网。 |
| `switches` | 是否允许尝试共享机器切换配方 |
| `max_splitters`、`max_belt_entities` | 分流器数、带类实体数上限 |
| `max_largest_void`、`max_open_area` | 最大空矩形面积、可容纳 4×4 建筑的空地并集面积上限 |
| `min_direct`、`min_shared_rows` | 直插机械臂数、跨排共享塔数下限 |

太空平台通过地板配电并自动建造。选定 `space-platform` 后，`power` 和 `constraints.construction` 不参与布局。蓝图不含电线杆、机器人平台或电源，平台需另备发电设备。

`power.pole` 支持 `substation`、`small-electric-pole`、`medium-electric-pole`、`big-electric-pole`。默认使用普通变电站。传送带、管道、箱子、运算器和机器人平台采用普通品质。供电半径和线长从[设备数据](../resources/poles.json)读取。

- `free` 允许电杆独立选址。
- `adaptive` 根据负载和障碍物选取横纵坐标，允许相邻行列的间距不同。
- `strict` 要求全图电杆和中继共用一个矩形网格。横、纵间距分别求解，最小为供电半径向上取整，最大取供电直径与线长上限中的较小值。普通变电站为 9～18 格，传说变电站为 14～28 格。允许空缺格点，电线只横向或纵向连接。

## 3. 优化目标

“均衡”（`balanced`）综合考虑面积、机械臂、建造成本、地下带和排布整齐度。默认排序把每个整齐度单位折算成基础分的 1%。超过 10 个单位后，折扣缓慢趋近 20%。单独选择“排布整齐度”（`alignment`）时按整齐度从高到低选。选择“最小面积”或“紧凑布局”时，整齐度只用于区分主指标相同的方案。配置了 `optimize` 时优先使用自定义顺序。

成排总分 `row_score` 是三类连续段的长度平方和。横排和竖排用同一规则。每个实体的自身分只计一次，交点两侧分别按所在直线计分。插件塔以中心相隔三格为连续。相邻机器可以共用中心线或对齐同一侧边，相隔的机器之间有直插机械臂也可成排。机械臂要并排、朝向相同，不能把首尾相接的机械臂算成一排。两座相邻同向机械臂计 4 分，两座分散的机械臂合计 2 分。

整齐度分别计算每类实体的平均同排邻居数，即该类平方分除以数量再减一。三项相加后扣去两倍错位塔对数除以插件塔数量。缺少某类实体时跳过对应项。孤立实体不增加整齐度。原始平方分与不重叠配对数 `arm_pairs` 分开统计，连续三个机械臂有 9 分和一对。

“紧凑布局”（`objective: "compact"`）在同一订单下最小化占地与物流用量之和。占地取主体外框面积，物流用量按传送带、管道、热管、机械臂、箱子和储液罐占用的格数计算。带和管计入地下跨度，分流器按两格计。两层线路在同一坐标穿过时分别计数。接口与测试电源不计入。合计相同时，依次优先考虑造价、分流器数与传送带转弯。

这个目标允许用多一格场地换少两格走线。若地块不能扩大，可同时填写尺寸或面积上限。非管带占地率只作诊断，按扣除地面带管实体后的其余实体占地除以外框面积计算。单纯填入更多插件塔不会使紧凑布局得分变好。

在网页的“优化目标”下点击“自定义优化顺序”，可调整搜索偏好、添加指标、移动优先级并填写每项允许的百分比偏差。点击“只用搜索偏好”并应用即可恢复默认排序。导出的配置会将百分比转换成小数。

`optimize` 是有顺序的列表。每一步只在上一步留下的候选中比较。单独写指标表示只保留该项最优值。写成 `{"area": 0.02}` 表示允许相对偏差 2%。

假设两个方案的面积分别为 16,000 和 16,200 格，接口边分别为 80 和 74 格。使用 `[{"area": 0.02}, "interface_width"]` 时，第一步的上限是 16,320 格，第二步选 74 格的方案。使用 `["area", "interface_width"]` 时，第一步就只剩 16,000 格的方案。

| 关注点 | 常用指标 | 方向 |
| --- | --- | --- |
| 外框 | `area`、`interface_width`、`depth`、`aspect_ratio` | 越小越好 |
| 占地与物流合计、物流用量 | `compact`、`logistics_tiles` | 越小越好 |
| 空间 | `largest_void`、`open_area`、`inlet_open_area` | 越小越好 |
| 走线长度（格） | `wiring`、`belts`、`pipes` | 越短越好 |
| 物流设备与转弯 | `belt_entities`、`pipe_entities`、`splitters`、`turns` | 越少越好 |
| 设备 | `machines`、`beacons`、`arms`、`entities` | 越少越好 |
| 费用 | `cost`、`inputs`、`input_belts` | 越小越好 |
| 排列 | `parallel_columns`、`beacon_stagger`、`diagonal_wires` | 越少越好 |
| 成排 | `alignment`、`row_score`、`beacon_run_score`、`machine_run_score`、`arm_run_score` | 越高越好 |
| 共享 | `direct`、`shared_rows`、`beacon_joins` | 越多越好 |
| 仿真 | `tick_us` | 通过 `benchmark` 计时，交给 `rank` 比较，离线布局阶段没有此项观测值 |

传送带总长 `belts`（`belt_tiles`）与管道总长 `pipes`（`pipe_tiles`）相加得到 `wiring`（`routing_tiles`）。两类线路都按实际经过的格数计量，包含地下段和两端，跨层交叉分别计数。共用段只计一次。分流器和泵各计两格，阀门计一格。永续接口和热管单独统计。

[指标表](../engine/plan/job.rs) 同时定义可以加 `max_` 或 `min_` 前缀的硬约束。计时缺少匹配的重复试验时，不利用单轮耗时淘汰候选。性能测量见[验收与计时](measurement.md)。

## 4. 搜索预算

| 字段 | 默认值 | 作用 |
| --- | --- | --- |
| `effort` | 网页为 `balanced`，命令行省略时采用固定轮数 | 按最近改进自动停止，或持续搜索 |
| `attempts` | 固定预算默认为 5 轮，需供暖时为 16 轮 | 各线程共用的总轮数。与 `effort` 同时指定时为硬上限 |
| `keep` | 实测时最多 4 个 | 合并生成和试产时的候选预算，命令行 `--candidates` 可覆盖 |
| `seed` | 0 | 采样与布局的随机种子 |
| `placement` | `standard` | 标准排布或实验性的自适应排布 `adaptive` |
| `warmup` | `"auto"` | 实测前的预热时间，单位为游戏秒 |
| `sample` | 15 | 逐秒试产时的初筛长度，小于 `seconds` 才启用 |
| `seconds` | 105 | 完整验收窗口，单位为游戏秒 |
| `copies` | 1 | 同一地表内的副本数 |
| `period` | `"auto"` | 按目标速率取货，以完整周期检查交付。显式指定 `strict` 时省略此字段 |
| `strict` | 显式指定时切换判据 | `true` 检查逐秒输出，`false` 检查窗口均值 |
| `discharge` | `adaptive` | 允许在出货冲突处尝试侧入缓存，`straight` 只允许直接出货 |

`objective` 选择搜索偏好，`optimize` 明确指定最终取舍。若想优先缩小面积，可同时使用 `"objective": "area"` 和 `"optimize": ["area", "interface_width"]`。

[六色窄版](../examples/science-narrow.json)要求接口边长不超过 70 格。候选超宽时，后续尝试仍可在它的基础上收缩。所有尝试都计入 `attempts`，只有满足全部硬约束的结果才计入 `search.solved`。

### 自适应排布

`"placement": "adaptive"` 保留标准排布，并在同一轮内尝试其他生产分组、直插关系、单元朝向和相对位置。对于单边受限的任务，填写 `constraints.max_depth` 或 `constraints.max_interface_width` 中的一项，省略另一项。尺寸是上限，外部永续接口不计入厂内进深。只限制进深时也会尝试将厂区转向，并重新接回左侧输入和右侧输出。

单边任务的常规候选和重新排布都失败时，搜索可用从零开始的轮次编号作为额外的初始种子。选中此分支时，回放文件记录实际种子。对于双原料、单工序的多排方案，求解器还可以保留双排转向布局参与试产。

两个方向都有上限时，大型共享布局还可以按其中一边估算排数，偶数轮使用进深，奇数轮使用接口边长。选定排数后按完整约束检查机器占地，布线和导出仍须满足全部上限。每轮计算量随任务变化。指定 `layout_search` 时优先使用分排参数。供热、回流和平台等场景沿用各自的布局流程。

进度中的 `near_miss` 记录仅一边超限的已布线候选及超出格数。超限图不能作为结果导出。部分多工序任务会在 `metrics.connected_supply` 中报告按固体物流连通分量计算的稳态供料比例，上限为 1。小于 1 代表可达产能存在缺口。此估计忽略带内方向、两侧车道的竞争、液体供给和缓存变化，达到 1 仍需游戏验收。命令行可用 `generate --verify --native --no-repair --candidates 4` 依次验证同一轮数预算中的不同蓝图。

启用自适应排布时，首选图通过静态筛选后按配置目标排序。游戏验收未通过时，后续试产优先覆盖采样较少的设备组合、排数和朝向。存在同等供料条件的多张图时，同一组内仍按目标排序。网页只返回静态选择的结果。

在默认出货模式下，求解器可以调整共享带上游的堆叠机械臂出货批量。对于同一条混带上服务两个独立输出网络的机器，还会估算下游达到目标需保留的最低带宽。如果上游有其他供货来源，允许限制一只进料集装机械臂每次的抓取量，并重新检查供料和配方负荷。布局中的 `metrics.metered_pickups` 记录机械臂所在格、抓取上限和按每秒配方次数折算的供料分配。此估算仅覆盖无分流、取料顺序明确的双物料带。

### 分排搜索

网页的“分排搜索”对应 `layout_search` 对象。留空时使用自动搜索。设置任一项后，每轮根据任务种子和轮次生成生产组与排布参数，再用公开指定的值覆盖相应参数。固定参数的分支不再自动收缩。回流网络使用自己的排布流程。

| 字段 | 含义 |
| --- | --- |
| `seed`、`rows` | 排布种子和生产排数。任务顶层的 `seed` 仍控制生产组采样 |
| `gap`、`aisle` | 相邻生产组的水平间距和排间通道宽度 |
| `border`、`crop` | 预留外缘的格数，及从左、上、右、下分别收回的格数 |
| `trim` | 在排布阶段尝试缩短的进深，实际尺寸由约束和布线共同决定 |
| `anneal` | 排布退火的迭代次数，独立于整厂搜索的 `attempts` |
| `rebalance` | 在 0 到 1 之间设置负荷调节比例，0 关闭重分配 |
| `bend_price` | 布线时的转弯代价，取非负整数 |

[216 × 75 示例](../examples/science-75.json)给出完整输入。使用同一生成器版本、种子与固定轮数复跑时，保留尺寸限制和优化顺序。自动停止可能因并发任务的完成顺序而改变实际轮数。

### 自动停止

`effort` 决定搜索多久。布局的优先级由 `objective` 与 `optimize` 决定。各档位共用同一套硬约束与排名规则。

| 档位 | 参数 | 停止条件 |
| --- | --- | --- |
| 首个可行解 | `first` | 首个布局通过静态检查 |
| 均衡 | `balanced` | 近期累计相对改进低于 0.5%，观察量相当于 8 个新可行布局 |
| 深入优化 | `deep` | 近期累计相对改进低于 0.1%，观察量相当于 32 个新可行布局 |
| 持续搜索 | `continuous` | 主动停止或达到指定上限 |

从首个可行解开始，搜索记录历次最优布局的变化。新可行布局计 3 个观察单位，重复可行布局计 2 个。失败的尝试没有可比较的目标值，计 0 个单位。均衡档保留覆盖最近 24 单位的最短窗口，深入档保留 96 单位。若可行布局稀少，达到 128 轮（均衡）或 512 轮（深入）时也会评估窗口内的改进幅度。每次改进取排序中第一个超出容差的指标，按相对上一最优值的改进幅度累加，单次最多计 100%。例如面积完全相同时，缩短走线仍能延长搜索。刚更新最佳布局时至少再观察一轮。以上阈值是停止搜索的启发式参数。

首解出现前没有可比较的分数。前三档会在连续找不到布局时暂停。首解和均衡档至少尝试 128 轮，深入档至少尝试 512 轮。如果最近四分之一个观察期内出现了新的失败原因，继续尝试，最多延长至两倍。网页可沿已完成的分支继续搜索，改用下一档并重新累计观察窗口。持续搜索无自动停止判据。

### 并行与进度

命令行默认使用一个搜索线程。下例将进度逐行写入标准错误，生成文件留在指定目录。

```sh
factorithm generate examples/circuits-normal.json --effort balanced --threads 4 --progress -o output/circuits
```

单独指定 `--effort` 会取代文件中的预设轮数，加上 `--attempts N` 可同时指定上限。命令行持续搜索时按 Ctrl+C，等待已分发任务结束后输出最佳布局。`--verify` 在搜索结束后按排名逐个启动游戏验证。

进度的 `step` 按完成顺序从 1 开始，`best_trial` 是从 0 开始的候选编号。每个新布局按实体位置、方向、配方、属性与接线去重。`solved` 包含所有通过静态检查的轮次，`unique` 只统计不同布局。`best_metrics` 给出当前最佳布局的数值指标，`recent_gain` 是主指标在近期窗口内的相对变化，`failures` 列出最常见的三类失败。静态可行性与游戏内交付记录分别见布局与[验收报告](runtime.md)。

固定轮数时，同一版本、配置和种子下，增加轮数会保留已枚举的候选。分支只等待自己的前序试次。自动停止依据完成顺序，线程数与运行耗时会影响实际结束轮次。

用 `job.json` 可以改动约束后重新搜索。共享布局的 `replay.json` 包含选中的生产结构、摆放、布线参数和候选序号。用同一版本执行 `factorithm generate output/factory/replay.json -o output/replayed` 可以直接重算这个候选。运行 `factorithm regularize` 改变了塔位时，回放文件中的 `beacon_passes` 会记下每次调整的搜索半径。保留 `blueprint.txt` 可以在更换求解器版本后直接导入原图。
