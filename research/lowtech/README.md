# 板材六色产线的布局实验

`plates.json` 在新地星生产六种科技包，每种 45 个/分。外供铁板、铜板、钢材、石矿、石砖、煤、水和原油。使用普通品质二级组装机、运量加成 2、普通机械臂、加长机械臂和快速机械臂。允许黄带和红带，所有固体接口使用未堆叠的黄带。炼油、裂解和中间品生产计入占地。

## 重跑

在仓库根目录执行。下面使用 Windows 的可执行文件名。其他系统去掉 `.exe`。

```powershell
cargo build --release --locked --bin factorithm --example floor-model
python research/lowtech/sweep.py --exe target/release/factorithm.exe --model target/release/examples/floor-model.exe --out output/lowtech/batch
```

每个种子独立运行一次 `generate`。默认种子 906 至 941，每次 10 轮。每个进程使用一个求解线程，`--workers` 控制并发进程数。`input.json` 保存公开任务，省略 `design`、`floor` 和 `allocation`。默认优化顺序依次为地下带对数（容差 25%）、带长（容差 6%）、连续空地和带子折返。运行目录必须是新路径。可用 `--start`、`--seeds` 和 `--attempts` 改变扫描范围。

`manifest.json` 记录程序摘要。`results.csv` 每个种子占一行，保留生成失败的退出码。摘要针对带测试接口的蓝图字符串。给定同一代码版本，可以用公开任务直接重跑生成过程，或对指定布局做游戏验证。

```powershell
target/release/factorithm.exe generate output/lowtech/batch/s919/input.json --threads 8 -o output/lowtech/repeat
target/release/factorithm.exe validate output/lowtech/batch/s919/layout.json --native --job plate919 --warmup 1800 --seconds 3600 --period 4 -o output/lowtech/game
```

游戏验证需要本地 Factorio 和测试环境。预热后每四秒各取三个科技包，一小时每种请求 2700 个。报告保留累计取货、最大欠量、末尾欠量和库存变化。生成成功率和实测交付分别统计。

### 最小面积与合流位置

下面的任务将 `objective` 和 `optimize` 分别设为 `"area"` 和 `["area"]`。同面积时仍按生成器的通用次序比较布线等指标。`--seconds` 写入任务的取货测量时长，生成阶段只计算布局。

```powershell
python research/lowtech/sweep.py --exe target/release/factorithm.exe --out output/lowtech/area --area-only --start 925 --seeds 1 --attempts 16 --seconds 3600
target/release/factorithm.exe generate output/lowtech/area/s925/input.json --threads 8 -o output/lowtech/repeat925
target/release/factorithm.exe validate output/lowtech/area/s925/layout.json --native --job area925 --warmup 1800 --seconds 3600 --period 4 -o output/lowtech/game925
```

种子 906 至 929 的对照使用 `--start 906 --seeds 24`，其余参数保持一致。两次生成的可复现性按 `layout.json` 的 `blueprint` 和 `metrics` 比较。带长展开地下跨度，两种物料占用同一条传送带时只计一次。

## 整厂指标

- `area` 使用生产实体的外接矩形。`open_area` 统计能容纳 4×4 空方块的空地并集。往空隙里塞更多传送带也能降低空地数，因此同时记录带长、管长和地下带对数。
- `--model` 让同一版本的 `floor-model` 在已完成的搜索上读取 `replay.json`，提取工序块、展开分支后的供需关系和接口。这个步骤只用于分析，不参与生成。
- `mean_gap` 取两个工序块矩形在两轴上间隔的和，权重为目的端流量的平方根。`near_pct` 是间隔不超过五格的加权比例。省略外供、直接出厂和同块连接。它们量化生产区的相邻程度，不能推断两个具体接口之间存在直达线路。
- `longest_exit` 取目标物料连接的最大端点曼哈顿距离。终端计量带由出口单元提供。多源合流时同一目标可包含分支连接。
- `walk.py` 将分流、合入和终端处分开的有向带段逐条测量。展开地下带，保留起终点和机械臂接触点。在每条坐标轴上，最少行程是覆盖范围的两倍减去两端坐标差的绝对值。`backtrack` 累加实际行程超过该下界的部分，`worst` 取单段最大值，`runs_ge16` 为超出至少 16 格的段数。这个下界忽略障碍、接触顺序和车道要求。纯环路没有起点，更多分流器也会切短可测量的连续段。

