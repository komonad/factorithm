# 本地生成与验收

[首页](../README.md) · [生成参数](configuration.md) · [引擎实现](architecture.md)

网页在浏览器中完成配方规划、布局和布线。验收需要在本机运行 Factorio，观察实际交付到出口的物料。两种环境共用 Rust 生成器。要复现网页里的任务，先导出配置 JSON，使用同一版本的命令行程序和相同的搜索参数生成布局。

单张蓝图交换串足以在游戏里导入工厂，也能用于几何分析。要判断产量是否达到目标，还需要知道应该在哪个地表建造、采用哪些科技等级、每个出口承担多少产量。因此验收的输入是包含交换串和这些信息的 `layout.json`。

## 1　生成与复测

在仓库根目录构建程序。下文用 `factorithm` 表示 Windows 下的 `.\target\release\factorithm.exe`，或 Linux 和 macOS 下的 `./target/release/factorithm`。

```shell
cargo build --locked --release --bin factorithm
factorithm recipes --game base --produces steel-plate
factorithm plan examples/steel.json --planner auto --objective inputs
factorithm generate --target iron-gear-wheel=120 --raw iron-plate -o output/gears
factorithm inspect output/gears
```

前两条查询和规划命令分别列出可选配方、计算维持目标产量所需的物料流。生成命令以铁板为外部原料，要求每分钟交付 120 个齿轮。多种产品可重复使用 `--target`，单位都是每分钟。命令行给出的目标集合整体替换配置里的目标。`--spm` 表示六种常规科技包各自的每分钟目标，与 `--target` 互斥。

`-o output/gears` 保存生成用的 `job.json`、完整布局 `layout.json` 和单行交换串 `blueprint.txt`。此时 `verified` 为 `false`。使用 `-o FILE.json` 可保存单个 JSON 文件，省略 `-o` 则输出到标准输出。输入文件名 `-` 表示从标准输入读取。只需要交换串时，可以直接使用 `factorithm generate examples/duo.json -o output/duo.txt`。

`inspect` 接受上述布局目录、布局 JSON、单张蓝图的交换串或解码后的蓝图 JSON。它从蓝图实体重新计算生产建筑占地率、设备排布和供电几何。如果实体重叠或坐标无法映射到地块，输出会保留可用的排布统计，并用 `footprint_error` 说明缺少面积的原因。

| 字段 | 计算方法 |
| --- | --- |
| `substations`、`grid_columns`、`grid_rows` | 变电站总数和中心点占据的不同横坐标、纵坐标数 |
| `machine_tiles`、`machine_occupancy` | 生产建筑的占地格数，以及占主体面积的比例。主体面积 `area` 等于 `depth` × `interface_width` |
| `two_axes` | 同时有同行邻站和同列邻站的变电站数，两个方向均按普通变电站的 18 格距离统计 |
| `power_links`、`axial_links` | 蓝图中显式记录的变电站间铜线数，以及其中两端同一行或列的铜线数 |
| `beacons`、`interior`、`in_run` | 插件塔总数、处在连续三塔正中的塔数、属于至少一段连续三塔的塔数。连续三塔要求同一行或列且相邻中心间距为 3 格 |

## 2　本机游戏环境

生成和检查几何均可离线进行。运行 `factorithm doctor` 可以检查游戏路径和依赖文件。实验使用 Factorio 2.1.25 的太空时代环境，额外模组为 `flib_0.17.2.zip` 和 `EditorExtensions_2.6.1.zip`。实验会核对游戏版本、模组版本和蓝图使用的实体。

| 环境变量 | 所指位置 |
| --- | --- |
| `FACTORIO_EXE` | Factorio 可执行文件。省略时搜索 PATH 和当前系统的常见安装目录 |
| `FACTORIO_DATA` | 包含 `base/info.json` 的游戏数据目录 |
| `FACTORIO_MODS` | 包含上面两个压缩包的模组目录 |
| `FBG_HOME` | 实验工作区的根目录，默认是当前目录 |

实验会在 `$FBG_HOME/.work/fbg/<job>` 内创建写入目录、配置、模组副本、日志和独立存档。默认地图种子为 1907。`--fresh` 重建实验存档。相同实验名共享存档和文件锁，并行运行应使用不同的 `--job` 名称。名字可含字母、数字、连字符和下划线。

## 3　验收范围

