# 生产区重排实验

## 重跑

从仓库根目录运行。原生程序与 `floor-model` 须来自同一提交。实验环境使用 Python 3.12、NumPy、CuPy 14.3 和 CUDA 13，GPU 需要支持 NVRTC。游戏校验依赖 [Factorio 和 Editor Extensions](../../docs/getting-started.md)。

```powershell
cargo build --locked --release --bin factorithm --example floor-model
python research/density/search.py --case six-75 --attempts 1 --exe target/release/factorithm.exe --model target/release/examples/floor-model.exe --run output/density/six75 --samples 1048576 --keep 144 --top 6 --generations 2 --workers 5 --rank compact --verify
```

`--case` 从 [任务清单](tasks.json) 读取样例、种子和默认轮数。也可以用 `--input` 传入可独立求解的单厂配置。初次搜索需要生成可回放的分带或序列布局。工艺与研究等级由输入确定。`--attempts` 控制初始排布预算，后续每代按 `--samples` 组合位移，向原生程序提交最多 `--keep` 次预检，再对最多 `--top` 个候选完整布线。每代可以用 `--shrink X Y` 收紧右边和下边。

`--rank` 控制各代之间的选择，默认最小化占地与物流用量之和。原生程序内部仍按输入中的目标与容差选择。启用 `--verify` 时，按排名依次在游戏里校验，只有通过校验且窗口结束时没有欠货的候选可以进入下一代。没有改进时停止。未启用校验的结果只说明几何与静态检查通过。

## 生产建筑占地率

原生与浏览器求解器使用相同的 `machine_occupancy` 目标。它按生产建筑的实际占地格数除以主体外框面积排序。对无塔联合布局，求解器同时移动多个生产区，预计算每对生产区在各相对位移上的碰撞和接口占用，再用短程布线比较候选的冲突数。完整布线和约束检查通过后才参与最终排序。

后续轮次会保留能够布通的平移方案，与行距、裁边等调整分别推进。每次平移以当前布局为基准，回放记录把同一生产区的位移累加到初始坐标。使用[火箭三件套](../../examples/rocket-90.json)的种子 4，分别设置 1、2、3 轮，三个结果是 114 × 36、115 × 35、114 × 35。三张图均有 1,565 格生产建筑，占地率为 38.13%、38.88%、39.22%。第二轮带长 1,247 格，第三轮为 1,287 格。

[五组对照](footprint.csv)在同一组原料、设备、种子和 5 轮预算下，分别选择面积和生产建筑占地率。目标会影响候选的生成，每轮计算量也会不同。测试使用 Factorio 2.1.28，预热 1,800 秒，每 4 秒取货一次，测量 1,200 秒。占地率单独衡量生产建筑的密度。蓝紫科技的最大空矩形从 108 格增至 360 格，红蓝电路的带长从 2,540 格增至 2,637 格。

```powershell
$cases = 'rocket-90','rocket-45','science-four-120','circuits-180','science-blue-purple-90'
foreach ($goal in 'area','machine_occupancy') {
    foreach ($action in 'generate','validate') {
        python research/density/run.py $action "output/density/$goal" --exe target/release/factorithm.exe --cases $cases --objective $goal --seconds 1200 --period 4 --workers 5 --threads 2
    }
}
python research/density/compare.py --pair "火箭三件套" output/density/area/rocket-90/layout.json output/density/machine_occupancy/rocket-90/layout.json --labels "最小面积" "生产建筑占地率" -o output/density/rocket.html
```

### 蓝紫科技的取货边界

在单独的运行目录中使用 `--cases science-blue-purple-90 --objective machine_occupancy --seed 12`，其余参数同上。130 × 34 格的解占地率 33.19%，通过静态检查，实测取到 1,800 个蓝瓶和 1,763 个紫瓶。紫瓶峰值欠货 46 个，窗口结束时欠 37 个。运行记录中，电炉和产能插件生产均出现红板短缺。保留设备和需求，改用种子 6 后，88 × 53 格的解占地率 31.45%，两种科技包各取足 1,800 个，峰值欠货为零。

## CUDA 联合位移

`--relax` 从原生解的实际生产区坐标出发。每个 CUDA 线程维护一套完整位移，按轮次改变更新顺序，允许中间步骤发生重叠。预计算表包含实体、保留格、进出口接近格和流体接口附近的空间。一次可处理 2 至 32 个生产区，各区沿每个轴最多平移 11 格。几何筛选通过后，`floor-model --probe` 对每组位移重新安装供料网络并估计布线冲突。完整布线、供电和产能检查仍由原生求解器完成。网页无需 CUDA。

```powershell
python research/density/search.py --input examples/rocket-90.json --attempts 1 --exe target/release/factorithm.exe --model target/release/examples/floor-model.exe --run output/density/rocket-relax --rank machine_occupancy --relax --samples 1048576 --shrink 1 1 --keep 168 --top 16 --workers 7 --generations 1 --verify
$env:FACTORITHM_CUDA_TEST = '1'
python -m unittest discover -s research/density
```

