#import "../drawing.typ": drawing
#import "template.typ": section, formula, tabular, legend
#import "results.typ"

= Experimental design <sec:experiments>

== Tasks and measurements <sec:protocol>

#ref(<tab:experiments>) identifies the implementation and type of evidence for each experiment. Factorithm generates layouts from a material plan. We distinguish its results from measurements archived with an earlier prototype. Both versions use the search framework in #ref(<alg:feedback>), with different cell libraries, rankings and budgets. We pair delivery results for matching inputs and attribute differences to individual changes only in controlled comparisons.

#tabular(
  table(
    columns: (20%, 22%, 28%, 30%),
    inset: (x: 2pt, y: 3pt),
    align: left,
    table.header([Experiment], [Implementation], [Conditions], [Measurements]),
    [Tasks Q01–Q07], [Factorithm and SeezoCode], [Matched recipes, supply and demand], [Area, cost, arrivals, withdrawals and backlog],
    [Tasks H01–H04], [Fixed solver revision], [One run per new order], [Feasible layouts, area and per-outlet backlog],
    [Six products], [Prototype and human], [240/s each, 32 copies], [Equipment, vacant area, cost and delivery],
    [Array timing], [Both versions and human], [32 copies and an empty map in each block], [Net update time per copy],
    [Published instances], [Original model, solver and enumeration], [Seven fixed rectangles and recipe sets], [Planning score and routable rate in the original model],
    [Discharge], [Prototype], [120/s each, two row ends varied], [Stack intervals, stock and shortfalls],
    [Switching and metering], [Factorithm], [Alternating recipes and a cable split], [Stock, shortages, branch and outlet flows],
    [Recycling], [Direct and buffered pairs], [Four inputs, three hand limits], [Intake, completions and output stock],
    [Heat and interface limits], [Factorithm], [Two heat networks, three width limits], [Thaw time, fuel and routing area],
    [Routing feedback], [64 paired seeds], [Circuit line, matched build counts], [Area, belt length, turns, transfers, withdrawals],
    [Reproduction], [Native and browser builds], [19 fixed budgets, 63 outlets], [Blueprint digests, withdrawals, late ticks],
    [Site bounds], [Adaptive placement], [Three sites, three pickup limits], [Dimensions, branch load and withdrawals],
    [Steel routes], [Material planning], [20/s, research level 6], [Molten iron and equipment cost],
    [Single steps], [Prototype, then Factorithm], [Matched recipe, surface and target rates], [Means, minima and machine states],
  ),
  caption: [Implementations and measurements by experiment],
  note: [The game benchmarks ran on Windows 11 with an AMD Ryzen 7 9800X3D. The planning instances compare model values. We measure delivery in game time and search duration in wall time.],
) <tab:experiments>

We used Factorio 2.1.25 with Space Age, Quality, Elevated Rails, Recycler, Editor Extensions 2.6.1 and flib 0.17.2. Lua probes collected in-game counts. The prototype used Python 3.12.12, SciPy 1.18.1 and NumPy 2.5.5. Each whole-factory generator used its own recipe database. We checked the resulting material flows individually.

The single-step study screens recipes separately on each surface. Each task supplies all ingredients externally and provides one outlet per product. An eligible recipe has a modeled machine, at least one product, at most one solid product and no material common to inputs and outputs. We choose the highest integer number of crafts per minute up to 300 that keeps each nominal solid flow within 75% of one belt. The initial and repeat studies allow up to 8 and 16 layout attempts, respectively. Both observe 60 seconds after warming for 660 seconds on Aquilo or 90 seconds elsewhere.

One observation counts the items delivered at one outlet of one factory during one complete game second. For example, 32 factories with six outlets observed for 166 seconds give $32 times 6 times 166=31","872$ observations. Identical copies can share a production cycle and consecutive seconds may be correlated. These counts measure the incidence and timing of shortfalls.

== Paired discharge experiment <sec:pairing>