```shell
factorithm validate output/gears --warmup 90 --seconds 60 --job gears -o output/gear-run
factorithm generate examples/duo.json --verify --copies 32 --job duo -o output/duo
factorithm generate examples/aquilo.json --verify --native --job ice -o output/ice
factorithm audit output/ice
```

`validate` 和别名 `verify` 只测指定布局。使用 `measure` 可以在一条命令中测量多个布局，按输入顺序返回 `cases`。这些布局共用科技配置，显式指定的 `id` 必须互不重复。原生行星上的生产计数器由整颗行星共享，程序会把同一行星的不同样本拆成独立的存档回放。

`generate --verify` 会在生成过程中实测候选。它继承配置中的验收参数，`--options FILE.json` 覆盖这些参数，命令行上的具体选项优先级最高。单独运行 `validate` 时使用命令行和 `--options` 指定的条件。要按原条件重测，可使用 `factorithm validate output/ice --options output/ice -o output/ice-again`。

| 选项 | 对实验的影响 |
| --- | --- |
| `--native` | 在对应原生行星或轨道平台上测试。默认使用具有匹配地表属性的独立场地。供热或防雷实验会自动启用原生地表 |
| `--orbit NAME`、`--clear-asteroids` | 为太空平台指定轨道或启用星岩清理。报告保留轨道和清理记录 |
| `--warmup auto` | 取 340 秒与供热启动估计的 1.2 倍向上取整再加 30 秒二者中的较大值。显式给出正整数秒数时严格按该值测量 |
| `--seconds N` | 预热结束后的连续测量时长，单图默认 105 秒 |
| `--copies N` | 默认为 1。大于 1 时，单图通过后再在同一地表铺设 N 份，每份连续验收至少 166 秒，或按更长的单图测量时间执行 |
| `--period continuous` | 在有限接收缓存上按到期的游戏 tick 检查取货 |
| `--loads 0,0.25,0.5,0.75,1` | 分别测量各负载下的连续交付、原料入厂量和实际消耗，要求单副本 |
| `--stall A B` | 在预热中从第 A 秒到第 B 秒暂停出口，要求 0 < A < B < 预热秒数 |
| `--no-activity`、`--no-hands`、`--no-surface-activity` | 分别关闭机器活动、机械臂和地上带占用观测。关掉某类观测会减少可用于定位缺额的证据 |

### 3.1　候选布局的导入

`--attempts` 限制生成器探索的布局轮数。`--candidates` 单独限制进入游戏的不同交换串数量，默认 4，也可以在配置中写 `keep`。相同 SHA-256 的交换串只计一次，修改过的布局占用新的名额。

1. 按配置中的优化目标选出几何可行的首张图，执行完整验收。只要单图未通过，就跳过对应的副本阵列。
2. 如果某个出口不足，检查对应机器的缺料和出料堵塞记录。缺料占主导时，沿物料流反查分流器各支路能够供给的机器，尝试让缺料时间更长的一支优先。若瓶颈在末端机械臂的落料位置，则尝试把此处改为侧入支带。
3. 修复后的图和其他候选在严格模式下先按相同预热时间测量正式区间的前 15 秒。`--sample N` 可改变这个窗口。窗口短于正式区间时才有初筛。出现短缺就保留反例，初筛通过仍需从头执行完整验收。
4. 如果单图通过而阵列失败，按副本和出口继续定位短缺。后续修复会保留之前启用的结构。`--no-repair` 可关闭修改，仅按优化目标切换候选。
5. 首张通过完整验收的蓝图成为结果。预算用尽或没有更多候选时，保留首张图的完整实测及其余候选的记录，结果仍为 `verified=false`。

启用验收的生成目录会增加 `measurement.json`、`options.json` 和 `verification.json`。最后一份文件中的 `attempts` 记录候选来源、父候选索引、测量阶段和缺额。索引从 0 开始。`selected` 指向根目录保存的那张图，其余候选的布局和报告保存在各自记录中。使用单文件输出时，同样的信息放在 `measurement`、`options`、`verification` 字段里。

### 3.2　测量记录

一份蓝图的一个出口在 60 个连续游戏 tick 内交付的数量构成一个出口秒。比如 32 份双出口布局连续测量 166 秒，会得到 10,624 个出口秒。每个出口都有独立的目标。一个副本多交付的物料不能抵消另一个副本的短缺。

