//! An experiment owns its write data, settings, enabled mods, save and logs.
//! Changing a probe never writes into the player's mod or save directory.

use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::env;
use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::thread;
use std::time::{Duration, Instant};

use super::Result;

pub(super) const PROBE: &str = "science-eda-lab";
const DEPS: [&str; 2] = ["flib_0.17.2.zip", "EditorExtensions_2.6.1.zip"];

pub(super) fn verify_dependencies(report: &Value) -> Result<()> {
    for file in DEPS {
        let (name, version) = file
            .trim_end_matches(".zip")
            .rsplit_once('_')
            .ok_or("依赖版本缺失")?;
        if report["version"][name] != version
            || !report["dependencies"][file]
                .as_str()
                .is_some_and(|d| d.len() == 64 && d.bytes().all(|x| x.is_ascii_hexdigit()))
        {
            return Err(format!("缺少依赖版本或摘要 · {file}"));
        }
    }
    if report["version"][PROBE] != "0.1.0" {
        return Err("探针模组版本不符".into());
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct Installation {
    pub executable: PathBuf,
    pub data: PathBuf,
    pub mods: PathBuf,
}

fn home() -> Result<PathBuf> {
    env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
        .map(PathBuf::from)
        .ok_or_else(|| "无法定位用户主目录".into())
}

fn absolute(p: &Path) -> Result<PathBuf> {
    let expanded = if let Ok(rest) = p.strip_prefix("~") {
        home()?.join(rest)
    } else {
        p.to_owned()
    };
    std::path::absolute(&expanded).map_err(|e| format!("{} · {e}", expanded.display()))
}

fn env_path(key: &str) -> Option<PathBuf> {
    env::var_os(key)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
}

fn candidates(os: &str, user: &Path) -> (Vec<PathBuf>, Vec<PathBuf>) {
    match os {
        "windows" => {
            let programs =
                env_path("ProgramFiles").unwrap_or_else(|| PathBuf::from("C:/Program Files"));
            let steam = env_path("ProgramFiles(x86)")
                .unwrap_or_else(|| PathBuf::from("C:/Program Files (x86)"));
            let appdata = env_path("APPDATA").unwrap_or_else(|| user.join("AppData/Roaming"));
            (
                vec![
                    steam.join("Steam/steamapps/common/Factorio/bin/x64/factorio.exe"),
                    programs.join("Factorio/bin/x64/factorio.exe"),
                ],
                vec![appdata.join("Factorio/mods")],
            )
        }
        "macos" => {
            let support = user.join("Library/Application Support");
            let roots = [
                support.join("Steam/steamapps/common/Factorio"),
                PathBuf::from("/Applications"),
                user.join("Applications"),
            ];
            (
                roots
                    .iter()
                    .map(|p| p.join("factorio.app/Contents/MacOS/factorio"))
                    .collect(),
                vec![support.join("factorio/mods")],
            )
        }
        _ => {
            let flatpak = user.join(".var/app/com.valvesoftware.Steam");
            let mut roots = vec![
                user.join(".steam/steam"),
                user.join(".local/share/Steam"),
                flatpak.join(".local/share/Steam"),
            ];
            for root in &mut roots {
                *root = root.join("steamapps/common/Factorio");
            }
            roots.extend([
                user.join(".factorio"),
                user.join("factorio"),
                PathBuf::from("/opt/factorio"),
            ]);
            (
                roots.iter().map(|p| p.join("bin/x64/factorio")).collect(),
                vec![user.join(".factorio/mods"), flatpak.join(".factorio/mods")],
            )
        }
    }
}

fn game_paths() -> Result<(PathBuf, PathBuf, Vec<PathBuf>)> {
    let (mut bins, mut mod_dirs) = candidates(env::consts::OS, &home().unwrap_or_default());
    if let Some(p) = env::var_os("PATH") {
        let name = if cfg!(windows) {
            "factorio.exe"
        } else {
            "factorio"
        };
        if let Some(found) = env::split_paths(&p)
            .map(|d| d.join(name))
            .find(|p| p.is_file())
        {
            bins.insert(0, found);
        }
    }
    let exe = env_path("FACTORIO_EXE")
        .or_else(|| bins.into_iter().find(|p| p.is_file()))
        .ok_or("找不到 Factorio，请设置 FACTORIO_EXE")?;
    let executable = absolute(&exe)?;
    if !executable.is_file() {
        return Err(format!(
            "FACTORIO_EXE 文件不存在 · {}",
            executable.display()
        ));
    }
    let base = fs::canonicalize(&executable).unwrap_or_else(|_| executable.clone());
    let data = env_path("FACTORIO_DATA")
        .or_else(|| {
            base.ancestors()
                .skip(1)
                .take(3)
                .map(|p| p.join("data"))
                .find(|p| p.join("base/info.json").is_file())
        })
        .ok_or("请用 FACTORIO_DATA 指定游戏 data 目录")?;
    let data = absolute(&data)?;
    if !data.join("base/info.json").is_file() {
        return Err(format!(
            "FACTORIO_DATA 缺少 base/info.json · {}",
            data.display()
        ));
    }
    if let Some(parent) = data.parent() {
        mod_dirs.push(parent.join("mods"));
    }
    Ok((executable, data, mod_dirs))
}

pub fn locate() -> Result<Installation> {
    let (executable, data, mod_dirs) = game_paths()?;
    let mods = env_path("FACTORIO_MODS")
        .or_else(|| {
            mod_dirs
                .into_iter()
                .find(|p| DEPS.iter().all(|d| p.join(d).is_file()))
        })
        .ok_or_else(|| format!("请用 FACTORIO_MODS 指定包含 {} 的模组目录", DEPS.join("、")))?;
    let mods = absolute(&mods)?;
    for file in DEPS {
        if !mods.join(file).is_file() {
            return Err(format!("FACTORIO_MODS 缺少 {file} · {}", mods.display()));
        }
    }
    Ok(Installation {
        executable,
        data,
        mods,
    })
}

pub(crate) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn write(file: &Path, bytes: impl AsRef<[u8]>) -> Result<()> {
    fs::write(file, bytes).map_err(|e| format!("写入失败 {} · {e}", file.display()))
}

fn directory(p: &Path) -> Result<()> {
    fs::create_dir_all(p).map_err(|e| format!("无法建立 {} · {e}", p.display()))
}

pub(super) fn config_path(p: &Path) -> Result<String> {
    let raw = p.to_str().ok_or("Factorio 需要 UTF-8 路径")?;
    if raw.contains(['\r', '\n']) {
        return Err("路径含换行符".into());
    }
    let raw = raw.strip_prefix(r"\\?\").unwrap_or(raw);
    Ok(if cfg!(windows) {
        raw.replace('\\', "/")
    } else {
        raw.to_string()
    })
}

pub(super) struct Lab {
    pub root: PathBuf,
    pub script: PathBuf,
    pub output: PathBuf,
    exe: PathBuf,
    pub dependencies: Value,
    _lock: File,
}

/// Raw prototype dumps must exclude the measurement mod. Socket lookup
/// uses a script, but only needs the official expansion prototypes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Profile {
    Base,
    Expansion,
    Sockets,
    Benchmark,
}

impl Profile {
    pub(super) fn modules(self) -> Value {
        let expansion = self != Self::Base;
        let external = self == Self::Benchmark;
        let probe = matches!(self, Self::Sockets | Self::Benchmark);
        let flags = [
            ("base", true),
            ("elevated-rails", expansion),
            ("quality", expansion),
            ("recycler", expansion),
            ("space-age", expansion),
            ("flib", external),
            ("EditorExtensions", external),
            (PROBE, probe),
        ];
        json!({"mods":flags.map(|(name,enabled)|json!({"name":name,"enabled":enabled}))})
    }
}

pub(super) fn job_root(job: &str) -> Result<PathBuf> {
    if job.is_empty()
        || job.len() > 120
        || !job
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-')
    {
        return Err("实验名仅允许字母、数字、连字符和下划线".into());
    }
    let home = absolute(&env_path("FBG_HOME").unwrap_or_else(|| ".".into()))?;
    Ok(home.join(".work/fbg").join(job))
}

pub(super) fn lock(root: &Path) -> Result<File> {
    let lock = File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".fbg.lock"))
        .map_err(|e| format!("无法创建实验锁 · {e}"))?;
    lock.try_lock()
        .map_err(|e| format!("实验 {} 正在使用 · {e}", root.display()))?;
    Ok(lock)
}

