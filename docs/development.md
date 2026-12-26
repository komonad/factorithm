# 开发与测试

命令行和网页共用 [Rust 库](../engine/lib.rs)。用同一个任务文件定位问题时，先找出最早出现差异的阶段。例如，出口缺料可能始于产能估计、带道合流或游戏内机械臂等待。先核对用量，再核对走线，最后看逐秒记录和机器状态，可以缩小需要重新求解的范围。

早期 Python 生成器与实验夹具保存在 [archive/python](https://github.com/komonad/factorithm/tree/archive/python)。固定布局的复测步骤见[论文实验环境](../tools/paper/README.md#早期实验环境)。

## 生成流程与代码入口

| 阶段 | 主要入口 | 在此处检查什么 |
| --- | --- | --- |
| 读取任务 | [配置](../engine/plan/job.rs)、[原型](../engine/catalog.rs) | 每分钟需求换算成每秒流量，地表、配方、机器和插件相容 |
| 计算产量 | [物料收支](../engine/plan/balance.rs)、[设备](../engine/plan/equipment.rs)、[生产路线](../engine/plan/alternatives.rs) | 概率产物、增产豁免、回流和外部供应上限逐项守恒 |
| 组织生产单元 | [构造单元](../engine/cell.rs)、[共享设备](../engine/switching.rs)、[回收](../engine/circulation.rs) | 相邻单元的需求、可供速率和带道容量相容，切换配方时下游有可用库存 |
| 搜索几何布局 | [搜索循环](../engine/search.rs)、[布局候选](../engine/placement/explore.rs)、[压缩](../engine/placement/explore/refine.rs) | 记录候选序号和参数，检查占地、接口上限、塔的覆盖范围及布线余量 |
| 构造实体 | [占地表](../engine/board.rs)、[布线](../engine/router.rs)、[供热](../engine/heat.rs)、[供电](../engine/power.rs) | 核对每个端口的连接、地下段配对、热源可达性、供电与施工覆盖 |
| 导出和复核 | [候选指标](../engine/report.rs)、[蓝图编码](../engine/exchange.rs)、[测量](../engine/validation.rs)、[排名](../engine/ranking.rs) | 导出的实体、回放参数和测点对应同一张图，排名引用相同口径的结果 |

[求解流程](architecture.md)给出各阶段的输入、输出与限制。[配置速查](configuration.md)说明哪些参数能直接改变搜索空间。

## 发布版本

`Cargo.toml` 的 `package.version` 标识生成器。新增兼容功能递增次版本，兼容修正递增补丁版本，测试版使用 `-beta.N`。在 0.x 阶段，影响配置兼容性的变化随次版本发布并写明迁移方式。发布后的版本号对应固定的构建产物。

1. 修改包版本，运行 `cargo metadata --offline --format-version 1` 同步 `Cargo.lock`。
2. 在 [CHANGELOG.md](../CHANGELOG.md) 顶部追加 `## 版本号 · YYYY-MM-DD`，按 `### 功能分组` 组织 `- ` 开头的单行纯文本条目。首条版本必须匹配包版本，每组至少一项。
3. 按[网页构建步骤](web.md#本机构建与离线分发)编译 Wasm 和静态站点。运行 `node tools/check-web.mjs` 验证清单、引擎、示例、静态资源和离线包。

网页读取的游戏数据版本为 `catalog.version`。生成器版本写入 `catalog.generator_version` 和 `layout.json` 的 `generator_version`。历史测量归档保留原始内容。

## 本地回归

在仓库根目录使用带有 rustfmt 和 Clippy 的稳定版 Rust 工具链。下面的测试直接读取仓库内的数据，不需要安装游戏。网页绘图测试使用 Node.js 的内置测试运行器。

```shell
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --release --all-targets
node --test tests/web_*.test.mjs
```

调试单个模块可以先运行 `cargo test --locked --lib placement::explore`。六色工厂的完整布线和回放测试在调试构建中默认跳过。用下面的命令单独检查接口边长约束、候选筛选和回放一致性。

```shell
cargo test --locked --release --lib width_constrained_search_preserves_and_replays_a_feasible_descendant
```

若改动涉及 [WebAssembly 接口](../engine/wasm.rs)、[网页构建程序](../engine/site.rs)或交互逻辑，还需要按[浏览器版说明](web.md)构建网页。对同一任务，先核对命令行和网页显示的规格，再在网页内重新生成，比较两个蓝图串。示例缩略图来自构建时保存的结果，单独打开示例无法验证浏览器里的求解。

## 余料处理的连续下界

运行 `cargo run --locked --release --example recovery-study -- examples/fulgora-scrap.json`，用同一组每秒剩余物料比较直接回收、允许一层制造和允许两层制造的工序集合。每层制造后都展开可达的回收产物。计算使用期望产量，设备不带插件塔和产能插件。各工序的实际运行时间折算为满负荷设备数。

`machine_equivalents` 是可行的分数设备数，`lower_bound` 来自同一工序集合的对偶可行解。`gap` 为两者的差。这个结果不含设备取整、库存、分拣、搬运、随机余量或启动时序，不能直接用作蓝图面积或设备清单。

## 双机回收的几何搜索

同一条 `recovery-study` 命令的 `pair_placements` 列出两台回收机与一条直进料带的相对位置。第一台面向可取料边。每个出料点可以直接落进另一台，也可以落进钢箱，再由一只短臂送到另一台。选定第一台的出料方向、传递方式和第二台的接收格后，第二台的中心唯一确定。反向连接和占地冲突可以逐格检查，无需预设搜索矩形。

以传送带为第 0 行，`depth_from_belt` 含取料臂，不含带本身。方向 0 到 3 依次为北、东、南、西。`chest_transfer_directions` 给出从箱子到接收机的方向，空值表示直送。28 种可行位置中有 5 种双向直送、4 种单向经过箱子、19 种双向经过箱子。单品自回收支路比较双向直送的占地和障碍。混料回路按可能产生的物品集合检查返料。多产物同时输出可能堵塞两台回收机时，至少一侧保留可测库存。回收机直送的流量由接收机消耗量、输入库存变化和外部进料臂读数推算。

```sh
cargo test --locked --lib recovery::pairs
cargo test --locked --lib validation::tests::recycler_pair_geometry -- --ignored --exact
```

第一项用独立的平移遍历核对搜索范围。第二项在游戏里核对实际出料格，每个位置做两份独立实验，每份只向一个方向补充固体燃料，检查另一台是否完成回收。这能证明每个方向可传料。混料持续运行还要检查两台同时堵塞和各个箱子的库存变化。

`empty_rectangle_frontier` 标出无障碍矩形中的帕累托前沿。只在两个方向的缓存方式都相同时比较宽度、深度与可取料格数。双箱回路有 10 × 3、5 × 5、4 × 6 和 2 × 11 四种互有取舍的尺寸，后两种最多装两只进料臂。相同尺寸的不同位置仍逐一保留。实际布线还要考虑端口位置、供热和周围障碍，局部尺寸无法判定整厂的优劣。

## 回放和交付校验

[安装命令行](getting-started.md)后，先生成一次，再用输出目录中的回放文件重建选中的候选。固定原型数据和程序版本，检查两份 `blueprint.txt` 是否相同。

```shell
factorithm generate examples/science-narrow.json -o output/narrow
factorithm generate output/narrow/replay.json -o output/replay
```

可共用带道的直排方案会在 `floor.row_counts` 中保存每组一排或两排的设备数。多个相同分组复用这组数值。输入带型、堆叠设置和机械臂范围也会影响分组与接触位置，跨配置回放时可能无法实现指定排布。

[相向生产排](../engine/pack/tracks/contacts.rs)将 `floor.contacts` 和每排机器数保存在回放中。搜索枚举进出带的行号和机械臂触点。短臂和长臂都要能服务各自一排的负荷。电杆占用的带面在同一次地下带配对检查中释放。验收时分别检查 `output_arm_pairs`、`unpaired_output_arms` 和未配对机械臂总数 `unpaired_arms`。

[进料端搜索实验](../tools/inlet_search.py)独立使用 OR-Tools CP-SAT，不参与网页和命令行构建。两种原料各由一个分流器提供两条支路，两路侧向合流各输出一条混带。格点限制地面占用，有向边保持物料连续，同轴地下段不能重叠。行号从零开始，入口装载器在矩形左侧。分别求解一列和两列的分料区。

```sh
uv run tools/inlet_search.py --width 1 --height 16 --taps 3 12 --reach 11
uv run tools/inlet_search.py --width 2 --height 16 --taps 3 12 --reach 11
```

在上述设备集合和接入行下，一列不可行，两列可行。两列解使用相向的分流器和一对地下带。程序输出的 `cost` 只用于给同宽候选中的直行、转弯、分流和地下跨度计价。入口的几何可行性不能证明整厂最优或保证满带交付。`UNKNOWN` 表示在时限内未能判定。

有游戏的机器上，先用 `factorithm doctor` 核对安装路径和模组。每个进程使用独立的 `--job` 名称和输出目录。[实验环境](../engine/validation/lab.rs)在工作根目录的 `.work/fbg/` 下保存隔离配置、存档和脚本输出。环境变量 `FBG_HOME` 可指定工作根目录。

```shell
factorithm validate output/narrow --native --warmup 960 --seconds 120 --period 1 --job narrow-paced -o output/delivery
factorithm audit output/delivery
cargo test --locked --release --test production_chains -- --ignored --nocapture
```

前两条命令检查六个限速出口，再由原始计数复核测量报告。最后一条命令为[七个多产品任务](../tests/fixtures/production_chains)各生成一张图，在游戏中测量并保存逐秒记录。出现短缺时，从报告里找到出口、时间和副本编号，再沿实际物流连接检查上游机器。扩大预热窗口后仍周期性出现的短缺，需结合每个周期的交付量判断。多副本计时与复测方法见[验收与计时](measurement.md)。

## 原型与机械臂数据更新

```shell
factorithm prototypes --fresh -o output/prototypes
factorithm probe -o output/inserters
```

[原型导出器](../engine/validation/prototypes.rs)分别运行本体与太空时代的游戏数据导出，并采集机器的流体接口。去掉 `--fresh` 可复用已有的导出文件。将结果中的 `base.json` 和 `rules.json` 与[内置数据](../resources)比较，重点核对配方数量、增产豁免、地表条件、实体尺寸和管口方位。

机械臂测试在独立夹具上测量吞吐。更新[速率表](../resources/inserters.csv)时要核对科技、品质、堆叠与取放对象。真实工厂中，缺料、等待装满和落点被占都会降低吞吐，最后仍需用整厂试产检查交付。