独立工厂默认使用 `--period auto`。出口按目标速率取货，预热后枚举能在观测窗内重复至少两次的整秒周期，选择所有出口都能满足的最短周期。每个完整周期末，累计取货量都要达到累计需求。固体每周期的需求量必须为整数。观测结束时还要结清尾段中已经到期的取货量。固体累计需求向下取整，液体按实际数量计。报告保留尾段长度和理论需求与实取量的差。显式指定 `--period N` 时允许只观察一个完整周期。例如每秒需要 2.5 件的出口可以在两秒内交付 5 件。

连续交付要求在约定的时间窗内，下游以任意不超过额定值的恒定速率取货时，每次到期都能足量取走。具体验收区分额定工况和抽测的负载。`--period continuous` 按额定速率测量，`--loads` 按指定比例分别测量。设一个出口的额定速率为 $r$ 件/秒，负载比例为 $q$，正式观测从 $t=0$ 开始。到第 $t$ 个 tick 为止，固体应取 $\lfloor rqt/60\rfloor$ 件，流体应取 $rqt/60$。固体接收端只开放一个物品栏，预热形成的库存保留，预热欠货清零。机器可成批生产，接收端按时取货即可。`late_ticks` 记录欠货的 tick 数，`first_debt` 和 `max_debt` 记录首次欠货时刻和最大缺额。任一出口发生欠货都会使本档连续交付失败，即使之后补齐。

`--strict` 让出口不限速并逐秒检查。对于固体，每秒只能交付整数件，若目标是 2.5/s，则严格验收每秒至少要交付 3 件。对于流体，每秒使用 $10^{-6}$ 的数值容差。指定 `--mean` 可以按整个窗口的均值检查非满带目标。`passed` 记录所选规则的结果，`strict_passed` 始终保留逐秒结果。

满带有独立的物理上限。绿带每秒通过 60 个堆叠位置，四层堆叠科技包的目标是 240/s。即使启用了 `--mean`，每秒也必须恰好 240 件。单图还要求两侧车道在整个测量窗口各交付总量的一半。

| 报告字段 | 含义 |
| --- | --- |
| `cases[i].outputs[j]` | 第 i 份布局的第 j 个出口，按交换串中出口的纵坐标排序。位置使用交换串坐标，预览坐标另减去了包围盒原点 |
| `series`、`target`、`rate` | 逐秒交付量、每秒目标和实测均值。序列包含预热，正式区间从数组下标 `warmup` 开始 |
| `minimum`、`maximum`、`strict_failures` | 正式区间最小值、最大值和严格规则下的缺额次数。满带还会计入两侧总量失衡 |
| `produced`、`total` | 测量期间产出量及出口交付量。两者可因带上物料或流体库存的变化而不同 |
| `lanes`、`lane_short` | 两侧车道的交付总量，以及各自低于一半目标的秒数。只用一侧的非满带即使达到目标，另一侧的 `lane_short` 也可能很大 |
| `machines`、`hands` | 配方设备的逐 tick 状态、缺少的原料，以及每只机械臂的搬运量和持货时间比例 |
| `surface_lanes`、`snapshots` | 每隔 53 tick 采样的地上带两侧占用记录和采样次数。占用率本身不能推导交付速率 |
| `buffer_checks`、`counter_residual` | 切配方下游的断料记录，以及按配方修正统计口径后仍未解释的生产计数残差 |

单图的副本证据位于 `replicas`，多张布局一起测量时位于对应的 `cases[i].replicas`。`validation` 按所选规则汇总，`strict_validation` 按严格规则汇总。`plots` 保存每个副本的坐标和逐秒序列。单图未通过时不会有阵列通过的结论。

在供热地表上，验收从交换串重建热网、供热塔、燃料入口和控制连接。供热设备必须由燃料实际启动。报告的 `heating.ready_tick` 应落在预热期内，正式测量的 `frozen_ticks` 必须为零，`minimum_c` 必须达到地表的解冻温度。消耗的燃料热量还应与维持生产的耗热量和热网储能变化相符。由于热管有热容，短窗口中没有新增燃料消耗也可能维持正常生产。

供热塔的逐塔记录位于 `heating.supply.ignition`。`loaded` 是建造时预装的燃料，`spent` 只统计预热期间的消耗，`run_spent` 只统计正式测量期间的消耗。三者都以物品为单位，消耗量包含正在燃烧的物品折算出的份额。`heating.seed` 包含供热塔和取料臂的预装燃料，`heating.supply.feeders` 单列各取料臂的预装量和测量结束时的库存与能量。逐塔 `run_spent` 之和应与 `heating.fuel_used` 相等，燃料机械臂的用量另计。

