use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

const BACKUP_FOLDER_NAME: &str = "OmniAgent-Backup";
const BACKUP_FILE_NAME: &str = "omni-agent-chat-backup.json";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GDriveAccountInfo {
    pub id: String,
    pub email: String,
    pub token_file: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct RegistryFile {
    pub active_id: Option<String>,
    pub accounts: Vec<GDriveAccountInfo>,
}

#[derive(Debug, Clone, Serialize)]
pub struct GDriveStatus {
    pub connected: bool,
    pub gdrive_rust_dir: Option<String>,
    pub active_account_id: Option<String>,
    pub active_email: Option<String>,
    pub accounts: Vec<GDriveAccountInfo>,
    pub message: String,
}

/// Locate the user's local `gdrive-rust` directory containing `client_secret.json` and `accounts/`.
pub fn find_gdrive_rust_dir() -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(env_dir) = std::env::var("GDRIVE_RUST_DIR") {
        candidates.push(PathBuf::from(env_dir));
    }
    if let Some(docs) = dirs::document_dir() {
        candidates.push(docs.join("gdrive-rust"));
    }
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join("Documents").join("gdrive-rust"));
        candidates.push(home.join("Downloads").join("gdrive-rust"));
        candidates.push(home.join(".omni-agent").join("gdrive-rust"));
    }
    for dir in candidates {
        if dir.join("client_secret.json").exists() && dir.join("accounts").join("registry.json").exists() {
            return Some(dir);
        }
    }
    None
}

pub fn get_status() -> GDriveStatus {
    let Some(dir) = find_gdrive_rust_dir() else {
        return GDriveStatus {
            connected: false,
            gdrive_rust_dir: None,
            active_account_id: None,
            active_email: None,
            accounts: vec![],
            message: "Folder gdrive-rust (client_secret.json & accounts/registry.json) belum ditemukan di Documents/gdrive-rust.".to_string(),
        };
    };

    let reg_path = dir.join("accounts").join("registry.json");
    let reg: RegistryFile = match fs::read_to_string(&reg_path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
    {
        Some(r) => r,
        None => {
            return GDriveStatus {
                connected: false,
                gdrive_rust_dir: Some(dir.display().to_string()),
                active_account_id: None,
                active_email: None,
                accounts: vec![],
                message: "File accounts/registry.json di gdrive-rust tidak valid.".to_string(),
            };
        }
    };

    let active_acc = reg
        .active_id
        .as_deref()
        .and_then(|aid| reg.accounts.iter().find(|a| a.id == aid))
        .or_else(|| reg.accounts.first())
        .cloned();

    GDriveStatus {
        connected: active_acc.is_some(),
        gdrive_rust_dir: Some(dir.display().to_string()),
        active_account_id: active_acc.as_ref().map(|a| a.id.clone()),
        active_email: active_acc.as_ref().map(|a| a.email.clone()),
        accounts: reg.accounts,
        message: match &active_acc {
            Some(a) => format!("Terhubung ke Google Drive ({})", a.email),
            None => "Belum ada akun Google yang login di gdrive-rust.".to_string(),
        },
    }
}

/// Extract client_id, client_secret, token_uri from gdrive-rust's client_secret.json
fn read_client_credentials(dir: &Path) -> Result<(String, String, String)> {
    let raw = fs::read_to_string(dir.join("client_secret.json"))
        .context("Gagal membaca client_secret.json")?;
    let val: serde_json::Value = serde_json::from_str(&raw)?;
    let root = val.get("installed").or_else(|| val.get("web")).unwrap_or(&val);
    let client_id = root
        .get("client_id")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("client_id tidak ditemukan di client_secret.json"))?
        .to_string();
    let client_secret = root
        .get("client_secret")
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("client_secret tidak ditemukan di client_secret.json"))?
        .to_string();
    let token_uri = root
        .get("token_uri")
        .and_then(|v| v.as_str())
        .unwrap_or("https://oauth2.googleapis.com/token")
        .to_string();
    Ok((client_id, client_secret, token_uri))
}