火箭三件套每种每分钟 90 件。基准解为 114 × 36 格，1,565 格生产建筑。上述任务在 RTX 5090 上有 1,032,785 个样本通过占用检查，168 个进入预检，16 个尝试完整布线，2 个生成蓝图。实测胜者为 114 × 35 格，占地率 39.22%，带长 1,239 格，管长 875 格。蓝图 SHA-256 为 `284946d563d76aa7b7cd00b3fd390601a705dd6f3e31a0c65f3d411638854844`。裁边发生在布线前，最终外框还会受到接口位置和边缘清理的影响。

把起点改为原生第 3 轮，用 `--attempts 3 --shrink 1 0 --keep 220` 替换对应参数并使用新的 `--run` 目录，得到 113 × 35 格，占地率 39.57%，带长 1,336 格，管长 929 格。蓝图 SHA-256 为 `742daab7efe3ec2e810fde097192c85e6ed958b8caedd0a74ca84f609e0c801d`。两张图在 1,200 秒内每种取足 1,800 件，峰值欠货为零。各自的搜索只覆盖给定生产区划分和位移范围。

## 数据与边界

- `experiment.json` 记录初始公开配置、预算、二进制和评估代码的摘要。原生搜索输出在 `initial`，每代的模型、提案与预检结果在 `geometry`。
- `selection.json` 保存各代候选、失败原因和胜者。每个布线目录保留完整输入、成品、求解日志和可回放参数。实测目录按布局、校验程序和计时设置缓存。校验过的布局在 `delivery.json` 中关联缓存键。
- 生产区的坐标以排布器给出的原点为准。`floor.refit` 记录相对位移、裁边量和原生产区编号。重排之后重新分配入口、出口和分支。已有布线只参与估价。
- GPU 枚举刚性单元的落点、交换和三方置换，检验实体及接入格占用。固体按端点间距估价，液体按各管网端口间的曼哈顿最小生成树估价。CPU 独立复算入选提案的占用和长度变化，再重建供料关系、塔覆盖及布线。估价不保证可布通。共享管段、地下层冲突和流量竞争仍会改变最终排序。
- `measure.py` 从几何独立复核带管跨度、机器排、塔排和机械臂排的平方分。使用 `--reference` 时，额外统计占地、带长、管长和转运设备分别超出参照的格数，避免一个子项的节省掩盖另一个子项的增长。不同科技和输入配置之间只能做几何比较。
- `replay.py` 检查单个胜者回放。复查完整搜索时使用新的 `--run` 目录，以初始配置和预算重新运行 `search.py`，对照各代候选和蓝图摘要。

## 其他探针

`run.py` 对同一组公开配置做批量生成和校验。`size.py` 只对可等价重建的生产排增减一台机器并估计造价。`probe.py` 枚举直插关系，`route.py` 对指定配置或预检清单执行完整布线。`networks.py` 按物理连通分量统计带长与端点跨度，忽略速率和车道，不能单独判定替代线路可行。

## 六色科技包的连续生产排

[测量记录](six-lines.csv)按配置和蓝图 SHA-256 区分不同版本的结果。每种科技包目标为每分钟 14,400 个。Factorio 2.1.25 预热 1,800 秒，每秒取货一次，测量 600 秒。版本比较使用相应 Git 标签下的示例和求解器。

- `science-legendary-width` 使用种子 49 和 12 轮自适应搜索。接口宽度上限为 122 格。0.3.1 把蓝瓶的两排各 17 台合为一排 34 台。连续塔排最长 32 座，至少 8 座连排的塔占 27.1%。传送带缩短 515 格，管道缩短 90 格，分流器增加 8 个。
- `science-75-legendary` 和 `science-lines` 使用相同的 222 × 75 上限和种子 38。0.3.1 的面积优先与整齐度优先方案均为 222 × 71。整齐度优先方案的蓝瓶排从 14 台延长至 28 台，物流用量多 463 格。
- `six-lines` 从[均衡配置](jobs/six-lines.json)启动原生搜索，再由 CUDA 提议移动生产组。原生程序与模型快照使用提交 `4f285bd`，脚本和任务清单使用 0.3.1。第一代的 `round01-p0158` 得到 29 座连续插件塔。第二代未改善整齐度。GPU 搜索独立于网页生成器。

```powershell
python research/density/search.py --case six-lines --exe target/release/factorithm.exe --model target/release/examples/floor-model.exe --run output/density/lines --attempts 1 --samples 1048576 --keep 180 --top 6 --generations 2 --workers 4 --rank alignment --verify
python research/density/compare.py --pair "双车道长排" dist/web/examples/science-75-legendary.json dist/web/examples/science-lines.json -o output/density/compare.html
```

