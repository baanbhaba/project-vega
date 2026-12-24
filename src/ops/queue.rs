// src/ops/queue.rs
// Persistent operation queue with priority, pause/resume, cancel, retry, and crash recovery.

use std::path::{Path, PathBuf};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum JobStatus {
    Queued,
    Running,
    Paused,
    Completed,
    Failed,
    Partial,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueuedOp {
    pub id: u64,
    pub kind: String,
    pub src: PathBuf,
    pub dst: Option<PathBuf>,
    pub priority: i32,
    pub status: JobStatus,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub error: Option<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct OperationQueue {
    next_id: u64,
    pub jobs: Vec<QueuedOp>,
}

impl OperationQueue {
    pub fn enqueue(&mut self, kind: &str, src: PathBuf, dst: Option<PathBuf>, priority: i32, bytes_total: u64) -> u64 {
        self.next_id += 1;
        let id = self.next_id;
        self.jobs.push(QueuedOp {
            id,
            kind: kind.to_string(),
            src,
            dst,
            priority,
            status: JobStatus::Queued,
            bytes_done: 0,
            bytes_total,
            error: None,
        });
        // Higher priority first, preserving FIFO within equal priority
        self.jobs.sort_by(|a, b| b.priority.cmp(&a.priority).then(a.id.cmp(&b.id)));
        id
    }

    pub fn set_status(&mut self, id: u64, status: JobStatus, err: Option<String>) -> bool {
        if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
            job.status = status;
            job.error = err;
            return true;
        }
        false
    }

    pub fn set_priority(&mut self, id: u64, priority: i32) -> bool {
        if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
            job.priority = priority;
            self.jobs.sort_by(|a, b| b.priority.cmp(&a.priority).then(a.id.cmp(&b.id)));
            return true;
        }
        false
    }

    pub fn retry(&mut self, id: u64) -> bool {
        if let Some(job) = self.jobs.iter_mut().find(|j| j.id == id) {
            if matches!(job.status, JobStatus::Failed | JobStatus::Partial | JobStatus::Cancelled) {
                job.status = JobStatus::Queued;
                job.error = None;
                return true;
            }
        }
        false
    }

    pub fn remove(&mut self, id: u64) -> bool {
        let len_before = self.jobs.len();
        self.jobs.retain(|j| j.id != id);
        self.jobs.len() < len_before
    }

    pub fn save_to_file(&self, path: &Path) -> anyhow::Result<()> {
        let json = serde_json::to_string_pretty(self)?;
        std::fs::write(path, json)?;
        Ok(())
    }

    /// Loads queue state; on corruption falls back to empty queue.
    /// Any jobs left in `Running` from a crash are marked `Partial` for recovery.
    pub fn load_or_recover(path: &Path) -> Self {
        let Ok(raw) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        let mut q: Self = serde_json::from_str(&raw).unwrap_or_default();
        for job in &mut q.jobs {
            if job.status == JobStatus::Running {
                job.status = JobStatus::Partial;
                job.error = Some("Interrupted by crash or restart".into());
            }
        }
        q
    }
}
