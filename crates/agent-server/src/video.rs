use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Serialize)]
pub struct VideoStatus {
    pub ffmpeg_installed: bool,
    pub ffmpeg_path: Option<String>,
    pub workspace_videos: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct VideoEditRequest {
    pub action: String, // trim | reels_9_16 | compress | extract_mp3 | mute | speed | to_gif | watermark | concat | auto_jumpcut
    #[serde(default)]
    pub input_file: String,
    #[serde(default)]
    pub start: Option<String>,
    #[serde(default)]
    pub end: Option<String>,
    #[serde(default)]
    pub speed: Option<f32>,
    #[serde(default)]
    pub watermark_file: Option<String>,
    #[serde(default)]
    pub output_file: Option<String>,
}

/// Find `ffmpeg` binary from PATH, ~/.omni-agent/tools, WinGet links, or common install folders.
pub fn find_ffmpeg() -> Option<PathBuf> {
    // 1. Check ~/.omni-agent/tools/ffmpeg(.exe)
    if let Some(home) = dirs::home_dir() {
        let local_bin = home
            .join(".omni-agent")
            .join("tools")
            .join(if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" });
        if local_bin.is_file() {
            return Some(local_bin);
        }
    }

    // 2. Check WinGet Links on Windows
    #[cfg(target_os = "windows")]
    if let Some(local_app) = dirs::data_local_dir() {
        let winget_link = local_app
            .join("Microsoft")
            .join("WinGet")
            .join("Links")
            .join("ffmpeg.exe");
        if winget_link.is_file() {
            return Some(winget_link);
        }
        // Scan WinGet Packages folder for ffmpeg.exe
        let pkgs = local_app.join("Microsoft").join("WinGet").join("Packages");
        if let Ok(entries) = std::fs::read_dir(&pkgs) {
            for e in entries.flatten() {
                let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                if name.contains("ffmpeg") {
                    if let Some(found) = find_file_recursive(&e.path(), "ffmpeg.exe", 4) {
                        return Some(found);
                    }
                }
            }
        }
    }

    // 3. Check standard PATH
    let candidate = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    if Command::new(candidate)
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return Some(PathBuf::from(candidate));
    }

    None
}

#[cfg(target_os = "windows")]
fn find_file_recursive(dir: &Path, target: &str, depth: usize) -> Option<PathBuf> {
    if depth == 0 {
        return None;
    }
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let p = entry.path();
        if p.is_file()
            && p.file_name()
                .and_then(|s| s.to_str())
                .map(|s| s.eq_ignore_ascii_case(target))
                .unwrap_or(false)
        {
            return Some(p);
        }
        if p.is_dir() {
            if let Some(found) = find_file_recursive(&p, target, depth - 1) {
                return Some(found);
            }
        }
    }
    None
}

pub fn list_workspace_videos(workspace: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(entries) = std::fs::read_dir(workspace) {
        for e in entries.flatten() {
            let p = e.path();
            if p.is_file() {
                let ext = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if matches!(ext.as_str(), "mp4" | "mov" | "mkv" | "webm" | "avi" | "m4v") {
                    if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                        out.push(name.to_string());
                    }
                }
            }
        }
    }
    out.sort();
    out
}

pub fn get_video_status(workspace: &Path) -> VideoStatus {
    let ff = find_ffmpeg();
    VideoStatus {
        ffmpeg_installed: ff.is_some(),
        ffmpeg_path: ff.map(|p| p.display().to_string()),
        workspace_videos: list_workspace_videos(workspace),
    }
}

