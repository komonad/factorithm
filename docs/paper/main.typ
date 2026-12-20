#import "template.typ": paper, section, appendix

#show: paper.with(
  title: "《异星工厂》中多产品工厂的自动布局与布线",
  english: "Placement and Routing for Multi-Product Factories in Factorio",
  abstract: [
    《异星工厂》中，同一条传送带可以在总运力充足时让末端机器缺料。本文研究如何从多种成品的交付需求生成紧凑的工厂蓝图。我们从用料点向上游反推支路与车道的负荷，联合安排机器、加速设施与输送路径，再按布线后每台机器的产能配置出料机械臂。游戏内的下游设备按需求取货，逐刻记录未能按时交付的数量。在七项整厂任务中，所得布局均按时交付，占地均小于公开生成器的分块方案。处理器生产线的对照实验显示，增大抓取量能缓解供料不足，按支路分配运力才使该产线交足订单。在电路板产线上，按布线长度重新选择机器间的直插关系，64 个种子下的主体面积中位数从 798 格降至 456 格。六种科技包每分钟各需 14,400 件时，与专家设计同为 75 格接口的生成方案多占 8.54% 的面积。提高增产研究等级并使用传说变电站后，另一方案在 255 × 59 格内完成同一订单。
  ],
  keywords: ("设施布局", "物料平衡", "布线", "离散时间仿真", "异星工厂"),
)

#include "sections/introduction.typ"

#include "sections/model.typ"

#include "sections/physical.typ"

#include "sections/verification.typ"

#include "sections/experiments.typ"

#include "sections/discussion.typ"

#bibliography("references.bib", title: [参考文献])

#text(size: 7.2pt, fill: luma(65))[在线资料查阅日期为 2026 年 12 月 14 日。原型文档与百科页面说明字段和物理规则，文中数值以#section(<sec:scope>)列出的本地版本快照为准。]

#show: appendix
#include "sections/appendix.typ"