当预装燃料不足以维持额定启动功率，且厂内燃料产能低于供热塔的总额定功率时，`metrics.fuel_power_watts` 给出按燃料生产设备产能折算的供热功率。`metrics.grid_charge_s` 估算维持全厂稳态耗热并将热网充至设定温度的时间。若可补充功率不超过稳态耗热，该项为空。充热时间用于候选排序，实际解冻时间还取决于管路、设备库存和投料节拍。

自供热布局的 `metrics.ignition_overlap_s` 估算预装燃料能让首轮补料链同时解冻的最长时段。求解器合并同一设备各供热接触点的可用时间，再求各设备的共同时间。`metrics.ignition_cycle_s` 估算首批生产、传送和机械臂投料的时长。补料链覆盖有独立去路的固体副产物，生产线停收时仍需保留该出口。

#### 定速负载与原料预算

```sh
factorithm generate examples/fulgora-recovery-1.json --demand-control --attempts 1 -o output/recovery
factorithm validate output/recovery --native --warmup 1800 --seconds 3600 --loads 0,0.25,0.5,0.75,1 -o output/curve
factorithm audit output/curve
```

`validate`、`verify` 和 `measure` 的 `--loads` 接受互不重复的 0 到 1 之间的数。每档从独立的额定预热开始，正式观测时所有出口同时按同一个比例取货。零负载仍允许收货库存填满。同时指定 `--stall A B` 时，物理关闭接口期间也会记录进料与消耗，保存在该档的 `stall.inputs`。这段时间的取货量为零，原料预算单独检查，恢复供货后重新计时。多档测试使用连续交付规则，要求 `copies=1` 且无跨地表联运。`coverage=sampled` 的结果只覆盖列出的比例、预热条件和时长。`runs` 保留各档测量，`summary` 列出交付、原料与判定，`review` 和 `audit` 从记录重算。

在 `--options` 文件中可以按原料指定额定产量下每秒的允许消耗量 `rate_s` 和固定周转量 `buffer`。例如额定每秒交付 2 瓶，每瓶允许使用 60 份废料，另有 15,000 份周转量时可用以下参数。省略 `rate_s` 时使用布局的 `inputs_s`。

```json
{
  "loads": [0, 0.25, 0.5, 0.75, 1],
  "input_budgets": {
    "scrap": {"rate_s": 120, "buffer": 15000}
  }
}
```

在每个整秒边界，令 $W_i(t)$ 为出口 $i$ 已取的累计量，$r_i$ 为该口每秒额定速率。按最慢的出口，将已取走的整套产物折算成额定生产时间 $D(t)=\min_i W_i(t)/r_i$，单位为秒。对原料 $j$，在窗口内任意两个整秒边界 $u\le v$ 检查

$$
I_j(v)-I_j(u) \le a_j [D(v)-D(u)] + b_j
$$

其中 $a_j$ 是 `rate_s`，$b_j$ 是 `buffer`。累计量 $I_j$ 分别取厂内净消耗和可计量的入厂量，对两种计数独立检查，取需要的较大周转量。连续停单时 $D$ 不增长，消耗和进料都受固定周转量约束。计划速率按配方期望值计算，随机回收的实际速率可能不同。

| 字段 | 计量方式 |
| --- | --- |
| `inputs[j].inlet`、`inventory_change` | 各进料带两侧车道的入厂总数及其与净消耗之差。没有带式计量时为 `null` |
| `consumed`、`produced`、`net_consumption` | 地表的原料使用量、同种物料产量及前者减后者 |
| `quantity`、`basis`、`second_half_s`、`last_increase_s` | 优先列进料量，缺少进料带时列净消耗。另列后半窗均速和最近一次增加的秒数。`net_second_half_s` 和 `last_net_increase_s` 总是按净消耗计算 |
| `required_buffer`、`critical_interval_s`、`limiting_counter` | 满足所有子区间所需的最小周转量、对应时段及决定它的计数器 |
| `delivery_passed`、`input_passed`、`passed` | 交付结果、已声明的原料预算结果和综合验收结果。未指定预算时 `input_passed` 为 `null`，原料统计仅供评估 |

### 3.3　离线复核

```shell
factorithm review output/ice
factorithm audit output/ice
factorithm audit output/ice/measurement.json output/ice/layout.json --options output/ice/options.json
```