For the two products in #section(<sec:duo>) we fix seed 104 and route the first batch in order of estimated cost. Candidate 3 is the first to connect all ports and pass the lane flow check. We preserve its 159 non-belt entities and 23 wires. At the end of each production row we choose between direct discharge (0) and discharge onto a short spur that feeds the main belt from the side (1). In D$x y$, $x$ selects the path for automation science packs (red) and $y$ the path for logistic science packs (green). We track stacks upstream (A), one tile past the last drop (C) and at the outlet (D). We also record the lane state at the drop tile (B). #ref(<fig:discharge>) compares arrivals on the red row.

#figure(
  scope: "column",
  drawing(read("../../figures/paper-discharge-en.svg"), single: true, alt: "The same upstream crossing times lead to outlet intervals of three ticks with direct discharge and two ticks with a spur."),
  caption: [Red pack arrivals at outlet D#legend[Each mark represents four packs. Diamonds indicate stacks from the spur. Stacks 1 and 2 passed A at ticks 231 and 233. Shading begins at tick 301. The right column counts packs from ticks 301 through 360.]],
) <fig:discharge>

We run each layout alone for 70 seconds after a 120-second warm-up. We then place 32 copies in the same four columns and eight rows, with horizontal and vertical pitches of 384 and 224 tiles. Each array runs for 166 measured seconds after the same warm-up. Each outlet must deliver at least 120 items every second. The attached designs and observations give placements, delivery counts and minimum inventories at both switching cells. Since every count is either 116 or 120, the list `indices_116` suffices to reconstruct the series.

To locate the first gap, we record the end inserter's load, hand position and status, the source machine's output stock and the stack identifiers at each probe every tick #cite(<transport-line>) #cite(<entity>). With tick zero at the end of warm-up, we retain $-1200 <= t <= 4200$ and count deliveries for $1 <= t <= 4200$. The overlap captures upstream passage during warm-up. Travel time is the difference between first sightings at two probes. Stack identifiers are local to a run, so we compare layouts by time and location.

The query `can_insert_at(0.5)` samples room for one item at the midpoint of the far lane on the drop tile. Releasing a whole batch also depends on the motion of the arm and available space elsewhere on the lane.

== Six products and the human reference <sec:six>

The six products are automation, logistic, military, chemical, production and utility science packs. We require 14,400 items per minute of each, or 86,400 in all, using the inputs in #section(<sec:scope>). The nine layouts in the earlier study vary in search budget and priorities for area, interface width, equipment grouping and power distribution.

Undertow aligned the substations on a rectangular grid, used continuous rows of beacons and left room to substitute chemical plants for cryogenic plants. We used the recorded inventory to separate the production area from the test interfaces, then reconstructed the infinite sources, sinks and external power supply. Eight underground belt ends lack a partner inside the accounting boundary. We count each end individually.

For that study we use the same four-by-eight array and 384- and 224-tile pitches. Each plan warms up for 665 seconds. We observe Compact, Slender and the reference continuously for 785 seconds each and the other seven generated designs for 166 seconds each. We disable delivery instrumentation during benchmarks and use separate uninterrupted runs to measure delivery.

== Paired timing measurements <sec:timing>

The game reports `wholeUpdate` for the entire surface. For each layout we warmed 32 copies for 960 seconds and verified arrivals for 166 seconds. We then disabled outlet counting and averaged eight windows of 900 ticks each. Subtracting the empty-map mean in the same block and dividing by 32 gives net time per copy per tick. #ref(<tab:interface-time>) reports the median and range over four blocks. Each block contains the same four layouts and a separate empty-map run.

An earlier study used repeated loads of identical saves to estimate noise. Let $t_(a j)$ denote whole-array time for layout $a$ in block $j$. We define the paired percentage difference as

$
  d_j^(a b) &= ln (t_(a j) slash t_(b j)), \
  Delta_(a b) &= 100 (exp (op("median")_j d_j^(a b)) - 1) .
$ <eq:contrast>

For 45 comparisons among ten layouts we invert a two-sided sign test for the median and apply a Bonferroni correction. Assuming 24 independent blocks and a common median of paired differences, the endpoints are order statistics $r$ and $25-r$. We take the largest integer $r$ satisfying

$ 45 dot 2 sum_(k=0)^(r-1) binom(24,k) 2^(-24)<=0.05 . $ <eq:sign-test>

This gives $r=4$. A direction is distinguishable only when the entire interval lies outside the symmetric band set by the 90th percentile of absolute log ratios between identical saves. The appendix reports the outcome of this check.