/// 1-click install FFmpeg using winget (Windows) or brew/apt (macOS/Linux).
pub fn install_ffmpeg_auto() -> Result<String> {
    if let Some(p) = find_ffmpeg() {
        return Ok(format!("FFmpeg sudah terpasang di {}", p.display()));
    }

    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = Command::new("winget")
            .args([
                "install",
                "--id",
                "Gyan.FFmpeg",
                "-e",
                "--silent",
                "--accept-source-agreements",
                "--accept-package-agreements",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .context("Gagal menjalankan winget untuk memasang FFmpeg")?;
        if let Some(p) = find_ffmpeg() {
            return Ok(format!("FFmpeg berhasil dipasang di {}", p.display()));
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if out.status.success() {
            return Ok("FFmpeg selesai dipasang via winget. Silakan klik refresh atau coba lagi.".to_string());
        }
        return Err(anyhow!(
            "Install FFmpeg via winget gagal: {} {}",
            stdout.trim(),
            stderr.trim()
        ));
    }

    #[cfg(target_os = "macos")]
    {
        let out = Command::new("brew").args(["install", "ffmpeg"]).output()?;
        if out.status.success() {
            return Ok("FFmpeg berhasil dipasang via Homebrew.".to_string());
        }
        return Err(anyhow!("Gagal install FFmpeg via brew"));
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        return Err(anyhow!(
            "Silakan pasang FFmpeg di Linux dengan: sudo apt install -y ffmpeg"
        ));
    }
}

fn safe_workspace_file(workspace: &Path, rel: &str) -> Result<PathBuf> {
    let trimmed = rel.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("Nama file video tidak boleh kosong"));
    }
    let p = Path::new(trimmed);
    for comp in p.components() {
        match comp {
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
                return Err(anyhow!("Path tidak diizinkan (traversal): {trimmed}"));
            }
            _ => {}
        }
    }
    Ok(workspace.join(p))
}

fn sanitize_time(t: &str) -> Result<String> {
    let clean: String = t
        .trim()
        .chars()
        .filter(|c| c.is_ascii_digit() || *c == ':' || *c == '.')
        .collect();
    if clean.is_empty() {
        return Err(anyhow!("Format waktu tidak valid: {t} (contoh: 00:05 atau 15)"));
    }
    Ok(clean)
}

fn default_output_name(input: &str, suffix: &str, ext: &str) -> String {
    let stem = Path::new(input)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("video");
    let safe_stem: String = stem
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    format!(
        "{}_{}.{}",
        if safe_stem.is_empty() { "video" } else { &safe_stem },
        suffix,
        ext
    )
}

