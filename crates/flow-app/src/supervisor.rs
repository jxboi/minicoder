//! Keeping the background runner alive (docs/PUBLISHED-ROUTINES-PLAN.md,
//! Phase 3). On macOS a per-user `launchd` agent (a LaunchAgent plist in
//! `~/Library/LaunchAgents`) starts a headless dispatcher for a data folder at login
//! and restarts it if it exits. The desktop agent runs the app executable with
//! `--published-runner` so it retains the app’s Keychain identity. It is installed while
//! the folder has at least one routine that isn't paused, and removed when
//! the last one is paused or unpublished.
//!
//! The plist and `launchctl` calls sit behind [`LaunchAgents`], so tests use
//! a fake and never touch the real `~/Library/LaunchAgents`. Other platforms
//! report that supervision isn't supported yet: there the runner is
//! whatever `minicoder-cli serve --published` the user starts.
//!
//! For CLI-managed agents, the executable is selected by [`find_cli`]: `MINICODER_CLI`,
//! else this process when it is the CLI, else a `minicoder-cli` next to this
//! process's executable (`target/<profile>/` in development, `Contents/MacOS`
//! in a bundled app, where Tauri's `externalBin` puts sidecars), else one on
//! `PATH`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::APP_ID;

/// Overrides which `minicoder-cli` the agent starts.
pub const CLI_ENV: &str = "MINICODER_CLI";
/// `off` turns supervision off for this process (tests, CI).
pub const AGENTS_ENV: &str = "MINICODER_LAUNCH_AGENTS";
/// Overrides the agent's label (a uniquely named agent for a check).
pub const LABEL_ENV: &str = "MINICODER_AGENT_LABEL";
/// The runner's log, in the data folder.
pub const LOG_FILE: &str = "runner.log";

/// A loaded launchd job.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Job {
    /// Its process, while it runs.
    pub pid: Option<u32>,
    /// How its last process ended, if one did.
    pub last_exit: Option<i32>,
}

/// The per-user agents: plist files and `launchctl`. Blocking.
pub trait LaunchAgents: Send + Sync {
    /// Where the plist for `label` goes.
    fn plist_path(&self, label: &str) -> PathBuf;
    /// The plist's contents, or `None` if there's none.
    fn read_plist(&self, label: &str) -> Result<Option<String>, String>;
    fn write_plist(&self, label: &str, contents: &str) -> Result<(), String>;
    /// Removes the plist; fine if there's none.
    fn remove_plist(&self, label: &str) -> Result<(), String>;
    /// Loads the agent from its plist (`launchctl bootstrap`).
    fn load(&self, label: &str) -> Result<(), String>;
    /// Unloads the agent, stopping its process (`launchctl bootout`); fine
    /// if it isn't loaded.
    fn unload(&self, label: &str) -> Result<(), String>;
    /// The loaded job, or `None` if it isn't loaded.
    fn job(&self, label: &str) -> Result<Option<Job>, String>;
}

/// Where the agent stands, as **Live** shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum AgentState {
    /// Not on this OS (or turned off for this process, or no data folder).
    Unsupported,
    /// No routine needs it, and none is installed.
    Idle,
    /// Installed, loaded and its runner is going.
    Running,
    /// Loaded, but its process isn't going (it exited and launchd is
    /// waiting to restart it, or gave up).
    Stopped,
    /// The plist is there but launchd hasn't loaded it.
    NotLoaded,
    /// A routine needs it and there's no plist.
    Missing,
    /// The plist starts something else (another `minicoder-cli`, an older
    /// layout): repair rewrites it.
    Outdated,
    /// Installed though no routine needs it.
    Leftover,
}

impl AgentState {
    /// Whether "Repair" would change something.
    pub fn repairable(self) -> bool {
        matches!(
            self,
            Self::Stopped | Self::NotLoaded | Self::Missing | Self::Outdated | Self::Leftover
        )
    }
}

/// The agent for one data folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct AgentStatus {
    pub state: AgentState,
    /// Whether "Repair" would change something.
    pub repairable: bool,
    /// One line on what's going on, for people.
    pub detail: String,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// The plist's path.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plist: Option<String>,
    /// The `minicoder-cli` it starts.
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub program: Option<String>,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[ts(optional)]
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_exit: Option<i32>,
}

