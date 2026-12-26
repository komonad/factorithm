# 布局搜索对照

## 固定输入

[constraints](../adaptive/cases.json) 包含 20 个单厂任务。每项指定用例、轮数、种子、进深和接口边长，最后一列覆盖示例文件中的公开配置。用例包括单道冶炼、多工序直插、多出口、不同品质、回收、外星环境、平台以及六种科技包。目标函数沿用各任务的设置。基线为 `267b6d73945ef31f63dfaf67b7542bc01c42491c`，两组都使用 `placement: adaptive`，无内部回放参数。

从各次提交分别构建可执行文件，保存到独立路径。使用同一份任务清单和同一版本的游戏验证器。比较时同时报告完整布线和游戏交付，生成失败的项目仍计入总数。

```powershell
cargo build --locked --release --bin factorithm
python research/adaptive/bench.py generate constraints output/constraints/base --exe output/constraints/base.exe --adaptive --threads 1 --workers 5
python research/adaptive/bench.py validate constraints output/constraints/base --exe output/constraints/base.exe --cache output/constraints/measure
```

生成器对每个任务单独计时，工作进程数影响墙钟时间。相同轮数用于复现选择顺序，不保证计算量相同。每项的 `input.json`、`search.log`、`score.json` 记录输入、逐轮结果与汇总，成功时还生成 `layout.json` 和 `blueprint.txt`。验证步骤用原生游戏按固定速率取货，观测 600 秒，按出口最小整数取货周期的公倍数检查累计需求。测量缓存以验证器、测试条件与布局内容的摘要为键。交付记录绑定蓝图 SHA-256。

## 读数

面积采用不含外部测试设备的包围盒。生产建筑占地率只计生产建筑，不能用插满电杆或插件塔提高分数。另记含地下跨度的带长和管长、回折、转弯、直插数和建造成本。比较交付时保留测量窗口内峰值欠货、期末欠货和每个出口的取货量。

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
