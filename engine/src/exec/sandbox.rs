//! Local OS Bash Sandbox configuration, availability checks, and process isolation.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

use crate::permissions::glob_match;
use crate::session_state::Settings;

fn default_true() -> bool {
    true
}

fn default_denied_paths() -> Vec<String> {
    vec![
        "~/.ssh".to_string(),
        "~/.aws".to_string(),
        "**/.env*".to_string(),
    ]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub fail_if_unavailable: bool,
    #[serde(default)]
    pub auto_allow_sandboxed: bool,
    #[serde(default = "default_true")]
    pub allow_unsandboxed_fallback: bool,
    #[serde(default)]
    pub writable_roots: Vec<PathBuf>,
    #[serde(default = "default_denied_paths")]
    pub denied_paths: Vec<String>,
    #[serde(default)]
    pub excluded_commands: Vec<String>,
}

impl Default for SandboxConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            fail_if_unavailable: false,
            auto_allow_sandboxed: false,
            allow_unsandboxed_fallback: true,
            writable_roots: Vec::new(),
            denied_paths: default_denied_paths(),
            excluded_commands: Vec::new(),
        }
    }
}

impl SandboxConfig {
    pub fn from_settings(settings: &Settings, cwd: &Path) -> Self {
        let mut cfg = settings
            .get("sandbox")
            .and_then(|v| serde_json::from_value::<SandboxConfig>(v.clone()).ok())
            .unwrap_or_default();
        if let Some(obj) = settings.get("sandbox").and_then(Value::as_object) {
            if let Some(b) = obj.get("fail_if_unavailable").and_then(Value::as_bool) {
                cfg.fail_if_unavailable = b;
            }
            if let Some(b) = obj.get("auto_allow_sandboxed").and_then(Value::as_bool) {
                cfg.auto_allow_sandboxed = b;
            }
            if let Some(b) = obj.get("allow_unsandboxed_fallback").and_then(Value::as_bool) {
                cfg.allow_unsandboxed_fallback = b;
            }
        }
        if cfg.writable_roots.is_empty() {
            cfg.writable_roots = vec![cwd.to_path_buf(), std::env::temp_dir()];
        }
        cfg
    }