impl AgentStatus {
    fn unsupported(detail: impl Into<String>) -> Self {
        Self {
            state: AgentState::Unsupported,
            repairable: false,
            detail: detail.into(),
            label: None,
            plist: None,
            program: None,
            pid: None,
            last_exit: None,
        }
    }
}

/// Installs, removes and checks the runner's agent. Cheap to clone.
#[derive(Clone)]
pub struct Supervisor(Kind);

#[derive(Clone)]
enum Kind {
    /// Why there's no supervision here.
    Off(String),
    Agents {
        agents: Arc<dyn LaunchAgents>,
        /// The `minicoder-cli` to start, or why none was found.
        cli: Result<PathBuf, String>,
        desktop: bool,
        /// A label to use instead of the data folder's.
        label: Option<String>,
    },
}

impl Supervisor {
    /// This OS's supervision: `launchd` on macOS (unless `MINICODER_LAUNCH_AGENTS=off`),
    /// none elsewhere yet.
    pub fn platform() -> Self {
        Self::with_program(find_cli(), false)
    }

    /// Use the signed desktop executable itself so Keychain sees the same
    /// application identity when the editor window is closed.
    pub fn desktop() -> Self {
        Self::with_program(std::env::current_exe().map_err(|e| e.to_string()), true)
    }

    fn with_program(program: Result<PathBuf, String>, desktop: bool) -> Self {
        if std::env::var(AGENTS_ENV).is_ok_and(|v| v.eq_ignore_ascii_case("off")) {
            return Self::off(format!(
                "Runner supervision is turned off ({AGENTS_ENV}=off): run `minicoder-cli serve --published` yourself"
            ));
        }
        if !cfg!(target_os = "macos") {
            return Self::off(format!(
                "Runner supervision isn't supported on {} yet: run `minicoder-cli serve --published` to run published routines",
                std::env::consts::OS
            ));
        }
        let label = std::env::var(LABEL_ENV)
            .ok()
            .filter(|l| !l.trim().is_empty());
        match Launchctl::for_user() {
            Ok(agents) => Self(Kind::Agents {
                agents: Arc::new(agents),
                cli: program,
                label,
                desktop,
            }),
            Err(e) => Self::off(format!("Runner supervision isn't available: {e}")),
        }
    }

    /// No supervision, for this reason.
    pub fn off(why: impl Into<String>) -> Self {
        Self(Kind::Off(why.into()))
    }

    /// Supervision through `agents`, starting `cli`. `label` replaces the
    /// data folder's label (see [`label_for`]).
    pub fn new(
        agents: Arc<dyn LaunchAgents>,
        cli: Result<PathBuf, String>,
        label: Option<String>,
    ) -> Self {
        Self(Kind::Agents {
            agents,
            cli,
            label,
            desktop: false,
        })
    }

