//! The payload stays UTF-8 across JavaScript messages. Converting the replay
//! through a JS object could round seeds or change integer-valued floats.
use super::{evaluate, Answer, Outcome, Branch, Queue, Search, MAX_THREADS};
use serde::{Deserialize, Serialize};
use serde_json::json;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Message {
    id: u64,
    trial: usize,
    payload: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    cached: Option<bool>,
    #[serde(default)]
    parent: Option<usize>,
    #[serde(default)]
    refinement: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    effort: Option<crate::plan::Effort>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    preview: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    slots: usize,
    #[serde(default)]
    answers: Vec<Message>,
}

#[derive(Deserialize)]
struct Fetch {
    id: u64,
    trial: usize,
    committed: usize,
    solved: usize,
}

fn decode<T: serde::de::DeserializeOwned>(s: &str) -> Answer<T> {
    serde_json::from_str(s).map_err(|e| format!("无效的并行搜索消息 · {e}"))
}

fn encode(v: &impl Serialize) -> Answer<String> {
    serde_json::to_string(v).map_err(|e| e.to_string())
}

impl Queue {
    pub(crate) fn busy(&self) -> bool {
        !self.running.is_empty()
    }

    pub(crate) fn idle(&self) -> bool {
        !self.busy() && self.frontier.is_none()
    }

    pub(crate) fn worker(&mut self, search: &Search, request: &str) -> Answer<String> {
        let Message {
            id, trial, payload, effort, preview, ..
        } = decode(request)?;
        if trial >= search.steps {
            return Err("试号超出当前搜索预算".into());
        }
        let parent: Option<Branch> = decode(&payload)?;
        // Resuming changes the coordinator's policy while workers retain their original plans.
        let mut local = search.job.clone();
        local.effort = effort.or(local.effort);
        let (outcome, board) = evaluate(&local, &search.plans, trial, parent.as_ref(), preview);
        let cached = Some(board.is_some());
        if let Some(v) = board {
            self.remote = Some((id, v));
        }
        encode(&Message {
            id,
            trial,
            payload: encode(&outcome)?,
            cached,
            parent: search.predecessor(trial),
            refinement: parent.is_some(),
            effort: None,
            preview: false,
        })
    }

    pub(crate) fn fetch(&self, search: &Search, request: &str) -> Answer<String> {
        let Fetch {
            id,
            trial,
            committed,
            solved,
        } = decode(request)?;
        if let Some((key, board)) = &self.remote {
            if id == *key
                && board.trial == trial
                && trial < search.steps
                && committed <= search.steps
                && solved > 0
                && solved <= committed
            {
                return Ok(search.present(board, committed, solved).to_string());
            }
        }
        Ok(json!({"miss":true}).to_string())
    }

    pub(crate) fn dispatch(&mut self, search: &mut Search, request: &str) -> Answer<String> {
        let Request { slots, answers } = decode(request)?;
        if slots > MAX_THREADS
            || answers.len() > self.running.len()
            || slots > MAX_THREADS - (self.running.len() - answers.len())
        {
            return Err("并发任务数量超出范围".into());
        }
        let mut received = std::collections::BTreeSet::new();
        let mut decoded = Vec::with_capacity(answers.len());
        for Message {
            id, trial, payload, ..
        } in answers
        {
            if !received.insert(id) || self.running.get(&id) != Some(&trial) {
                return Err("未知、重复或不匹配的搜索任务".into());
            }
            let mut outcome: Outcome = decode(&payload)?;
            if let Ok(score) = &mut outcome.result {
                score.task_id = Some(id);
            }
            for score in outcome.result.iter().chain(&outcome.peers) {
                let required = [
                    "area",
                    "arms",
                    "machines",
                    "beacons",
                    "belt_entities",
                    "pipe_entities",
                    "cost_index",
                ];
                if score.trial != trial || required.iter().any(|&k| !score.metrics[k].is_number()) {
                    return Err("无效的候选评分".into());
                }
            }
            decoded.push((id, trial, outcome));
        }
        for (id, trial, outcome) in decoded {
            self.receive(search, id, trial, outcome, None)?;
        }
        let tasks = self
            .issue(search, slots)?
            .into_iter()
            .map(|t| {
                Ok(Message {
                    id: t.id,
                    trial: t.trial,
                    payload: encode(&t.parent)?,
                    cached: None,
                    parent: search.predecessor(t.trial),
                    refinement: t.parent.is_some(),
                    effort: search.job.effort,
                    preview: search.telemetry.winner.is_none(),
                })
            })
            .collect::<Answer<Vec<_>>>()?;
        let mut status = search.progress()?;
        let best_id = search
            .telemetry
            .winner
            .and_then(|key| search.score(key))
            .and_then(|s| s.task_id);
        status["best_id"] = json!(best_id);
        status["tasks"] = json!(tasks);
        status["committed"] = json!(search.n);
        status["completed"] = json!(search.n);
        status["evaluated"] = json!(search.n);
        status["running"] = json!(self.running.len());
        status["done"] = json!(self.done(search));
        Ok(status.to_string())
    }
}