## 公开蓝图

```powershell
python research/lowtech/references.py --fetch output/lowtech/batch/s919/layout.json
python research/lowtech/references.py output/lowtech/batch/s919/layout.json
```

`references.json` 固定交换字符串的 SHA-256 和展平后的页号（从 0 开始）。首次抓取时校验摘要，后续读取本地缓存。按 1.x 或 2.x 的方向编码还原地面带、同级地下带配对和机械臂接触位置。各书的外供边界、设备等级和产量不同，适合比较几何特征。带长总数不能直接用作等任务的性能排名。

- [Timq 的六色整厂](https://factoriobin.com/post/I9-elsRW/8) 采用外供炼化产品。连续带段折返共 30 格，最大 10 格，包含 84 台分流器。
- [NeoVortex 的科技包产线](https://factorio.tech/b/mX0BecJJQR) 将齿轮、管道安排在引擎线头，铁棒和铁轨机器交错排列，邻接机械臂向两侧分配中间品。
- [Nilaus Master Key](https://factoriobin.com/post/rrjpz1) 的蓝瓶和黄瓶生产区可用于研究短程供料和多级直插。
- [Undertow 的化学科技包方案](https://github.com/abucnasty/factorio-benchmarks/blob/master/competitions/2025-Q1-Nauvis/chemical-science/blueprints/design_01_undertow.txt) 使用不同的设备和工艺条件。带段折返共 16 格，最大 6 格。

## 对照记录

- `2400908` 和 `49a6735` 使用相同的最小面积任务，种子 906 至 929 各搜索 16 轮。两组均有 23 个种子得到布局，种子 910 在预算内未解出。按配对结果统计，20 张图带长降低，2 张持平，种子 923 增加 5 格并减少 117 格占地。占地中位数从 9558 降至 9462，带长从 3694 降至 3620，地下带对数从 167 降至 162，折返从 440 降至 390。连续空地中位数从 583 增至 608。这组数据只比较布局几何。
- 种子 925 的成品从 114×76 收至 114×75。带长 3611 → 3364，管长 635 → 615，地下带 176 → 161 对，最长单段折返 72 → 26。最大空矩形 99 → 78 格，`open_area` 306 → 424 格。`49a6735` 的测试蓝图字符串 SHA-256 为 `dca060a4169fcf7258ad81050b21cce7a172fa34c1c8b879cb1879199c00d1b6`。Factorio 2.1.28 预热 1800 秒后按 4 秒周期取货 900 次，每种科技包累计取出 2700 个，期末欠量均为零。

### 供料与位置的联动

无塔、未使用堆叠机械臂的双边排布会检查两路相对侧入。每种物料的流量必须装得下一条车道。若生产排的侧入口已被占用，先选合流位置，再让两段支线和共用段一同参与布线。对已布通的图，求解器可收回两段原路径，比较不同合流位置与接入方向。只有整排均为取料点且没有其他注入、出料或控制连接时，才允许反向供料。若需调整相邻传送带，计入替代路径的开销后再决定是否接受。

布线后暴露出的长条空地可容纳相邻生产排的移动。空地接触外边界时，还会尝试把同一边上其他生产排一起内移一格。位置变化会重新生成接口、分支和走线。候选按原任务的排序规则竞争。

### 早期实验

- `5a3b1f7` 与 `d56dce2` 使用同一批 36 个种子和默认优化顺序。两组均得到 36 个布局。占地中位数分别为 10134.5 和 9816，带长为 3972 和 3615.5，管长为 698.5 和 670，地下带对数为 162.5 和 147，折返为 425 和 324。32 对布局的带长降低。这里比较生成几何，未对全部种子进行游戏测量。
- `dba017e` 在 `699aea4` 上加入单带原料从上边或下边进入的几何实验。用 `constraints.side_inputs=true` 启用。同批 36 个种子的带长中位数从 3756 变为 3693.5，占地中位数从 9979.5 变为 10363。该分支只用于几何筛选，标准接口验证仍要求两个相对边上的连续物料分组。

## 共用原料带和相向供料

`streams.py` 从未加插件的三格组装机工序图提取两种原料与两种成品的依赖关系。上排从一条混合带取料。中排由多条直插链组成，下排从两条独立的带上取料。同一种中间品的两处需求可以共用一台设备，条件是产能足够且合并后的直插图是一条简单路径。

`streams.cu` 并行检查链排列、朝向、间隔、落点、取料位置及两条带的方向。若某条带有等产量的 `m` 个供货点和等用量的 `n` 个取料点，在前 `j` 个供货点下游且第 `j + 1` 个供货点上游，最多有 `floor(n × j / m)` 个取料点。GPU 统计中的 `assigned` 含无效槽位，`accepted` 是通过前缀流量和几何初筛的组合数。完整布置还涉及机械臂速度、入口、供电、皮带等级与游戏交付。

```powershell
cargo build --release --locked --bin factorithm --example floor-model
$run = 'output/lowtech/streams'
New-Item -ItemType Directory "$run/base" -Force
Copy-Item examples/early-pair.json "$run/base/input.json"
target/release/factorithm.exe generate "$run/base/input.json" -o "$run/base" --threads 2
python research/lowtech/streams.py --source "$run/base" --model target/release/examples/floor-model.exe --out "$run/gpu" --limit 4
target/release/factorithm.exe validate "$run/gpu/pattern-00/layout.json" --native --job streams --warmup 1800 --seconds 600 --period 4 -o "$run/measurement"
```

GPU 实验使用 Python 3.12、NumPy 2.5.5 和 CuPy 14.3.0（CUDA 13）。`study.json` 记录候选的排列、几何参数和蓝图摘要。`design.json` 可序列化为单行 JSON 后输入 `floor-model --compose`。该实验限定黄带进料，使用单处可调间隔。

原生与网页求解器通过前缀约束直接推导下排可用起点的区间，分配链间空隙并按科技计算机械臂负载。该候选与常规排布一起评分。原生求解不依赖 CUDA。

[原生测量记录](stream-runs.csv)对应提交 `b214393` 的独立出货带。以 `examples/early-pair.json` 为基础，将两种产量同设为 `spm`，搜索 2 轮。指定数值的 `level` 对应 `inserter_capacity_level`，其余保持默认。每次预热 1,800 秒，按 `period_s` 取货，记录 600 秒。

## 共带进出

[分带与共带测量](return-runs.csv)使用 `e806ad8` 的求解器和种子 939。所有记录的目标均为红绿瓶每分钟各 150 个。Factorio 2.1.28 预热 1,800 秒，每 4 秒提取两种产品各 10 个，测量 3,600 秒。每次测量均关联带测试接口的蓝图摘要。

- `separate` 使用 `examples/early-pair-order.json`。成品走独立直带。
- `filtered` 使用 `examples/early-pair.json`。中排向南放料，下排向北出货，垂直于同一条向东的传送带。两类物品落在相反车道，末端分流器只让成品进入计量带。原料一侧回堵时仍有独立的成品车道。
- `hood` 从 `filtered` 的配置出发，设 `attempts` 为 2、`constraints.max_interface_width` 为 19、`constraints.max_splitters` 为 0。向南的地下带入口只接收北侧车道。最后一组机器向东移，反向的供料带穿过两个地下带端点之间。
- `level0` 和 `level2` 从 `filtered` 的配置出发，设 `attempts` 为 2，分别指定 `inserter_capacity_level` 为 0 和 2。

共带要求两种物品各自不超过半带容量，取放面固定且车道分离。候选生成目前限于两种固体原料、两种成品、三格无塔机器、非堆叠的三排组合。输入输出均用黄带，实验允许内部使用红带。其余工序图仍由其他布局策略处理。

`layout_complexity` 等于机器排数、插件塔排数和传送带变化点数之和，优先选较小值。横排与竖排分别作为二分图的两侧，每个建筑连接它所在的两排。通过最大匹配求出覆盖所有建筑的最少排数。机器按中心线分组，间隔最多 3 格，塔必须相邻。变化点包括转弯、侧向与对向合流、分流器、地下带对和侧入地下带的过滤口。直线延长没有加分，带长、管网和机械臂配对可另行排序。