/// Execute a workspace-jailed FFmpeg video editing operation safely (no shell interpolation).
pub fn run_video_edit(workspace: &Path, req: &VideoEditRequest) -> Result<serde_json::Value> {
    let ffmpeg = find_ffmpeg().ok_or_else(|| {
        anyhow!("FFmpeg belum terpasang. Klik tombol 'Pasang FFmpeg Otomatis' di jendela Video Editor.")
    })?;

    let mut args: Vec<String> = vec!["-y".to_string()];
    let out_name: String;
    let out_path: PathBuf;

    if req.action == "concat" {
        let vids = list_workspace_videos(workspace);
        if vids.len() < 2 {
            return Err(anyhow!(
                "Butuh minimal 2 file video di folder aktif untuk digabungkan."
            ));
        }
        let list_path = workspace.join(".omni_concat_list.txt");
        let list_body: String = vids
            .iter()
            .map(|v| format!("file '{}'\n", v.replace('\'', "'\\''")))
            .collect();
        std::fs::write(&list_path, list_body)?;

        out_name = req
            .output_file
            .clone()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "combined_video.mp4".to_string());
        out_path = safe_workspace_file(workspace, &out_name)?;

        args.extend([
            "-f".into(),
            "concat".into(),
            "-safe".into(),
            "0".into(),
            "-i".into(),
            list_path.to_string_lossy().to_string(),
            "-c:v".into(),
            "libx264".into(),
            "-preset".into(),
            "veryfast".into(),
            "-c:a".into(),
            "aac".into(),
            out_path.to_string_lossy().to_string(),
        ]);

        let status = run_ffmpeg_cmd(&ffmpeg, &args)?;
        let _ = std::fs::remove_file(&list_path);
        if !status.0 {
            return Err(anyhow!("FFmpeg concat gagal: {}", status.1));
        }
    } else {
        let in_path = safe_workspace_file(workspace, &req.input_file)?;
        if !in_path.is_file() {
            return Err(anyhow!("File video tidak ditemukan: {}", req.input_file));
        }
        let in_str = in_path.to_string_lossy().to_string();

        match req.action.as_str() {
            "trim" => {
                let start = sanitize_time(req.start.as_deref().unwrap_or("00:00"))?;
                out_name = req
                    .output_file
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| default_output_name(&req.input_file, "trimmed", "mp4"));
                out_path = safe_workspace_file(workspace, &out_name)?;
                args.extend(["-ss".into(), start, "-i".into(), in_str]);
                if let Some(ref e) = req.end {
                    if !e.trim().is_empty() {
                        args.extend(["-to".into(), sanitize_time(e)?]);
                    }
                }
                args.extend([
                    "-c:v".into(),
                    "libx264".into(),
                    "-preset".into(),
                    "veryfast".into(),
                    "-c:a".into(),
                    "aac".into(),
                    out_path.to_string_lossy().to_string(),
                ]);
            }
            "reels_9_16" => {
                out_name = req
                    .output_file
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| default_output_name(&req.input_file, "reels_9x16", "mp4"));
                out_path = safe_workspace_file(workspace, &out_name)?;
                args.extend([
                    "-i".into(),
                    in_str,
                    "-vf".into(),
                    "scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920".into(),
                    "-c:v".into(),
                    "libx264".into(),
                    "-preset".into(),
                    "veryfast".into(),
                    "-crf".into(),
                    "24".into(),
                    "-c:a".into(),
                    "aac".into(),
                    out_path.to_string_lossy().to_string(),
                ]);
            }
            "compress" => {
                out_name = req
                    .output_file
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| default_output_name(&req.input_file, "compressed", "mp4"));
                out_path = safe_workspace_file(workspace, &out_name)?;
                args.extend([
                    "-i".into(),
                    in_str,
                    "-c:v".into(),
                    "libx264".into(),
                    "-preset".into(),
                    "veryfast".into(),
                    "-crf".into(),
                    "28".into(),
                    "-c:a".into(),
                    "aac".into(),
                    "-b:a".into(),
                    "128k".into(),
                    out_path.to_string_lossy().to_string(),
                ]);
            }
            "extract_mp3" => {
                out_name = req
                    .output_file
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| default_output_name(&req.input_file, "audio", "mp3"));
                out_path = safe_workspace_file(workspace, &out_name)?;
                args.extend([
                    "-i".into(),
                    in_str,
                    "-vn".into(),
                    "-acodec".into(),
                    "libmp3lame".into(),
                    "-q:a".into(),
                    "2".into(),
                    out_path.to_string_lossy().to_string(),
                ]);
            }
            "mute" => {
                out_name = req
                    .output_file
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| default_output_name(&req.input_file, "muted", "mp4"));
                out_path = safe_workspace_file(workspace, &out_name)?;
                args.extend([
                    "-i".into(),
                    in_str,
                    "-c:v".into(),
                    "copy".into(),
                    "-an".into(),
                    out_path.to_string_lossy().to_string(),
                ]);
            }
            "speed" => {
                let spd = req.speed.unwrap_or(1.5).clamp(0.5, 2.0);
                let vpts = 1.0 / spd;
                out_name = req
                    .output_file
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| {
                        default_output_name(
                            &req.input_file,
                            &format!("speed_{}x", (spd * 10.0).round() as i32),
                            "mp4",
                        )
                    });
                out_path = safe_workspace_file(workspace, &out_name)?;
                args.extend([
                    "-i".into(),
                    in_str,
                    "-filter_complex".into(),
                    format!("[0:v]setpts={vpts:.3}*PTS[v];[0:a]atempo={spd:.2}[a]"),
                    "-map".into(),
                    "[v]".into(),
                    "-map".into(),
                    "[a]".into(),
                    "-c:v".into(),
                    "libx264".into(),
                    "-preset".into(),
                    "veryfast".into(),
                    out_path.to_string_lossy().to_string(),
                ]);
            }
            "to_gif" => {
                out_name = req
                    .output_file
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| default_output_name(&req.input_file, "clip", "gif"));
                out_path = safe_workspace_file(workspace, &out_name)?;
                if let Some(ref s) = req.start {
                    if !s.trim().is_empty() {
                        args.extend(["-ss".into(), sanitize_time(s)?]);
                    }
                }
                args.extend(["-i".into(), in_str]);
                if let Some(ref e) = req.end {
                    if !e.trim().is_empty() {
                        args.extend(["-to".into(), sanitize_time(e)?]);
                    }
                }
                args.extend([
                    "-vf".into(),
                    "fps=12,scale=480:-1:flags=lanczos".into(),
                    out_path.to_string_lossy().to_string(),
                ]);
            }
            "watermark" => {
                let wm = req
                    .watermark_file
                    .as_deref()
                    .ok_or_else(|| anyhow!("Pilih file gambar logo watermark terlebih dahulu"))?;
                let wm_path = safe_workspace_file(workspace, wm)?;
                if !wm_path.is_file() {
                    return Err(anyhow!("File watermark tidak ditemukan: {wm}"));
                }
                out_name = req
                    .output_file
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| default_output_name(&req.input_file, "watermarked", "mp4"));
                out_path = safe_workspace_file(workspace, &out_name)?;
                args.extend([
                    "-i".into(),
                    in_str,
                    "-i".into(),
                    wm_path.to_string_lossy().to_string(),
                    "-filter_complex".into(),
                    "[1:v]scale=120:-1[wm];[0:v][wm]overlay=W-w-20:20".into(),
                    "-c:v".into(),
                    "libx264".into(),
                    "-preset".into(),
                    "veryfast".into(),
                    "-c:a".into(),
                    "copy".into(),
                    out_path.to_string_lossy().to_string(),
                ]);
            }
            "auto_jumpcut" => {
                // Remove silent gaps > 0.6s automatically via silenceremove audio filter + re-sync
                out_name = req
                    .output_file
                    .clone()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or_else(|| default_output_name(&req.input_file, "jumpcut", "mp4"));
                out_path = safe_workspace_file(workspace, &out_name)?;
                args.extend([
                    "-i".into(),
                    in_str,
                    "-af".into(),
                    "silenceremove=stop_periods=-1:stop_duration=0.6:stop_threshold=-35dB".into(),
                    "-c:v".into(),
                    "libx264".into(),
                    "-preset".into(),
                    "veryfast".into(),
                    "-c:a".into(),
                    "aac".into(),
                    out_path.to_string_lossy().to_string(),
                ]);
            }
            other => return Err(anyhow!("Aksi video tidak dikenal: {other}")),
        }

        let status = run_ffmpeg_cmd(&ffmpeg, &args)?;
        if !status.0 {
            return Err(anyhow!("FFmpeg gagal: {}", status.1));
        }
    }

    let bytes = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);
    Ok(serde_json::json!({
        "ok": true,
        "action": req.action,
        "output_file": out_name,
        "output_path": out_path.display().to_string(),
        "bytes": bytes
    }))
}

fn run_ffmpeg_cmd(ffmpeg: &Path, args: &[String]) -> Result<(bool, String)> {
    let mut cmd = Command::new(ffmpeg);
    cmd.args(args);
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let out = cmd.output().context("Gagal menjalankan proses FFmpeg")?;
    let stderr = String::from_utf8_lossy(&out.stderr);
    let tail: String = stderr
        .lines()
        .rev()
        .take(4)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect::<Vec<_>>()
        .join(" | ");
    Ok((out.status.success(), tail))
}