= Results <sec:results>

== Whole-factory benchmarks and external comparisons <sec:whole-comparison>

#include "generators.typ"

#include "runtime.typ"

=== Area relative to the human reference <sec:geometry>

Under the boundary in #section(<sec:metrics>), Balance occupies the least area among the nine layouts from the earlier study (#ref(<tab:geometry>)). Of these, Compact and Slender have interfaces no longer than 78 tiles. Compact is the smaller of the two. #ref(<fig:compact>) shows two of its internal connections.

#tabular(
  table(
    columns: (19%, 14%, 13%, 12%, 15%, 12%, 15%),
    inset: (x: 2pt, y: 3.5pt),
    align: (left, right, right, right, right, right, right),
    table.header([Design], [$D times W$], [Occupancy], [Area], [Cost index], [Vacant], [Largest void]),
    ..results.joint,
  ),
  caption: [Area, occupancy and cost of six-product factories],
  note: [Areas in tiles exclude test interfaces and decorative paving. We reconstructed the interfaces for testing Undertow’s design.],
) <tab:geometry>

#figure(
  drawing(read("../../figures/paper-compact-en.svg"), alt: "The complete Compact factory, with two enlarged regions showing direct insertion and a shared row of beacons."),
  caption: [Direct insertion and shared beacons in Compact#legend[Details A and B use the same scale. The #link("https://gist.github.com/komonad/3984f7f1a3d9a670b922611f96785047")[blueprint] is attached as `compact.txt`.]],
) <fig:compact>

Compact takes three belts of coal and nine of stone, with adjacent inlets for each material. Four pipe inlets supply molten iron, molten copper, water and crude oil at planned rates of 22,697.34, 14,568.01, 2,736.09 and 1,038.29 units per second. In detail A the electromagnetic plant centered at $(72, 7)$ receives iron plates from a foundry on the left through one stack inserter and copper cable from a foundry on the right through three. Both intermediates bypass belts entirely. Detail B shows six of the beacons shared by two rows. The beacon at $(161.5, 11.5)$ reaches an engine assembler above and a foundry making low density structures below. Coordinates are measured in tiles from the upper left of the blueprint.

From top to bottom, the outlets carry logistic, chemical, automation, military, production and utility packs. The full blueprint measures $216 times 78$ tiles. Removing the two interface columns gives the $214 times 78$ production area in the table.

Relative to the reference, Balance occupies 909 fewer tiles with equipment but leaves 1,944 more vacant. The net difference is 1,035 tiles (6.93%). For Compact, 511 fewer occupied tiles and 2,278 more vacant tiles give an excess of 1,767 (11.84%). The largest empty rectangle in Balance covers 92 tiles, smaller than the 145 in the reference. At its present equipment footprint, Balance would have to reduce its vacant area from 3,947 to 2,912 tiles to match the reference. Reclaiming the largest void in full would close less than a tenth of that gap.

#tabular(
  table(
    columns: (19%, 11%, 9%, 10%, 9%, 10%, 11%, 11%, 10%),
    inset: (x: 2pt, y: 3.5pt),
    align: (left, right, right, right, right, right, right, right, right),
    table.header([Design], [Machines], [Beacons], [Arms], [Direct], [Surface belts], [Tunnel ends], [Splitters], [Pipes]),
    ..results.hardware,
  ),
  caption: [Production and transport equipment for six products],
  note: [Direct transfers are included in the inserter count. Underground belts are counted by endpoint.],
) <tab:hardware>