    pub fn is_excluded(&self, command: &str) -> bool {
        let trimmed = command.trim();
        self.excluded_commands.iter().any(|pat| {
            let pat = pat.trim();
            !pat.is_empty()
                && (trimmed == pat
                    || trimmed.starts_with(&format!("{pat} "))
                    || glob_match(pat, trimmed))
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SandboxBackend {
    Bubblewrap,
    Seatbelt,
    WindowsJob,
    Unavailable(String),
}

impl SandboxBackend {
    pub fn is_available(&self) -> bool {
        !matches!(self, SandboxBackend::Unavailable(_))
    }

    /// True only for kernel-level filesystem isolation (`bwrap`, `sandbox-exec`).
    /// Windows Job Objects + path guard provide partial/advisory isolation and
    /// must NOT unlock `auto_allow_sandboxed` for arbitrary mutating commands.
    pub fn has_full_fs_isolation(&self) -> bool {
        matches!(self, SandboxBackend::Bubblewrap | SandboxBackend::Seatbelt)
    }

    pub fn name(&self) -> &str {
        match self {
            SandboxBackend::Bubblewrap => "bwrap",
            SandboxBackend::Seatbelt => "sandbox-exec",
            SandboxBackend::WindowsJob => "windows-job",
            SandboxBackend::Unavailable(_) => "unavailable",
        }
    }
}

pub fn detect_backend() -> SandboxBackend {
    #[cfg(target_os = "linux")]
    {
        if which_exists("bwrap") {
            return SandboxBackend::Bubblewrap;
        }
        return SandboxBackend::Unavailable("bubblewrap (`bwrap`) not found in PATH".into());
    }
    #[cfg(target_os = "macos")]
    {
        if Path::new("/usr/bin/sandbox-exec").exists() {
            return SandboxBackend::Seatbelt;
        }
        return SandboxBackend::Unavailable("/usr/bin/sandbox-exec not found".into());
    }
    #[cfg(windows)]
    {
        return SandboxBackend::WindowsJob;
    }
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    {
        SandboxBackend::Unavailable("no native OS sandbox backend for this platform".into())
    }
}

#[cfg(target_os = "linux")]
fn which_exists(bin: &str) -> bool {
    let Some(path_var) = std::env::var_os("PATH") else {
        return false;
    };
    std::env::split_paths(&path_var).any(|dir| dir.join(bin).is_file())
}

/// Check whether `command` references a denied path pattern from `SandboxConfig`.
pub fn check_denied_paths(command: &str, denied_paths: &[String]) -> Option<String> {
    let home = dirs::home_dir().map(|p| p.to_string_lossy().replace('\\', "/"));
    let normalized_cmd = command.replace('\\', "/");
    for token in normalized_cmd.split_whitespace() {
        let tok = token.trim_matches(|c| matches!(c, '\'' | '"' | ';' | ',' | '(' | ')'));
        if tok.is_empty() {
            continue;
        }
        let expanded = if let (Some(rest), Some(h)) = (tok.strip_prefix("~/"), &home) {
            format!("{h}/{rest}")
        } else if tok == "~" {
            home.clone().unwrap_or_else(|| tok.to_string())
        } else {
            tok.to_string()
        };
        for pat in denied_paths {
            let pat_norm = pat.replace('\\', "/");
            let pat_expanded = if let (Some(rest), Some(h)) = (pat_norm.strip_prefix("~/"), &home) {
                format!("{h}/{rest}")
            } else {
                pat_norm.clone()
            };
            if tok == pat_norm
                || expanded == pat_expanded
                || expanded.starts_with(&format!("{pat_expanded}/"))
                || glob_match(&pat_norm, tok)
                || glob_match(&pat_expanded, &expanded)
                || tok
                    .rsplit('/')
                    .next()
                    .is_some_and(|base| glob_match(pat_norm.trim_start_matches("**/"), base))
            {
                return Some(pat.clone());
            }
        }
    }
    None
}

/// Build an OS-isolated command when `Bubblewrap` or `Seatbelt` is active,
/// or fall back to direct shell execution (with Windows Job enforcement attached after spawn).
pub fn wrap_shell_command(
    backend: &SandboxBackend,
    cfg: &SandboxConfig,
    shell: &str,
    command: &str,
) -> tokio::process::Command {
    match backend {
        SandboxBackend::Bubblewrap => {
            let mut c = tokio::process::Command::new("bwrap");
            c.args(["--ro-bind", "/", "/", "--dev", "/dev", "--proc", "/proc", "--die-with-parent"]);
            for root in &cfg.writable_roots {
                if root.exists() {
                    let s = root.to_string_lossy().to_string();
                    c.arg("--bind").arg(&s).arg(&s);
                }
            }
            for pat in &cfg.denied_paths {
                let p = expand_home(pat);
                if p.exists() && p.is_dir() {
                    c.arg("--tmpfs").arg(p.to_string_lossy().as_ref());
                }
            }
            c.arg("--");
            if shell == "bash" {
                c.args(["bash", "-lc", command]);
            } else {
                c.args([shell, "-c", command]);
            }
            c
        }
        SandboxBackend::Seatbelt => {
            let profile = build_seatbelt_profile(cfg);
            let mut c = tokio::process::Command::new("/usr/bin/sandbox-exec");
            c.args(["-p", &profile, "bash", "-lc", command]);
            c
        }
        SandboxBackend::WindowsJob | SandboxBackend::Unavailable(_) => {
            super::shell::shell_command(shell, command)
        }
    }
}

fn expand_home(raw: &str) -> PathBuf {
    if let Some(rest) = raw.strip_prefix("~/") {
        if let Some(h) = dirs::home_dir() {
            return h.join(rest);
        }
    }
    PathBuf::from(raw)
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn build_seatbelt_profile(cfg: &SandboxConfig) -> String {
    let mut out = String::from("(version 1)\n(allow default)\n(deny file-write*)\n");
    for root in &cfg.writable_roots {
        let esc = root.to_string_lossy().replace('"', "\\\"");
        out.push_str(&format!("(allow file-write* (subpath \"{esc}\"))\n"));
    }
    for denied in &cfg.denied_paths {
        if !denied.contains('*') {
            let esc = expand_home(denied).to_string_lossy().replace('"', "\\\"");
            out.push_str(&format!(
                "(deny file-read* file-write* (subpath \"{esc}\"))\n"
            ));
        }
    }
    out
}

#[cfg(windows)]
pub struct JobGuard {
    handle: *mut core::ffi::c_void,
}

#[cfg(windows)]
unsafe impl Send for JobGuard {}
#[cfg(windows)]
unsafe impl Sync for JobGuard {}

#[cfg(windows)]
impl Drop for JobGuard {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                CloseHandle(self.handle);
            }
        }
    }
}

#[cfg(not(windows))]
pub struct JobGuard;

#[cfg(windows)]
#[repr(C)]
struct JobObjectBasicLimitInformation {
    per_process_user_time_limit: i64,
    per_job_user_time_limit: i64,
    limit_flags: u32,
    minimum_working_set_size: usize,
    maximum_working_set_size: usize,
    active_process_limit: u32,
    affinity: usize,
    priority_class: u32,
    scheduling_class: u32,
}

#[cfg(windows)]
#[repr(C)]
struct IoCounters {
    read_operation_count: u64,
    write_operation_count: u64,
    other_operation_count: u64,
    read_transfer_count: u64,
    write_transfer_count: u64,
    other_transfer_count: u64,
}

#[cfg(windows)]
#[repr(C)]
struct JobObjectExtendedLimitInformation {
    basic_limit_information: JobObjectBasicLimitInformation,
    io_info: IoCounters,
    process_memory_limit: usize,
    job_memory_limit: usize,
    peak_process_memory_used: usize,
    peak_job_memory_used: usize,
}

#[cfg(windows)]
extern "system" {
    fn CreateJobObjectW(
        lp_job_attributes: *const core::ffi::c_void,
        lp_name: *const u16,
    ) -> *mut core::ffi::c_void;
    fn SetInformationJobObject(
        h_job: *mut core::ffi::c_void,
        job_object_information_class: u32,
        lp_job_object_information: *const core::ffi::c_void,
        cb_job_object_information_length: u32,
    ) -> i32;
    fn AssignProcessToJobObject(
        h_job: *mut core::ffi::c_void,
        h_process: *mut core::ffi::c_void,
    ) -> i32;
    fn CloseHandle(h_object: *mut core::ffi::c_void) -> i32;
}

/// Attach a Windows Job Object configured with `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE`
/// to the spawned child so all descendants terminate when the handle closes.
pub fn attach_process_sandbox(child: &tokio::process::Child) -> Option<JobGuard> {
    #[cfg(windows)]
    {
        const JOB_OBJECT_EXTENDED_LIMIT_INFORMATION: u32 = 9;
        const JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE: u32 = 0x0000_2000;
        let raw = child.raw_handle()?;
        unsafe {
            let job = CreateJobObjectW(core::ptr::null(), core::ptr::null());
            if job.is_null() {
                return None;
            }
            let mut info: JobObjectExtendedLimitInformation = core::mem::zeroed();
            info.basic_limit_information.limit_flags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let ok = SetInformationJobObject(
                job,
                JOB_OBJECT_EXTENDED_LIMIT_INFORMATION,
                &info as *const _ as *const core::ffi::c_void,
                core::mem::size_of::<JobObjectExtendedLimitInformation>() as u32,
            );
            if ok == 0 || AssignProcessToJobObject(job, raw) == 0 {
                CloseHandle(job);
                return None;
            }
            Some(JobGuard { handle: job })
        }
    }
    #[cfg(not(windows))]
    {
        let _ = child;
        Some(JobGuard)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sandbox_config_defaults_and_denied_paths() {
        let cfg = SandboxConfig::default();
        assert!(!cfg.enabled);
        assert!(cfg.allow_unsandboxed_fallback);
        assert!(check_denied_paths("cat ~/.ssh/id_rsa", &cfg.denied_paths).is_some());
        assert!(check_denied_paths("type .env.local", &cfg.denied_paths).is_some());
        assert!(check_denied_paths("cargo test", &cfg.denied_paths).is_none());
    }

    #[test]
    fn excluded_commands_match_prefix_and_glob() {
        let cfg = SandboxConfig {
            excluded_commands: vec!["docker".into(), "cargo *".into()],
            ..Default::default()
        };
        assert!(cfg.is_excluded("docker ps"));
        assert!(cfg.is_excluded("cargo test --lib"));
        assert!(!cfg.is_excluded("rm -rf /tmp/x"));
    }

    #[test]
    fn windows_job_backend_is_marked_partial_isolation() {
        assert!(!SandboxBackend::WindowsJob.has_full_fs_isolation());
        assert!(SandboxBackend::Bubblewrap.has_full_fs_isolation());
        assert!(SandboxBackend::Seatbelt.has_full_fs_isolation());
    }
}