    /// The agent's state for `data_dir`; `wanted` says whether a routine
    /// needs it. Changes nothing.
    pub fn status(&self, data_dir: Option<&Path>, wanted: bool) -> AgentStatus {
        let (agents, cli, label, desktop) = match &self.0 {
            Kind::Off(why) => return AgentStatus::unsupported(why.clone()),
            Kind::Agents {
                agents,
                cli,
                label,
                desktop,
            } => (agents, cli, label, *desktop),
        };
        let Some(dir) = data_dir else {
            return AgentStatus::unsupported(
                "Runner supervision needs a data folder (this one is in memory)",
            );
        };
        let label = label.clone().unwrap_or_else(|| label_for(dir));
        let plist_path = agents.plist_path(&label);
        let mut status = AgentStatus {
            state: AgentState::Idle,
            repairable: false,
            detail: String::new(),
            label: Some(label.clone()),
            plist: Some(plist_path.display().to_string()),
            program: cli.as_ref().ok().map(|p| p.display().to_string()),
            pid: None,
            last_exit: None,
        };
        let installed = agents.read_plist(&label);
        let job = agents.job(&label);
        let (installed, job) = match (installed, job) {
            (Ok(i), Ok(j)) => (i, j),
            (Err(e), _) | (_, Err(e)) => {
                status.state = AgentState::Stopped;
                status.repairable = true;
                status.detail = format!("Couldn't check the runner's agent: {e}");
                return status;
            }
        };
        if let Some(job) = &job {
            status.pid = job.pid;
            status.last_exit = job.last_exit;
        }
        let desired = cli
            .as_ref()
            .ok()
            .map(|cli| agent_plist(&label, cli, dir, desktop));
        status.state = match (&installed, &job, wanted) {
            (None, None, false) => AgentState::Idle,
            (_, _, false) => AgentState::Leftover,
            (None, _, true) => AgentState::Missing,
            (Some(text), _, true) if desired.as_ref().is_some_and(|d| d != text) => {
                AgentState::Outdated
            }
            (Some(_), None, true) => AgentState::NotLoaded,
            (Some(_), Some(Job { pid: None, .. }), true) => AgentState::Stopped,
            (Some(_), Some(Job { pid: Some(_), .. }), true) => AgentState::Running,
        };
        status.repairable = status.state.repairable();
        status.detail = match status.state {
            AgentState::Idle => "No routine needs the runner: its agent isn't installed".into(),
            AgentState::Running => format!(
                "launchd keeps the runner going ({label}, process {})",
                status.pid.unwrap_or_default()
            ),
            AgentState::Stopped => match status.last_exit {
                Some(code) => {
                    format!("The runner exited (code {code}); launchd hasn't restarted it yet")
                }
                None => "The runner isn't going; launchd hasn't started it yet".into(),
            },
            AgentState::NotLoaded => "The runner's agent is installed but not loaded".into(),
            AgentState::Missing => "The runner's agent isn't installed".into(),
            AgentState::Outdated => "The runner's launch command has changed. Repair the agent to use the current runner.".into(),
            AgentState::Leftover => {
                "The runner's agent is installed, but no routine needs it".into()
            }
            AgentState::Unsupported => String::new(),
        };
        if let (Err(e), true) = (cli, wanted) {
            status.detail = format!("{} · {e}", status.detail);
        }
        status
    }

    /// Makes the agent match `wanted`: installs (or rewrites) and loads it
    /// if a routine needs it, restarting it if it's stopped; unloads and
    /// removes it if not. Returns where it stands after. What fails is in
    /// the status's detail: publishing doesn't fail for it.
    pub fn sync(&self, data_dir: Option<&Path>, wanted: bool) -> AgentStatus {
        let before = self.status(data_dir, wanted);
        let (
            Kind::Agents {
                agents,
                cli,
                desktop,
                ..
            },
            Some(dir),
            Some(label),
        ) = (&self.0, data_dir, before.label.clone())
        else {
            return before;
        };
        let done = if wanted {
            install(agents.as_ref(), cli, &label, dir, before.state, *desktop)
        } else {
            remove(agents.as_ref(), &label, before.state)
        };
        let mut after = self.status(data_dir, wanted);
        if let Err(e) = done {
            after.detail = format!("{} · {e}", after.detail);
        }
        after
    }
}

fn install(
    agents: &dyn LaunchAgents,
    cli: &Result<PathBuf, String>,
    label: &str,
    dir: &Path,
    state: AgentState,
    desktop: bool,
) -> Result<(), String> {
    if state == AgentState::Running {
        return Ok(());
    }
    let cli = cli.as_ref().map_err(String::clone)?;
    let desired = agent_plist(label, cli, dir, desktop);
    let loaded = agents.job(label)?.is_some();
    if agents.read_plist(label)?.as_deref() != Some(desired.as_str()) {
        if loaded {
            agents.unload(label)?;
        }
        agents.write_plist(label, &desired)?;
        return agents.load(label);
    }
    if state == AgentState::Stopped {
        agents.unload(label)?;
    }
    agents.load(label)
}

fn remove(agents: &dyn LaunchAgents, label: &str, state: AgentState) -> Result<(), String> {
    if state == AgentState::Idle {
        return Ok(());
    }
    if agents.job(label)?.is_some() {
        agents.unload(label)?;
    }
    agents.remove_plist(label)
}

/// The agent's label for a data folder: the app's id for the app's own
/// folder, with a short hash of the path for any other.
pub fn label_for(data_dir: &Path) -> String {
    let base = format!("{APP_ID}.runner");
    if crate::default_data_dir().is_some_and(|d| same_path(&d, data_dir)) {
        return base;
    }
    let path = data_dir
        .canonicalize()
        .unwrap_or_else(|_| data_dir.to_path_buf());
    format!(
        "{base}.{:08x}",
        fnv1a(path.to_string_lossy().as_bytes()) as u32
    )
}