Compact uses 3,421 belt entities against 2,510 in the reference. The 911 additional entities comprise 645 surface belts, 261 underground ends and five splitters (#ref(<tab:hardware>)). Compact has 119 fewer pipe entities and 19 fewer direct transfers. Balance uses the fewest beacons, reaching 4.09 machines per beacon on average. The reference reaches 4.03 and Compact 3.75. Balance uses 120 fewer beacons than the reference with nearly the same number of machines served per beacon. Counting from the machine side gives 5.59 beacons per machine in Balance and 6.50 in the reference. The beacon totals differ mainly because of machine counts and the boost per machine.

Under #formula(<eq:geometry>), Balance and Compact cost 15.23% and 9.88% less than the reference. Modules in machines and beacons cost 1,002,270 in Compact and 1,117,545 in the reference, a difference of 115,275. Inserters cost 64,560 in Compact against 60,675 in the reference. For Balance, modules account for about 177,000 of the 231,000 difference in the cost index. The net saving from a shared beacon depends on the machines, modules and feed belts it displaces, after charging for the beacon and its own modules.

The cost difference also includes process choices. Both factories require 60 grenades per second at ten coal each. Plastic accounts for the rest of the coal demand. Advanced circuits and low density structures require 414.16 and 230.77 plastic bars per second, respectively. With plastic productivity research at level zero, Compact uses two cryogenic plants with eight legendary tier-3 productivity modules each. One coal yields $2 (1+8 times 0.25)=6$ plastic bars. The reference uses 11 chemical plants with three such modules each, yielding 3.5 bars per coal. For the same demand, the two plans require $600+644.932 slash 6 approx 707.489$ and $600+644.932 slash 3.5 approx 784.266$ coal per second. This difference of 76.78 coal/s changes the requirement from three to four belts by #formula(<eq:belt-capacity>). Both designs require $5800 slash 3$ stone per second and nine stone belts. The reference also leaves room to exchange plant types. The area and cost comparison includes these differences.

For each design we measured a single factory for 120 seconds after a 665-second warm-up. Compact and the reference consumed 720.275 and 790.842 coal/s, respectively. Their measured stone consumption was 1,946.617 and 1,935.608 items/s. The measured difference in coal consumption was 70.57 items/s.

In Compact, three full belts admitted 86,400 coal while production consumed 86,433, drawing down stock by 33. Consumption exceeded the steady-state plan of about 84,899 by roughly 1,534. Grenade production reached 7,336 items, 136 above plan, accounting for 1,360 extra coal. Downstream machines used 7,189 grenades, a net stock increase of 147. Plastic used the remaining 13,073 coal. The factory received 233,556 stone. Rail and brick production consumed 71,980 and 161,614, respectively, drawing 38 from stock and exceeding the plan by 1,594. Intermediate stocks can change within a finite window even at constant final delivery.

To separate machine idleness from empty space, let $N_(j v)$ count completions on machine $j$ under configuration $v$, including bonus crafts recorded by the game. With $k_j$ effective beacons and $T$ seconds of observation, #formula(<eq:productivity>) and #formula(<eq:speed>) give an estimate of the fraction of time spent processing,

$ hat(u)_j = frac(1,T) sum_v frac(N_(j v), G_v c_v (k_j)) . $ <eq:utilization>

Each term converts completions to base crafts and then to processing time. A switching machine contributes one term for each active recipe. Work in progress and fractional productivity at the boundaries of the window can yield estimates slightly above one. The accompanying data retain the completion counts and machine states.

Across 269 machines in Compact, median load was 99.78% and mean load 86.70%. Of these, 159 exceeded 95% and 24 fell below 50%. The five electronic circuit machines operated at 84.73% to 95.94%. The busiest produced 35,062 circuits in 120 seconds, or 292.18 per second, exceeding the capacity of a full turbo belt. Four switching foundries changed recipes 95 times in total. Their loads were 55.14%, 6.13%, 29.25% and 34.93%.

We took 136 snapshots of both belt lanes at intervals of 53 ticks. Of the 2,213 surface belt tiles in Compact, 1,328 showed items on only one lane over the observation period. Of 1,574 observed tiles in the reference, 314 showed items on just one lane and nine showed none. This count includes six tiles in the test connections outside the boundary in #ref(<tab:hardware>). Across lane samples, 59.20% were nonempty in Compact and 81.90% in the reference.

=== Power grid and beacon rows <sec:regularity>

We measure three geometric properties (#ref(<tab:regularity>)). A substation is aligned on both axes when it has a neighbor on the same row and another on the same column, each within the normal 18-tile reach. A copper wire between two substations is aligned when its endpoints share a row or column. A beacon belongs to a continuous row if at least three consecutive centers lie three tiles apart horizontally or vertically. Both endpoints count, and a beacon at an intersection counts once.

#tabular(
  table(
    columns: (20%, 17%, 16%, 16%, 17%, 14%),
    inset: (x: 3pt, y: 3.5pt),
    align: (left, right, right, right, right, right),
    table.header([Design], [Grid $x times y$], [Aligned stations], [Axis-aligned wires], [Beacons in rows], [Share in rows]),
    ..results.regularity,
  ),
  caption: [Alignment of substations, wires and beacon rows],
  note: [Each fraction gives the number meeting the stated criterion over all elements of that type.],
) <tab:regularity>

The reference has a substation at each intersection of 13 columns and five rows, with all 112 wires aligned. Aligned achieves the same alignment on a larger grid and has the lowest share of beacons in continuous rows. Packed and Packed-cadence occupy the same rectangle with the same equipment counts. The number of beacons in continuous rows rises from 188 to 220.

=== Delivery and update time for six-product arrays <sec:duration>

Compact and Slender contributed 150,720 observations each, the other seven layouts 31,872 each. All 524,544 observations were 240. Over the 785-second reference run, automation, military, chemical and production packs also held at 240. Logistic packs averaged 239.995, with a minimum of 232 and 15 of 25,120 observations below 240, totaling 116 missing items. Utility packs averaged 239.977, with a minimum of 232 and 124 observations below 240, totaling 576 missing items.

In a separate 166-second run, Compact, Balance and Aligned met the target at every outlet in every second. The reconstructed reference had 14 shortfalls on logistic packs and 42 on utility packs, with minima of 232 for both. We keep these observations separate from the longer run.

#tabular(
  table(
    columns: (22%, 15%, 13%, 13%, 15%, 22%),
    inset: (x: 2pt, y: 3pt), align: (left, right, right, right, right, right),
    table.header([Layout], [Outlet-seconds], [Below target], [Minimum items], [Median net time], [Range]),
    ..results.array-times,
  ),
  caption: [Delivery and net update time per copy in paired arrays],
  note: [Each layout runs separately with 32 copies in every block. Counts cover all four blocks. An outlet falls short with fewer than 240 arrivals in a second. Times are microseconds per tick per copy after subtracting the empty map, with one mean per block.],
) <tab:interface-time>

