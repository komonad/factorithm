# 选择示例

每个 JSON 都是一道完整的规划问题。`per_min` 表示每分钟交付量，`raw` 表示允许从工厂外部补入的物料。先用 `factorithm plan examples/duo.json` 看供料量，再用 `factorithm generate examples/duo.json -o output/duo` 离线生成蓝图。加上 `--verify` 可以在本机游戏里试产。安装步骤见[入门](../docs/getting-started.md)。

任务文件记录发布时的种子和搜索轮数。网页打开示例后可以直接编辑，默认使用均衡搜索，轮数上限留空。需要严格重复同一预算时，选择“固定轮数”并填入示例卡片上的轮数，或导入任务文件。结果中的 `search.replay` 仅用于诊断和单独重建候选。尺寸与定速取货数据见[网页说明](../docs/web.md#六色科技包示例)。

## 同一产线的不同布局

[打开布局对照](https://factorithm.pages.dev/?gallery=layouts)。同组使用相同的产量、原料、设备和科技。尺寸按进深 × 接口宽度排列，不含外侧测试接口。各文件保留自己的种子和轮数。

- **前期 · 黄带炼铁**　[56 × 11](stone-smelting.json) 和 [11 × 60](stone-smelting-depth.json) 都用 52 台石炉和一对地下带。后者从两列石炉之间收走铁板。
- **中期 · 铜线直插**　[30 × 12](green-circuits.json) 和 [12 × 31](green-circuits-depth.json) 都用 11 只机械臂直接传递铜线。二级组装机空槽运行，全线使用黄带。
- **中后期 · 三色电路**　[90 × 23](circuit-bus.json) 以横排为主。[25 × 85](circuit-bus-depth.json) 沿接口一侧纵向展开。两座工厂都单独外送三种电路。
- **后期 · 炼油与铸造**　[81 × 42](circuits-normal.json) 和 [60 × 56](circuits-normal-depth.json) 都从原油和熔融金属起步。限制进深后，带长减少 121 格，管长减少 47 格。
- **传说 · 六色科技**　[260 × 56](science-legendary.json) 和[三种场地的配置](#在同一六色目标下比较布局)都用 10 级增产科技、传说变电站和最少固体输入带。

## 单厂生产

| 配置 | 适合检查的内容 |
| --- | --- |
| [stone-smelting.json](stone-smelting.json) | 石炉、黄爪和黄带，每分钟 900 铁板 |
| [green-circuits.json](green-circuits.json) | 二级组装机直插铜线，每分钟 600 绿板 |
| [rocket-90.json](rocket-90.json) | 处理器、轻质框架和火箭燃料各 90 件/分。全线黄带和小电杆，二级组装机，只给处理器工序每台装一块一级产能插件 |
| [fulgora-arrival.json](fulgora-arrival.json) | 电磁科技包 120 SPM，红带进料、黄带出料，二级插件，普通品质，废料回收增产 0 级 |
| [fulgora-recovery-1.json](fulgora-recovery-1.json) | 电磁科技包 120 SPM，废料回收增产 1 级，四带进料，面积优先 |
| [fulgora-sorting.json](fulgora-sorting.json) | 电磁科技包 120 SPM，废料回收增产 1 级，优先在回收机内分料，比较出料臂负载 |
| [science-pair.json](science-pair.json) | 铜铁板输入，红绿科技包各 2,400 个/分 |
| [circuit-bus.json](circuit-bus.json) | 同时外送绿板、红板和蓝板 |
| [metallurgy.json](metallurgy.json) | 普通品质设备生产冶金科技包，与双满带方案比较 |
| [iron-smelting-stacked.json](iron-smelting-stacked.json) | 与单层进矿对照，钢炉每分钟 3,600 铁板 |
| [duo.json](duo.json) | 以红绿瓶各 7,200 个/分为例，跟着[求解流程](../docs/architecture.md)从配方看到实测 |
| [science-legendary.json](science-legendary.json) | 传说品质，六色科技包各 14,400 个/分，增产科技 10 级，接口限宽 59 格 |
| [science-normal.json](science-normal.json) | 普通品质，六色科技包各 1,440 个/分，按 87% 的计划负载分配设备，限制同种物料的入口带数 |
| [duo-normal.json](duo-normal.json) | 普通品质，红绿科技包各 3,600 个/分，按每排组装机的消耗分配原料 |
| [rocket-supplies.json](rocket-supplies.json) | 新地星，处理器、轻质框架和火箭燃料各 14,400 个/分，轻油和石油气分别制取固体燃料 |
| [circuits-normal.json](circuits-normal.json) | 普通品质，处理器 720 个/分，另供应集成电路 1,440 个/分，核算内用和外供的总需求 |
| [circuit.json](circuit.json) | 把一条绿板出口填满，比较直插与传送带供料 |
| [steel.json](steel.json) | 在每分钟 1,200 块钢的需求下，按设备成本选择配方与插件 |
| [iron-smelting.json](iron-smelting.json) | 普通品质钢炉每分钟交付 3,600 块铁板，单层供矿，四排钢炉共用一个出口 |
| [iron-smelting-depth.json](iron-smelting-depth.json) | 同产量、进深上限 44 格，比较[折返供料](https://factorithm.pages.dev/?example=iron-smelting-depth)与直排 |
| [mixed-supply.json](mixed-supply.json) | 在祝融星限制铜板供应，以两种配方合做一条满带铜线，检查[受控支路](../docs/production.md#两条工艺路线的合流) |
| [condensation.json](condensation.json) | 指定硫酸中和和蒸汽冷凝，由中间配方决定制水地点 |
| [lava.json](lava.json) | 每秒产出 1,000 单位熔融铁时，给联产的石头留多少带宽 |
| [propellants.json](propellants.json) | 在太空平台上融冰，分两路制造推进剂，检查两个流体出口 |
| [planet-vulcanus.json](planet-vulcanus.json) | 祝融星的冶金科技包每分钟 28,800 个，按钨板和碳化钨的用量分配钨矿 |
| [cryogenic.json](cryogenic.json) | 玄冥星的低温科技包每分钟 28,800 个，预装固体燃料点火，升温后厂内自供燃料 |
| [vulcanus.json](vulcanus.json) | 祝融星的冶金科技包，检查气压与钨制品用量 |
| [fulgora.json](fulgora.json) | 雷神星的电磁科技包末级装配，外供超级电容器、蓄电器、电解液和钬溶液 |
| [gleba.json](gleba.json) | 句芒星的农业科技包，另计生物室的营养物消耗 |
| [aquilo.json](aquilo.json) | 玄冥星的低温科技包，回收氟酮并给设备供热 |
| [platform.json](platform.json) | 太空平台的太空科技包，按零重力筛选配方 |

最后五份配置都以 1,200 包/分为目标，逐秒检查出口。可直接导入[五地科技包蓝图书](../docs/figures/science-book.txt)，对照[各地的测量条件与结果](../docs/measurement.md#原生地表验收)。

## 在多个地点之间分工

跨地表输入使用 `factorithm network examples/network.json`。附加 `--generate -o output/chain` 可生成各地工厂和蓝图书。运行 `factorithm verify-network output/chain --native --mean --warmup 180 --seconds 600` 检验整批运输下的平均产量。参见[跨地表规划](../docs/network.md)。

| 配置 | 需要做出的决定 |
| --- | --- |
| [network.json](network.json) | 让求解器决定祝融星和雷神星分别运什么，才能让玄冥星生产聚变发电机 |
| [quantum-4.json](quantum-4.json) | 祝融星、雷神星和句芒星分批供应三种材料，在玄冥星组装量子处理器并回收热氟酮 |
| [orbit-fuel.json](orbit-fuel.json) | 地面制碳、平台制推进剂，[估算两批到货之间需要的缓存](../docs/network.md#到货间隔与库存容量) |
| [fluid-cargo.json](fluid-cargo.json) | [跨星球运硫酸](../docs/network.md#流体跨地表运输)，自动选择装桶工序并回收空桶 |
| [bioflux.json](bioflux.json) | 生物结晶凑满一批再运输，到货时还剩多少新鲜度 |

## 只计算物料

下面的例子用于查看 `factorithm plan` 的收支和 `layout_limitations`。相应的实体结构还需要额外处理。[生产模型](../docs/production.md)给出了计算过程。

| 配置 | 要检查的数值 |
| --- | --- |
| [base.json](base.json) | 纯本体的设备与传送带运力 |
| [asteroids.json](asteroids.json) | 金属星块粉碎后随机返还的期望数量 |
| [scrap.json](scrap.json) | 从废料取得钬矿时，每秒还要处理多少其他产物 |
| [fulgora-scrap.json](fulgora-scrap.json) | 雷神星废料分拣和电磁科技包整厂，余料经组装机加工后回收，含就地返料 |
| [planet-fulgora.json](planet-fulgora.json) | 雷神星每分钟 28,800 个电磁科技包，仅输入废料和重油，计算各级回收和余料流量 |
| [kovarex.json](kovarex.json) | 铀浓缩的净产量、催化剂返还和首批启动库存 |

## 在同一六色目标下比较布局

这些配置都把每种科技包的目标设为每分钟 14,400 个。`constraints` 规定可接受的范围，`optimize` 给出比较顺序。产量和科技保持一致时，单独改变一项约束更容易读懂结果。各字段见[配置速查](../docs/configuration.md)。

[三种场地的等比例预览](../docs/examples/science-sites.png)使用传说变电站和 10 级增产科技，种子均为 49。轮数写在每份配置的 `attempts` 字段中。

- [只限进深 150 格](science-legendary-depth.json) 得到 132 × 125，搜索 3 轮。[蓝图串](../docs/examples/science-legendary-depth.txt)
- [只限宽度 122 格](science-legendary-width.json) 得到 155 × 102，搜索 12 轮。[蓝图串](../docs/examples/science-legendary-width.txt)
- [两边同时受限](science-legendary-box.json) 得到 147 × 114，搜索 12 轮。[蓝图串](../docs/examples/science-legendary-box.txt)

还可以改变科技、分排策略或优化目标。下表中的任务分别记录这些设置。

| 配置 | 主要取舍 |
| --- | --- |
| [science-compact.json](science-compact.json) | 接口边最多 59 格，本体最多 16,384 格。要求最少固体入口和连通的机器人网络 |
| [science-61.json](science-61.json) | 接口边最多 61 格，以进深换取更短的接口。可[查看缩略图](../docs/figures/science-61.png)或[复制交换串](../docs/figures/science-61.txt) |
| [science-75.json](science-75.json) | [216 × 73](../docs/examples/science-75.png)，分排搜索，普通变电站 · [蓝图串](../docs/examples/science-75.txt) |
| [science-75-legendary.json](science-75-legendary.json) | [221 × 70](../docs/examples/science-75-legendary.png)，四项增产 10 级 · [蓝图串](../docs/examples/science-75-legendary.txt) |
| [science-narrow.json](science-narrow.json) | 接口限宽 70，种子 24，面积目标，最少输入带与连通的机器人网络 |
| [science.json](science.json) | 先看面积，在接近的候选之间比较接口边长和物流 |
| [slender.json](slender.json) | 接口边最多 78 格，铺 32 份测量更新耗时 |
| [minimum.json](minimum.json) | 先找面积最小的候选，不限长宽比 |
| [square.json](square.json) | 长宽比不超过 2.2 |
| [adaptive.json](adaptive.json) | 利用空位对齐电杆，减少斜线 |
| [aligned.json](aligned.json) | 把矩形电网设为硬约束 |
