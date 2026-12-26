//! Optional native neighbourhood search. The child receives integer
//! factors only. The model and final physical checks stay in this process.
use super::finite::{Model, Solution};
use serde::Deserialize;
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::Path,
    process::{Child, Command, Stdio},
    sync::{mpsc, Arc, Mutex},
    time::Duration,
};

#[derive(Clone, Debug)]
pub struct ProposalWorker(Arc<Mutex<Session>>);

#[derive(Debug)]
struct Session {
    child: Child,
    send: mpsc::Sender<Vec<u8>>,
    receive: mpsc::Receiver<Result<Vec<u8>, String>>,
    name: String,
    stopped: bool,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[derive(Deserialize)]
struct Hello {
    version: u32,
    name: String,
}

#[derive(Deserialize)]
struct Reply {
    solutions: Vec<Vec<usize>>,
    #[serde(default)]
    sampled: u64,
    #[serde(default)]
    error: Option<String>,
}

pub(super) struct Contribution {
    pub name: String,
    pub samples: u64,
    pub proposals: Vec<Solution>,
    pub invalid: usize,
}

const LIMIT: u64 = 4 * 1024 * 1024;

impl Session {
    fn receive(&mut self) -> Result<Vec<u8>, String> {
        self.receive
            .recv_timeout(Duration::from_secs(60))
            .map_err(|e| match e {
                mpsc::RecvTimeoutError::Timeout => "求解后端在 60 秒内未返回结果".to_owned(),
                mpsc::RecvTimeoutError::Disconnected => "求解后端已退出".to_owned(),
            })?
    }
    fn exchange(&mut self, input: Vec<u8>) -> Result<Reply, String> {
        if self.stopped {
            return Err("求解后端已停止".into());
        }
        self.stopped = true;
        self.send
            .send(input)
            .map_err(|e| format!("无法发送求解模型 · {e}"))?;
        let reply = serde_json::from_slice(&self.receive()?)
            .map_err(|e| format!("求解后端返回值无效 · {e}"))?;
        self.stopped = false;
        Ok(reply)
    }
}

impl ProposalWorker {
    /// Only a trusted executable selected by the native caller can run.
    /// A layout, saved job or imported blueprint cannot select a worker.
    pub fn start(path: &Path) -> Result<Self, String> {
        let file = path
            .canonicalize()
            .map_err(|e| format!("无法找到求解后端 · {e}"))?;
        let mut command = if file.extension().is_some_and(|e| e == "py") {
            let mut python = Command::new("python");
            python.arg("-u").arg(&file);
            python
        } else {
            Command::new(&file)
        };
        let mut child = command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|e| format!("无法启动求解后端 · {e}"))?;
        let mut stdin = child.stdin.take().ok_or("求解后端没有输入管道")?;
        let (send, requests) = mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            for request in requests {
                if stdin
                    .write_all(&request)
                    .and_then(|_| stdin.flush())
                    .is_err()
                {
                    break;
                }
            }
        });
        let mut output = BufReader::new(child.stdout.take().ok_or("求解后端没有输出管道")?);
        let (tx, receive) = mpsc::sync_channel(1);
        std::thread::spawn(move || loop {
            let mut line = Vec::new();
            let result = match output.by_ref().take(LIMIT).read_until(b'\n', &mut line) {
                Ok(0) => break,
                Ok(_) if line.last() == Some(&b'\n') => Ok(line),
                _ => Err("求解后端响应超长或不完整".to_owned()),
            };
            let end = result.is_err();
            if tx.send(result).is_err() || end {
                break;
            }
        });
        let mut engine = Session {
            child,
            send,
            receive,
            name: String::new(),
            stopped: false,
        };
        let hello = serde_json::from_slice::<Hello>(&engine.receive()?)
            .map_err(|e| format!("求解后端握手失败 · {e}"))?;
        if hello.version != 1 || hello.name.is_empty() {
            return Err("求解后端版本不匹配".into());
        }
        engine.name = hello.name;
        Ok(Self(Arc::new(Mutex::new(engine))))
    }

    pub(super) fn propose(
        &self,
        model: &Model,
        hints: &[Solution],
        seed: u32,
    ) -> Result<Contribution, String> {
        let input = model.encode(hints, seed)?;
        let mut engine = self.0.lock().map_err(|_| "求解后端已断开")?;
        let name = engine.name.clone();
        let reply = engine.exchange(input)?;
        drop(engine);
        if let Some(e) = reply.error {
            return Err(e);
        }
        let mut proposals = Vec::new();
        let mut invalid = 0;
        for values in reply.solutions.into_iter().take(128) {
            if let Some(cost) = model.cost(&values) {
                proposals.push(Solution { cost, values });
            } else {
                invalid += 1;
            }
        }
        proposals.sort_unstable();
        proposals.dedup();
        Ok(Contribution {
            name,
            samples: reply.sampled,
            proposals,
            invalid,
        })
    }
}
