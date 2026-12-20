#import "../template.typ": section, formula

= 蓝图与实验数据 <sec:replication>

== 六产品工厂的导入与运行 <sec:import>

#ref(<fig:compact>)中的 Compact 工厂每分钟交付机自、物流、军备、化工、生产和效能科技包各 14,400 件。交换串见#link("https://gist.github.com/komonad/3984f7f1a3d9a670b922611f96785047")[公开存档]和 PDF 附件 `compact.txt`。游戏快捷栏的“导入字符串”功能接收从字符 `0` 开始的完整一行。

#block(text(size: 6.6pt, "gist.github.com/komonad/3984f7f1a3d9a670b922611f96785047"))

运行环境采用#section(<sec:protocol>)的扩展和#section(<sec:scope>)的研究等级。布局含接口共 $216 times 78$ 格，持续外接电源。左侧三条煤带、九条石矿带和四个流体口连续供料，右侧六口自由卸货。

#ref(<tab:narrow>)的三份蓝图依次为 `science-narrow.txt`、`science-61.txt` 和 `science-compact.txt`。含接口尺寸依次为 $237 times 70$、$284 times 61$、$277 times 59$ 格。`paper-narrow-plan.csv` 列出单次用料、产出与运行频率，`paper-narrow.csv` 给出实体清单和面积。`paper-narrow-series.csv` 的秒序号从 1 开始，前 960 秒为预热。`open` 为排空时的到货量，`inbound`、`taken`、`stock` 分别为按需运行时的到货量、取货量和期末收货库存。两种条件分别运行。

== 固定轮数任务与布线反馈 <sec:reproduce>

`paper-search-jobs.json` 按任务名保存#section(<sec:release>)的完整输入。取出一个对象作为任务文件，使用#link("https://github.com/komonad/factorithm/tree/d329ca25cbc1effb7aa11b37a1d48d40b9ec0bdc")[版本 0.2.0-beta.2 的生成器]执行 `fbg generate`。交换串去除首尾空白后计算 SHA-256。`paper-search.csv` 中的 `trial` 从零计数。`paper-search-ports.csv` 按出口记录测量时长、到货和实取。`science-75` 的分排搜索使用 39,560 次退火迭代，保留的边界与转弯代价参数均在任务文件中。

`paper-adaptive.json` 保存#section(<sec:adaptive>)的三份任务、蓝图摘要和六次取货记录。`factorithm generate` 的输入为各任务的 `config`。取料对照只改动进深受限方案中位于 $(47.5, 14.5)$ 的集装机械臂。

`paper-feedback.csv` 给出#section(<sec:paired>)的逐种子结果。`independent` 关闭轮间反馈，`matched` 追加独立构造，`feedback` 使用默认反馈。`builds` 计搜索阶段的候选构造次数。按交换串摘要连接 `paper-feedback-delivery.csv`，同一蓝图的不同种子共用一份交付观测。

== 整厂任务与独立试验 <sec:tasks-data>

`paper-generator-discharge.csv` 保留 Q03 首轮布局及五项对照。用两列抓取上限和预热秒数区分试验。缺铜缆和电路板的机器刻在三个出口行中各重复一次。

附件以 `paper-generator-` 为共同前缀。`tasks.csv` 的每分钟需求除以 60 得#ref(<tab:generator-sealed>)中的速率。`inputs.csv`、`trials.csv` 记录首轮配置和结果。`demand.csv`、`blocks.csv` 记录复测条件与两方流量，后者的交付量无后缀时对应 SeezoCode 预热 120 秒，带 `_960` 时对应两方预热 960 秒。

`periods.csv` 逐口记录每秒实取量 `withdrawn`，120 秒合计见#ref(<tab:block-results>)。`due_gap` 为截至当秒的整数配额减去累计实取量。各口末秒缺额之和即期末欠货量。

按 `paper-controlled.csv` 的 `row_loads` 和 `calibrate` 分组，可复算#ref(<tab:controlled>)。每组两行对应同一蓝图的两次预热。各产品的取货量之和为 `total_withdrawn`。同一刻若有两个出口欠货，`total_late_port_ticks` 增加 2。

`paper-holdout.csv` 按任务、预热时长和出口记录#section(<sec:holdout>)的四项试验。`config` 是该题的完整输入。逐秒将累计需求 `quota_series` 减去累计实取量 `withdrawn_series_cumulative`，所得差值的最大值为 `due_gap_max_s`，末值为 `end_debt`。按刻统计的 `max_debt` 还包括两次采样之间的欠货峰值。`late_ticks` 统计该口有欠货的刻数。

== 双产品出料对照 <sec:replay>

`paper-duo-designs.csv` 保存四份交换串和测点。每个出口的目标为每秒 120 件。预热 120 秒后，单厂观测 70 秒，另一次 32 厂阵列观测 166 秒。每秒到货量只有 116 或 120 件，按 `paper-duo.csv` 的 `indices_116` 可恢复逐秒序列。