impl Lab {
    pub fn new(job: &str) -> Result<Self> {
        Self::open(job, Profile::Benchmark)
    }

    pub(super) fn open(job: &str, profile: Profile) -> Result<Self> {
        let root = job_root(job)?;
        let (executable, data, external) = if profile == Profile::Benchmark {
            let inst = locate()?;
            (inst.executable, inst.data, Some(inst.mods))
        } else {
            let (exe, data, _) = game_paths()?;
            (exe, data, None)
        };
        directory(&root)?;
        let lock = lock(&root)?;
        let output = root.join("script-output");
        let mods = root.join("mods");
        let script = mods.join(format!("{PROBE}_0.1.0"));
        directory(&output)?;
        directory(&mods)?;
        let mut dependencies = json!({});
        if let Some(source) = external {
            for file in DEPS {
                let target = mods.join(file);
                let bytes =
                    fs::read(source.join(file)).map_err(|e| format!("无法读取 {file} · {e}"))?;
                if fs::read(&target).ok().as_deref() != Some(bytes.as_slice()) {
                    write(&target, &bytes)?;
                }
                dependencies[file] = json!(digest(&bytes));
            }
        }
        if matches!(profile, Profile::Sockets | Profile::Benchmark) {
            directory(&script)?;
            let mut required = vec!["base", "space-age"];
            if profile == Profile::Benchmark {
                required.push("EditorExtensions");
            }
            write(
                &script.join("info.json"),
                json!({
                    "name":PROBE,"title":"Factorithm lab","author":"Factorithm",
                    "version":"0.1.0","factorio_version":"2.1","dependencies":required
                })
                .to_string(),
            )?;
        }
        write(&mods.join("mod-list.json"), profile.modules().to_string())?;
        write(
            &root.join("config.ini"),
            format!(
                "[path]\nread-data={}\nwrite-data={}\n[general]\nlocale=en\n",
                config_path(&data)?,
                config_path(&root)?
            ),
        )?;
        Ok(Self {
            root,
            script,
            output,
            exe: executable,
            dependencies,
            _lock: lock,
        })
    }