In #ref(<tab:interface-time>), each generated layout delivered 240 items in every one of its 127,488 outlet-seconds. The human reference fell short in 24 outlet-seconds and had the lowest net time in every block. Balance and the second $152 times 105$ layout each use 264 machines and 710 inserters. The latter adds nine beacons and 161 belt entities. Their timing order varied across blocks. Four blocks describe these layouts under the measured load and cannot isolate the contributions of individual entity types.

#include "planning-check.typ"

== Delivery bottlenecks and layout constraints <sec:mechanisms>

=== Discharge and gaps between stacks <sec:discharge>

All four two-product factories occupy $66 times 23=1","518$ tiles. They contain 24 production machines, 22 beacons, 48 inserters and 152 surface belt tiles. Each spur adds one pair of underground belt ends and 10 units of construction cost. In #ref(<tab:discharge>) each product has 70 observations in the single factory and $32 times 166=5","312$ in the array. Every shortfall amounts to one missing stack of four, giving 116 items that second.

#tabular(
  table(
    columns: (10%, 14%, 21%, 23%, 16%, 16%),
    inset: (x: 3pt, y: 3.5pt),
    align: (left, right, right, right, right, right),
    table.header([Design], [Tunnel pairs], [Single shortfalls], [Array shortfalls], [Red mean], [Green mean]),
    ..results.discharge,
  ),
  caption: [One-second shortfalls by discharge path],
  note: [Shortfalls count outlet-seconds for red and green packs, in that order. The final columns give mean arrivals per outlet in items per second for the 32-copy array.],
) <tab:discharge>

With direct discharge, red fell short in six seconds and green in nine. Changing only the red row (D10) eliminated every red shortfall and left the same nine seconds short on green. Changing only the green row (D01) gave the symmetric result. With both spurs (D11), each product reached 120 items every second.

In the longer D00 array run, red missed one stack in 15 seconds and green in 16, with the last events at seconds 155 and 166. All 32 copies had identical shortfall times, giving the counts of 480 and 512 in #ref(<tab:discharge>). All 10,624 observations for D11 were 120.

