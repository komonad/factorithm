# 安装与入门

设基地可以持续供应熔融铁、熔融铜和常用原料，目标是每分钟各交付 7,200 个红瓶和绿瓶。可以先核算原料，再看机器和线路是否排得下，最后在游戏里检查交付。前两步都可以在[浏览器](web.md)里完成。下面的命令在仓库根目录运行。

## 安装命令行程序

安装稳定版 Rust 和 Cargo。Windows 上使用 MSVC 工具链时需要安装对应的 C++ 生成工具。Linux 和 macOS 使用系统链接器。

```sh
cargo install --locked --path . --bin factorithm
factorithm --version
```

Cargo 默认把程序安装到用户目录下的 `.cargo/bin`。也可以直接用 `cargo run --locked --release --bin factorithm --` 代替下文中的 `factorithm`。

## 物料计划

```sh
factorithm plan examples/duo.json -o output/plan
```

[示例](../examples/duo.json)用 `per_min` 写入两种需求。每种每分钟 7,200 件，对应每秒 120 件。查看 `output/plan/plan.json` 中的 `inputs_s` 和 `processes`，核对外供量、配方和设备。如果基地提供铁板和铜板，可以把 `raw` 改为 `["iron-plate", "copper-plate"]` 后重新计算。这个列表定义了工厂和基地的供料边界。

## 蓝图生成

```sh
factorithm generate examples/duo.json -o output/duo
```

程序尝试不同的生产单元、排布和走线，按配置中的目标选择一张图。复制 `output/duo/construction.txt` 的全部内容即可导入常规存档。按蓝图说明连接左侧原料、右侧出口和外部电网。`blueprint.txt` 保留沙盒供料和计量接口，供原生试产使用。离线求解会检查空间、供电、塔覆盖和物料供给等约束。机器实际何时出货，还取决于爪子转动、带上空位以及两侧车道的分配。

| 要检查的内容 | 文件与字段 |
| --- | --- |
| 生产目标、原料范围、搜索预算 | `job.json` |
| 本体尺寸和占地率 | `layout.json` 的 `metrics.depth`、`metrics.interface_width`、`metrics.occupancy` |
| 生产建筑占地格数和占地率 | `metrics.machine_tiles`、`metrics.machine_occupancy` |
| 每种工序需要多少台机器、理论产能和负载 | `layout.json` 的 `loads` |
| 选中的生产组织和排布参数 | 共享布局输出的 `replay.json`，可直接交给 `generate` |

## 游戏内交付测试

游戏测试使用 Factorio 2.1、太空时代、`EditorExtensions_2.6.1.zip` 和 `flib_0.17.2.zip`。用 `factorithm doctor` 检查安装位置。自动发现失败时，将 `FACTORIO_EXE` 指向可执行文件，`FACTORIO_DATA` 指向含 `base/info.json` 的目录，`FACTORIO_MODS` 指向存放两个模组压缩包的目录。

```sh
factorithm validate output/duo --native --warmup 120 --seconds 70 --period 1 -o output/check
factorithm audit output/check
```

第一条命令在独立存档中导入蓝图，预热 120 个游戏秒，再按目标速率取货 70 秒。两条出口各应交付 8,400 瓶。第二条命令核对测量文件和对应的蓝图。运行文件放在 `.work/fbg/` 下，可用 `FBG_HOME` 更改根目录。

查看 `output/check/measurement.json` 的 `passed` 及 `cases[].outputs`。有欠货时，先看是哪种产品从哪个周期开始缺货，再沿生产链查看 `machines` 中的 `states` 和 `lacking`。例如装配机一直在等齿轮，就要检查齿轮供应、抓取点和上游出口。一直显示成品满仓的上游机器则值得检查出货路径。

要让求解器对候选依次试产，可以把生成和验证合并。每个候选和基于测量结果的修复都会占用一次实测名额。

```sh
factorithm generate examples/duo.json --verify --native --candidates 3 -o output/verified
```

命令返回 0 表示成功，1 表示参数、求解或运行错误，2 表示实测未达到判据。保留输出目录可以复查每次观察。换用新目录可以避免混淆不同批次的文件。

## 相关文档

- [配置速查](configuration.md)说明如何给不同配方设置可选工厂和插件，如何限制接口边长，以及如何权衡面积和造价。
- [实测判据与命令](runtime.md)给出限速取货、逐秒测量、重复计时和归档复核的方法。
- [示例目录](../examples/README.md)收录流体、供暖、六色科技包和其他工厂。