fn same_path(a: &Path, b: &Path) -> bool {
    a == b
        || a.canonicalize()
            .ok()
            .zip(b.canonicalize().ok())
            .is_some_and(|(a, b)| a == b)
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, b| {
        (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3)
    })
}

/// The agent's plist: `minicoder-cli --data-dir <dir> --no-keychain serve
/// --published`, started at load (login) and kept alive, logging to
/// `runner.log` in the data folder. The standalone CLI gets no Keychain access.
pub fn plist(label: &str, cli: &Path, data_dir: &Path) -> String {
    agent_plist(label, cli, data_dir, false)
}

fn agent_plist(label: &str, cli: &Path, data_dir: &Path, desktop: bool) -> String {
    let log = data_dir.join(LOG_FILE);
    let args = if desktop {
        vec![cli.display().to_string(), "--published-runner".into()]
    } else {
        vec![
            cli.display().to_string(),
            "--data-dir".into(),
            data_dir.display().to_string(),
            "--no-keychain".into(),
            "serve".into(),
            "--published".into(),
        ]
    };
    let args: String = args
        .iter()
        .map(|a| format!("\n        <string>{}</string>", xml(a)))
        .collect();
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>{args}
    </array>
    <key>RunAtLoad</key>
    <true/>
    <key>KeepAlive</key>
    <true/>
    <key>ThrottleInterval</key>
    <integer>30</integer>
    <key>ProcessType</key>
    <string>Background</string>
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>
"#,
        label = xml(label),
        log = xml(&log.display().to_string()),
    )
}

