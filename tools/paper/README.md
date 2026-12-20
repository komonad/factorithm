# 论文构建与实验复现

[中文 PDF](https://factorithm.pages.dev/paper/factorithm.pdf) · [English PDF](https://factorithm.pages.dev/paper/factorithm-en.pdf)

[Pages 工作流](../../.github/workflows/pages.yml)从 Typst 源文件构建两版论文，核对附件后与网页一同发布。Ubuntu 构建使用 Noto Serif CJK SC、TeX Gyre Termes 和 TeX Gyre Pagella。PDF 生成在 `output/pdf/`。

以下命令从仓库根目录运行。编译论文和复算已归档的时间数据都可以离线完成。生成新方案和在游戏中重测需要另行安装[项目依赖](../../docs/getting-started.md)。

## 编译中英文论文

[中文主文件](../../docs/paper/main.typ)和[英文主文件](../../docs/paper/main-en.typ)分别加载 [sections](../../docs/paper/sections/) 和 [en](../../docs/paper/en/) 下的 Typst 原稿。两版共用[文献记录](../../docs/paper/references.bib)、[数据表](../../docs/paper/results.typ)与[实验附件](../../docs/figures/)。

使用 Python 3.12 及以上版本，安装固定版本的 Typst 编译器绑定。编译脚本核对 Compact 交换串、中文字体、编译诊断和编号对象的标签。任何一项失败都会中止该版输出。

```sh
python -m pip install -r tools/paper/requirements.txt
python tools/paper/build.py --lang both
```

- `--lang zh` 为默认值，生成 `output/pdf/factorithm.pdf`。`--lang en` 生成 `output/pdf/factorithm-en.pdf`。单独编译一种语言时可用 `--out` 指定输出文件。
- 中文正文使用宋体，摘要横跨两栏。西文和数字优先使用 Times New Roman，其次是 TeX Gyre Termes 和 Liberation Serif。`--font-path` 可以重复指定字体目录。程序依次查找 Noto Serif SC Static、Noto Serif CJK SC、Source Han Serif SC、Noto Serif SC、Songti SC 与 SimSun。建议使用同一字体的常规和粗体静态文件。
- 英文正文按 Palatino Linotype、TeX Gyre Pagella、Book Antiqua 的顺序选字。两种语言都可回退到 Libertinus Serif。等宽字体为 DejaVu Sans Mono，数学字体为本地的 [Libertinus Math](../../docs/paper/fonts/LibertinusMath-Regular.otf)。数学字体来自 [CTAN 的 Libertinus 7.051 发行包](https://ctan.org/pkg/libertinus-fonts)，按 [SIL Open Font License 1.1](../../docs/paper/fonts/OFL.txt) 分发。图内文字使用无衬线字体，英文版需要 Arial、Liberation Sans 或 Noto Sans 之一。
- `SOURCE_DATE_EPOCH` 控制生成时间，默认为 0。复现分页还需要相同的字体文件、Typst 版本和图表。

[场地限制与混带取料实验](../../docs/figures/paper-adaptive.json)中的 `jobs` 保存三种尺寸约束、公开配置和蓝图摘要，`runs` 保存按出口统计的交付、缓存净变化和期末欠量。在 0.3.0 中使用 `factorithm generate` 运行 `config`，对去掉首尾空白的交换串计算 SHA-256。单爪对照和一小时试产的复现命令见[自适应排布实验](../../research/adaptive/README.md#混带取料与支路竞争)。

也可以用 Typst 0.15 系列命令行程序直接编译。下面的中文命令假定系统已安装 Noto Serif SC，有其他中文字体时相应修改 `serif` 的值。命令行编译跳过 Python 脚本的数据和版式检查。

```sh
typst compile --root . --font-path docs/paper/fonts --input "serif=Noto Serif SC" docs/paper/main.typ
typst compile --root . --font-path docs/paper/fonts docs/paper/main-en.typ
```

发布前可用 Poppler 的 `pdfinfo` 确认页数，用 `pdfdetach -list` 核对附件，再用 `pdftoppm -scale-to 1400 -png output/pdf/factorithm.pdf page` 逐页查看公式、表头、图题和参考文献。

## 从需求求解

下列命令比较钢材任务的固定工艺、连续规划和整数规划结果，再读取双产品与六产品的材料计划。

```bash
factorithm plan examples/steel.json --planner fixed --objective inputs
factorithm plan examples/steel.json --planner auto --objective inputs
factorithm plan examples/steel.json --planner auto --objective cost
factorithm plan examples/steel.json --planner milp --objective inputs
factorithm plan examples/steel.json --planner milp --objective cost
factorithm plan examples/duo.json
factorithm plan examples/science.json
```

本地程序和网页调用同一 Rust 求解器。以下命令在独立目录内保存配置、布局和交换串。加 `--verify` 可用本地游戏对候选布局取货验收，环境要求见[运行测量](../../docs/runtime.md)。

```sh
cargo run --release --bin factorithm -- generate examples/duo.json -o output/duo
cargo run --release --bin factorithm -- generate examples/mixed-supply.json -o output/copper
cargo run --release --bin factorithm -- generate examples/science-compact.json -o output/science
cargo run --release --bin factorithm -- generate examples/aquilo.json -o output/aquilo
```

论文中的布局来自多次搜索。种子、时限或求解器版本不同，搜索可能选择不同的候选。复测同一设计时，先将去掉首尾空白的交换串与归档记录比较，确保布局和测点均相同。

## 双机回收实验

在已安装游戏与测量依赖的环境中运行以下命令。实验在同一场景中放置 144 对回收机，运行 7,200 个游戏刻，每 1,800 刻记录一组累计读数。

```sh
cargo test --locked --lib validation::tests::recycler_pair_experiment -- --ignored --exact
```

[场景脚本](../../engine/validation/lua/recycler_pairs.lua)将结果写入 `.work/fbg/recycler-pairs/script-output/results.json`，每个对象对应[原始记录](../../docs/figures/paper-recycler-pairs.csv)的一行。按进料、抓取上限、布局和副本号配对。比较第 60 秒和第 120 秒的 `withdrawn`、`a`、`b` 三个累计数，三者均无增长时计为停滞。`a_out`、`b_out` 与 `bins` 为采样时的出料槽与箱内件数。

## 复现固定预算搜索与逐口取货

论文的发布版实验以[含实验入口的 `0.2.0-beta.2` 求解器](https://github.com/komonad/factorithm/tree/4836f8deedb501e4e00ed0d8d10fdd671f06c19d)、[19 份配置](../../docs/figures/paper-search-jobs.json)和游戏 2.1.25 为基准。使用同一版本的生成器和[网页构建产物](../../docs/web.md)，在仓库根目录执行以下命令。该版本的命令行程序名为 `fbg`。原生测量需要本地游戏，`--jobs` 控制并行测量数。

```sh
cargo test --release --locked --lib search::study::paired_circuit_search -- --ignored --exact
python tools/paper/search.py feedback --fbg target/release/fbg --jobs 3
node tools/check-search.mjs
python tools/paper/search.py examples --fbg target/release/fbg --jobs 3
```

第一项实验用 64 个种子分别运行独立搜索、等构建次数的独立搜索和带反馈的搜索，按蓝图串 SHA-256 对结果去重。第二项实验从公开配置重跑网页求解器，再按每份配置的预热时间、取货周期和窗口核对各出口。省略 `--fbg` 可复用 `target/paper/measurements/<SHA-256>/` 中的测量结果。表格写入 `target/paper/`，可与 `docs/figures/` 中的同名文件比较。

```sh
cargo run --release --locked --example paper-figures -- target/paper/circuits-independent.txt target/paper/paper-independent.svg --overview
cargo run --release --locked --example paper-figures -- target/paper/circuits-feedback.txt target/paper/paper-feedback.svg --overview
cargo run --release --locked --example paper-figures -- docs/examples/science-legendary.txt target/paper/paper-release-59.svg --overview
```

## 从归档数据绘图

直接使用已归档的观测时，运行下列命令即可核对示例时间偏移并从交换串和观测表生成中英文矢量图。

```sh
python tools/paper/discharge.py
cargo run --release --example paper-figures
```

## 早期实验环境

[archive/python](https://github.com/komonad/factorithm/tree/archive/python) 保存 Python 生成器、原生辅助程序、采样夹具和配对计时工具。以下实验在该分支的独立副本中运行。安装需要 Python 3.12 或更高版本以及 Rust。复测游戏内行为还需要本地 Factorio 和相应模组。

```sh
git clone --single-branch --branch archive/python https://github.com/komonad/factorithm.git fbg-python
cd fbg-python
python -m venv .venv
```

在 Windows PowerShell 中执行 `.venv\Scripts\Activate.ps1`，在 Linux 或 macOS 中执行 `. .venv/bin/activate`，然后安装依赖。

```sh
python -m pip install -e .
cargo build --release --bin anneal --bin router
```

### 复测固定布局

`paper-duo-designs.csv` 保存 D00、D01、D10 和 D11 的交换串及测点。下列命令跳过结构搜索，重新运行单厂和阵列试验。输出依次为方案名、机自和物流科技包单厂缺额秒数，以及两种产品合计的阵列缺额观测数。

```bash
python -m tools.paper.replay duo
```

归档结果为 `D00 [6, 9] 992`、`D01 [6, 0] 480`、`D10 [0, 9] 512` 和 `D11 [0, 0] 0`。该试验只用于复测产量。图中逐刻观测可用下列两条命令重新采集。第一条将八份逐刻记录和汇总表写入 `output/discharge/`，第二条从追踪记录提取示例并更新 `docs/figures/paper-discharge-example.csv`。

```sh
python -m fbg.benchmarks.discharge
python tools/paper/discharge.py --traces output/discharge
```

### 从配对观测复算更新用时

这两条命令读取归档的进程级数据，无须启动游戏。第一条处理十份生成方案，第二条处理包含人工设计的四份方案。每份档案均包含 48 对同存档对照。

```bash
python -m tools.paper.replay timing
python -m tools.paper.replay timing docs/figures/paper-reference-timing.csv
```

`median_ms` 以毫秒/游戏刻计，`comparisons` 给出区组配对差值和区间。两次实验的 `median_noise_pct` 与 `noise_pct` 分别为 3.14% 与 15.44%、4.62% 与 19.67%。对应的出口复测记录位于 `paper-output.csv` 和 `paper-reference-output.csv`。
