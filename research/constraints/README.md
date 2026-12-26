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

面积采用不含外部测试设备的包围盒。生产建筑占地率只计生产建筑，不能用插满电杆或插件塔提高分数。另记可容纳 4×4 建筑的空地并集、最大空矩形、含地下跨度的带长和管长、回折、转弯、直插数和建造成本。比较交付时保留测量窗口内峰值欠货、期末欠货和每个出口的取货量。
