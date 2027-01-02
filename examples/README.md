# 选择示例

每个 JSON 都是一道完整的规划问题。`per_min` 表示每分钟交付量，`raw` 表示允许从工厂外部补入的物料。先用 `factorithm plan examples/duo.json` 看供料量，再用 `factorithm generate examples/duo.json -o output/duo` 离线生成蓝图。加上 `--verify` 可以在本机游戏里试产。安装步骤见[入门](../docs/getting-started.md)。

任务文件记录发布时的种子和搜索轮数。网页打开示例后可以直接编辑，轮数上限留空。手机和窄屏默认使用首个可行解，桌面默认使用均衡搜索。需要严格重复同一预算时，选择“固定轮数”并填入示例卡片上的轮数，或导入任务文件。结果中的 `search.replay` 仅用于诊断和单独重建候选。尺寸与定速取货数据见[网页说明](../docs/web.md#六色科技包示例)。

## 游戏内实测示例

[打开网页示例库](https://factorithm.pages.dev/?gallery=all)。点击表中的名称查看完整输入和测量窗口。每个阶段的任务可以独立运行。

| 阶段 | 配置 | 每分钟交付 | 设备与物流 |
| --- | --- | --- | --- |
| 新地星六瓶 | [钢炉炼铁](iron-smelting.json) | 3,600 铁板 | 普通钢炉，单层红带进矿，双带出铁 |
| 新地星六瓶 | [红绿灰瓶](early-trio.json) | 各 90 瓶 | 二级组装机，机械臂运量 0 级 |
| 新地星六瓶 | [板材六色](plates-six-45.json) | 各 45 瓶 | 厂内炼油和裂解，黄带进出 |
| 火箭 | [火箭三件套](rocket-90.json) | 各 90 件 | 小电杆、黄带，只有处理器使用产能插件 |
| 三颗星 | [祝融星冶金科技](metallurgy.json) | 600 瓶 | 普通品质铸造厂，厂内制碳 |
| 三颗星 | [雷神星电磁科技](fulgora-recovery-1.json) | 120 瓶 | 废料回收增产 1 级，四条单层红带进料 |
| 玄冥 | [浮冰平台](ice-platform.json) | 20 块 | 氨溶液和原油进厂，供热塔接入左侧热管外框，点火需 200 个固体燃料 |
| 玄冥 | [低温科技](aquilo-120.json) | 120 瓶 | 普通品质，6 台制瓶机共用 1 台冷却机，点火需 300 个固体燃料 |
| 玄冥 | [红板与蓝板联产](circuits-normal.json) | 红板 1,440，蓝板 720 | 原油和熔融金属进厂，低温工厂处理化工原料 |
| 传说 | [火箭零件原料](rocket-supplies.json) | 各 14,400 件 | 三条堆叠绿带分别出货 |
| 传说 | [六色科技](science-legendary.json) | 各 14,400 瓶 | 六个出口，接口宽度上限 59 格 |
| 传说 | [冶金科技包发射](vulcanus-orbit.json) | 14,400 瓶 | 钨矿、硫酸、方解石、煤和岩浆，六座井发射 |
| 传说 | [电磁科技包发射](fulgora-orbit.json) | 14,400 瓶 | 废料和重油，分拣库存控制进料，五座井发射 |
| 传说 | [低温科技](cryogenic.json) | 28,800 瓶 | 氟酮回流，闭合热管外框，接口宽度上限 70 格 |

## 专项任务

[多配方合流](mixed-supply.json)限制铜板供应，检查两条支路的合计产量。[硫酸中和与蒸汽冷凝](condensation.json)通过中间配方指定制水路线。[铸造](lava.json)计算联产石头所需的带宽。[双流体出口](propellants.json)检查太空平台的燃料和氧化剂供给。图内采矿、发电和发射任务见 [facilities](facilities/)。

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

## 比较场地约束

[进深限制](science-legendary-depth.json)、[接口限制](science-legendary-width.json)和[矩形地块](science-legendary-box.json)都以六种科技包各 14,400 个/分为目标。固定设备与科技后，可以单独研究接口宽度对分排、占地和管带用量的影响。发布时的游戏版本和交付数据见[测量记录](../docs/measurement.md)。