两条命令都根据布局、验收条件和原始计数重新计算结论，检查蓝图 SHA-256、游戏和探针版本、科技、测量窗口、机器与插件、总量和副本记录。使用归档目录时，程序从同一目录取得对应布局和参数。独立审查时可显式指定手中的布局和验收条件。归档复核能发现记录之间的矛盾，无法证明整套文件的来源真实可信。

| 退出码 | 含义 |
| --- | --- |
| `0` | 命令成功。验收命令满足所选判据。`review` 只要求可复核，允许报告中的 `passed` 为 `false` |
| `1` | 输入、执行过程或证据校验出错。错误信息写入标准错误 |
| `2` | 验收、批次覆盖或联运检查没有满足条件。报告仍可用于排查。对同一份一致的缺额记录，`audit` 返回 2，`review` 返回 0 |

`review` 与 `audit` 处理普通单图、批量布局和多副本吞吐报告。联运总报告、执行时间基准和配方全集索引分别包含额外的实验结构，不能直接作为单图验收报告传入。

## 4　执行时间对比

```shell
factorithm generate examples/duo.json --attempts 16 --objective area -o output/area
factorithm benchmark output/duo output/area --copies 32 --repeats 4 --seed 1907 -o output/timing
factorithm rank output/duo output/area --timing output/timing --objective time --catalog output/timing.html -o output/order.json
```

当两份目录只有布局时，`rank` 依据 `benchmark.json` 中的原始副本和计时窗口复核交付。两份目录若都包含独立的单厂测量，程序还会校验单厂报告。参加一次阵列计时的布局需要全部提供。打开 `output/timing.html`，可切换总览、物流、设备和计时四张表，点击表头排序。

比较前先确认两个目录的交换串不同。预算和优化目标不同仍可能收敛到同一张图。程序要求所有参测布局的地表、科技、轨道和出口目标一致。每个区组包括所有候选和一个空场地。种子确定第一个区组的随机顺序，第二个区组反向回放，然后重新洗牌。每次回放先验收所有副本的交付，关闭观测后才计时。

默认铺设 32 份，连续验收 166 秒，再记录 8 个各 900 tick 的计时窗口。可通过 `--consecutive-s`、`--rounds` 和 `--timed` 调整。`benchmark.json` 保留 `blocks` 执行顺序和 `runs` 中的原始窗口、通过情况与诊断。`ranked` 仅列入通过所有区组验收的布局，按整张地图每次更新的耗时排序。

设第 b 个区组的更新耗时均值为 $t_b$，同组空场地均值为 $e_b$，副本数为 $N$。`summary` 中的 `tick_us` 是各区组 $t_b$ 的中位数，`net_per_copy_us` 是各区组 $(t_b-e_b)/N$ 的中位数。时间单位是微秒。`--no-baseline` 省略空场地，此时没有扣除基线后的估计。判断差异是否可复现时应比较完整区组的波动，同一副本内相邻出口秒共享游戏状态，不能视作独立计时试验。

若要分离机械臂类型与传送路径的影响，可单独测量铜线到电子电路的重复单元。

```shell
factorithm microbenchmark --method direct-bulk --method belt-mixed --side 24 --repeats 4 -o output/arms
```

`direct` 表示一只机械臂直插，`dual` 表示两只直插，`belt` 表示通过传送带转运。机械臂类型可选 `standard`、`fast`、`bulk`、`stack`，直插还支持 `long`。`belt-mixed` 使用堆叠机械臂放货、集装机械臂取货。先按相同负载比较 `rate` 与 `equal_output`。后者要求达到单元理论产量的 99.7% 以上。产量不同时，较低的更新时间也可能源于产量较低。单独的性能分析轮次只提供分项耗时。

## 5　配方与地表回归测试

```shell
factorithm coverage --surface all --recipe iron-gear-wheel --offline -o output/drafts
factorithm coverage --surface nauvis --recipe iron-gear-wheel,beacon -o output/pair
factorithm review output/pair/nauvis/beacon
factorithm audit output/pair/nauvis/iron-gear-wheel
```

`coverage` 用一个单步工厂隔离一个配方。所有原料从外部供给，每种产物都有交付目标。候选来自当前地表能使用的设备和工艺。仅参与物料规划的设备、没有产物的配方、多种固体同时产出或同一物料兼作输入输出的工艺不进入这组实验。覆盖率的分母是符合这些条件的配方与地表组合。

