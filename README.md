# Factorithm

[在线使用](https://factorithm.pages.dev/) · [GitHub Pages 镜像](https://komonad.github.io/factorithm/) · [蓝图示例](#蓝图示例) · [配置参考](docs/configuration.md) · [更新日志](CHANGELOG.md) · [中文论文](https://factorithm.pages.dev/paper/factorithm.pdf) · [Paper](https://factorithm.pages.dev/paper/factorithm-en.pdf)

**Factorithm** 是《异星工厂》太空时代的蓝图生成器。指定产物、目标产量、可用原料和设备，它会计算配方用量，布置机器，连接传送带、管道和电网，生成可导入游戏的蓝图。

## 快速开始

1. 打开[网页版](https://factorithm.pages.dev/)，从示例库载入一份配置，或直接填写生产目标。
2. 选择允许使用的设备和带型，设置占地限制和优化目标，点击 **生成蓝图**。
3. 在预览中检查出入口和物料流向。点击 **复制蓝图串**，在游戏里选择“导入字符串”。

示例在[配置编辑器](docs/web.md#配置编辑器)中打开，可以直接修改。点击 **保存** 把方案留在当前浏览器，点击配置名即可切换或另存。选择 **固定轮数** 后，在右侧输入要跑的轮数。

场地只有一边受限时，展开 **高级设置 → 布局条件**，把排布方式改为 **自适应（实验）**。沿进料方向的长度填在“进深”，接口所在边的长度填在“宽度”，不限的一项留空。[布局对照](https://factorithm.pages.dev/?gallery=layouts)可以查看同一条产线在不同地块上的排法。默认优先满足尺寸和用量目标。找不到达标方案时，页面会标明最接近的完整布局和各项偏差。场地不能越界时，关闭 **未达标时显示最接近的布局**。

求解在浏览器本地运行。点击版本号可下载单文件离线版，也可以在 [GitHub Releases](https://github.com/komonad/factorithm/releases/latest) 下载 Windows 命令行工具和示例。已有蓝图可直接点 **预览蓝图**，粘贴交换串或打开 TXT 文件。详见[网页使用说明](docs/web.md)。

示例用 [Editor Extensions](https://mods.factorio.com/mod/EditorExtensions) 的永续接口供料和取货。接入基地时，按图中标注替换接口，并接通电网。

## 工作原理

求解器从目标产量反推各道工序的物料需求，按机器速度、机械臂吞吐量和带宽拆分产线，再尝试不同的排布和接线方式。如果中间产物需要绕远路，求解器会尝试调整供料方向、拆分生产排或让相邻机器直接传料，然后重新布线。通过静态检查的方案按你选择的目标排序。搜索范围受已实现的生产单元和布线规则限制，增加轮数不保证找到全局最优解。

[物料规划](docs/production.md) · [布局与布线](docs/architecture.md) · [搜索预算与复现](docs/configuration.md#4-搜索预算) · [游戏内验证](docs/measurement.md)

## 蓝图示例

[打开示例库](https://factorithm.pages.dev/?gallery=all)。按生产地点和游戏阶段筛选后，可以查看厂内物流、修改设备和产量、重新求解。每份测试蓝图的交付记录只对应那份交换串。

| 阶段 | 在线预览 | 每分钟交付 | 建造条件与接口 | 文件 |
| --- | --- | --- | --- | --- |
| 新地星六瓶 | [钢炉炼铁](https://factorithm.pages.dev/?example=iron-smelting) | 3,600 铁板 | 普通钢炉，单层红带进矿，双带出铁 | [配置](examples/iron-smelting.json) · [蓝图串](docs/examples/iron-smelting.txt) |
| 新地星六瓶 | [红绿灰瓶](https://factorithm.pages.dev/?example=early-trio) | 各 90 瓶 | 二级组装机，机械臂运量 0 级 | [配置](examples/early-trio.json) · [蓝图串](docs/examples/early-trio.txt) |
| 新地星六瓶 | [板材六色](https://factorithm.pages.dev/?example=plates-six-45) | 各 45 瓶 | 厂内炼油和裂解，黄带进出 | [配置](examples/plates-six-45.json) · [蓝图串](docs/examples/plates-six-45.txt) |
| 火箭 | [火箭三件套](https://factorithm.pages.dev/?example=rocket-90) | 各 90 件 | 小电杆、黄带，只有处理器使用产能插件 | [配置](examples/rocket-90.json) · [蓝图串](docs/examples/rocket-90.txt) |
| 三颗星 | [祝融星冶金科技](https://factorithm.pages.dev/?example=metallurgy) | 600 瓶 | 普通品质铸造厂，厂内制碳 | [配置](examples/metallurgy.json) · [蓝图串](docs/examples/metallurgy.txt) |
| 三颗星 | [雷神星电磁科技](https://factorithm.pages.dev/?example=fulgora-recovery-1) | 120 瓶 | 废料回收增产 1 级，四条单层红带进料 | [配置](examples/fulgora-recovery-1.json) · [蓝图串](docs/examples/fulgora-recovery-1.txt) |
| 玄冥 | [浮冰平台](https://factorithm.pages.dev/?example=ice-platform) | 20 块 | 氨溶液和原油进厂，供热塔接入左侧热管外框，点火需 200 个固体燃料 | [配置](examples/ice-platform.json) · [蓝图串](docs/examples/ice-platform.txt) |
| 玄冥 | [低温科技](https://factorithm.pages.dev/?example=aquilo-120) | 120 瓶 | 普通品质，6 台制瓶机共用 1 台冷却机，点火需 300 个固体燃料 | [配置](examples/aquilo-120.json) · [蓝图串](docs/examples/aquilo-120.txt) |
| 玄冥 | [红板与蓝板联产](https://factorithm.pages.dev/?example=circuits-normal) | 红板 1,440，蓝板 720 | 原油和熔融金属进厂，低温工厂处理化工原料 | [配置](examples/circuits-normal.json) · [蓝图串](docs/examples/circuits-normal.txt) |
| 传说 | [火箭零件原料](https://factorithm.pages.dev/?example=rocket-supplies) | 各 14,400 件 | 三条堆叠绿带分别出货 | [配置](examples/rocket-supplies.json) · [蓝图串](docs/examples/rocket-supplies.txt) |
| 传说 | [六色科技](https://factorithm.pages.dev/?example=science-legendary) | 各 14,400 瓶 | 六个出口，接口宽度上限 59 格 | [配置](examples/science-legendary.json) · [蓝图串](docs/examples/science-legendary.txt) |
| 传说 | [冶金科技包发射](https://factorithm.pages.dev/?example=vulcanus-orbit) | 14,400 瓶 | 钨矿、硫酸、方解石、煤和岩浆，六座井发射 | [配置](examples/vulcanus-orbit.json) · [测试蓝图串](docs/examples/vulcanus-orbit.txt) |
| 传说 | [电磁科技包发射](https://factorithm.pages.dev/?example=fulgora-orbit) | 14,400 瓶 | 废料和重油，分拣库存控制进料，五座井发射 | [配置](examples/fulgora-orbit.json) · [测试蓝图串](docs/examples/fulgora-orbit.txt) |
| 传说 | [低温科技](https://factorithm.pages.dev/?example=cryogenic) | 28,800 瓶 | 氟酮回流，闭合热管外框，接口宽度上限 70 格 | [配置](examples/cryogenic.json) · [布局](docs/examples/cryogenic.png) · [蓝图串](docs/examples/cryogenic.txt) |

### 红绿灰瓶

[![红绿灰瓶联产，53 × 23 格](docs/examples/early-trio.png)](docs/examples/early-trio.png)

铁板、铜板、钢材、石砖和煤从同一侧进入。三种科技包各交付 90 个/分。图中尺寸按进深 × 接口宽度计，外侧测试接口单独标出。

### 雷神星电磁科技

[![电磁科技包，60 × 45 格](docs/examples/fulgora-recovery-1.png)](docs/examples/fulgora-recovery-1.png)

普通品质设备和二级插件，机械臂运量 5 级。外供废料和重油，目标为每分钟 120 个电磁科技包。

### 六色科技

[![六色科技包联产，255 × 59 格](docs/examples/science-legendary.png)](docs/examples/science-legendary.png)

煤、石矿、原油、水、熔融铁和熔融铜进厂，经过 38 道工序，六种科技包各产出 14,400 个/分。在游戏内预热 1,800 秒后连续取货 600 秒，六个出口各交付 144,000 个。

### 轨道交付

[雷神星电磁科技包](docs/examples/fulgora-orbit.png)与[祝融星冶金科技包](docs/examples/vulcanus-orbit.png)在厂内制造火箭组件并装货。两张图的目标各为 14,400 瓶/分，接口与发射设置见[图内供需与发电](docs/web.md#图内供需与发电)。

## 支持范围

勾选项表示已实现的功能。网页的“静态通过”表示通过物料和布局的静态检查。尺寸和用量目标的偏差单独列出。“游戏实测”记录的是特定蓝图在给定供料、预热和取货条件下的表现。交付按各出口定时取货的结果判断，修改配置后需要重新验证。

### 生产与物流

- [x] 本体和太空时代的物料规划，太空时代五颗行星和已有太空平台的实体布局
- [x] 多产品联产、外供中间品、燃料炉、流体配方和部分副产物回收
- [x] 传送带分车道、地下带、分流器、堆叠、机械臂直插和混料分拣
- [x] [自适应排布](docs/configuration.md#自适应排布)可在限制进深、限制接口宽度或同时限制两边时探索不同排数、朝向和直插组合
- [x] 独立限制[厂内带型、输入和输出带型及堆叠](docs/configuration.md#传送带与堆叠)
- [ ] 纯本体实体布局和任意模组配方
- [x] 新地星上的[独立铀浓缩回路](docs/production.md#净产量与启动库存)，每台离心机启动需要 40 个铀-235
- [x] [双机回收单元](docs/development.md#双机回收的几何搜索)的直送与缓存布局搜索，混合余料的[制造与回收](docs/production.md#从废料到电磁科技包)
- [x] 在导入的蓝图中框选独立的地面带和管道，比较和撤销重新布线的结果
- [ ] 在任意选区内联动重排生产建筑、机械臂与物流网络
- [ ] 通用催化循环、从铀矿石开始的联产分拣与自动保种
- [x] 以火箭发射井作分拣库存，按库存控制废料进料
- [x] 用静止货运车厢合并回收产物，按物品设置可用货格（实验）

### 设备与控制

- [x] 设备、插件、插件塔和机械臂的品质属性，供电、供热、防雷和机器人建造覆盖
- [x] 配方切换、供热启动和回收限流所需的局部电路
- [ ] 品质插件的概率升品、按物品品质分流和跨品质回收
- [ ] 根据任意控制目标生成组合器逻辑、优先级和时序电路

### 行星与太空

- [x] [跨地表物流](docs/network.md)的产地分配、批量运输、排队与到货新鲜度模拟
- [x] 在已有平台上生产太空科技包和推进剂，估算星块粉碎产出
- [x] [草星农业科技包](docs/gleba.md)末段生产、果实到科技包的物料规划，以及停取和新鲜度实验
- [ ] 厂内逐批追踪新鲜度、处理变质产物和断供恢复
- [x] 图内采矿、抽水、科研与净供电，火箭部件生产、装货和发射
- [ ] 铁路、物流机器人配送和轨道卸货调度的实体布局
- [ ] 完整飞船设计，包括船体、星块收集器、推进器、供能与航线补给

游戏实测记录包括[钢炉带宽](docs/measurement.md#钢炉带宽实测)、[六色科技](docs/measurement.md#六色工厂的求解与取货)、[废料回收](docs/measurement.md#废料回收整厂验收)、[行星与平台](docs/measurement.md#原生地表验收)及[流体交付](docs/measurement.md#流体交付量的测量)。

## 命令行

安装稳定版 Rust，在仓库根目录运行以下命令。网页与命令行共用同一个求解器。

```sh
cargo install --locked --path . --bin factorithm
factorithm plan examples/science-compact.json -o output/plan
factorithm generate examples/science-compact.json -o output/compact
```

`output/compact/blueprint.txt` 可以导入游戏，`layout.json` 包含物料、机器负载和布局指标。按[安装说明](docs/getting-started.md)配置 Factorio 和 Editor Extensions 后，可以在游戏里验证交付。

```sh
factorithm validate output/compact --native --warmup 960 --seconds 600 --period 1 -o output/delivery
```

## 路线图

以下是可能开展的实验，尚未排定发布版本。

- **布局搜索**　从实体尺寸、接口和可达性约束出发，搜索新的生产单元。让布线拥堵、空地和供电开销影响上游的排布选择。
- **混料回收**　根据带上实际堆叠与机械臂负载分配取料能力，比较直送与缓存回路在长时间运行中的堵塞风险。
- **品质生产**　比较直接升品、分级加工和回收循环，分别优化原料消耗、设备成本或占地。
- **变质与物流**　把厂内等待、运输批次和到货新鲜度放在同一次试产中测量。

[开发与测试](docs/development.md) · [实验复现](tools/paper/README.md) · [论文源码](docs/paper/)

## 许可证

Factorithm 的原创代码和文档采用 [MIT 许可证](LICENSE)。论文使用的 [charged-ieee 模板](docs/paper/vendor/preview/charged-ieee/0.1.4/LICENSE)和 [Libertinus Math 字体](docs/paper/fonts/OFL.txt)分别采用 MIT-0 和 SIL OFL 1.1。游戏内容与引用的第三方作品由各自的权利人保留权利。
