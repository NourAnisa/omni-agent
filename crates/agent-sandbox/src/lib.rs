use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use std::path::{Path, PathBuf};
use tokio::process::Command;
use tracing::info;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct ExecOutput {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

/// Swappable execution sandbox trait inspired by OpenHands (`LocalWorkspace`, `DockerWorkspace`)
/// and omp.sh / Antigravity (`WorktreeWorkspace`).
#[async_trait]
pub trait WorkspaceSandbox: Send + Sync {
    fn kind(&self) -> &'static str;
    fn root_dir(&self) -> &Path;
    async fn exec(&self, command: &str) -> Result<ExecOutput>;
    async fn cleanup(&self) -> Result<()> {
        Ok(())
    }
}

/// Direct local directory execution with destructive-command guardrails.
#[derive(Debug, Clone)]
pub struct LocalWorkspace {
    root: PathBuf,
}

impl LocalWorkspace {
    pub fn new(root: PathBuf) -> Self {
        Self { root }
    }
}

#[async_trait]
impl WorkspaceSandbox for LocalWorkspace {
    fn kind(&self) -> &'static str {
        "local"
    }

    fn root_dir(&self) -> &Path {
        &self.root
    }

    async fn exec(&self, command: &str) -> Result<ExecOutput> {
        check_command_safety(command)?;
        run_host_shell(&self.root, command).await
    }
}

/// Isolated Docker container workspace (OpenHands-style).
/// Mounts the target directory at `/workspace` inside an ephemeral container.
#[derive(Debug, Clone)]
pub struct DockerWorkspace {
    host_root: PathBuf,
    image: String,
    network_disabled: bool,
}

impl DockerWorkspace {
    pub fn new(host_root: PathBuf, image: impl Into<String>, network_disabled: bool) -> Self {
        Self {
            host_root,
            image: image.into(),
            network_disabled,
        }
    }

    pub async fn is_available() -> bool {
        Command::new("docker")
            .arg("version")
            .output()
            .await
            .map(|o| o.status.success())
            .unwrap_or(false)
    }
}

#[async_trait]
impl WorkspaceSandbox for DockerWorkspace {
    fn kind(&self) -> &'static str {
        "docker"
    }

    fn root_dir(&self) -> &Path {
        &self.host_root
    }

    async fn exec(&self, command: &str) -> Result<ExecOutput> {
        check_command_safety(command)?;
        let mount = format!("{}:/workspace", self.host_root.display());
        let mut args = vec![
            "run".to_string(),
            "--rm".to_string(),
            "-v".to_string(),
            mount,
            "-w".to_string(),
            "/workspace".to_string(),
        ];
        if self.network_disabled {
            args.push("--network".to_string());
            args.push("none".to_string());
        }
        args.push(self.image.clone());
        args.push("sh".to_string());
        args.push("-c".to_string());
        args.push(command.to_string());

        let output = Command::new("docker")
            .args(&args)
            .output()
            .await
            .context("failed to invoke docker CLI")?;

        Ok(ExecOutput {
            exit_code: output.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&output.stdout).to_string(),
            stderr: String::from_utf8_lossy(&output.stderr).to_string(),
        })
    }
}

/// Isolated Git Worktree workspace for parallel Swarm workers (omp.sh / Antigravity style).
#[derive(Debug, Clone)]
pub struct WorktreeWorkspace {
    repo_root: PathBuf,
    worktree_path: PathBuf,
    branch_name: String,
}

impl WorktreeWorkspace {
    /// Creates a new detached/branch git worktree under `.omni-worktrees/<worker-id>`.
    pub async fn create(repo_root: PathBuf, worker_label: &str) -> Result<Self> {
        let short_id = &Uuid::new_v4().to_string()[..8];
        let safe_label: String = worker_label
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
            .collect();
        let branch_name = format!("omni-swarm/{safe_label}-{short_id}");
        let worktree_path = repo_root
            .join(".omni-worktrees")
            .join(format!("{safe_label}-{short_id}"));

        if let Some(parent) = worktree_path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        info!(
            branch = %branch_name,
            path = %worktree_path.display(),
            "creating isolated git worktree"
        );

        let out = Command::new("git")
            .args([
                "worktree",
                "add",
                "-b",
                &branch_name,
                worktree_path
                    .to_str()
                    .ok_or_else(|| anyhow!("invalid path"))?,
            ])
            .current_dir(&repo_root)
            .output()
            .await
            .context("failed to execute git worktree add")?;

        if !out.status.success() {
            return Err(anyhow!(
                "git worktree add failed: {}",
                String::from_utf8_lossy(&out.stderr)
            ));
        }

        Ok(Self {
            repo_root,
            worktree_path,
            branch_name,
        })
    }

    pub fn branch_name(&self) -> &str {
        &self.branch_name
    }
}

#[async_trait]
impl WorkspaceSandbox for WorktreeWorkspace {
    fn kind(&self) -> &'static str {
        "git-worktree"
    }

    fn root_dir(&self) -> &Path {
        &self.worktree_path
    }

    async fn exec(&self, command: &str) -> Result<ExecOutput> {
        check_command_safety(command)?;
        run_host_shell(&self.worktree_path, command).await
    }

    async fn cleanup(&self) -> Result<()> {
        let _ = Command::new("git")
            .args([
                "worktree",
                "remove",
                "--force",
                self.worktree_path.to_str().unwrap_or_default(),
            ])
            .current_dir(&self.repo_root)
            .output()
            .await;
        let _ = Command::new("git")
            .args(["branch", "-D", &self.branch_name])
            .current_dir(&self.repo_root)
            .output()
            .await;
        Ok(())
    }
}

pub fn check_command_safety(cmd: &str) -> Result<()> {
    let lower = cmd.to_ascii_lowercase();
    let blocked = lower.contains("rm -rf /")
        || lower.contains("format ")
        || lower.contains("del /s /q c:\\")
        || lower.contains("git push --force");
    if blocked {
        return Err(anyhow!(
            "Security guardrail blocked potentially destructive command: {cmd}"
        ));
    }
    Ok(())
}

async fn run_host_shell(cwd: &Path, command: &str) -> Result<ExecOutput> {
    let output = if cfg!(target_os = "windows") {
        Command::new("powershell")
            .args(["-NoProfile", "-Command", command])
            .current_dir(cwd)
            .output()
            .await?
    } else {
        Command::new("sh")
            .args(["-c", command])
            .current_dir(cwd)
            .output()
            .await?
    };

    Ok(ExecOutput {
        exit_code: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).to_string(),
        stderr: String::from_utf8_lossy(&output.stderr).to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn local_workspace_executes_and_blocks_destructive() {
        let ws = LocalWorkspace::new(std::env::temp_dir());
        assert_eq!(ws.kind(), "local");
        let res = ws.exec("echo hello-sandbox").await.unwrap();
        assert_eq!(res.exit_code, 0);
        assert!(res.stdout.contains("hello-sandbox"));

        let blocked = ws.exec("rm -rf /").await;
        assert!(blocked.is_err());
    }
}