#for (file, description) in (
  ("compact.txt", "六产品工厂 Compact，六种科技包各 14,400 件/分"),
  ("science-narrow.txt", "六产品工厂，主体 235 × 70 格"),
  ("science-61.txt", "六产品工厂，主体 282 × 61 格"),
  ("science-compact.txt", "六产品工厂，主体 275 × 59 格"),
  ("paper-search-jobs.json", "19 份固定轮数任务的完整配置"),
  ("paper-search.csv", "任务、种子、胜出轮次、几何指标与蓝图摘要"),
  ("paper-search-ports.csv", "63 个出口的预热、到货、取货与欠货"),
  ("paper-adaptive.json", "三种场地的排布、单臂取料对照与一小时取货记录"),
  ("paper-feedback.csv", "电路板的 64 组配对搜索与构造次数"),
  ("paper-recycler-pairs.csv", "144 组双机回收单元的取料、完工与积存读数"),
  ("paper-feedback-delivery.csv", "43 张不同电路板蓝图的游戏取货结果"),
  ("paper-narrow.csv", "三份限宽工厂的搜索条件、主体清单、面积和验收结果"),
  ("interface-timing.csv", "同区组空场校正的 32 份工厂阵列记录"),
  ("paper-narrow-plan.csv", "三份限宽布局共用的 38 道工序和流量"),
  ("paper-narrow-series.csv", "限宽方案从启动到验收的逐秒到货、取货量和库存"),
  ("mixed-supply.txt", "多源铜缆工厂"),
  ("cryogenic-baseline.txt", "低温科技包工厂逐点供热方案"),
  ("cryogenic-baseline-validation.json", "逐点供热方案的冷启动和交付记录"),
  ("cryogenic-14400.txt", "每分钟 14,400 件低温科技包的分组供热方案"),
  ("cryogenic-14400-validation.json", "每分钟 14,400 件分组供热方案的冷启动和到货记录"),
  ("paper-duo-designs.csv", "双产品实验的四份交换串和监测配置"),
  ("paper-duo.csv", "双产品单厂和阵列的交付统计"),
  ("paper-discharge.csv", "末端机械臂和传送带测点汇总"),
  ("paper-discharge-gaps.csv", "长间隔前的机械臂动作和库存"),
  ("paper-discharge-example.csv", "末端落料时序图的数据"),
  ("paper-regularity.csv", "六产品工厂的变电站、供电线和连续塔排"),
  ("paper-six.csv", "六产品工厂几何、成本和单轮耗时"),
  ("paper-loads.csv", "Compact 各机器负载"),
  ("paper-timing.csv", "十份生成方案的配对计时"),
  ("paper-output.csv", "六产品工厂的逐出口交付统计"),
  ("paper-reference-timing.csv", "含人工设计的四方案配对计时"),
  ("paper-reference-output.csv", "含人工设计的四方案逐出口复测"),
  ("paper-cable.csv", "铜缆出口和计量支路记录"),
  ("paper-cable-balance.csv", "铜缆工厂物料平衡"),
  ("paper-switch.csv", "十六个切配方实验的任务和结果"),
  ("paper-switch-designs.csv", "切配方蓝图、科技和测点配置"),
  ("paper-switch-machines.csv", "切配方实验各设备的配方完工量"),
  ("paper-switch-outputs.csv", "切配方实验各副本逐出口的逐秒交付量"),
  ("paper-switch-guards.csv", "切配方实验缓存库存和缺料统计"),
  ("paper-coverage-rust.csv", "分配方、分地表的单步生产复测"),
  ("paper-generator-discharge.csv", "处理器出料抓取量与逐出口对照记录"),
  ("paper-holdout.csv", "四份新订单的配置、选图和逐口按需交付记录"),
  ("paper-controlled.csv", "支路负荷与抓取量的交叉试验"),
  ("paper-generation-time.csv", "单线程生成用时与入选布局"),
  ("paper-generator-demand.csv", "生成方案、取货检验和整厂搜索"),
  ("paper-generator-variants.csv", "供料方式的配对实验"),
  ("paper-generator-periods.csv", "各出口逐秒到货、取货和库存"),
  ("paper-generator-blocks.csv", "对照生成器的分块布局"),
  ("paper-generator-patterson.csv", "Patterson 等的七项模型参数、三方复算及可布线解"),
  ("paper-generator-tasks.csv", "封存任务的目标、原料、配方数和规划塔数"),
  ("paper-generator-inputs.csv", "封存任务的配对配置和逐配方流量核对"),
  ("paper-generator-trials.csv", "封存任务的执行顺序、预算、退出状态和诊断"),
  ("paper-generator-metrics.csv", "全部十四次生成的状态、几何、成本与验收结果"),
  ("paper-generator-flows.csv", "封存任务逐产品交付统计"),
  ("paper-generator-ports.csv", "封存任务的逐出口验收结果"),
  ("paper-generator-series.csv", "封存任务的逐出口逐秒交付序列"),
  ("paper-generator-development-plans.csv", "开发组配对输入及物料流量核对"),
  ("paper-generator-development.csv", "开发组布局几何、成本、失败与补充设置"),
  ("paper-generator-development-flows.csv", "开发组逐产品供货与出口缺额"),
  ("paper-six-inputs.csv", "单厂测量窗内煤与石矿的工序核算"),
  ("paper-narrow-routes.csv", "限宽实验的单元选择与运煤路线"),
  ("paper-coverage-audit.csv", "两轮单步实验的设备运行状态与交付记录"),
  ("paper-coverage.csv", "六地表单步生产逐出口测量"),
) {
  let extension = file.split(".").last()
  let types = (txt: "text/plain", csv: "text/csv", json: "application/json")
  pdf.attach(
    "/" + file, read("../figures/" + file, encoding: none),
    mime-type: types.at(extension), description: description,
    relationship: if extension == "txt" { "supplement" } else { "data" },
  )
}