Two foundries alternate between iron plates and gears for the belt and inserter cells. Minimum stocks were 100 plates and 116 gears at the first cell and 172 and 131 at the second. No monitored consumer reported a shortage. When only the other row's path changed, local observations on the fixed row agreed at all 5,401 sample times, apart from run-specific stack identifiers.

The ideal interval at 120 items per second is two ticks. All 4,185 stacks in D00 took 36 ticks from C to D. On the red row, three intervals lasted three ticks and four lasted four ticks. On the green row, 14 lasted three ticks and two lasted four ticks. All 23 long intervals were present at C. Their positions relative to the one-second window boundaries determine which counts fell short.

In #ref(<fig:discharge>), two stacks cross A at ticks 231 and 233. With direct discharge, the end inserter finishes its previous drop at tick 256, picks up eight items at 260 and returns to the drop point at 264. The midpoint of the far lane on the drop tile accepts insertion at 260 and 261 while the arm is in motion. The stacks reach C at 264 and 267 and D at 300 and 303. Before each of the 23 long intervals, the midpoint was open for two or three consecutive ticks. The arm made no drop in those ticks and the source machine held at least eight items.

With a spur, the stacks that crossed A at the same times reach D at 300 and 302. Their predecessors at 296 and 298 had crossed C on the spur during warm-up, at ticks $-198$ and $-172$. In D11 travel from the spur to the outlet ranged from 258 to 554 ticks for red and 254 to 386 for green. Every outlet interval was two ticks.

The last inserter spent more time waiting for space on the red line (3,760 to 3,799 ticks) and less on the green line (3,264 to 3,185 ticks). Both rows nevertheless closed their gaps. The tick trace explains why. The inserter could release a stack onto the spur in advance, leaving a queue ready to fill the next opening on the main belt.

#include "switching.typ"

#include "recyclers.typ"

=== Metered supply on a shared belt <sec:cable-result>

After a 120-second warm-up on Vulcanus, the factory in #ref(<fig:cable>) delivered 240 cables every second for 120 seconds, or 14,400 per lane. The metered branch carried exactly 1,200. We repeated the measurement at four locations for 166 seconds each. All 664 outlet counts were 240. Each metered branch carried 1,664 cables against a quota of 1,660, within the 48-item tolerance of #section(<sec:metering>). The raw material limit applies to the steady-state plan. The single factory consumed 2,401 copper plates during the window, one more than planned.

=== Routing a production loop and a heating network <sec:heating>

The Aquilo factory delivers 240 cryogenic science packs per second from holmium plates, ammoniacal solution, fluorine, lithium brine and crude oil. Each craft yields three packs. The 80 crafts per second consume 240 ice, 80 lithium plates and 480 units of cold fluoroketone. The hot return supplies half the coolant. A pump admits fresh fluid when the tank level falls, leaving room for the return. Separating ammoniacal solution supplies the ice. If ammonia accumulates, separation stops. The factory combines excess ammonia with crude oil to make solid fuel, supplies the process and heating towers first, then sends the surplus to opposing recyclers.

#figure(
  drawing(read("../../figures/paper-heating-en.svg"), alt: "Starter on the left, heating towers along a central belt, one row of cryogenic plants for each output lane"),
  caption: [Heating and discharge for cryogenic science on Aquilo#legend[Two rows feed opposite lanes of one belt. Orange lines denote heat pipes and blue lines denote fluid pipes.]],
  scope: "parent",
) <fig:heating>

A frozen belt cannot deliver the first load of fuel. Two chemical plants near the inlet separate ammoniacal solution and make solid fuel. The starter has its own heating circuit. Its tower starts with 22 solid fuel items and the other seven start empty. Each section heats the next tower's pickup before that tower has fuel of its own. When sensors detect solid fuel on the main line, the circuit stops the belt from the starter. In each design the starter produced eight fuel items during measurement. Neither factory received fuel from outside.

We held the positions of production equipment, interfaces and heating towers fixed and compared the two methods in #section(<sec:infrastructure>). The individual method keeps the initial connections to each device. The grouped method in #ref(<fig:heating>) reselects shared contacts, prunes redundant branches and reconnects the network. Both methods then surface unobstructed belt spans, place substations and set each tower's refueling threshold. Both factories started at $15 thin degree "C"$. After a 3,690-second warm-up we recorded every tick for 180 seconds. Both factories delivered 240 packs in every second, 21,600 packs per lane. No entity froze during measurement.