逐刻记录以预热结束为第 0 刻，向前追溯 1,200 刻辨识在途物堆，统计第 1 至 4,200 刻。物堆编号仅在同一次运行内有效。相邻物堆的通过间隔归入后一堆所在的窗口。插入探针检查远侧车道中点能否放入一件物品。

`paper-discharge.csv` 汇总各排记录，`paper-discharge-gaps.csv` 用 $1/256$ 格表示夹爪相对底座的位置，`paper-discharge-example.csv` 给出#ref(<fig:discharge>)的逐刻序列。

== 六产品布局与逐秒交付量 <sec:data>

按#section(<sec:six>)的条件，阵列为四列八行，预热 665 秒。按刻读取两道堆叠标识和件数，每 60 刻汇总新到货物。Compact 连续记录 785 秒，每种产品应有 $32 times 785=25","120$ 个观测，每次 240 件。

`paper-output.csv` 按设计和产品列出样本数、极值、总量及缺额。`missing` 为累计缺少的件数，`failures` 为低于目标的出口秒数。若某出口在一秒内少交一堆四件物品，两列分别增加 4 和 1。`paper-six.csv` 给出几何量和设备清单。`paper-loads.csv` 记录 Compact 各台机器的完工次数、产出倍率及理论速率，可按#formula(<eq:utilization>)复算负载。

== 计时与其他测量 <sec:reanalysis>

`paper-generation-time.csv` 每行记录一次单线程生成，`block` 标识重复区组，`order` 为组内顺序。按任务对三次 `elapsed_s` 取中位数。`science-compact` 以选定参数运行一次尝试，Q01 至 Q07 各运行 128 次尝试。

#ref(<tab:interface-time>)只取 `interface-timing.csv` 中的 A 组。每行 `mean_tick_us` 与 `empty_tick_us` 之差除以 32 即为 `net_per_copy_us`。B 组两个区组与编译或其他模拟并行，仅保留原始记录。

早期的两次重载试验各有 24 个区组。每次重载舍弃最初 6 秒，再对三个 10 秒窗口求平均。`paper-timing.csv` 对十个生成方案采用 Williams 平衡设计 #cite(<williams>)，另以两个席位重复载入相同存档。按#formula(<eq:contrast>)与#formula(<eq:sign-test>)计算，48 个同存档绝对差的 90 分位数经指数变换为 15.44%，45 对比较的区间均与噪声范围相交。另一次含人工参考的四方案试验见 `paper-reference-timing.csv`，测量期间有其他计算任务，同存档波动的 90 分位数为 19.67%。两次重载均不用于排列性能名次。独立的产量复测见 `paper-reference-output.csv`。

== 物料、设备状态与取整 <sec:input-audit>

`paper-six-inputs.csv` 以布局、原料和配方标识各行。每秒所需成品数乘单次原料再除以含增产的单次产出，即得该工序的稳态原料需求。全厂原料流入和消耗在同种原料的两行重复，只取一次。Compact 按手雷和铁轨的实际产量核算耗料，将煤和石矿总消耗的余量分别归入塑料和石砖。人工参考缺少分项运行计数，对应栏留空。

`paper-narrow-routes.csv` 给出限宽搜索的单元参数摘要、手雷组装机中心与入口列的横向距离和运煤带分类计数。地下带只计两个端点，分流器各占两格。

`paper-coverage.csv` 与 `paper-coverage-rust.csv` 分别记录单步首测与复测。按地表、配方、产品匹配 `paper-coverage-audit.csv`。首测秒序列取自首表，复测取自核查表的 `series`。固体缺额按#ref(<tab:diagnostics>)的顺序归类。同一任务若同时有固体和流体缺额，按固体计一次。两轮分别有 2 项和 1 项同时出现两种缺额。机器状态以机器刻计，同一任务各出口重复记录，只取一次。热网首次解冻时刻从创建起算，冻结刻数只计测量窗。

== 计量与供热 <sec:additional>

#ref(<fig:cable>)的计量工厂见 `mixed-supply.txt`。`paper-cable.csv` 记录预热后的出口和计量支路，`paper-cable-balance.csv` 记录工艺流量和生产消耗计数。

#ref(<tab:thermal-compare>)的逐点和分组方案分别见 `cryogenic-baseline.txt` 与 `cryogenic-14400.txt`。启动塔预装 22 件固体燃料。对应的 `-validation.json` 记录含 3,690 秒预热和 180 秒测量。`heating.ready_tick` 除以 60 得到首次完全解冻的秒数。`heating.fuel_used` 表示供热塔消耗的燃料，`heating.stored_delta_j` 为同期储热增量，单位为焦耳。
