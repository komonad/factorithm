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