    pub fn command(&self, phase: &str, args: &[&str], timeout: u64) -> Result<String> {
        let log = self.root.join(format!("{phase}.log"));
        let stream = File::create(&log).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(&self.exe);
        cmd.current_dir(&self.root)
            .arg("--config")
            .arg(self.root.join("config.ini"))
            .arg("--mod-directory")
            .arg(self.root.join("mods"))
            .arg("--disable-audio")
            .args(args)
            .stderr(stream.try_clone().map_err(|e| e.to_string())?)
            .stdout(stream);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000);
        }
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("无法运行 Factorio · {e}"))?;
        let start = Instant::now();
        let status = loop {
            if let Some(done) = child.try_wait().map_err(|e| e.to_string())? {
                break done;
            }
            if start.elapsed() > Duration::from_secs(timeout) {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "Factorio {phase} 超过 {timeout} 秒 · {}",
                    log.display()
                ));
            }
            thread::sleep(Duration::from_millis(50));
        };
        let bytes = fs::read(&log).map_err(|e| e.to_string())?;
        let text = String::from_utf8_lossy(&bytes);
        if !status.success() {
            let reason = text
                .split_once("FBG_INTERRUPTED: ")
                .and_then(|(_, s)| s.lines().next())
                .or_else(|| text.get(text.floor_char_boundary(text.len().saturating_sub(2600))..))
                .unwrap_or("");
            return Err(format!(
                "Factorio {phase} {status} · {reason} · {}",
                log.display()
            ));
        }
        Ok(text.into_owned())
    }

    pub fn configure(&self, control: &str, config: &Value) -> Result<()> {
        write(&self.script.join("control.lua"), control)?;
        let encoded = serde_json::to_string(&config.to_string()).map_err(|e| e.to_string())?;
        write(&self.script.join("cases.lua"), format!("return {encoded}"))
    }

    pub fn create(&self, fresh: bool) -> Result<PathBuf> {
        let save = self.root.join("empty.zip");
        if fresh || !save.is_file() {
            self.command(
                "create",
                &["--map-gen-seed", "1907", "--create", &config_path(&save)?],
                600,
            )?;
        }
        Ok(save)
    }

    pub fn clear(&self, name: &str) -> Result<()> {
        let file = self.output.join(name);
        if file.is_file() {
            fs::remove_file(&file).map_err(|e| format!("{} · {e}", file.display()))?;
        }
        Ok(())
    }

    pub fn read(&self, name: &str) -> Result<Value> {
        let file = self.output.join(name);
        let bytes = fs::read(&file).map_err(|e| format!("{} · {e}", file.display()))?;
        serde_json::from_slice(&bytes).map_err(|e| format!("{} · {e}", file.display()))
    }

    pub fn benchmark(
        &self,
        control: &str,
        config: &Value,
        ticks: u64,
        fresh: bool,
    ) -> Result<Value> {
        self.configure(control, config)?;
        let save = self.create(fresh)?;
        self.clear("results.json")?;
        self.command(
            "benchmark",
            &[
                "--benchmark",
                &config_path(&save)?,
                "--benchmark-ticks",
                &ticks.to_string(),
                "--benchmark-runs",
                "1",
            ],
            // The simulated window scales with tick count. Large factories
            // can run below ten times real time on a shared CPU.
            600.max(ticks.div_ceil(120)),
        )?;
        self.read("results.json")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_paths_cover_steam_portable_and_app_bundles() {
        let user = Path::new("user");
        let bins = |os| candidates(os, user).0;
        assert!(bins("windows")
            .iter()
            .any(|p| p.ends_with("steamapps/common/Factorio/bin/x64/factorio.exe")));
        assert!(bins("linux")
            .iter()
            .any(|p| p.ends_with("factorio/bin/x64/factorio")));
        assert!(bins("macos")
            .iter()
            .any(|p| p.ends_with("factorio.app/Contents/MacOS/factorio")));
        assert!(config_path(Path::new("a\nb")).is_err());
        for bad in ["", "..", "nested/job", "a:b"] {
            assert!(Lab::new(bad).is_err());
        }
    }
}
