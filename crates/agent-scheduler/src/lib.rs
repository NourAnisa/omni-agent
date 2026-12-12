use agent_core::AgentSession;
use agent_memory::MemoryStore;
use agent_proto::{ChatMessage, MessageRole, ScheduledJobConfig};
use anyhow::Result;
use chrono::{DateTime, Utc};
use serde::Serialize;
use std::fs;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Mutex;
use tracing::{info, warn};

#[derive(Debug, Clone, Serialize)]
pub struct JobStatus {
    pub name: String,
    pub interval_secs: u64,
    pub enabled: bool,
    pub run_count: u64,
    pub last_run: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DreamReport {
    pub sessions_scanned: usize,
    pub highlights_saved: usize,
    pub summary: String,
}

struct TrackedJob {
    config: ScheduledJobConfig,
    run_count: u64,
    last_run: Option<DateTime<Utc>>,
}

/// Manages periodic autonomous jobs, heartbeat ticks, and OpenClaw-style background
/// memory curation ("Dreaming").
pub struct SchedulerEngine {
    jobs: Arc<Mutex<Vec<TrackedJob>>>,
}

impl SchedulerEngine {
    pub fn new(initial_jobs: Vec<ScheduledJobConfig>) -> Self {
        let entries = initial_jobs
            .into_iter()
            .map(|config| TrackedJob {
                config,
                run_count: 0,
                last_run: None,
            })
            .collect();
        Self {
            jobs: Arc::new(Mutex::new(entries)),
        }
    }

    pub async fn list_jobs(&self) -> Vec<JobStatus> {
        let guard = self.jobs.lock().await;
        guard
            .iter()
            .map(|j| JobStatus {
                name: j.config.name.clone(),
                interval_secs: j.config.interval_secs,
                enabled: j.config.enabled,
                run_count: j.run_count,
                last_run: j.last_run,
            })
            .collect()
    }

    pub async fn add_job(&self, config: ScheduledJobConfig) {
        let mut guard = self.jobs.lock().await;
        guard.push(TrackedJob {
            config,
            run_count: 0,
            last_run: None,
        });
    }

    /// Spawns a background autonomous loop that checks due jobs every 15 seconds
    /// and executes them against the shared AgentSession.
    pub fn spawn_background_loop(
        self: &Arc<Self>,
        session: Arc<Mutex<AgentSession>>,
    ) -> tokio::task::JoinHandle<()> {
        let engine = Arc::clone(self);
        tokio::spawn(async move {
            loop {
                let has_enabled_jobs = {
                    let guard = engine.jobs.lock().await;
                    guard
                        .iter()
                        .any(|j| j.config.enabled && j.config.interval_secs > 0)
                };
                // Sleep longer when idle to keep CPU usage at ~0%
                let sleep_secs = if has_enabled_jobs { 15 } else { 60 };
                tokio::time::sleep(Duration::from_secs(sleep_secs)).await;
                if !has_enabled_jobs {
                    continue;
                }

                let now = Utc::now();
                let due_jobs: Vec<(usize, ScheduledJobConfig)> = {
                    let guard = engine.jobs.lock().await;
                    guard
                        .iter()
                        .enumerate()
                        .filter(|(_, j)| {
                            j.config.enabled
                                && j.config.interval_secs > 0
                                && match j.last_run {
                                    None => true,
                                    Some(prev) => {
                                        (now - prev).num_seconds() >= j.config.interval_secs as i64
                                    }
                                }
                        })
                        .map(|(i, j)| (i, j.config.clone()))
                        .collect()
                };

                for (idx, job) in due_jobs {
                    info!(job = %job.name, "executing scheduled autonomous job");
                    let prompt = format!("[Scheduled Job: {}]\n{}", job.name, job.prompt);
                    let run_res = {
                        let mut sess = session.lock().await;
                        let prev_role = sess.role;
                        sess.set_role(job.role);
                        let res = sess.send_user_message(prompt).await;
                        sess.set_role(prev_role);
                        res
                    };

                    if let Err(err) = run_res {
                        warn!(job = %job.name, error = %err, "scheduled job execution failed");
                    }

                    let mut guard = engine.jobs.lock().await;
                    if let Some(tracked) = guard.get_mut(idx) {
                        tracked.run_count += 1;
                        tracked.last_run = Some(Utc::now());
                    }
                }
            }
        })
    }

    /// Background Memory Curation ("Dreaming"):
    /// Scans recent session JSONL transcripts, extracts concise user-intent highlights,
    /// and appends a curated summary to `MEMORY.md` with provenance protection.
    pub fn run_dreaming_sweep(memory: &MemoryStore) -> Result<DreamReport> {
        let sessions_dir = memory.root().join("sessions");
        let mut sessions_scanned = 0;
        let mut user_topics: Vec<String> = Vec::new();

        if let Ok(entries) = fs::read_dir(&sessions_dir) {
            for entry in entries.flatten() {
                let transcript = entry.path().join("transcript.jsonl");
                if !transcript.exists() {
                    continue;
                }
                sessions_scanned += 1;
                if let Ok(raw) = fs::read_to_string(&transcript) {
                    for line in raw.lines().take(40) {
                        if let Ok(msg) = serde_json::from_str::<ChatMessage>(line) {
                            if msg.role == MessageRole::User {
                                let clean: String =
                                    msg.content.replace('\n', " ").chars().take(100).collect();
                                if !clean.trim().is_empty() && user_topics.len() < 5 {
                                    user_topics.push(clean);
                                }
                            }
                        }
                    }
                }
            }
        }

        let mut highlights_saved = 0;
        let summary = if user_topics.is_empty() {
            "No new session highlights to curate.".to_string()
        } else {
            let entry = format!(
                "Dreaming sweep ({sessions_scanned} sessions): recent focus -> {}",
                user_topics.join(" | ")
            );
            // Apply untrusted provenance guard so web-injected prompts never pollute MEMORY.md
            if memory.append_memory(&entry, false).is_ok() {
                highlights_saved = user_topics.len();
            }
            entry
        };

        info!(
            sessions = sessions_scanned,
            highlights = highlights_saved,
            "completed dreaming memory curation sweep"
        );

        Ok(DreamReport {
            sessions_scanned,
            highlights_saved,
            summary,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_proto::ModelRole;

    #[tokio::test]
    async fn scheduler_tracks_jobs_and_runs_dreaming() {
        let engine = SchedulerEngine::new(vec![ScheduledJobConfig {
            name: "daily-check".into(),
            interval_secs: 3600,
            prompt: "Check repo status".into(),
            role: ModelRole::Fast,
            enabled: true,
        }]);
        let list = engine.list_jobs().await;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "daily-check");

        let tmp = std::env::temp_dir().join("omni_dream_test");
        let _ = fs::remove_dir_all(&tmp);
        let mem = MemoryStore::open(Some(tmp.clone())).unwrap();
        mem.append_transcript("s1", &ChatMessage::user("Build Rust AI agent"))
            .unwrap();

        let report = SchedulerEngine::run_dreaming_sweep(&mem).unwrap();
        assert_eq!(report.sessions_scanned, 1);
        assert_eq!(report.highlights_saved, 1);
        let _ = fs::remove_dir_all(&tmp);
    }
}