每个样本最多每分钟执行 300 次配方。对任一固体输入或输出 i，设每次配方数量为 $q_i$，一条带子的容量为 $C_i$ 件每秒。为给输送留出四分之一余量，每分钟执行次数还需满足 $n \le 45C_i/q_i$。取所有上界中的最小值向下取整，再按每次实际产量换算出口目标。生成器计算每次产量时已经考虑增产和不参与增产的返还量。

`--surface auto` 为每个配方选择第一个可测试地表，`all` 枚举全部可测试组合。默认每个样本搜索 16 轮、在原生地表测 60 秒。常规预热 90 秒，供热地表预热 660 秒。实验固定测量该轮搜索选出的布局，不会根据测量结果更换候选。`--offline` 只检查布局可生成性，状态 `draft` 不计作已测。

完整矩阵使用一个新目录。每完成一组，程序更新 `coverage.json`，并在各地表与配方目录中保存可独立复核的布局和记录。

```shell
factorithm coverage --surface all -o output/coverage
factorithm coverage-csv output/coverage -o output/recipes.csv
```

有逐秒缺额时，第一条命令会以 2 退出，索引中相应案例标记为 `shortfall`。第二条命令独立核对所有预期样本、目标、地表、采样窗口、蓝图摘要和热网证据。只要所有样本达到均值要求且证据完整，仍可以导出均值与最小值表。表中的 `target_s` 是每秒目标，`<surface>_mean_s` 和 `<surface>_minimum` 分别是该地表的每秒均值和最小值。空单元格表示该组合不在测试集合中。导出成功不能代替逐秒验收。

## 6　跨地表的交付约束

```shell
factorithm payload iron-plate
factorithm network examples/iron-imports.json --generate -o output/network
factorithm verify-network output/network --warmup 240 --seconds 200 -o output/network-run
```

第一条命令查询单次可装载的物品数量。第二条求解各地表的生产目标和运输批次，并为有生产任务的地表生成布局。归档包含 `network.json`、各地表的 `jobs` 和已生成的 `sites`。全部生产地表都有布局时，目录中还会生成可导入的 `book.txt`。也可以使用 `network --verify` 连续完成规划、生成和实测。

联运实验在同一游戏时间线上模拟有限的发货和收货库存，按配置中的数量与延迟转移物料。若运输速率为 $r$、测量时间为 $T$、每批数量为 $B$，至少需要收到 $\max(1,\lfloor rT/B \rfloor)$ 批。过期、拒收和缺少交付批次都会影响结果。中转出口可因收货库存已满而暂停，最终消费地的出口仍按所选产量判据验收。这个实验验证工厂与运输合同的匹配程度，火箭发射和太空平台航行本身由运输模型代替。

报告中的 `deliveries` 记录批次，`inventory` 记录起止库存，`mixed_inputs` 区分本地与进口的同一种物料，`outputs` 是终端出口。只有 `status=verified` 表示通过联运验收。`local` 表示没有跨地表运输，`planning-only` 会给出暂时无法实测的原因。

## 7　Rust 验收接口

本机程序可以直接调用 `fbg_core::validation`。模块使用 `serde_json::Value` 传递布局、选项和报告，验收失败和运行出错分别通过 `passed=false` 和 `Err` 表达。

```rust
use fbg_core::validation;
use serde_json::{json, Value};

fn run(config: &Value) -> Result<Value, String> {
    let result = validation::generate_verified(config, &json!({"copies": 4}))?;
    let layouts = std::slice::from_ref(&result["layout"]);
    validation::review(layouts, &result["measurement"], &result["options"])
}
```

| 调用 | 返回内容 |
| --- | --- |
| `locate()`、`specimen(layout, id)` | 本机安装路径、从交换串重建的测量规范 |
| `validate(layout, options)`、`measure(layouts, options)` | 一张或多张给定布局的实测报告 |
| `generate_verified(config, options)` | 选定的布局、完整报告、实际选项和候选搜索轨迹 |
| `review(layouts, report, options)`、`audit(layouts, report, options)` | 复核摘要。Rust 的 `audit` 还要求验收通过，否则返回 `Err` |
| `benchmark(layouts, options)`、`microbenchmark(options)` | 完整工厂的区组计时、机械臂单元的独立计时 |
| `verify_network(network, options)` | 多地表联合测量和运输交付结果 |
| `coverage(options)`、`coverage_csv(root)` | 配方批次索引、从完整归档目录重建的 CSV 文本 |