/// Read refresh_token (and fallback access_token) from yup-oauth2 persisted token JSON file
fn read_account_tokens(dir: &Path, account_id: Option<&str>) -> Result<(String, Option<String>, Option<String>)> {
    let reg: RegistryFile = serde_json::from_str(
        &fs::read_to_string(dir.join("accounts").join("registry.json"))
            .context("Gagal membaca accounts/registry.json")?,
    )?;

    let acc = account_id
        .and_then(|aid| reg.accounts.iter().find(|a| a.id == aid))
        .or_else(|| {
            reg.active_id
                .as_deref()
                .and_then(|aid| reg.accounts.iter().find(|a| a.id == aid))
        })
        .or_else(|| reg.accounts.first())
        .ok_or_else(|| anyhow!("Tidak ada akun Google tersimpan di gdrive-rust"))?;

    let token_path = dir.join(&acc.token_file);
    let raw = fs::read_to_string(&token_path)
        .with_context(|| format!("Gagal membaca token file {}", token_path.display()))?;
    let val: serde_json::Value = serde_json::from_str(&raw)?;

    let entry = if let Some(arr) = val.as_array() {
        arr.first().ok_or_else(|| anyhow!("Token array kosong"))?
    } else {
        &val
    };
    let tok_obj = entry.get("token").unwrap_or(entry);
    let refresh_token = tok_obj
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let access_token = tok_obj
        .get("access_token")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());

    Ok((acc.email.clone(), refresh_token, access_token))
}

/// Obtain a fresh Google OAuth2 access token using gdrive-rust's saved refresh_token.
async fn get_fresh_access_token(
    client: &reqwest::Client,
    account_id: Option<&str>,
) -> Result<(String, String)> {
    let dir = find_gdrive_rust_dir()
        .ok_or_else(|| anyhow!("Folder gdrive-rust tidak ditemukan di Documents/gdrive-rust"))?;
    let (client_id, client_secret, token_uri) = read_client_credentials(&dir)?;
    let (email, refresh_token, fallback_access) = read_account_tokens(&dir, account_id)?;

    if let Some(rt) = refresh_token {
        let resp = client
            .post(&token_uri)
            .form(&[
                ("client_id", client_id.as_str()),
                ("client_secret", client_secret.as_str()),
                ("refresh_token", rt.as_str()),
                ("grant_type", "refresh_token"),
            ])
            .send()
            .await
            .context("Gagal menghubungi Google OAuth2 token endpoint")?;
        if resp.status().is_success() {
            let body: serde_json::Value = resp.json().await?;
            if let Some(at) = body.get("access_token").and_then(|v| v.as_str()) {
                return Ok((email, at.to_string()));
            }
        } else {
            let status = resp.status();
            let err_txt = resp.text().await.unwrap_or_default();
            return Err(anyhow!(
                "Gagal refresh token Google Drive (HTTP {status}): {err_txt}"
            ));
        }
    }

    if let Some(at) = fallback_access {
        return Ok((email, at));
    }
    Err(anyhow!(
        "Token Google Drive tidak ditemukan. Silakan buka aplikasi gdrive-rust dan login ulang."
    ))
}

async fn find_or_create_backup_folder(
    client: &reqwest::Client,
    access_token: &str,
) -> Result<String> {
    let q = format!(
        "name='{}' and mimeType='application/vnd.google-apps.folder' and trashed=false",
        BACKUP_FOLDER_NAME
    );
    let resp = client
        .get("https://www.googleapis.com/drive/v3/files")
        .bearer_auth(access_token)
        .query(&[("q", q.as_str()), ("fields", "files(id,name)")])
        .send()
        .await?;
    if !resp.status().is_success() {
        let st = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        return Err(anyhow!("Google Drive list folder error ({st}): {txt}"));
    }
    let body: serde_json::Value = resp.json().await?;
    if let Some(id) = body["files"]
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|f| f["id"].as_str())
    {
        return Ok(id.to_string());
    }

    // Create folder
    let create_resp = client
        .post("https://www.googleapis.com/drive/v3/files")
        .bearer_auth(access_token)
        .json(&serde_json::json!({
            "name": BACKUP_FOLDER_NAME,
            "mimeType": "application/vnd.google-apps.folder"
        }))
        .send()
        .await?;
    if !create_resp.status().is_success() {
        let st = create_resp.status();
        let txt = create_resp.text().await.unwrap_or_default();
        return Err(anyhow!("Gagal membuat folder OmniAgent-Backup ({st}): {txt}"));
    }
    let created: serde_json::Value = create_resp.json().await?;
    created["id"]
        .as_str()
        .map(|s| s.to_string())
        .ok_or_else(|| anyhow!("ID folder baru tidak dikembalikan Google Drive"))
}

