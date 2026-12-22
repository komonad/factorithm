# 生产规划与物料平衡

假设你要给太空平台供应铁矿。每分钟收集多少金属星块才够？如果粉碎机偶尔退回一块星块，能不能把它算进供给？如果退回的数量也受增产影响，又该怎么算？

FBG 把这类问题拆成三步。先确定这块场地允许哪些机器和配方，再按每次生产的实际收支算速率，最后检查这些速率能否用现有生产单元实现。前两步运行 `factorithm plan` 即可。第三步的已知限制列在 `layout_limitations`。这个列表为空时可以尝试布局，是否能排下、能否持续交货还要看生成和测试结果。

## 生产地表与外部输入

[纯本体](../resources/base.json)和[太空时代](../resources/rules.json)的数据来自 Factorio 2.1.28，分别收录 217 和 662 个配方原型。总数包含隐藏配方、参数占位和随机产物。`recipes --all` 显示这些条目和无法参加当前规划的原因。默认查询只显示当前设置下的可用配方。

```shell
factorithm recipes --game base --produces steel-plate
factorithm recipes --surface nauvis --produces metallurgic-science-pack --all
factorithm recipes --surface vulcanus --produces metallurgic-science-pack
factorithm plan examples/vulcanus.json -o output/metallurgy.json
```

冶金科技包需要气压 4,000，新地星为 1,000，祝融星为 4,000。换地点能解决气压问题，但不会凭空产生碳化钨、钨板或熔融铜。[祝融星样例](../examples/vulcanus.json)用 `raw` 明确这三种原料都由外部供应。目标 1,200 包/分时，`summary.inputs` 给出的每秒用量分别为 24、16 和 1,600。要把钨板生产也纳入工厂，就从 `raw` 中拿掉钨板，并为这道工序指定可取得的上游原料。

| 地表 | 配置名 | 例子里实际要解决的条件 |
| --- | --- | --- |
| 新地星 | `nauvis` | [钢材](../examples/steel.json)可以直接铸，也可以先铸铁板再炼钢 |
| 祝融星 | `vulcanus` | [冶金科技包](../examples/vulcanus.json)需要当地气压 |
| 雷神星 | `fulgora` | [电磁科技包](../examples/fulgora.json)需要两种流体，电网和设备还要防雷 |
| 句芒星 | `gleba` | [农业科技包](../examples/gleba.json)的生物室还要吃营养物 |
| 玄冥星 | `aquilo` | [低温科技包](../examples/aquilo.json)涉及冷却液回收和设备供热 |
| 太空平台 | `space-platform` | [太空科技包](../examples/platform.json)要求零重力，不能使用机器人平台组网 |

`"game": "base"` 使用纯本体的机器、普通品质和带速计算物料。实体生成依赖太空时代的堆叠带、机器和品质机制。需要在多地协同生产时，参见[跨地表规划](network.md)。

### 自动选择生产地表

先查成品，再检查整条生产链。第一条命令列出能制作冶金科技包的地点和机器。第二条命令沿用示例中的生产目标和原料清单，重新选址。

```shell
factorithm recipes --surface auto --produces metallurgic-science-pack
factorithm plan examples/vulcanus.json --surface auto -o output/locations.json
```

在 `output/locations.json` 里，`summary.surface` 是选中的祝融星。展开 `solver.surface_options`，其他五处的 `error` 会指出当地条件挡住了哪道工序。对可行地点，`layout_limitations` 列出从物料计划到实体布局还缺的能力。`value` 是规划目标的估值，`input_index` 是外供原料的加权用量。

成品配方可用，也可能在中间工序遇到限制。例如[蒸汽冷凝成水](../examples/condensation.json)可以在多地进行。若蒸汽必须来自硫酸中和，就只能选祝融星。求解器会在每个地点从头计算一次，所有工序必须在同一处完成。每个候选地点沿用同一份 `raw`，它假设外供原料可以送达。若原料只能从指定产地获得，可用[跨地表任务](network.md)一并安排运输。

