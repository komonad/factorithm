# 布局搜索对照

## 固定输入

[constraints](../adaptive/cases.json) 包含 20 个单厂任务。每项指定用例、轮数、种子、进深和接口边长，最后一列覆盖示例文件中的公开配置。用例包括单道冶炼、多工序直插、多出口、不同品质、回收、外星环境、平台以及六种科技包。目标函数沿用各任务的设置。初始实验的基线为 `267b6d73945ef31f63dfaf67b7542bc01c42491c`，两组都使用 `placement: adaptive`，无内部回放参数。

从各次提交分别构建可执行文件，保存到独立路径。使用同一份任务清单和同一版本的游戏验证器。比较时同时报告完整布线和游戏交付，生成失败的项目仍计入总数。

```powershell
cargo build --locked --release --bin factorithm
python research/adaptive/bench.py generate constraints output/constraints/base --exe output/constraints/base.exe --adaptive --threads 1 --workers 5
python research/adaptive/bench.py validate constraints output/constraints/base --exe output/constraints/base.exe --cache output/constraints/measure
```

生成器对每个任务单独计时，工作进程数影响墙钟时间。相同轮数用于复现选择顺序，不保证计算量相同。每项的 `input.json`、`search.log`、`score.json` 记录输入、逐轮结果与汇总，成功时还生成 `layout.json` 和 `blueprint.txt`。验证步骤用原生游戏按固定速率取货，观测 600 秒，按出口最小整数取货周期的公倍数检查累计需求。测量缓存以验证器、测试条件与布局内容的摘要为键。交付记录绑定蓝图 SHA-256。

## 读数

面积采用不含外部测试设备的包围盒。生产建筑占地率只计生产建筑，不能用插满电杆或插件塔提高分数。另记含地下跨度的带长和管长、回折、转弯、直插数和建造成本。比较交付时保留测量窗口内峰值欠货、期末欠货和每个出口的取货量。

## 0.3.5 的复现条件

准备两个命令行程序，分别来自 0.3.4（`224ef74`）和 0.3.5。使用 0.3.5 的任务表和验收程序，启用自适应布局。每个任务使用一个生成线程，计量窗口 600 秒，预热和取货周期取自各任务的 `input.json`。目录名可以自定，生成步骤要求目标用例目录不存在。

```powershell
$base = 'output/constraints/v034.exe'
$exe = 'output/constraints/v035.exe'
$bench = 'research/adaptive/bench.py'
python $bench generate constraints output/constraints/old --adaptive --threads 1 --workers 4 --exe $base
python $bench generate constraints output/constraints/cpu --adaptive --threads 1 --workers 4 --exe $exe
python $bench generate constraints output/constraints/gpu --adaptive --threads 1 --workers 3 --exe $exe --solver-worker research/constraints/cuda_worker.py
foreach ($run in 'old', 'cpu', 'gpu') {
    python $bench validate constraints "output/constraints/$run" --cache output/constraints/measure --exe $exe
}
python research/adaptive/compare.py --pair constraints output/constraints/old output/constraints/cpu --titles 0.3.4 0.3.5 --csv output/release.csv --html output/release.html
python research/adaptive/compare.py --pair constraints output/constraints/cpu output/constraints/gpu --titles CPU CUDA --csv output/device.csv --html output/device.html
```

在 Factorio 2.1.28 下，0.3.4 的 20 项中有 18 项完成布线、15 项首选蓝图通过取货。0.3.5 有 20 项完成布线、17 项通过。两版均通过的 15 项中，面积减少 6 项、持平 8 项、增加 1 项。带长和管长合计减少 3 项、持平 7 项、增加 5 项。废料回收任务固定使用[种子 7 的自动配置](../adaptive/fixtures/fulgora-scrap.json)。0.3.5 在这组输入中增加 9 台余料组装机，面积从 22,110 增至 23,120 格。网页示例使用种子 2，指定优先制造后回收。

内置搜索和 RTX 5090 辅助搜索均通过 17 项。CUDA 后端累计采样 3,219,456 次，贡献 2,532 个经检查的局部赋值。两组均通过的结果中仅 `six-width` 改变，外框从 156 × 102 变为 156 × 101，带长从 7,135 增至 7,140，管长从 1,597 降至 1,474。未通过的三项为 `aquilo` 冷启动、`vulcanus` 冶金科技包和 `six-75` 限宽六色。最后一项在两种搜索下的欠货出口不同，分别欠 980 个化工科技包和 352 个生产科技包。

## 混合余料的制造与回收

`recovery-study` 估算所有物料可以自由交换时的分数设备下界。物理规划按各条分拣带计算可用材料。汇入同一条优先供料带时，先扣除直行带承担的需求，再按沿途剩余量选择制造配方。处理能力要覆盖额外到料。两者分别影响可用配方和终端回收机数量。

```powershell
$exe = 'target/release/factorithm.exe'
& $exe plan examples/fulgora-scrap.json --seed 13 -o output/recovery-plan.json
& $exe generate examples/fulgora-scrap.json --seed 13 -o output/recovery-layout
& $exe validate output/recovery-layout/layout.json --native --activity --warmup 1800 --seconds 600 --period auto -o output/recovery-run
python research/constraints/recovery.py output/recovery-plan.json output/recovery-run
```

[计量脚本](recovery.py)核对蓝图摘要和每台组装机的坐标、机型及配方。首个方案与最终排布可能不同，`first_plan_matches` 只比较工序、供料和设备数量。按配方汇总的回收次数包括整个工厂的同名配方。开窗和关窗时的机器、传送带及箱内库存会导致制造次数和回收次数有差异。