async fn find_backup_file_id(
    client: &reqwest::Client,
    access_token: &str,
    folder_id: &str,
) -> Result<Option<String>> {
    let q = format!(
        "name='{}' and '{}' in parents and trashed=false",
        BACKUP_FILE_NAME, folder_id
    );
    let resp = client
        .get("https://www.googleapis.com/drive/v3/files")
        .bearer_auth(access_token)
        .query(&[("q", q.as_str()), ("fields", "files(id,name,modifiedTime)")])
        .send()
        .await?;
    if !resp.status().is_success() {
        return Ok(None);
    }
    let body: serde_json::Value = resp.json().await?;
    Ok(body["files"]
        .as_array()
        .and_then(|arr| arr.first())
        .and_then(|f| f["id"].as_str())
        .map(|s| s.to_string()))
}

/// Build full Omni Agent backup payload including ALL chat sessions + memory + learned skills.
pub fn build_full_backup_json(root: &Path, config_path: &Path) -> serde_json::Value {
    let read_opt = |p: PathBuf| fs::read_to_string(p).unwrap_or_default();

    let mut skills = serde_json::Map::new();
    let learned = root.join("skills").join("learned");
    if let Ok(entries) = fs::read_dir(&learned) {
        for e in entries.flatten() {
            if e.path().extension().and_then(|s| s.to_str()) == Some("md") {
                if let Ok(txt) = fs::read_to_string(e.path()) {
                    skills.insert(
                        e.file_name().to_string_lossy().to_string(),
                        serde_json::Value::String(txt),
                    );
                }
            }
        }
    }

    let mut sessions = serde_json::Map::new();
    let sessions_dir = root.join("sessions");
    if let Ok(entries) = fs::read_dir(&sessions_dir) {
        for e in entries.flatten() {
            if e.path().is_dir() {
                let sid = e.file_name().to_string_lossy().to_string();
                let transcript = e.path().join("transcript.jsonl");
                if let Ok(txt) = fs::read_to_string(&transcript) {
                    if !txt.trim().is_empty() {
                        sessions.insert(sid, serde_json::Value::String(txt));
                    }
                }
            }
        }
    }

    let read_identity = |fname: &str| {
        let p1 = root.join("identity").join(fname);
        if p1.exists() {
            read_opt(p1)
        } else {
            read_opt(root.join(fname))
        }
    };

    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "synced_at": chrono::Utc::now().to_rfc3339(),
        "soul_md": read_identity("SOUL.md"),
        "user_md": read_identity("USER.md"),
        "memory_md": read_identity("MEMORY.md"),
        "config_toml": read_opt(config_path.to_path_buf()),
        "skills": skills,
        "sessions": sessions
    })
}

fn merge_jsonl_lines(local: &str, remote: &str) -> String {
    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for src in [local, remote] {
        for line in src.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            if seen.insert(trimmed.to_string()) {
                out.push(trimmed.to_string());
            }
        }
    }
    if out.is_empty() {
        String::new()
    } else {
        format!("{}\n", out.join("\n"))
    }
}

fn merge_markdown_notes(local: &str, remote: &str) -> String {
    let l = local.trim();
    let r = remote.trim();
    if l.is_empty() {
        return r.to_string();
    }
    if r.is_empty() || l == r {
        return l.to_string();
    }
    let existing: std::collections::HashSet<&str> = l
        .lines()
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    let mut additions = Vec::new();
    for line in r.lines() {
        let t = line.trim();
        if !t.is_empty() && !existing.contains(t) {
            additions.push(line);
        }
    }
    if additions.is_empty() {
        l.to_string()
    } else {
        format!("{l}\n\n{}\n", additions.join("\n"))
    }
}

/// Restore sessions, memory, and skills safely from backup JSON.
/// When `smart_merge` is true, existing local sessions and memory notes are merged instead of overwritten.
pub fn restore_full_backup_json(root: &Path, data: &serde_json::Value) -> Result<(usize, usize)> {
    restore_full_backup_json_mode(root, data, true)
}

