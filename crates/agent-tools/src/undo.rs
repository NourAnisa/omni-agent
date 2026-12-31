//! Lightweight Smart Diff & 1-Click Undo Edit snapshot manager.
//! Stores pre-edit file snapshots under `~/.omni-agent/undo/history.json` (last 40 edits)
//! so any AI file edit or creation can be rolled back cleanly in one step.

use anyhow::{anyhow, Result};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const MAX_UNDO_ENTRIES: usize = 40;
const MAX_SNAPSHOT_BYTES: usize = 512 * 1024; // 512 KB cap per snapshot

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UndoEntry {
    pub id: String,
    pub timestamp: String,
    pub path: String,
    pub action: String,
    pub existed_before: bool,
    pub previous_content: Option<String>,
    pub diff_summary: String,
}

fn undo_store_path() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(".omni-agent")
        .join("undo")
        .join("history.json")
}

fn load_entries_from(store_path: &Path) -> Vec<UndoEntry> {
    fs::read_to_string(store_path)
        .ok()
        .and_then(|s| serde_json::from_str::<Vec<UndoEntry>>(&s).ok())
        .unwrap_or_default()
}

fn save_entries_to(store_path: &Path, entries: &[UndoEntry]) -> Result<()> {
    if let Some(parent) = store_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_string_pretty(entries)?;
    fs::write(store_path, json)?;
    Ok(())
}

/// Compute a concise human-readable line diff summary (`+added / -removed baris`).
pub fn compute_diff_summary(before: Option<&str>, after: &str) -> String {
    let old_lines: Vec<&str> = before.map(|b| b.lines().collect()).unwrap_or_default();
    let new_lines: Vec<&str> = after.lines().collect();
    if before.is_none() {
        return format!("file baru (+{} baris)", new_lines.len());
    }
    let mut added = 0usize;
    let mut removed = 0usize;
    let max_len = old_lines.len().max(new_lines.len());
    for i in 0..max_len {
        match (old_lines.get(i), new_lines.get(i)) {
            (Some(a), Some(b)) if a != b => {
                added += 1;
                removed += 1;
            }
            (None, Some(_)) => added += 1,
            (Some(_), None) => removed += 1,
            _ => {}
        }
    }
    format!("+{added} / -{removed} baris (total {} baris)", new_lines.len())
}

/// Snapshot a file BEFORE overwriting or editing it.
pub fn record_snapshot(target_path: &Path, action: &str, new_content: &str) -> String {
    let existed = target_path.is_file();
    let previous = if existed {
        fs::read_to_string(target_path)
            .ok()
            .filter(|s| s.len() <= MAX_SNAPSHOT_BYTES)
    } else {
        None
    };
    let diff = compute_diff_summary(previous.as_deref(), new_content);

    let store = undo_store_path();
    let mut entries = load_entries_from(&store);
    entries.push(UndoEntry {
        id: uuid::Uuid::new_v4().to_string()[..8].to_string(),
        timestamp: Utc::now().to_rfc3339(),
        path: target_path.display().to_string(),
        action: action.to_string(),
        existed_before: existed,
        previous_content: previous,
        diff_summary: diff.clone(),
    });
    if entries.len() > MAX_UNDO_ENTRIES {
        let excess = entries.len() - MAX_UNDO_ENTRIES;
        entries.drain(0..excess);
    }
    let _ = save_entries_to(&store, &entries);
    diff
}

/// List recent undoable file edits (newest first, without full file bodies).
pub fn list_recent_edits(limit: usize) -> Vec<serde_json::Value> {
    let entries = load_entries_from(&undo_store_path());
    entries
        .into_iter()
        .rev()
        .take(limit)
        .map(|e| {
            serde_json::json!({
                "id": e.id,
                "timestamp": e.timestamp,
                "path": e.path,
                "action": e.action,
                "existed_before": e.existed_before,
                "diff_summary": e.diff_summary
            })
        })
        .collect()
}

/// Roll back the last `count` file edits (or a specific snapshot `id`).
pub fn undo_edits(count: usize, target_id: Option<&str>) -> Result<String> {
    undo_edits_in_store(&undo_store_path(), count, target_id)
}

fn undo_edits_in_store(store_path: &Path, count: usize, target_id: Option<&str>) -> Result<String> {
    let mut entries = load_entries_from(store_path);
    if entries.is_empty() {
        return Err(anyhow!("Belum ada riwayat perubahan file yang bisa di-undo."));
    }

    let mut restored_logs = Vec::new();
    if let Some(id) = target_id {
        let pos = entries
            .iter()
            .rposition(|e| e.id == id)
            .ok_or_else(|| anyhow!("Snapshot undo dengan ID '{id}' tidak ditemukan."))?;
        let entry = entries.remove(pos);
        restored_logs.push(apply_restore(&entry)?);
    } else {
        let steps = count.clamp(1, 10).min(entries.len());
        for _ in 0..steps {
            if let Some(entry) = entries.pop() {
                restored_logs.push(apply_restore(&entry)?);
            }
        }
    }

    save_entries_to(store_path, &entries)?;
    Ok(format!(
        "Berhasil membatalkan {} perubahan file:\n- {}",
        restored_logs.len(),
        restored_logs.join("\n- ")
    ))
}

fn apply_restore(entry: &UndoEntry) -> Result<String> {
    let p = Path::new(&entry.path);
    if entry.existed_before {
        let prev = entry
            .previous_content
            .as_deref()
            .ok_or_else(|| anyhow!("Konten lama untuk {} terlalu besar untuk di-restore.", entry.path))?;
        if let Some(parent) = p.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(p, prev)?;
        Ok(format!("Dikembalikan: `{}` ({})", entry.path, entry.diff_summary))
    } else {
        if p.is_file() {
            fs::remove_file(p)?;
        }
        Ok(format!("Dihapus kembali file baru: `{}`", entry.path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_and_undo_restores_previous_content() {
        let tmp = std::env::temp_dir().join(format!("omni_undo_test_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&tmp).unwrap();
        let file = tmp.join("demo.txt");
        let store = tmp.join("history.json");
        fs::write(&file, "hello\nworld\n").unwrap();

        let prev = fs::read_to_string(&file).unwrap();
        let diff = compute_diff_summary(Some(&prev), "hello\nrust\nnew\n");
        assert!(diff.contains("+2 / -1"));

        let entry = UndoEntry {
            id: "abcd1234".into(),
            timestamp: Utc::now().to_rfc3339(),
            path: file.display().to_string(),
            action: "edit_file".into(),
            existed_before: true,
            previous_content: Some(prev),
            diff_summary: diff,
        };
        save_entries_to(&store, &[entry]).unwrap();
        fs::write(&file, "hello\nrust\nnew\n").unwrap();

        let msg = undo_edits_in_store(&store, 1, None).unwrap();
        assert!(msg.contains("Dikembalikan"));
        assert_eq!(fs::read_to_string(&file).unwrap(), "hello\nworld\n");
        let _ = fs::remove_dir_all(&tmp);
    }
}