fn xml(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

/// The `minicoder-cli` the agent should start: `MINICODER_CLI`; this
/// process, if it is `minicoder-cli`; a `minicoder-cli` beside this
/// process's executable (development builds share `target/<profile>`, and a
/// bundled app has its sidecar in `Contents/MacOS`); one on `PATH`.
pub fn find_cli() -> Result<PathBuf, String> {
    let name = format!("minicoder-cli{}", std::env::consts::EXE_SUFFIX);
    if let Some(path) = std::env::var_os(CLI_ENV).filter(|v| !v.is_empty()) {
        let path = PathBuf::from(path);
        return if path.is_file() {
            Ok(path)
        } else {
            Err(format!(
                "{CLI_ENV} is {}, which isn't a file",
                path.display()
            ))
        };
    }
    let exe = std::env::current_exe().ok();
    let exe = exe.map(|e| e.canonicalize().unwrap_or(e));
    if let Some(exe) = &exe {
        if exe.file_name().is_some_and(|n| n == name.as_str()) {
            return Ok(exe.clone());
        }
        if let Some(beside) = exe.parent().map(|d| d.join(&name))
            && beside.is_file()
        {
            return Ok(beside);
        }
    }
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .map(|d| d.join(&name))
        .find(|p| p.is_file())
        .ok_or_else(|| {
            format!(
                "couldn't find minicoder-cli (build it with `cargo build -p minicoder-cli`, or set {CLI_ENV})"
            )
        })
}

/// The real agents: plists in `~/Library/LaunchAgents`, loaded into the
/// user's GUI domain with `launchctl`.
pub struct Launchctl {
    dir: PathBuf,
    domain: String,
}

impl Launchctl {
    /// The logged-in user's agents.
    pub fn for_user() -> Result<Self, String> {
        let home = std::env::var_os("HOME")
            .filter(|h| !h.is_empty())
            .ok_or("HOME isn't set")?;
        let uid = Command::new("/usr/bin/id")
            .arg("-u")
            .output()
            .map_err(|e| format!("couldn't run id: {e}"))?;
        let uid = String::from_utf8_lossy(&uid.stdout).trim().to_string();
        if uid.is_empty() {
            return Err("couldn't find the user id".into());
        }
        Ok(Self {
            dir: PathBuf::from(home).join("Library/LaunchAgents"),
            domain: format!("gui/{uid}"),
        })
    }

    fn launchctl(&self, args: &[&str]) -> Result<std::process::Output, String> {
        Command::new("/bin/launchctl")
            .args(args)
            .output()
            .map_err(|e| format!("couldn't run launchctl: {e}"))
    }
}

impl LaunchAgents for Launchctl {
    fn plist_path(&self, label: &str) -> PathBuf {
        self.dir.join(format!("{label}.plist"))
    }

    fn read_plist(&self, label: &str) -> Result<Option<String>, String> {
        match std::fs::read_to_string(self.plist_path(label)) {
            Ok(text) => Ok(Some(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn write_plist(&self, label: &str, contents: &str) -> Result<(), String> {
        std::fs::create_dir_all(&self.dir).map_err(|e| format!("{}: {e}", self.dir.display()))?;
        let path = self.plist_path(label);
        std::fs::write(&path, contents).map_err(|e| format!("{}: {e}", path.display()))
    }

    fn remove_plist(&self, label: &str) -> Result<(), String> {
        match std::fs::remove_file(self.plist_path(label)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
            _ => Ok(()),
        }
    }

    fn load(&self, label: &str) -> Result<(), String> {
        let path = self.plist_path(label);
        let out = self.launchctl(&["bootstrap", &self.domain, &path.to_string_lossy()])?;
        if out.status.success() || self.job(label)?.is_some() {
            Ok(())
        } else {
            Err(format!(
                "launchctl bootstrap failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }

    fn unload(&self, label: &str) -> Result<(), String> {
        let out = self.launchctl(&["bootout", &format!("{}/{label}", self.domain)])?;
        if out.status.success() || self.job(label)?.is_none() {
            Ok(())
        } else {
            Err(format!(
                "launchctl bootout failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }

    fn job(&self, label: &str) -> Result<Option<Job>, String> {
        let out = self.launchctl(&["print", &format!("{}/{label}", self.domain)])?;
        if !out.status.success() {
            return Ok(None);
        }
        Ok(Some(parse_print(&String::from_utf8_lossy(&out.stdout))))
    }
}

/// Reads `pid` and `last exit code` from `launchctl print` (the job's own
/// top-level lines, tab-indented once).
pub fn parse_print(text: &str) -> Job {
    let mut job = Job::default();
    for line in text.lines() {
        let Some(line) = line.strip_prefix('\t') else {
            continue;
        };
        if line.starts_with('\t') {
            continue;
        }
        if let Some(v) = line.strip_prefix("pid = ") {
            job.pid = v.trim().parse().ok();
        } else if let Some(v) = line.strip_prefix("last exit code = ") {
            job.last_exit = v.trim().parse().ok();
        }
    }
    job
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_launchctl_print() {
        let text = "gui/501/dev.minicoder.desktop.runner = {\n\tactive count = 1\n\tpath = /Users/me/Library/LaunchAgents/x.plist\n\tstate = running\n\n\tprogram = /x/minicoder-cli\n\targuments = {\n\t\tpid = 9\n\t}\n\n\tpid = 4242\n\tlast exit code = (never exited)\n}\n";
        assert_eq!(
            parse_print(text),
            Job {
                pid: Some(4242),
                last_exit: None
            }
        );
        let stopped = "x = {\n\tstate = not running\n\tlast exit code = 2\n}\n";
        assert_eq!(
            parse_print(stopped),
            Job {
                pid: None,
                last_exit: Some(2)
            }
        );
    }

    #[test]
    fn labels_and_plists() {
        let dir = Path::new("/tmp/some folder/data");
        let label = label_for(dir);
        assert!(
            label.starts_with("dev.minicoder.desktop.runner."),
            "{label}"
        );
        assert_eq!(label, label_for(dir));
        let desktop = agent_plist(&label, Path::new("/bundle/App"), dir, true);
        let args = desktop
            .split("<array>")
            .nth(1)
            .unwrap()
            .split("</array>")
            .next()
            .unwrap();
        assert_eq!(args.matches("<string>").count(), 2);
        assert!(args.contains("<string>/bundle/App</string>"));
        assert!(args.contains("<string>--published-runner</string>"));
        let text = plist(&label, Path::new("/opt/m&c/minicoder-cli"), dir);
        assert!(text.contains("<string>/opt/m&amp;c/minicoder-cli</string>"));
        assert!(text.contains("<string>--published</string>"));
        assert!(text.contains("/tmp/some folder/data/runner.log"));
    }
}