pub fn restore_full_backup_json_mode(
    root: &Path,
    data: &serde_json::Value,
    smart_merge: bool,
) -> Result<(usize, usize)> {
    fs::create_dir_all(root.join("skills").join("learned"))?;
    fs::create_dir_all(root.join("identity"))?;
    fs::create_dir_all(root.join("sessions"))?;

    let mut restored_files = 0usize;
    let mut restored_sessions = 0usize;

    for (key, fname) in [
        ("soul_md", "SOUL.md"),
        ("user_md", "USER.md"),
        ("memory_md", "MEMORY.md"),
    ] {
        if let Some(txt) = data.get(key).and_then(|v| v.as_str()) {
            if !txt.is_empty() {
                let id_path = root.join("identity").join(fname);
                let final_txt = if smart_merge && id_path.exists() {
                    let local_txt = fs::read_to_string(&id_path).unwrap_or_default();
                    merge_markdown_notes(&local_txt, txt)
                } else {
                    txt.to_string()
                };
                let _ = fs::write(&id_path, &final_txt);
                let _ = fs::write(root.join(fname), &final_txt);
                restored_files += 1;
            }
        }
    }

    if let Some(skills) = data.get("skills").and_then(|v| v.as_object()) {
        for (fname, val) in skills {
            if let Some(txt) = val.as_str() {
                let safe_name = Path::new(fname)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("restored.md");
                let target = root.join("skills").join("learned").join(safe_name);
                if smart_merge && target.exists() {
                    let local_txt = fs::read_to_string(&target).unwrap_or_default();
                    if local_txt.len() >= txt.len() {
                        continue;
                    }
                }
                fs::write(target, txt)?;
                restored_files += 1;
            }
        }
    }

    if let Some(sessions) = data.get("sessions").and_then(|v| v.as_object()) {
        for (sid, val) in sessions {
            if let Some(txt) = val.as_str() {
                let safe_sid: String = sid
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                    .collect();
                if safe_sid.is_empty() {
                    continue;
                }
                let sdir = root.join("sessions").join(&safe_sid);
                fs::create_dir_all(&sdir)?;
                let tpath = sdir.join("transcript.jsonl");
                let final_jsonl = if smart_merge && tpath.exists() {
                    let local_jsonl = fs::read_to_string(&tpath).unwrap_or_default();
                    merge_jsonl_lines(&local_jsonl, txt)
                } else {
                    txt.to_string()
                };
                fs::write(tpath, final_jsonl)?;
                restored_sessions += 1;
            }
        }
    }

    Ok((restored_files, restored_sessions))
}

/// Upload or update `omni-agent-chat-backup.json` inside `My Drive / OmniAgent-Backup`.
pub async fn sync_to_gdrive(
    root: &Path,
    config_path: &Path,
    account_id: Option<&str>,
) -> Result<serde_json::Value> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let (email, access_token) = get_fresh_access_token(&client, account_id).await?;
    let folder_id = find_or_create_backup_folder(&client, &access_token).await?;
    let existing_file_id = find_backup_file_id(&client, &access_token, &folder_id).await?;

    // Smart Two-Way Merge: if a backup already exists on Google Drive, pull & merge remote
    // sessions/memory into local first so multi-PC usage NEVER overwrites another PC's chats!
    let mut merged_from_drive = false;
    let mut merged_sessions = 0usize;
    if let Some(ref fid) = existing_file_id {
        let dl_url = format!("https://www.googleapis.com/drive/v3/files/{}?alt=media", fid);
        if let Ok(dl_resp) = client.get(&dl_url).bearer_auth(&access_token).send().await {
            if dl_resp.status().is_success() {
                if let Ok(remote_data) = dl_resp.json::<serde_json::Value>().await {
                    if let Ok((_, ms)) = restore_full_backup_json_mode(root, &remote_data, true) {
                        merged_from_drive = true;
                        merged_sessions = ms;
                    }
                }
            }
        }
    }

    let payload = build_full_backup_json(root, config_path);
    let sessions_count = payload["sessions"].as_object().map(|m| m.len()).unwrap_or(0);
    let json_bytes = serde_json::to_vec_pretty(&payload)?;

    let file_id = if let Some(fid) = existing_file_id {
        // In-place media update (no duplicates!)
        let url = format!(
            "https://www.googleapis.com/upload/drive/v3/files/{}?uploadType=media",
            fid
        );
        let resp = client
            .patch(&url)
            .bearer_auth(&access_token)
            .header("Content-Type", "application/json")
            .body(json_bytes.clone())
            .send()
            .await?;
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            return Err(anyhow!("Gagal update backup di Google Drive ({st}): {txt}"));
        }
        fid
    } else {
        // Multipart create inside OmniAgent-Backup folder
        let boundary = "omni_agent_gdrive_boundary_2026";
        let meta = serde_json::json!({
            "name": BACKUP_FILE_NAME,
            "parents": [folder_id]
        })
        .to_string();
        let mut body = Vec::new();
        body.extend_from_slice(format!("--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n--{boundary}\r\nContent-Type: application/json\r\n\r\n").as_bytes());
        body.extend_from_slice(&json_bytes);
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let resp = client
            .post("https://www.googleapis.com/upload/drive/v3/files?uploadType=multipart")
            .bearer_auth(&access_token)
            .header(
                "Content-Type",
                format!("multipart/related; boundary={boundary}"),
            )
            .body(body)
            .send()
            .await?;
        if !resp.status().is_success() {
            let st = resp.status();
            let txt = resp.text().await.unwrap_or_default();
            return Err(anyhow!("Gagal upload backup ke Google Drive ({st}): {txt}"));
        }
        let created: serde_json::Value = resp.json().await?;
        created["id"].as_str().unwrap_or_default().to_string()
    };

    Ok(serde_json::json!({
        "synced": true,
        "smart_merged": merged_from_drive,
        "merged_sessions": merged_sessions,
        "email": email,
        "folder": BACKUP_FOLDER_NAME,
        "file": BACKUP_FILE_NAME,
        "file_id": file_id,
        "sessions_count": sessions_count,
        "bytes": json_bytes.len(),
        "synced_at": chrono::Utc::now().to_rfc3339()
    }))
}

