# 蓝图布局能力对照

## 判定规则

把生产需求记成各出口的取货函数。给定配方、科技、设备和原料限制后，每个工序有物料守恒式与产能上界。机器的实际产能取决于占地、插件和共享塔覆盖。供料网络还要满足分支容量、车道、插入方向、流体连接和实体互斥。地下段要配对，端点仍占地。外供从左侧进入，成品从右侧离开。只旋转内部单元时，需同步变换占格、机械臂、出入端点、隧道和服务对象，然后重新布线。

从用途区分三种判断。

1. 设备和流量的松弛下界可以证明部分边界不可达。搜索耗尽只能记作未找到。控制组含两个可证无解的输入。
2. 完成布线、供电、产能与尺寸检查的候选计为静态解。检查最终结果的接口位置。候选数量与按几何去重的数量分别记录。
3. 按任务规定的科技和原料在游戏中验收排名第一的候选。取货口按目标速率取货，记录 `delivery.withdrawn`、`end_debt` 和验收结论。验收周期取所有固体出口每秒速率分母的最小公倍数，确保每个完整周期的应取件数是整数。计量带通过量和逐秒波动另属诊断信息。计量错误同样不能算通过。预热和测量窗口有限，验收结论只覆盖该窗口。

## 样本与指标

[任务表](cases.json)将仓库中的公开输入与尺寸、需求、种子、轮数合成独立任务。两个尺寸字段为空时清除对应上限。其余约束沿用示例。原料次序、产品次序、技术等级、目标函数与候选排序均属于任务。预热不少于 600 秒，测量 600 秒。开发组用于试验，留出组在算法冻结后评估跨产量、形状、工艺和种子的迁移。控制组单列。

- 适配性按固定预算内的静态解数、首解轮数和通过取货验收的任务数衡量。每份规格算一次，同时记录不同蓝图的数量和各类任务覆盖，避免由同一张图重复计分推断结构多样性。
- 质量在两组均通过验收的任务上成对比较。记录厂内面积、含地下跨度的带长与管长、非运输占格、最大空洞、转弯、分流器、直插、插件塔规则性和造价。非运输占格从已用格数扣除地面带体、地下带端点、分流器、管道、地下管端点和泵。该比例会被冗余设备抬高，需要同时看面积和设备数。
- 搜索记录每轮结果、有效解和独特解数量、墙钟毫秒。相同轮数未必代表相同计算量。用 `--multiplier` 增加对照组的尝试数，或针对同一子集用单进程多次测量。并发多任务的耗时仅用于估算实验成本。

## 复跑

在仓库根目录执行。以任务表中的基线提交构建基线程序，保留副本。换用另一个二进制时使用新的结果目录。仅对实验程序指定 `--adaptive`。游戏验证可统一使用基线版本的验证器。

```sh
cargo build --locked --release --bin factorithm
python research/adaptive/bench.py generate development output/base --exe target/release/factorithm --workers 4
python research/adaptive/bench.py validate development output/base --exe target/release/factorithm
```

每个结果目录包含原始输入、日志、排名第一的布局、评分和可选的交付数据。验收按验证器二进制、测量参数和布局内容缓存于 `output/measurements`。更换游戏版本、模组或环境时指定新的 `--cache`。使用 `--cases` 可指定部分任务。对已完整生成的任务组执行 `report` 可重新合并全部结果。

## 单边约束

`single` 组把每个生产任务展开成两个独立的尺寸序列。`d` 限制左进右出方向的进深，`h` 限制与进料边平行的接口边长。另一个方向无尺寸上限。两组都保留原任务的优化顺序和产量要求。上限允许留余量。每个系列固定种子和轮数，以便发现较紧的上限能出图、放宽后反而无解的情况。

```sh
python research/adaptive/bench.py generate single output/strip --exe target/release/factorithm --workers 4 --adaptive
python research/adaptive/bench.py validate single output/strip --exe target/release/factorithm
python research/adaptive/compare.py --pair single output/reference output/strip --html output/single.html --csv output/single.csv
```

## 验收顺序与复现

首选图通过时直接使用其验收记录。首选图失败时，`ranked.py` 用同一生成程序和相同输入重建排序，调用 `generate --verify --no-repair --native`，逐张验收到首个通过的结果或候选用尽。上限包含首选图。检查生成程序摘要、输入、首选蓝图摘要、取货结果、游戏版本和测量窗口。每张图保存自己的探针摘要。电源、带型和管路等配置会改变探针。配置中的 `placement` 控制搜索分支，`search.replay` 只用于复核已选候选。

