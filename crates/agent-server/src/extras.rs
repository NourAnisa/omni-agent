//! Lightweight local helpers for Omni Agent:
//! - Pure-Rust local document text extractor (.pdf, .docx, .xlsx, .pptx, .csv, .txt) using `flate2`
//! - 1-click silent Windows screen capture (JPEG data URL for Vision models)
//! - 1-click GitHub Releases auto-updater

use anyhow::{anyhow, Context, Result};
use base64::Engine as _;
use flate2::read::{DeflateDecoder, ZlibDecoder};
use serde::Serialize;
use std::io::Read;

/// Extracts readable plain text from `.docx`, `.xlsx`, `.pptx`, `.pdf`, or text/CSV files locally.
pub fn extract_document_text(filename: &str, bytes: &[u8]) -> Result<String> {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".docx") || lower.ends_with(".xlsx") || lower.ends_with(".pptx") {
        extract_ooxml_zip_text(bytes, &lower)
    } else if lower.ends_with(".pdf") {
        extract_pdf_text(bytes)
    } else {
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}

/// Minimal pure-Rust ZIP local-file-header reader for OOXML (.docx / .xlsx / .pptx)
/// using `flate2::read::DeflateDecoder` (zero extra crates).
fn extract_ooxml_zip_text(bytes: &[u8], lower_name: &str) -> Result<String> {
    let mut i = 0usize;
    let mut collected = String::new();

    while i + 30 <= bytes.len() {
        // Local file header signature: PK\x03\x04
        if &bytes[i..i + 4] != b"PK\x03\x04" {
            i += 1;
            continue;
        }
        let flags = u16::from_le_bytes([bytes[i + 6], bytes[i + 7]]);
        let method = u16::from_le_bytes([bytes[i + 8], bytes[i + 9]]);
        let comp_size =
            u32::from_le_bytes([bytes[i + 18], bytes[i + 19], bytes[i + 20], bytes[i + 21]])
                as usize;
        let name_len = u16::from_le_bytes([bytes[i + 26], bytes[i + 27]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[i + 28], bytes[i + 29]]) as usize;

        let name_start = i + 30;
        let data_start = name_start + name_len + extra_len;
        if data_start > bytes.len() {
            break;
        }
        let entry_name =
            String::from_utf8_lossy(&bytes[name_start..name_start + name_len]).to_string();

        // If data descriptor bit (bit 3) is set and comp_size == 0, scan for next PK\x03\x04 or PK\x01\x02
        let actual_comp_size = if comp_size == 0 && (flags & 0x08) != 0 {
            find_next_pk_signature(bytes, data_start).saturating_sub(data_start)
        } else {
            comp_size
        };

        let data_end = (data_start + actual_comp_size).min(bytes.len());
        let is_target_xml = (lower_name.ends_with(".docx") && entry_name == "word/document.xml")
            || (lower_name.ends_with(".xlsx")
                && (entry_name == "xl/sharedStrings.xml"
                    || (entry_name.starts_with("xl/worksheets/sheet")
                        && entry_name.ends_with(".xml"))))
            || (lower_name.ends_with(".pptx")
                && entry_name.starts_with("ppt/slides/slide")
                && entry_name.ends_with(".xml"));

        if is_target_xml && data_start < data_end {
            let slice = &bytes[data_start..data_end];
            let xml_bytes = match method {
                0 => slice.to_vec(),
                8 => {
                    let mut dec = DeflateDecoder::new(slice);
                    let mut out = Vec::new();
                    let _ = dec.read_to_end(&mut out);
                    out
                }
                _ => Vec::new(),
            };
            if !xml_bytes.is_empty() {
                let xml_str = String::from_utf8_lossy(&xml_bytes);
                let text = strip_xml_tags(&xml_str);
                if !text.trim().is_empty() {
                    if !collected.is_empty() {
                        collected.push_str("\n\n");
                    }
                    collected.push_str(&text);
                }
            }
        }

        i = if data_end > i { data_end } else { i + 4 };
    }

    if collected.trim().is_empty() {
        return Err(anyhow!(
            "Tidak dapat mengekstrak teks dari dokumen Office ini (mungkin terenkripsi atau hanya berisi gambar)."
        ));
    }
    Ok(collected.chars().take(24_000).collect())
}

fn find_next_pk_signature(bytes: &[u8], start: usize) -> usize {
    let mut pos = start;
    while pos + 4 <= bytes.len() {
        let sig = &bytes[pos..pos + 4];
        if sig == b"PK\x03\x04" || sig == b"PK\x01\x02" || sig == b"PK\x07\x08" {
            return pos;
        }
        pos += 1;
    }
    bytes.len()
}