`compare.py` 内嵌网页预览器和两张蓝图，可叠加图层、同步缩放或按产品分别定位。每组蓝图必须有相同的产量和科技等级。没有关联的取货记录时只展示几何比较。

`long_beacon_share` 是处于至少 8 座连续横排或竖排中的插件塔比例，交叉点只计一次。`beacon_axis_share` 是随机选两座不同插件塔、中心位于同一行或同一列的两种概率中较大的一项，允许中间有空隙。前者反映连续性，后者反映整体对齐。两项都不参与候选排序。

### 带覆盖约束的分组平移

`bands.py` 需要 OR-Tools 9.15。它在一个轴上同时平移生产组，按列约束实体间距，估计接口连线长度。`--protect` 将预估塔排一同纳入模型，并限制塔与受益机器的相对位移。报告中的可行性只反映布线前的覆盖估计，仍需完整布线和游戏测量。CP-SAT 的时间预算会影响找到的候选，报告中保存具体位移用于回放。

```powershell
python research/density/bands.py output/density/lines/initial/replay.json --exe target/release/examples/floor-model.exe --output output/density/bands --workers 4 --radius 2 5 --clearance 0 1 --price 1 4 12 --budget 0.8 --protect
python research/density/route.py output/density/bands/report.json --exe target/release/factorithm.exe --run output/density/bands-routed --workers 4 --top 6
```

### 合流与出口联合搜索

`outlets.py` 对已经完成供料和生产区布置的蓝图重排出货。输入为同目录下的 `input.json` 和 `layout.json`。研究程序仅处理向右出货、两个相向分支汇入同一物料的绿带。它沿预览图回溯到不可移动的端点，固定机器、机械臂接触点、供电和电路。一个状态包含带子所在格与出带方向。地上带占一个表面格，地下带占两端以及相应方向的地下区间。

CUDA 计算从各分支出发和从各可用出口反向出发的最短距离，按两个入口方向、合流格、共享主干和出口行组合计价。只有能推断上游单侧落料的分支可以直行受侧载。自交路径在冲突处分别禁用一种走法后重算。CPU 从各产品的候选树中选择资源互斥的组合。评分每格 10、每次转向 5、每对地下带 2。搜索只保留部分低价树并限制分支数，不提供全局最优性证明。

[测量记录](outlet-runs.csv)使用基础生成器 `4522a3b`，三个示例均为每色 14,400 个/分。59 格、75 格、整齐度优先的基础进深为 254、216、222，目标进深为 253、215、222。统一使用 16 轮预算和 7 格支路余量。三张图的带长分别减少 192、101、191 格。整齐度优先方案中，能容纳 4 × 4 方块的空地从 80 格增至 239 格。GPU 布线和基础生成器是两个独立步骤。

`--reserve` 限制无法证明任一分支只用单车道时的合流位置。两端到合流点的曼哈顿距离下限取该值和原有较短支路长度的最小值。余量为零的 59 格对照组带长为 7,385，但 600 秒内少取了 4 个生产科技包。余量为 7 时带长为 7,390，按固定速率取满六种科技包。这两个观测值只适用于表中的布局和测量窗口。

重跑使用 Python 3.12、NumPy 2.5.5、CuPy 14.3.0（CUDA 13）和 RTX 5090。以下示例使用 Windows PowerShell，每次指定新输出目录。其他两组直接复制对应示例，保留 1 轮，调整 `--depth`。

```powershell
cargo build --locked --release --bin factorithm --example floor-model
$root = 'output/outlet-study'
New-Item -ItemType Directory "$root/base" -Force
$job = Get-Content -Raw examples/science-legendary.json | ConvertFrom-Json
$job.attempts = 2
$job | ConvertTo-Json -Depth 32 | Set-Content -Encoding utf8NoBOM "$root/base/input.json"
target/release/factorithm.exe generate "$root/base/input.json" --threads 2 -o "$root/base"
python research/density/outlets.py --source "$root/base" --model target/release/examples/floor-model.exe --depth 253 --passes 16 --reserve 7 --out "$root/gpu"
target/release/factorithm.exe validate "$root/gpu/layout.json" --native --job outlets --warmup 1800 --seconds 600 --period 1 -o "$root/game"
```

`routes.json` 保存基础蓝图摘要、搜索预算、各轮松弛步数和选中路线。组合计数包括不同轮次中重复计价的坐标，不等于独立蓝图数。使用 `--replay "$root/gpu/routes.json"` 和新的 `--out` 可在没有 GPU 的机器上重建所选路线。重建器检查两个来源、接触点、连通性、地下带配对和输出计量带。交付能力以对应蓝图的游戏实测为准。设置 `FACTORITHM_CUDA_TEST=1` 后运行 `python research/density/test_outlets.py` 可将小图上所有合流点和出口的 GPU 计价与 Dijkstra 逐项核对。
