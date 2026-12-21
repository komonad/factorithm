# 生产区重排实验

## 重跑

从仓库根目录运行。原生程序与 `floor-model` 须来自同一提交。实验环境使用 Python 3.12、NumPy、CuPy 14.3 和 CUDA 13，GPU 需要支持 NVRTC。游戏校验依赖 [Factorio 和 Editor Extensions](../../docs/getting-started.md)。

```powershell
cargo build --locked --release --bin factorithm --example floor-model
python research/density/search.py --case six-75 --attempts 1 --exe target/release/factorithm.exe --model target/release/examples/floor-model.exe --run output/density/six75 --samples 1048576 --keep 144 --top 6 --generations 2 --workers 5 --rank compact --verify
```

`--case` 从 [任务清单](tasks.json) 读取样例、种子和默认轮数。也可以用 `--input` 传入可独立求解的单厂配置。初次搜索需要生成可回放的分带或序列布局。工艺与研究等级由输入确定。`--attempts` 控制初始排布预算，后续每代按 `--samples` 组合位移，向原生程序提交最多 `--keep` 次预检，再对最多 `--top` 个候选完整布线。每代可以用 `--shrink X Y` 收紧右边和下边。

`--rank` 控制各代之间的选择，默认最小化占地与物流用量之和。原生程序内部仍按输入中的目标与容差选择。启用 `--verify` 时，按排名依次在游戏里校验，只有通过校验且窗口结束时没有欠货的候选可以进入下一代。没有改进时停止。未启用校验的结果只说明几何与静态检查通过。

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