fn strip_xml_tags(xml: &str) -> String {
    let mut out = String::with_capacity(xml.len() / 3);
    let mut in_tag = false;
    let mut tag_buf = String::new();

    for ch in xml.chars() {
        match ch {
            '<' => {
                in_tag = true;
                tag_buf.clear();
            }
            '>' => {
                in_tag = false;
                if tag_buf == "/w:p" || tag_buf == "/a:p" || tag_buf == "/row" || tag_buf == "/si" {
                    out.push('\n');
                } else if tag_buf == "/w:tc" || tag_buf == "/c" {
                    out.push_str(" | ");
                }
            }
            _ => {
                if in_tag {
                    if tag_buf.len() < 16 {
                        tag_buf.push(ch);
                    }
                } else {
                    out.push(ch);
                }
            }
        }
    }

    out.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/// Lightweight pure-Rust PDF text extractor: decompresses FlateDecode streams via `flate2`
/// and extracts literal text operators `(...) Tj` / `[...] TJ`.
fn extract_pdf_text(bytes: &[u8]) -> Result<String> {
    let mut out = String::new();
    let mut pos = 0usize;

    while let Some(idx) = find_subslice(&bytes[pos..], b"stream") {
        let stream_kw = pos + idx;
        let mut data_start = stream_kw + 6;
        if data_start < bytes.len() && bytes[data_start] == b'\r' {
            data_start += 1;
        }
        if data_start < bytes.len() && bytes[data_start] == b'\n' {
            data_start += 1;
        }
        let Some(end_rel) = find_subslice(&bytes[data_start..], b"endstream") else {
            break;
        };
        let stream_data = &bytes[data_start..data_start + end_rel];

        // Try zlib decompression first (standard PDF FlateDecode), fallback to raw stream
        let mut decoded = Vec::new();
        let mut z = ZlibDecoder::new(stream_data);
        let content_bytes = if z.read_to_end(&mut decoded).is_ok() && !decoded.is_empty() {
            decoded.as_slice()
        } else {
            stream_data
        };

        extract_pdf_text_operators(content_bytes, &mut out);
        if out.len() >= 24_000 {
            break;
        }
        pos = data_start + end_rel + 9;
    }

    let cleaned = out
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join("\n");

    if cleaned.trim().is_empty() {
        return Err(anyhow!(
            "PDF ini kemungkinan berupa scan gambar (tanpa lapisan teks). Gunakan tombol 📷 Screen Vision atau kirim sebagai gambar."
        ));
    }
    Ok(cleaned.chars().take(24_000).collect())
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn extract_pdf_text_operators(stream: &[u8], out: &mut String) {
    let text = String::from_utf8_lossy(stream);
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut in_text = false;
    let mut line_buf = String::new();

    while i < chars.len() {
        if i + 1 < chars.len() && chars[i] == 'B' && chars[i + 1] == 'T' {
            in_text = true;
            i += 2;
            continue;
        }
        if i + 1 < chars.len() && chars[i] == 'E' && chars[i + 1] == 'T' {
            in_text = false;
            if !line_buf.trim().is_empty() {
                out.push_str(line_buf.trim());
                out.push('\n');
                line_buf.clear();
            }
            i += 2;
            continue;
        }
        if in_text && chars[i] == '(' {
            i += 1;
            let mut depth = 1;
            let mut escaped = false;
            while i < chars.len() && depth > 0 {
                let c = chars[i];
                if escaped {
                    match c {
                        'n' => line_buf.push('\n'),
                        'r' => {}
                        't' => line_buf.push(' '),
                        _ => line_buf.push(c),
                    }
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == '(' {
                    depth += 1;
                    line_buf.push(c);
                } else if c == ')' {
                    depth -= 1;
                    if depth == 0 {
                        i += 1;
                        break;
                    }
                    line_buf.push(c);
                } else if !c.is_control() || c == '\n' || c == ' ' {
                    line_buf.push(c);
                }
                i += 1;
            }
            if !line_buf.ends_with(' ') && !line_buf.ends_with('\n') {
                line_buf.push(' ');
            }
            continue;
        }
        i += 1;
    }
    if !line_buf.trim().is_empty() {
        out.push_str(line_buf.trim());
        out.push('\n');
    }
}

/// Captures the primary Windows desktop silently as a compact resized JPEG data URL (max 1280px wide).
#[cfg(target_os = "windows")]
pub fn capture_screen_jpeg_data_url() -> Result<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let ps_script = r#"
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
$bounds = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
$bmp = New-Object System.Drawing.Bitmap($bounds.Width, $bounds.Height)
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($bounds.Location, [System.Drawing.Point]::Empty, $bounds.Size)
$g.Dispose()
$maxW = 1280
if ($bmp.Width -gt $maxW) {
  $newH = [int]($bmp.Height * ($maxW / $bmp.Width))
  $resized = New-Object System.Drawing.Bitmap($maxW, $newH)
  $g2 = [System.Drawing.Graphics]::FromImage($resized)
  $g2.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
  $g2.DrawImage($bmp, 0, 0, $maxW, $newH)
  $g2.Dispose()
  $bmp.Dispose()
  $bmp = $resized
}
$ms = New-Object System.IO.MemoryStream
$codec = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq 'image/jpeg' } | Select-Object -First 1
$ep = New-Object System.Drawing.Imaging.EncoderParameters(1)
$ep.Param[0] = New-Object System.Drawing.Imaging.EncoderParameter([System.Drawing.Imaging.Encoder]::Quality, [long]78)
$bmp.Save($ms, $codec, $ep)
$bmp.Dispose()
[Convert]::ToBase64String($ms.ToArray())
"#;

    let output = std::process::Command::new("powershell")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            ps_script,
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .context("gagal menjalankan screenshot capture")?;

    if !output.status.success() {
        return Err(anyhow!(
            "Screenshot gagal: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let b64 = String::from_utf8_lossy(&output.stdout).trim().to_string();
    if b64.is_empty() {
        return Err(anyhow!("Hasil screenshot kosong"));
    }
    Ok(format!("data:image/jpeg;base64,{b64}"))
}

#[cfg(not(target_os = "windows"))]
pub fn capture_screen_jpeg_data_url() -> Result<String> {
    Err(anyhow!(
        "1-klik Screen Vision otomatis saat ini hanya tersedia di Windows Desktop. Anda tetap bisa mengunggah gambar lewat tombol +."
    ))
}

#[derive(Debug, Serialize)]
pub struct UpdateCheckInfo {
    pub current_version: String,
    pub latest_version: String,
    pub has_update: bool,
    pub download_url: Option<String>,
    pub release_url: String,
}

pub async fn check_github_update() -> Result<UpdateCheckInfo> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(6))
        .user_agent("OmniAgent-Updater")
        .build()?;

    let resp = client
        .get("https://api.github.com/repos/NourAnisa/omni-agent/releases/latest")
        .send()
        .await
        .context("gagal menghubungi GitHub Releases")?;

    if !resp.status().is_success() {
        return Ok(UpdateCheckInfo {
            current_version: current.clone(),
            latest_version: current,
            has_update: false,
            download_url: None,
            release_url: "https://github.com/NourAnisa/omni-agent/releases".to_string(),
        });
    }

    let val: serde_json::Value = resp.json().await?;
    let tag = val
        .get("tag_name")
        .and_then(|v| v.as_str())
        .unwrap_or(&current)
        .trim_start_matches('v')
        .to_string();
    let release_url = val
        .get("html_url")
        .and_then(|v| v.as_str())
        .unwrap_or("https://github.com/NourAnisa/omni-agent/releases")
        .to_string();

    let mut download_url = None;
    if let Some(assets) = val.get("assets").and_then(|v| v.as_array()) {
        // Prefer standard Windows Setup Installer first, fallback to portable OmniAgent.exe
        for a in assets {
            if let (Some(name), Some(url)) = (
                a.get("name").and_then(|v| v.as_str()),
                a.get("browser_download_url").and_then(|v| v.as_str()),
            ) {
                if name.starts_with("OmniAgent-Setup-") && name.ends_with(".exe") {
                    download_url = Some(url.to_string());
                    break;
                }
            }
        }
        if download_url.is_none() {
            for a in assets {
                if let (Some(name), Some(url)) = (
                    a.get("name").and_then(|v| v.as_str()),
                    a.get("browser_download_url").and_then(|v| v.as_str()),
                ) {
                    if name == "OmniAgent.exe" {
                        download_url = Some(url.to_string());
                        break;
                    }
                }
            }
        }
    }

    let has_update = is_newer_version(&tag, &current);
    Ok(UpdateCheckInfo {
        current_version: current,
        latest_version: tag,
        has_update,
        download_url,
        release_url,
    })
}

fn is_newer_version(latest: &str, current: &str) -> bool {
    let parse = |s: &str| -> Vec<u32> {
        s.split('.')
            .map(|p| {
                p.chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect()
    };
    let l = parse(latest);
    let c = parse(current);
    for i in 0..l.len().max(c.len()) {
        let lv = *l.get(i).unwrap_or(&0);
        let cv = *c.get(i).unwrap_or(&0);
        if lv != cv {
            return lv > cv;
        }
    }
    false
}

pub async fn download_and_launch_update(url: &str) -> Result<String> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(90))
        .user_agent("OmniAgent-Updater")
        .build()?;
    let bytes = client.get(url).send().await?.bytes().await?;
    let fname = url
        .rsplit('/')
        .next()
        .filter(|s| s.ends_with(".exe"))
        .unwrap_or("OmniAgent-Update.exe");
    let dest = std::env::temp_dir().join(fname);
    std::fs::write(&dest, &bytes)?;

    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd")
            .args(["/C", "start", "", dest.to_str().unwrap_or_default()])
            .spawn()?;
    }

    Ok(dest.display().to_string())
}

pub fn decode_base64_payload(b64_or_data_url: &str) -> Result<Vec<u8>> {
    let raw = b64_or_data_url
        .split_once(",")
        .map(|(_, r)| r)
        .unwrap_or(b64_or_data_url)
        .trim();
    base64::engine::general_purpose::STANDARD
        .decode(raw)
        .context("base64 dokumen tidak valid")
}