```sh
python research/adaptive/ranked.py output/reference --exe output/bin/baseline.exe --threads 3 --limit 4
python research/adaptive/ranked.py output/strip --exe output/bin/0ebba8a.exe --threads 3 --limit 4
python research/adaptive/compare.py --pair single output/reference output/strip --limit 4 --html output/ranked.html --csv output/ranked.csv
```

取货端带有限缓存，按累计需求取货，允许补取。`debt` 记录各出口的期末欠量，`peak_debt` 记录中途积欠峰值，`window_filled` 表示所有出口在测量结束时已取足。`status` 还检查接口、游戏错误和配置指定的周期。需要只在期末核对总量时，指定与测量时长相同的取货周期，如 `--seconds 600 --period 600`。预热期与测量期分别计账。

## 冻结结果

基线为 `34e1ba0`。每个对照任务共用种子、轮数、设备和其他约束。实验版打开 `"placement": "adaptive"`。用对应提交的 release 二进制重跑，验收环境为 Factorio 2.1.25。下列数字按任务计，同一几何布局可以符合多个尺寸上限。

- [开发与留出组](results-8eaa65f.csv)使用 `8eaa65f`。22 个开发任务的首选图通过数为 16 → 22，16 个留出任务为 5 → 10。供热、回收、显式排布及两种可证无解的任务另列。
- [单边组](single-0ebba8a.csv)使用 `0ebba8a`。42 个任务中，静态解数为 27 → 42，首选图通过数为 23 → 35。[最多验收四张](single-ranked-0ebba8a.csv)时为 26 → 42，分别对应 15 张和 29 张不同蓝图。双方均通过的 26 个任务中，面积减小 5 个、增加 1 个，带管总长减少 7 个、增加 1 个。
- [跨场景组](transfer-0ebba8a.csv)用同一冻结版本测试 20 个任务，首选图通过数为 14 → 16，[最多验收四张](transfer-ranked-0ebba8a.csv)时为 16 → 17。两项本体模式仅能规划物料，另有接口宽度 60 格的火箭物资任务未取足。供热与废料回收使用专用生成路径。

单边组基线每个任务使用一个线程，实验版使用三个线程，跨场景组均使用两个线程。并行时 `first` 是第一次见到静态解时已返回的任务数，`trial` 是入选候选的零基确定性编号。线程数、竞争负载和任务返回顺序都会影响观测用时。相同轮数下实验版可能执行更多排布和布线。

### 共享出货带与试产覆盖

[两组复测](strips-ranked-c9ee0c8.csv)使用 `c9ee0c8`，每个实验任务两个搜索线程，重建验收序列时用三个线程。单边组首选图 37 / 42 在期末取足，36 / 42 通过每个周期。依次检查最多四张图时，基线通过 26 项，实验版通过 42 项，分别有 15 和 29 张不同蓝图。共同通过的任务中面积减小 5 项、增大 2 项，带管总长减小 8 项、增大 1 项。跨场景组双方通过数均为 16 / 20，实验版增加 `duo-d53`，失去 `legendary-d150`。后者前四张图只来自两轮，两个版本的候选顺序可用各自的 `verification.json` 复查。

[单臂对照](discharge-c9ee0c8.csv)比较 `0ebba8a` 与 `c9ee0c8` 的首选图。先核对公开输入及解码后的全部实体、连线和属性，唯一差异为同侧共用直带的第一只集装机械臂的抓取量从 16 调至 12。再从原图分别改动中间和最后一只机械臂。三个位置按带的流向排序。各组固定游戏版本、探针、测量窗口和取货周期。`delivered` 是三只机械臂分别放到带上的物品总数，`withdrawn` 是目标出口实际取走的产品数量。

| 任务与观测出口 | 原图 | 首臂 12 | 中间 12 | 末臂 12 | 目标 |
| --- | ---: | ---: | ---: | ---: | ---: |
| `normal-h122` 生产科技包 | 11,297 | 14,400 | 11,162 | 10,718 | 14,400 |
| `bus-h22` 电子电路 | 46,813 | 48,000 | 46,213 | 42,913 | 48,000 |

首臂在两组的四次试产中均放出 15,600 块电子电路。调整首臂改变了下游机械臂能利用的带上空位。这两项干预不能推断所有同侧出货都适用相同的批量。生成规则要求首台机器在缩小批量后仍有足够的卸料能力，且下游至少有一台机器需要更高的卸料速率。

复现时分别用两个冻结版本执行单边组的生成和验收，目录名对应下面的两个参数。保留 `output/measurements` 中的测量记录。对照验证器用基线版本构建。

```sh
python research/adaptive/discharge.py output/sweep-0ebba8a output/single-c9ee0c8 --exe output/bin/baseline.exe --out output/phase-study --csv output/discharge.csv
```
