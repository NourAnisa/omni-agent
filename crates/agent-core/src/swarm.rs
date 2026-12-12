use crate::AgentSession;
use agent_proto::{AgentConfig, ModelRole};
use agent_sandbox::{LocalWorkspace, WorkspaceSandbox, WorktreeWorkspace};
use anyhow::Result;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::task::JoinSet;
use tracing::{info, warn};

#[derive(Debug, Clone)]
pub struct WorkerReport {
    pub worker_id: String,
    pub task: String,
    pub branch: Option<String>,
    pub provider: String,
    pub model: String,
    pub reply: String,
    pub tool_steps: usize,
    pub error: Option<String>,
}

/// Parallel multi-agent Swarm orchestrator inspired by Antigravity Swarm & omp.sh Git Worktrees.
pub struct SwarmOrchestrator {
    config: AgentConfig,
    workspace_dir: PathBuf,
    memory_root: Option<PathBuf>,
}

impl SwarmOrchestrator {
    pub fn new(config: AgentConfig, workspace_dir: PathBuf, memory_root: Option<PathBuf>) -> Self {
        Self {
            config,
            workspace_dir,
            memory_root,
        }
    }

    /// Runs a set of independent subtasks in parallel using `ModelRole::Coding` workers.
    /// When `use_worktrees` is true, each worker gets an isolated Git worktree branch.
    pub async fn run_parallel(
        &self,
        goal: &str,
        tasks: Vec<String>,
        use_worktrees: bool,
    ) -> Result<Vec<WorkerReport>> {
        let mut set = JoinSet::new();

        for (idx, task) in tasks.into_iter().enumerate() {
            let worker_id = format!("worker-{}", idx + 1);
            let cfg = self.config.clone();
            let repo_root = self.workspace_dir.clone();
            let mem_root = self.memory_root.clone();
            let goal_owned = goal.to_string();

            set.spawn(async move {
                let (sandbox, work_dir, branch): (
                    Arc<dyn WorkspaceSandbox>,
                    PathBuf,
                    Option<String>,
                ) = if use_worktrees {
                    match WorktreeWorkspace::create(repo_root.clone(), &worker_id).await {
                        Ok(wt) => {
                            let dir = wt.root_dir().to_path_buf();
                            let br = wt.branch_name().to_string();
                            (Arc::new(wt), dir, Some(br))
                        }
                        Err(err) => {
                            warn!(
                                worker = %worker_id,
                                error = %err,
                                "worktree creation failed, falling back to local workspace"
                            );
                            (
                                Arc::new(LocalWorkspace::new(repo_root.clone())),
                                repo_root,
                                None,
                            )
                        }
                    }
                } else {
                    (
                        Arc::new(LocalWorkspace::new(repo_root.clone())),
                        repo_root,
                        None,
                    )
                };

                info!(worker = %worker_id, task = %task, "starting swarm worker");
                let prompt = format!(
                    "Swarm Goal: {goal_owned}\n\
                     Your Assigned Subtask ({worker_id}): {task}\n\
                     Complete your subtask concisely and report what you did."
                );

                let result = match AgentSession::new_with_sandbox(
                    cfg,
                    work_dir,
                    mem_root,
                    ModelRole::Coding,
                    sandbox,
                ) {
                    Ok(mut session) => match session.send_user_message(prompt).await {
                        Ok(turn) => WorkerReport {
                            worker_id,
                            task,
                            branch,
                            provider: turn.provider,
                            model: turn.model,
                            reply: turn.reply,
                            tool_steps: turn.tool_steps,
                            error: None,
                        },
                        Err(err) => WorkerReport {
                            worker_id,
                            task,
                            branch,
                            provider: String::new(),
                            model: String::new(),
                            reply: String::new(),
                            tool_steps: 0,
                            error: Some(err.to_string()),
                        },
                    },
                    Err(err) => WorkerReport {
                        worker_id,
                        task,
                        branch,
                        provider: String::new(),
                        model: String::new(),
                        reply: String::new(),
                        tool_steps: 0,
                        error: Some(err.to_string()),
                    },
                };

                result
            });
        }

        let mut reports = Vec::new();
        while let Some(joined) = set.join_next().await {
            if let Ok(rep) = joined {
                reports.push(rep);
            }
        }
        reports.sort_by(|a, b| a.worker_id.cmp(&b.worker_id));
        Ok(reports)
    }
}