#tabular(
  table(
    columns: (46%, 27%, 27%), align: (left,right,right),
    inset: (x: 2pt, y: 3pt),
    table.header([Measure], [Individual], [Grouped]),
    [Heat pipes], [2,170], [1,475],
    [Body (tiles)], [153 × 51], [153 × 49],
    [Time to thaw (s)], [3,038.30], [1,876.12],
    [Minimum (°C)], [49.27], [90.35],
    [Tower fuel (items)], [1,027.89], [756.31],
    [Heat stored (MJ)], [11,875.53], [3,982.33],
  ),
  caption: [Thaw time, fuel use and heat storage for two networks],
  note: [Minimum temperature, tower fuel and changes in stored heat refer to the 180 seconds after warm-up.],
) <tab:thermal-compare>

Grouping removed 695 heat pipes and shortened the time to thaw by 1,162.18 seconds. Four underground spans could then run on the surface. The substation count fell from 34 to 29 and the body area from 7,803 to 7,497 tiles. Removing the pipe tiles reduced occupancy from 64.80% to 58.01%.

Both networks were still storing heat during measurement. Each solid fuel item supplied 30 MJ of heat. Subtracting the increase in stored energy gives the mean load of the grouped network,

$ P_"observed" = frac(756.31 times 30 - 3","982.33,180) approx 103.93 thin "MW" . $ <eq:heat-balance>

Individual connections give 105.34 MW by the same calculation. The respective equipment inventories predict 103.911 and 105.351 MW. The difference in stored heat accounts for most of the difference in tower fuel consumption.

#include "narrow.typ"
#include "release.typ"

== Process trade-offs and transfer across surfaces <sec:route-coverage>

=== Resource and equipment costs for steel <sec:steel>

For 20 steel plates per second and research level 6, direct casting in a foundry with four productivity modules yields $1+0.5+0.6+4 times 0.25=3.1$ plates per craft by #formula(<eq:productivity>). Each craft takes 30 units of molten iron, so the requirement is $20 times 30 slash 3.1=6000 slash 31$ units per second. Casting iron plates and then smelting steel in electric furnaces gives multipliers of 2.5 and 2.1. Five iron plates per steel craft and ten units of molten iron per iron craft give $20 times 5 times 10 slash (2.5 times 2.1)=4000 slash 21$.

#ref(<tab:steel>) compares plans at the same nominal beacon count. The fractional cost charges each configuration in proportion to its required load. The installed cost rounds the load for each configuration up to whole machines. Both include machines and their internal modules. We price beacons, transport and power distribution only after placement.

#figure(
  table(
    columns: (25%, 21%, 12%, 14%, 14%, 14%),
    inset: (x: 3pt, y: 3.5pt),
    align: (left, left, right, right, right, right),
    table.header([Mode and objective], [Route], [Prod. slots], [Molten iron/s], [Fractional cost], [Installed cost]),
    [Fixed preference], [Direct casting], [4], [193.548], [349.51], [3,060],
    [Equipment, inputs], [Cast and smelt], [4, 2], [190.476], [2,580.86], [5,550],
    [Equipment, cost], [Direct casting], [2], [230.769], [343.14], [2,910],
    [Integer, inputs], [Cast and smelt], [4, 2], [190.476], [2,580.86], [5,550],
    [Integer, cost], [Direct casting], [4], [193.548], [349.51], [3,060],
  ),
  caption: [Material use and equipment cost for 20 steel plates per second],
) <tab:steel>

The two-stage route consumes 1.59% less molten iron than direct casting with four productivity modules. It adds two electric furnaces to the one foundry. Cost minimization in equipment selection mode chooses two productivity and two speed modules, with a load of 0.118 machines and an installed cost of 2,910. The default integer mode admits only four productivity modules for direct casting, yielding 3,060. The difference of 150 reflects the choice of candidate configurations.

=== Single-step coverage across surfaces <sec:coverage>

