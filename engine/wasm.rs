//! One byte buffer and one incremental search per worker. Clients copy the
//! response before the next call, as any export can grow the linear memory.

use crate::search::{Queue, Search};
use serde_json::json;
use std::cell::RefCell;

const MAX_REQUEST: usize = 1 << 20;
const MAX_BATCH: usize = 8 << 20;
const MAX_BLUEPRINT: usize = 10 << 20;
// The transport serializes a base64 exchange string in a one-field JSON object.
const MAX_INSPECT: usize = MAX_BLUEPRINT + br#"{"blueprint":""}"#.len();
thread_local! {
    static IO: RefCell<Vec<u8>> = const { RefCell::new(Vec::new()) };
    static RUN: RefCell<Option<(Search, Queue)>> = const { RefCell::new(None) };
}

#[no_mangle]
pub extern "C" fn fbg_alloc(n: usize) -> *mut u8 {
    if n > MAX_INSPECT {
        return std::ptr::null_mut();
    }
    IO.with(|buf| {
        let mut buf = buf.borrow_mut();
        buf.resize(n, 0);
        buf.as_mut_ptr()
    })
}

fn dispatch(op: u32) -> Result<String, String> {
    if op == 0 {
        return Ok(crate::catalog());
    }
    if matches!(op, 4 | 10) {
        return RUN.with(|run| {
            let mut state = run.borrow_mut();
            let (job, queue) = state.as_mut().ok_or("没有正在运行的任务")?;
            if op == 4 {
                if !queue.idle() {
                    return Err("并行任务尚未合入，无法执行串行步骤".into());
                }
                job.step();
                return Ok(job.progress()?.to_string());
            }
            job.finish()
        });
    }
    IO.with(|buf| {
        let s = buf.borrow();
        match op {
            12 | 13 if s.len() > MAX_BATCH => return Err("并行批次超过 8 MiB".into()),
            8 | 12 | 13 => (),
            _ if s.len() > MAX_REQUEST => return Err("配置大小超过 1 MiB".into()),
            _ => (),
        }
        let config = std::str::from_utf8(&s).map_err(|_| "配置需要 UTF-8 编码")?;
        match op {
            1 => crate::plan(config),
            // Editor estimates need rates and equipment counts before any recovery floor is placed.
            16 => {
                let job = crate::plan::Job::parse(config)?;
                let plan = crate::plan::solve(&job)?;
                Ok(json!({
                    "surface":plan.surface, "inputs_s":plan.inputs_s,
                    "summary":{"minimum_machines":plan.summary["minimum_machines"],
                        "nodes":plan.nodes.iter().map(|n|json!({"count":n.count})).collect::<Vec<_>>()},
                    "solver":{"counts":plan.solver["counts"]}
                }).to_string())
            }
            2 => crate::generate(config),
            17 => {
                let metrics = serde_json::from_str(config).map_err(|_| "缺少已显示布局的评分")?;
                RUN.with(|run| {
                    let state = run.borrow();
                    let (search, _) = state.as_ref().ok_or("没有正在运行的任务")?;
                    Ok(json!({"retain":search.retain_display(&metrics)?}).to_string())
                })
            }
            11 => crate::equipment(config),
            3 => {
                let job = Search::new(config)?;
                let steps = job.steps;
                let parallelism = job.parallelism();
                RUN.with(|v| v.replace(Some((job, Queue::default()))));
                Ok(json!({"step":0,"steps":steps,"parallelism":parallelism}).to_string())
            }
            5 => crate::recipes(config),
            6 => crate::network(config, false),
            7 => crate::network(config, true),
            8 => {
                let source: serde_json::Value =
                    serde_json::from_str(config).map_err(|_| "需要蓝图交换串")?;
                let text = source["blueprint"].as_str().ok_or("缺少蓝图交换串")?;
                if text.len() > MAX_BLUEPRINT {
                    return Err("蓝图串超过 10 MiB".into());
                }
                if let Some(bounds) = source.get("redraw") {
                    let rect =
                        serde_json::from_value(bounds.clone()).map_err(|_| "重绘范围无效")?;
                    return crate::redraw::redraw(text, rect);
                }
                crate::inspect(text)
            }
            9 => {
                #[derive(serde::Deserialize)]
                struct More {
                    attempts: usize,
                }
                let more: More = serde_json::from_str(config).map_err(|_| "请指定追加轮数")?;
                RUN.with(|run| {
                    let mut state = run.borrow_mut();
                    let (job, queue) = state.as_mut().ok_or("没有正在运行的任务")?;
                    if !queue.idle() {
                        return Err("并行任务尚未合入，无法追加轮数".into());
                    }
                    job.extend(more.attempts)?;
                    Ok(
                        json!({"step":job.n,"steps":job.steps,"parallelism":job.parallelism()})
                            .to_string(),
                    )
                })
            }
            15 => {
                #[derive(serde::Deserialize)]
                struct Resume {
                    effort: crate::plan::Effort,
                }
                let next: Resume = serde_json::from_str(config).map_err(|_| "请指定求解强度")?;
                RUN.with(|run| {
                    let mut state = run.borrow_mut();
                    let (job, queue) = state.as_mut().ok_or("没有正在运行的任务")?;
                    if queue.busy() {
                        return Err("并行任务尚未合入，无法继续优化".into());
                    }
                    job.resume(next.effort);
                    Ok(json!({"step":job.n,"steps":job.steps,"effort":next.effort}).to_string())
                })
            }
            // The coordinator owns the frontier. Compute workers only read
            // the job and the explicit dependency carried by each message.
            12..=14 => RUN.with(|run| {
                let mut state = run.borrow_mut();
                let (job, queue) = state.as_mut().ok_or("没有正在运行的任务")?;
                match op {
                    12 => queue.dispatch(job, config),
                    13 => queue.worker(job, config),
                    _ => queue.fetch(job, config),
                }
            }),
            _ => Err("未知操作".into()),
        }
    })
}

#[no_mangle]
pub extern "C" fn fbg_run(op: u32) -> usize {
    let s = dispatch(op).unwrap_or_else(|err| json!({"error":err}).to_string());
    let n = s.len();
    IO.with(|buf| buf.replace(s.into_bytes()));
    n
}

#[no_mangle]
pub extern "C" fn fbg_output() -> *const u8 {
    IO.with(|buf| buf.borrow().as_ptr())
}
