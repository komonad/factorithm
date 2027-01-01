//! Intra-trial telemetry stays separate from the deterministic search transcript.

#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "env")]
extern "C" {
    fn fbg_event(kind: u32, data: *const u8, len: usize, index: usize, count: usize);
}

#[derive(Clone, Copy)]
#[repr(usize)]
pub(crate) enum Phase {
    Place = 1,
    Route,
    Check,
    Export,
}

pub(crate) fn placement() {
    event(4, "安排设备与接口", Phase::Place as usize, 1);
}

/// Phase boundaries are independent of labels and nested iteration counters.
pub(crate) fn phase(step: Phase, label: &str) {
    #[cfg(target_arch = "wasm32")]
    event(4, label, step as usize, 0);
    #[cfg(not(target_arch = "wasm32"))]
    {
        let _ = step;
        stage(label);
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn congestion(current: usize, best: usize) {
    event(5, "", current, best);
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn candidate(row: &serde_json::Value) {
    event(6, &row.to_string(), 0, 0);
}

#[inline]
pub(crate) fn stage(label: &str) {
    step(label, 0, 0);
}

#[inline]
pub(crate) fn step(_label: &str, _index: usize, _count: usize) {
    event(0, _label, _index, _count);
}

/// The position in a candidate batch remains visible through nested routing passes.
pub(crate) fn batch(label:&str,index:usize,count:usize) {
    event(3,label,index,count);
}

/// One routed proposal can be retried on multiple placements within a trial.
pub(crate) fn route(error: Option<&str>) {
    event(2, error.unwrap_or_default(), 0, 0);
}

fn event(kind: u32, label: &str, index: usize, count: usize) {
    #[cfg(target_arch = "wasm32")]
    // The host copies UTF-8 synchronously and never reenters the engine.
    unsafe {
        fbg_event(kind, label.as_ptr(), label.len(), index, count);
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::{sync::OnceLock, time::Instant};
        static TRACE: OnceLock<Option<Instant>> = OnceLock::new();
        let Some(started) = TRACE.get_or_init(|| std::env::var_os("FBG_STAGE_TRACE").map(|_| Instant::now())) else {
            return;
        };
        eprintln!("{}", serde_json::json!({
            "event": match kind { 2=>"route", 3=>"batch", _=>"stage" }, "label": label,
            "index": index, "count": count, "elapsed_ms": started.elapsed().as_millis(),
            "thread": format!("{:?}", std::thread::current().id())
        }));
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) fn preview(layout: serde_json::Value) {
    let bytes = layout.to_string();
    // Memory can grow again as soon as this call returns.
    unsafe {
        fbg_event(1, bytes.as_ptr(), bytes.len(), 0, 0);
    }
}