Factorio 2.1.28 的种子 13 样本带有 70 台专用回收机、264 台混合回收机。600 秒内，4 台组装机制造变电站 3,184 个，2 台制造离心机 109 台，4 台制造回收机 1,415 台。混合回收机分别完成 3,187、108、1,417 次对应回收。两出口各取走 144,000 个电磁科技包，期末欠货均为零。蓝图字符串 SHA-256 为 `0678946f338af749f583649be643ec3a2ec283e7038b46ae51330f9b0a3c7b3d`。

## 有限域与外部求解

生产单元的可行位置、转向和进出料面组成离散变量。每个变量有一张局部代价表。两个单元之间的矩阵记录互斥位置和条件运输代价。覆盖、走线和供电还需要在实际地图中检验。预布线返回的冲突位置用于选择要重新求解的邻域。有限域搜索的完备性只适用于当前变量和代价表。

本地命令行通过 `--solver-worker` 启用自适应布局并启动指定的可信程序。浏览器和不带该参数的命令使用 Rust 求解器。后端接收整数代价表，返回候选索引，Rust 逐一核对取值范围、硬冲突和代价，再将新增候选与内置结果合并。一个生成进程共用一个后端，重复请求的返回结果应独立于请求顺序。

```powershell
python research/constraints/verify_worker.py sat
python research/constraints/verify_worker.py cuda
factorithm generate examples/fulgora-scrap.json --solver-worker research/constraints/cuda_worker.py --progress -o output/device
```

[CP-SAT 后端](sat_worker.py)使用 Python 的 OR-Tools，单线程和确定性工作量预算。[GPU 后端](cuda_worker.py)使用与 CUDA 版本相符的 CuPy 和 NumPy。脚本由 PATH 中的 `python` 执行。测试环境分别使用 OR-Tools 9.15、CuPy 14.3 与 CUDA 13。检验脚本将 30 个小问题重复发送两次，比较可重复性、合法性和穷举最小值。该测试只检查代价表的解。

内置的冲突消解搜索使用同一组一元与二元代价表。每个问题按表的大小生成 12 至 192 条搜索轨迹，每条最多扫描 10 次。早期允许冲突，末期提高冲突代价，返回时逐条复核硬约束。候选在主要变量投影上去重，并保留不同取料面。缩小变量域、放开取料面和外部求解各自保留布线尝试，避免局部代价排位挤掉已有的连通方案。`adaptive.joint.relaxed.relax` 记录内置采样与贡献数。`adaptive.joint.improved` 指完整布局是否入选。

通信使用每行一个 JSON 对象。子进程先写出 `{"version":1,"name":"..."}`。每个请求包含 `seed`、`blocked`、`unary`、`pairs` 和 `hints`。二元关系 `[i,j,weights]` 中选项 `a,b` 对应的代价下标为 `a*len(unary[j])+b`，等于 `blocked` 表示禁止。回复形如 `{"solutions":[[0,1,0]],"sampled":128}`，索引从零开始。每个请求等待上限为 60 秒，响应小于 4 MiB。错误与超时保留原生候选。

`--progress` 的 `adaptive.joint.worker` 记录后端报告的采样数、通过核对的新增候选数、非法数和降低估算代价的子问题数。不同后端的采样单位不同。最终效果以实际蓝图和游戏取货记录为准。研究工具 `cargo run --release --example floor-model -- --survey` 逐行接收 `{"job":{...},"trial":0,"count":4}`，输出生产单元可选姿态、局部布局、端点、预布线冲突和插件塔覆盖。

## 分拣供料对照

`recovery_sweep.py` 固定原始任务与种子，改变 `surplus_strategy`，逐项调用 `plan`、`generate` 和 `validate`。每个进程使用独立的游戏测试目录。生成失败的项目保留错误信息，测试进程异常或缺少测量文件时终止统计。

```powershell
python research/constraints/recovery_sweep.py examples/fulgora-scrap.json output/recovery-pairs --exe target/release/factorithm.exe --seeds (1..14) --workers 3
```

`manifest.json` 记录可执行文件的摘要和测试条件。每项保留公开输入、求解进度、预排方案、蓝图、游戏记录和计数。汇总中的 `passed` 只要求游戏交付通过，`delivered_with_planned_manufacturing` 还要求预排方案与实际工序、供料、回收机数量一致，且每台余料组装机在测量窗口内至少完成一次制造。

提交 `fa322cf`，Factorio 2.1.28，每个种子一轮，预热 1,800 秒，测量 600 秒。下表包含全部 42 项。

| 余料策略 | 布线成功 | 取货达标 | 达标且制造方案全部开工并匹配 |
| --- | --- | --- | --- |
| direct | 12/14 | 10/14 | 无制造工序 |
| auto | 14/14 | 12/14 | 9/14 |
| manufacture | 11/14 | 9/14 | 9/14 |

种子 2、3、5、6、9、10、14 同时满足直接回收达标、自动方案达标且制造计划匹配。七对的混合回收机均从 284 台减至 264 台，专用回收机均为 70 台。自动方案使用 10 台余料组装机。自动减直接的面积差中位数为 0，管带长度差中位数为 −12，七对长度差合计为 +25。种子 5 的自动蓝图摘要为 `c7f4f226c2b658d783b8a9bef60d9ecdbb4d6b68abc71868676af029e51f4106`。两组均取满 288,000 个电磁科技包，面积均为 23,220，管带长度分别为 10,288 和 10,416。种子 1、7、11 的自动方案交货达标，采用了不同的分拣组合，存在未开工的组装机。
