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

点击图片可以放大查看，在网页中打开对应示例可以追踪物料、修改配置并重新求解。尺寸不含测试接口。

### 六色科技

[![六色科技包联产，260 × 56 格](docs/examples/science-legendary.png)](docs/examples/science-legendary.png)

**260 × 56**　煤、石矿、原油、水、熔融铁和熔融铜进厂，经过 38 道工序，六种科技包各产出 14,400 个/分。游戏内预热 1,800 秒后连续取货 600 秒，六个出口各交付 144,000 个。

[在线查看](https://factorithm.pages.dev/?example=science-legendary) · [蓝图串](docs/examples/science-legendary.txt) · [配置](examples/science-legendary.json) · [进深限制为 222 格](https://factorithm.pages.dev/?example=science-75-legendary) · [普通变电站方案 216 × 73](https://factorithm.pages.dev/?example=science-75)

### 板材六色 · 45 SPM

[![二级组装机与黄带接口，104 × 74 格](docs/examples/plates-six-45.png)](docs/examples/plates-six-45.png)

**104 × 74**　输入铁板、铜板、钢材、石矿、石砖、煤、原油和水。使用二级组装机、运量加成 2 级和单层传送带，黄带进出。预热 30 分钟后，每 4 秒各取 3 瓶，一小时六种科技包各交付 2,700 瓶。

[在线查看](https://factorithm.pages.dev/?example=plates-six-45) · [蓝图串](docs/examples/plates-six-45.txt) · [配置](examples/plates-six-45.json) · [红绿灰瓶 90 SPM](https://factorithm.pages.dev/?example=early-trio)

### 红绿瓶 · 150 SPM

[![红绿科技包联产，62 × 21 格](docs/examples/early-pair-order.png)](docs/examples/early-pair-order.png)

**简化布局 · 62 × 21**　两条黄带送铁板，一条黄带送铜板。齿轮和铜板共用一条带，供上排生产红瓶。中排直插生产黄带和机械臂，从两端供应下排的绿瓶组装机。两种成品各走一条直带。全厂只有一对地下带，位于铜板入口。

**面积优先 · 64 × 19**　绿瓶组装机从近侧车道取机械臂，向远侧车道放绿瓶。出口用分流器筛出绿瓶。共带节省 56 格传送带，沿线多用 6 对地下带。两张图均每 4 秒各取 10 瓶，10 分钟内各交付 1,500 瓶。

[简化布局](https://factorithm.pages.dev/?example=early-pair-order) · [蓝图串](docs/examples/early-pair-order.txt) · [配置](examples/early-pair-order.json)　｜　[共带进出](https://factorithm.pages.dev/?example=early-pair) · [蓝图串](docs/examples/early-pair.txt) · [配置](examples/early-pair.json)

### 双车道长排

[![28 台蓝瓶组装机共用一条双车道成品带](docs/examples/science-lines.png)](docs/examples/science-lines.png)

在 222 × 71 格的布局中，28 台蓝瓶组装机连成一排。原料从两端进入，前 14 台在中点把产品侧装到另一条车道，后 14 台继续向同一条带出料。与[面积优先的方案](https://factorithm.pages.dev/?example=science-75-legendary)相比，最长塔排从 24 座增至 26 座，传送带多用 37 格，管道少用 133 格。

[在线查看](https://factorithm.pages.dev/?example=science-lines) · [蓝图串](docs/examples/science-lines.txt) · [配置](examples/science-lines.json)

### 同一座六色工厂，三种场地

[![相同比例的六色工厂，依次为限进深、限接口宽度和同时限制两边](docs/examples/science-sites.png)](docs/examples/science-sites.png)

三张图使用同一套原料、设备和增产科技，种子都是 49。从左到右分别对应三种场地。

- [132 × 125](https://factorithm.pages.dev/?example=science-legendary-depth)　进深最多 150 格。只需 5 台分流器，管带总长 10,515 格。[蓝图串](docs/examples/science-legendary-depth.txt) · [配置](examples/science-legendary-depth.json)
- [155 × 102](https://factorithm.pages.dev/?example=science-legendary-width)　接口最多 122 格。34 台蓝瓶组装机连排。管带总长 8,423 格。[蓝图串](docs/examples/science-legendary-width.txt) · [配置](examples/science-legendary-width.json)
- [147 × 114](https://factorithm.pages.dev/?example=science-legendary-box)　前两张都放不进 150 × 122 的地块。两边一起限制时，蓝瓶分成两排，每排 17 台。管带总长 8,551 格。[蓝图串](docs/examples/science-legendary-box.txt) · [配置](examples/science-legendary-box.json)

预热 30 分钟后，三座工厂在 10 分钟内都交足了每种 144,000 个科技包。[实测条件和版本记录](docs/measurement.md#混带取料与场地限制)

### 三色电路

[![绿板、红板和蓝板联产，90 × 23 格](docs/examples/circuit-bus.png)](docs/examples/circuit-bus.png)

**90 × 23**　输入铁板、铜板、塑料和硫酸。绿板和红板同时供应厂内下游和外部出口，每分钟可取走 4,800 块绿板、1,200 块红板和 600 块蓝板。

进深只给 38 格时，[25 × 85 的方案](https://factorithm.pages.dev/?example=circuit-bus-depth)将产线沿接口一侧展开。主体占地从 2,070 格增加到 2,125 格，厂内传送带从 645 格增加到 791 格。

[在线查看](https://factorithm.pages.dev/?example=circuit-bus) · [蓝图串](docs/examples/circuit-bus.txt) · [横排配置](examples/circuit-bus.json) · [横纵混排配置](examples/circuit-bus-depth.json)

### 集成电路与处理器

[![铸造、炼油与电路联产，81 × 42 格](docs/examples/circuits-normal.png)](docs/examples/circuits-normal.png)

**81 × 42**　从原油、熔融铁和熔融铜起步，塑料、硫与硫酸在厂内生产。预热 16 分钟后，每秒取 24 块集成电路和 12 块处理器，一小时分别交付 86,400 和 43,200 块。

[在线查看](https://factorithm.pages.dev/?example=circuits-normal) · [蓝图串](docs/examples/circuits-normal.txt) · [配置](examples/circuits-normal.json) · [限进深方案](https://factorithm.pages.dev/?example=circuits-normal-depth)

### 雷神星电磁科技 · 120 SPM

[![电磁科技包四带进料，60 × 45 格](docs/examples/fulgora-recovery-1.png)](docs/examples/fulgora-recovery-1.png)

废料和重油进厂，黄带输出科技包。三种方案都使用普通品质设备、二级插件和 5 级机械臂运量加成。预热 30 分钟后，每秒取 2 瓶，一小时交付 7,200 瓶。

| 回收增产 | 方案 | 废料入口 | 主体尺寸 | 文件 |
| --- | --- | --- | --- | --- |
| 0 级 | [登陆后启动](https://factorithm.pages.dev/?example=fulgora-arrival) | 5 条红带 | 57 × 49 | [布局](docs/examples/fulgora-arrival.png) · [蓝图串](docs/examples/fulgora-arrival.txt) · [配置](examples/fulgora-arrival.json) |
| 1 级 | [面积优先](https://factorithm.pages.dev/?example=fulgora-recovery-1) | 4 条红带 | 60 × 45 | [布局](docs/examples/fulgora-recovery-1.png) · [蓝图串](docs/examples/fulgora-recovery-1.txt) · [配置](examples/fulgora-recovery-1.json) |
| 1 级 | [机内分料](https://factorithm.pages.dev/?example=fulgora-sorting) | 4 条红带 | 63 × 51 | [布局](docs/examples/fulgora-sorting.png) · [蓝图串](docs/examples/fulgora-sorting.txt) · [配置](examples/fulgora-sorting.json) |

[传说设备与余料再制造](https://factorithm.pages.dev/?example=fulgora-scrap) · [回收机的出料与取货记录](docs/measurement.md#电磁科技包的出料与取货)

### 玄冥星低温科技

[![玄冥星的热管、供热塔和氟酮循环，143 × 67 格](docs/examples/cryogenic.png)](docs/examples/cryogenic.png)

**143 × 67**　每分钟生产 28,800 个低温科技包。供热塔用预装的固体燃料启动，升温后由厂内补充燃料，冷却后的氟酮循环使用。

[在线查看](https://factorithm.pages.dev/?example=cryogenic) · [蓝图串](docs/examples/cryogenic.txt) · [配置](examples/cryogenic.json)

[更多示例](examples/README.md) · [双列石炉](https://factorithm.pages.dev/?example=stone-smelting-depth) · [纵排铜线直插](https://factorithm.pages.dev/?example=green-circuits-depth) · [红绿科技](https://factorithm.pages.dev/?example=science-pair) · [原油与熔融金属制电路](https://factorithm.pages.dev/?example=circuits-normal-depth) · [火箭原料](https://factorithm.pages.dev/?example=rocket-supplies) · [废料制电磁科技包](https://factorithm.pages.dev/?example=fulgora-scrap)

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
- [ ] 用货运车厢或火箭发射井组织多端口混料、分拣和缓存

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
- [ ] 铁路、物流机器人配送、火箭装卸和调度的实体布局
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