/// Download `omni-agent-chat-backup.json` from `My Drive / OmniAgent-Backup` and restore locally.
pub async fn restore_from_gdrive(
    root: &Path,
    account_id: Option<&str>,
) -> Result<serde_json::Value> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let (email, access_token) = get_fresh_access_token(&client, account_id).await?;
    let folder_id = find_or_create_backup_folder(&client, &access_token).await?;
    let file_id = find_backup_file_id(&client, &access_token, &folder_id)
        .await?
        .ok_or_else(|| anyhow!("Belum ada file backup Omni Agent di Google Drive ({email})."))?;

    let url = format!("https://www.googleapis.com/drive/v3/files/{}?alt=media", file_id);
    let resp = client.get(&url).bearer_auth(&access_token).send().await?;
    if !resp.status().is_success() {
        let st = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        return Err(anyhow!("Gagal mengunduh backup dari Google Drive ({st}): {txt}"));
    }
    let data: serde_json::Value = resp.json().await?;
    let (files_count, sessions_count) = restore_full_backup_json(root, &data)?;

    Ok(serde_json::json!({
        "restored": true,
        "email": email,
        "files_count": files_count,
        "sessions_count": sessions_count
    }))
}

/// Upload an exported chat document (Markdown/HTML/Text) directly into `My Drive / OmniAgent-Backup`.
pub async fn upload_doc_to_gdrive(
    filename: &str,
    content: &str,
    mime_type: &str,
    account_id: Option<&str>,
) -> Result<serde_json::Value> {
    let safe_name: String = filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(*c, '.' | '-' | '_' | ' '))
        .collect();
    let final_name = if safe_name.trim().is_empty() {
        format!("omni-chat-{}.md", chrono::Utc::now().format("%Y%m%d-%H%M%S"))
    } else {
        safe_name.trim().to_string()
    };

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;
    let (email, access_token) = get_fresh_access_token(&client, account_id).await?;
    let folder_id = find_or_create_backup_folder(&client, &access_token).await?;

    let boundary = "omni_agent_doc_boundary_2026";
    let meta = serde_json::json!({
        "name": final_name,
        "parents": [folder_id]
    })
    .to_string();
    let mut body = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Type: application/json; charset=UTF-8\r\n\r\n{meta}\r\n--{boundary}\r\nContent-Type: {mime_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(content.as_bytes());
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let resp = client
        .post("https://www.googleapis.com/upload/drive/v3/files?uploadType=multipart")
        .bearer_auth(&access_token)
        .header(
            "Content-Type",
            format!("multipart/related; boundary={boundary}"),
        )
        .body(body)
        .send()
        .await?;
    if !resp.status().is_success() {
        let st = resp.status();
        let txt = resp.text().await.unwrap_or_default();
        return Err(anyhow!("Gagal unggah dokumen ke Google Drive ({st}): {txt}"));
    }
    let created: serde_json::Value = resp.json().await?;
    Ok(serde_json::json!({
        "uploaded": true,
        "email": email,
        "folder": BACKUP_FOLDER_NAME,
        "file": final_name,
        "file_id": created["id"].as_str().unwrap_or_default(),
        "bytes": content.len()
    }))
}