选址时优先考虑没有已知布局限制的方案，再比较 `value` 和 `input_index`。同分时保持数据集顺序。`generate` 只在选定的地表布线和试车。若想比较建成后的占地和性能，可以把 `--surface` 固定到各个候选地点，分别生成和测量。

## 机器、插件与配方的联合选择

在同一份原料清单下试三次。下面的目标都是每分钟 1,200 块钢，默认钢材增产科技 6 级。

```shell
factorithm plan --target steel-plate=1200
factorithm plan --target steel-plate=1200 --planner auto --objective inputs
factorithm plan examples/steel.json
```

默认的直接铸钢方案约需 193.55 熔融铁/秒。以原料为先时，规划器选铸铁板再炼钢，两步增产叠加，用量降至 190.48。改为优先节约设备工时折算的造价时，规划器选择直接铸钢、两枚产能插件和两枚速度插件，铁水用量升至 230.77。原因和整数台数的区别见[路线比较](architecture.md#工艺路线选择)。

## 两条工艺路线的合流

[混合供货示例](../examples/mixed-supply.json)把祝融星的一条铜线出口定为每分钟 14,400 根。铜板只供应 20 块/秒，熔融铜可以补足余量。这里把一块铜板与一单位熔融铜的成本都设为 1，用来观察铜板紧缺时的选择。

```shell
factorithm plan examples/mixed-supply.json
factorithm generate examples/mixed-supply.json -o output/supply
```

电磁工厂装满产能插件后，一块铜板平均能拉出 5.5 根铜线，20 块能提供 110 根。满带需要 240 根，剩余 130 根用铸造厂补齐，每秒消耗 130 单位熔融铜。因为铜板更划算，规划器会用尽这 20 块。

[![祝融星铜线工厂。左侧两台电磁工厂使用铜板，右侧两座铸造厂使用熔融铜。紫色运算器控制两条生产路线的合流比例。](figures/mixed-supply.png)](figures/mixed-supply.txt)

图中右侧第一座铸造厂的出口紧挨两个紫色运算器，[限流电路](architecture.md)只让它供应 10 根/秒。另一座独自供满一侧的 120 根。可导入[这份蓝图串](figures/mixed-supply.txt)，对照[逐秒交付量与计量支路读数](figures/paper-sites.csv)检查两条车道。

如果把铜板上限改为 `"240/11"`，两种配方就能各自供应 120 根/秒，各占一侧，合流比例由车道容量决定。这种情况下生成器省掉两台运算器。`input_limits_s` 限制稳态计划，实际按整次配方消耗原料。短时间窗内的平均值可能比计划略高或略低，[测量记录](measurement.md#合流比例检查)区分了完工数、传送带通过量和原料消耗。

## 单次生产的物料收支

增产按**每一种产物**独立计算。设配方写的产量为 `q`，其中 `e` 件不参与增产，设备、科技和插件合计的增产率为 `p`。把 `p` 截到配方允许的上限后，产出量为

```text
实际产出 = e + (q − e) × (1 + p)
净贡献   = 实际产出 − 同一次生产消耗的这种物料
```

`e` 来自产物的 `ignored_by_productivity`。对于概率结果，期望产量还要乘出现概率。独立判定使用各自的概率，共享判定使用相应区间的长度。[计算实现](../engine/catalog.rs)保留分数，最后才转成显示用的小数。

### 净产量与启动库存

`factorithm plan examples/kovarex.json` 以铀-238 为外部输入，目标是每分钟取出 60 个铀-235。每次投入 40 个铀-235，基础产出 41 个，其中 40 个不增产。离心机的两枚产能插件合计加 50%，因此每次平均产出 41.5 个，扣掉回用的 40 个只增加 1.5 个。铀-238 每次投入 5 个，返还的 2 个完全不增产。

每秒执行 2/3 次，稳态只需外供 2 个铀-238。`summary.startup_blocked` 逐个配方列出空仓开工时缺少的物料。布局中的 `initial_stock` 按实际离心机数量计算一次性投料。

在新地星放下[铀浓缩蓝图](../examples/kovarex.json)后，接通电网和铀-238 输入带，**手动向每台离心机放入 40 个铀-235**。两只钢箱接收回料。电路限制新料进入，先积累下一批周转量，再允许过滤臂向出口送货。初期出口会空转一段时间，普通设备且无插件时可能需要接近一小时。

```sh
factorithm generate examples/kovarex.json --attempts 1 -o out/enrichment
factorithm validate out/enrichment --native --warmup 300 --stall 120 210 --seconds 600 --period 1 --copies 1 -o out/enrichment-check
factorithm generate examples/kovarex.json --objective area --attempts 1 -o out/enrichment-area
factorithm validate out/enrichment-area --native --warmup 420 --seconds 300 --period 1 --copies 1 -o out/enrichment-area-check
```

在太空时代 2.1.25 中，默认目标生成 9 × 10 的单机方案。预热期间停取 90 秒，恢复后 600 秒按需取足 600 个。最小占地目标生成 6 × 12 的双机方案，启动库存增至 80 个，300 秒按需取足 300 个。验收只在开局装入一次启动库存。`measurement.json` 中每个 `cases[]` 分别记录了交付量 `outputs[].demand.withdrawn` 和净新增量 `flows["uranium-235"].produced`。工序总产量还包含反复回用的物品。

此布局支持单排独立浓缩，需要集装机械臂，成品使用传送带的一侧。原矿加工有随机联产，接入燃料棒生产也会改变回流边界。两者都超出这个单元的适用范围。

### 概率结果和副产物

```shell
factorithm plan examples/asteroids.json
factorithm plan examples/scrap.json -o output/scrap.json
factorithm plan examples/planet-fulgora.json -o output/fulgora.json
```

[金属星块粉碎](../examples/asteroids.json)启用 `expected`。每次平均产出 30 个铁矿并返还 0.45 个星块。要供应每秒 100 个铁矿，平均每秒粉碎 10/3 次，净消耗 11/6 个星块，也就是每分钟 110 个。短时间内返还次数可能更少。这个数值不保证某一分钟能供够铁矿。

[废料回收](../examples/scrap.json)还启用 `byproducts`。在没有废料增产科技时，平均每秒回收 100 份废料得到 1 个钬矿。其余 11 种产物各自记到 `summary.surplus_s`。没有为这些副产物安排去处，回收机就可能堵住。规划结果保留了这项物流需求。

[雷神星电磁科技包](../examples/planet-fulgora.json)每分钟生产 28,800 个，仅输入废料和重油。钬矿来自废料回收，冰融化为水，电池由废料回收和厂内生产共同供应。废料回收增产为 0 级时，18 道工序平均每秒需要 8,435.88 份废料和 2,128.89 单位重油。按每条带每秒 240 份折算，废料入口下界为 36 条。增产升至 10 级或 30 级时，这一下界分别降至 18 条和 9 条。

三种增产等级的剩余物流总量相同，每秒约 3,213.57 件，分属 10 种物品。`summary.surplus_s` 逐项列出净余量。随机产物需要分拣、缓冲和溢流处理。`factorithm plan` 给出的是期望收支，`layout_limitations` 列出仍缺少实体布局的工序。

### 从废料到电磁科技包

[整厂配置](../examples/fulgora-scrap.json)把废料回收增产设为 10 级，并用 `recycle_overflow` 将余料处理纳入布局。[网页示例](https://factorithm.pages.dev/?example=fulgora-scrap)采用同一份配置。每分钟 28,800 个电磁科技包需要的钬矿，按期望产量折合每秒 4,217.94 份废料。17 条满带每秒只能送入 4,080 份，18 条可送入 4,320 份。另一个外部输入是每秒 2,128.89 单位重油。

在相同增产等级下，两份配置需要的废料和重油一样多，电子电路的来源却不同。物料平衡示例每秒回收 4.38 个处理器，再用铁板和铜线补足电子电路。整厂配置每秒回收 50.78 个处理器，能供足全部电子电路。省去这道制造工序后，铜线和铁齿轮等余料增多。`recycle_s` 列出 11 种余料，合计每秒约 3,612 件。回收这些余料还会产生下一轮物料，回收机数量取决于各轮的加工时间和搬运量。

废料回收机先把混合产物送入箱子。同一个箱子里的每种物品只交给一只出料臂。电路将物品库存与机械臂的抓取量相比较。抓取量为 16 时，常量运算器对该物品输出 −15，库存达到 16 件才产生正信号，机械臂可以一次向带上放出四叠。下游优先取用原料，剩余物品从带尾进入附近的回收机，降低混合带堵塞的风险。

初次和二次回收各自按箱内库存限制进料。每种产物均未达到阈值时，进料臂才取货。阈值按各种产物的堆叠上限和箱内可用槽位计算，最多为出料臂四次满手的数量。已经装入回收机的原料仍会产生物品，实际库存可以短时超过阈值。出料臂不受停料信号控制。

二次回收按输入和输出分别计算搬运能力。以铁齿轮为例，每件平均回收 0.5 块铁板。每秒能搬运 80 块铁板的出料臂可承接每秒 160 个齿轮的平均产物。两只进料臂合计每秒能抓取 144 个齿轮，因而进料先达到上限。本例每秒约需处理 698 个齿轮，分到六条支路后平均每路约 116 个。每路用一台回收机就能承担这项负载。对加工较慢的配方，求解器还会考虑在同一条进料带两侧各放一台。

各支路保留实际出料口的位置。求解器按位置排列供料端与用料端，用动态规划把相邻的供料端分给连续的一组用料端。每组总流量受带宽限制，每个供料端的取用量还要满足抓取能力和本地余料处理能力。在这些条件下，能独立供料的组越多，需要跨组汇合再分开的物流就越少。

固体分两端出货时，夹在两组机器之间的管道有时可以省掉。以超级电容器为例，两组三台电磁工厂可以交替镜像，排成相接的六台。相邻的电解液口正对，且每台机器两端的管口通向同一个流体箱，整排就只需一个外部接点。求解器从实际朝向和管口位置计算连通性，分别校验两端的出货量和各自能用的机器数。

合排也会增加进料端的流量。若一条混料带不能供应整排，求解器会尝试让两端分别进料。两段带在分界处相向终止，另一条带可以从地下贯穿。每台机器附近要露出足够的带面，还要在对应位置留出取料臂。满足这些条件的候选再参与整厂布线、供电和[原生地表交付测试](measurement.md#废料回收整厂验收)。

这条布局路径支持一种外供固体回收原料和外供流体。生产所需的同一种回收产物只能来自一道回收工序。二次回收的进料必须来自初次回收，且生产机器不直接取用这种进料。

## 流体成品出口

[推进剂工厂](../examples/propellants.json)有两个目标，推进器燃料和氧化剂各 36,000 单位/分。工厂从左侧接收碳、铁矿石和冰。右侧的化工厂融冰，绿色水管接到另外两台化工厂。两种成品不能混在同一管网内，因而右边各有一只永续管接收成品。图中出口标注的是一份蓝图实际交付的均值。

[![太空平台上的三台化工厂共用一条水管，粉色氧化剂管和蓝色燃料管分别通向右端。](figures/propellants.png)](figures/propellants.png)

```shell
factorithm generate examples/propellants.json -o output/propellants
factorithm generate examples/condensation.json -o output/condensation
factorithm generate examples/lava.json -o output/lava
```

同一道配方也可能同时产出固体和流体。[熔岩炼铁](../examples/lava.json)只指定每秒 1,000 单位熔融铁。按这座铸造厂的增产计算，一次得到 625 单位熔融铁和 25 块石头。每秒做 1.6 次就够了，但还得每秒送走 40 块石头。开启 `byproducts` 后，求解器将这 40 块记在 `surplus_s`，布局器给石头留出传送带。石头堆满会让熔融铁也停产，所以两个出口都要测。外部供料充足时机器可能超过目标，接入实际基地时还要按峰值预留余量，或控制进料。

[导入这三张蓝图](figures/fluids.txt)后可以对照[逐秒实测](measurement.md#流体交付量的测量)。流体出口要求该种流体由本厂生产，并且没有厂内消费者。例如平台能生产多余的水，但直接在供水管上接永续出口会和两台化工厂抢水。这类任务可计算物料，生成前会提示需要优先供给厂内的分支。

## 流体回收和供热

[低温科技包](../examples/aquilo.json)把两种流体接成回路。每次配方消耗 6 单位冷氟酮，返回 3 单位热氟酮。装满产能插件后，每次生产得到 3 个科技包。热氟酮的 3 单位全部豁免，返还量不变。

```shell
factorithm plan examples/aquilo.json -o output/ice-plan.json
factorithm generate examples/aquilo.json -o output/ice
```

| 每秒流量 | 科技包工序 | 冷却工序 | 从基地补入 |
| --- | ---: | ---: | ---: |
| 冷氟酮 | 消耗 40 | 产出 20 | 20 |
| 热氟酮 | 产出 20 | 消耗 20 | 0 |
| 冰 | 消耗 20 | 0 | 20 |
| 锂板 | 消耗 20/3 | 0 | 20/3 |

在 `summary.materials.fluoroketone-cold` 里，`consumers_s` 是管道必须送到机器的总流量，`internal_supply_s` 是内部补回的部分，`rate_s` 才是外供。输入永续管采用最低液位控制，给回流留出空间。要是一味往里灌满冷氟酮，冷却工序就无法排液，科技包工序也会被热氟酮堵住。

下图左侧的工厂把热氟酮冷却，右侧两台工厂做科技包。蓝色是冷氟酮，粉色是回流的热氟酮。橙色圆点和红色方块分别表示热管和热源。`layout.json` 中的 `pipes` 和 `heating` 分别记录物料管道和供热信息。

[![玄冥星上的低温科技包工厂。左侧补入冰、锂板和冷氟酮，冷却后的氟酮回到两台生产机器。](figures/aquilo.png)](figures/aquilo.png)

[导入这张蓝图](figures/aquilo.txt)。在游戏创建的玄冥星地表上，测试区铺设混凝土。工厂本体 30 × 16，使用 13 个编辑器热源和 77 段热管。沿管网走到最近热源最多 16 格，原型给出的供热需求合计 6.714 MW。预热 90 秒后连续观察 60 秒，`cases[0].heating` 记录了 118 个可冻结实体，3,600 个观测刻没有出现冻结，出口最低 20/s，均值 21.53/s。另一次试验把同一张图铺 32 份，预热 210 秒，再连续测 240 秒，7,680 个读数都在 20–28/s 之间。热源按 1,000 °C 下限供热，移植到生存基地时需要重新设计热源和燃料供应。

## 雷神星的供电与防雷

[电磁科技包样例](../examples/fulgora.json)需要电解液、钬溶液、超级电容器和蓄电池。工厂能接通管道、产出科技包，仍有可能在雷暴中损失供电设施。FBG 从游戏数据读取哪些地表有雷暴，按普通避雷针的 15 格半径选址。用 `--native` 实测可以检查设备在原生地表上的运行情况。

这张图的本体为 16 × 14 格。电网内有一处空位能覆盖整座工厂，最远的实体中心距针 10 格。避雷针用普通品质，供电仍来自编辑器电源。测量使用游戏生成的雷神星，保留雷暴，见[五地复测](measurement.md#原生地表验收)。

## 燃料消耗与配方用料

[农业科技包](../examples/gleba.json)的配方消耗生物结晶和五足虫卵。营养物另走一条带，给生物室供能。要做 20 包/秒，每秒执行 8 次配方。`summary.operations.agricultural-science-pack.fuel` 用名义塔数、设备功率、插件耗能和每份燃料的热值估算工作时的消耗。

以 8 座塔估算，目标产量约需 1.248 份营养物/秒。游戏里这一台生物室实际只受 2 座塔影响，且没有限产。实测每秒输出 28.87 包，平均消耗 2.287 份营养物。重算供料时要同时看实际速度和工作时间。`measurement.json` 的 `cases[].fuel_s` 给出全厂实测，`cases[].machines` 列出各台设备的记录。当前生成要求燃料由外部供应，试验使用新鲜物料，未验证长期储存和腐败物回收。

各地表实测的预热时间、出口波动和覆盖范围见[验收与计时](measurement.md)。