Whole factories test coordination across processes. To study individual production steps, we placed each of 306 eligible recipes on every surface satisfying the screen in #section(<sec:protocol>). This gave 1,687 recipe–surface tasks with 1,774 outlets. We matched the two runs by recipe, surface, product and target rate. Every outlet met its target on average over 60 seconds in both studies.

#tabular(
  table(
    columns: (19%, 10%, 11%, 15%, 15%, 15%, 15%),
    inset: (x: 2pt, y: 3pt),
    align: (left, right, right, right, right, right, right),
    table.header([Surface], [Tasks], [Outlets], [Initial pass], [Retest pass], [Recovered], [Regressed]),
    ..results.coverage,
  ),
  caption: [Paired single-step tasks meeting the one-second arrival criterion],
  note: [Every outlet must meet its own target in all 60 seconds. The last two columns count tasks passing only in the retest and only in the initial run, respectively.],
) <tab:coverage>

Under this stricter criterion, 854 tasks passed both times and 183 fell short both times (#ref(<tab:coverage>)). The retest gained 646 passes and lost four. The implementation and attempt budget changed together, so the difference cannot identify their individual effects.

To test whether retiming alone could eliminate a shortfall, let $N$ be the number of solid items arriving at one outlet over 60 seconds and $r$ its target per second. Counts are integers. When $N < 60 ceil(r)$, no rearrangement of the same total can meet the target every second. For example, the retest on Nauvis delivered 30 nuclear reactors in 60 seconds against a target of 0.35/s. The cumulative quota in #section(<sec:observations>) calls for 21 withdrawals over that window. Meeting the raw arrival criterion every second would require at least 60 reactors.

If we also preserve the observed delivery quantum $g$, the greatest common divisor of the 60 counts, at least $g ceil(r/g)$ items must arrive each second. Changing the inserter hand size or stack formation can change this quantum. Passing both tests means a redistribution is arithmetically possible. The transfer mechanism must still realize it.

#tabular(
  table(
    columns: (17%, 10%, 11%, 10%, 10%, 12%, 10%, 11%, 9%),
    inset: (x: 2pt, y: 3pt), align: (left, right, right, right, right, right, right, right, right),
    table.header([Tasks short], [Integer], [Quantum], [Timing], [Fluid only], [Working], [Starved], [Blocked], [Both]),
    [Initial (829)], ..results.diagnostics.at(0).map(str),
    [Retest (187)], ..results.diagnostics.at(1).map(str),
  ),
  caption: [Arrival constraints and machine states on tasks with shortfalls],
  note: [Read the first four counts in order of precedence. Totals are insufficient in single items, insufficient only at the observed quantum, sufficient but unevenly timed, or short only on fluid outlets. The last four counts classify machine states independently. Each group sums to the task count.],
) <tab:diagnostics>

Of the 187 tasks with shortfalls in the retest, 35 lacked enough items even for unit transfers, and another six were limited by the observed quantum (#ref(<tab:diagnostics>)). Of the 142 other tasks with solid shortfalls, 117 kept every machine working throughout. We classify a task as starved or blocked if any machine spent at least one tick short of an ingredient or with a full output slot. These concurrent states help locate transfers to inspect. They do not establish the cause of an individual missed delivery.

All four regressions occurred on Aquilo. The power armor outlet delivered four items against a 4.5/s target in each of 13 one-second windows. In the tier-2 productivity, quality and speed module tasks, two windows each recorded seven items against a 7.5/s target. Both machines in each task worked for all 3,600 ticks. Across 281 Aquilo tasks, full thaw took 14.28 to 549.87 seconds initially and 21.22 to 587.13 seconds in the retest. The lowest temperatures during measurement were 41.31 °C and 39.82 °C, respectively. Neither run recorded a frozen tick.

For steady withdrawals, buffer requirements depend on the order of arrivals. The initial storage tank tasks needed five items per second. On both the space platform and Vulcanus the count was four in each of 30 one-second windows and eight in each of the other 30. The platform alternated, so one item of initial stock sufficed. On Vulcanus, four arrived in each of seconds 56 and 57, requiring two items in stock. Replaying the sequences under #formula(<eq:inventory>), 358 of 831 outlets with shortfalls needed more stock than their largest one-second deficit in the initial run, compared with 19 of 188 in the retest.

#include "generalization.typ"
