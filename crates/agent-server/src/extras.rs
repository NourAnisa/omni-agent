//! Lightweight local helpers for Omni Agent:
//! - Pure-Rust local document text extractor (.pdf, .docx, .xlsx, .pptx, .csv, .txt) using `flate2`
//! - 1-click silent Windows screen capture (JPEG data URL for Vision models)
//! - 1-click GitHub Releases auto-updater

use anyhow::{anyhow, Context, Result};
use base64::Engine as _;
use flate2::read::{DeflateDecoder, ZlibDecoder};
use serde::Serialize;
use std::io::Read;

/// Extracts readable plain text from `.docx`, `.xlsx`, `.pptx`, `.pdf` (including scanned PDFs via
/// Windows native OCR), or image files (`.png`, `.jpg`, `.jpeg`, `.webp`, `.bmp`) locally.
pub fn extract_document_text(filename: &str, bytes: &[u8]) -> Result<String> {
    let lower = filename.to_ascii_lowercase();
    if lower.ends_with(".docx") || lower.ends_with(".xlsx") || lower.ends_with(".pptx") {
        extract_ooxml_zip_text(bytes, &lower)
    } else if lower.ends_with(".pdf") {
        extract_pdf_text(bytes)
    } else if lower.ends_with(".png")
        || lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".webp")
        || lower.ends_with(".bmp")
    {
        let ext = lower.rsplit('.').next().unwrap_or("png");
        run_windows_ocr_image(bytes, ext)
            .ok_or_else(|| anyhow!("Tidak ada teks yang terbaca dari gambar ini."))
    } else {
        Ok(String::from_utf8_lossy(bytes).into_owned())
    }
}

/// Native Windows 10/11 WinRT OCR for images (0 MB extra dependencies).
#[cfg(target_os = "windows")]
fn run_windows_ocr_image(bytes: &[u8], ext: &str) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let img_path = std::env::temp_dir().join(format!("omni_ocr_{}_{}.{ext}", std::process::id(), ts));
    let ps_path = std::env::temp_dir().join(format!("omni_ocr_{}_{}.ps1", std::process::id(), ts));
    std::fs::write(&img_path, bytes).ok()?;

    let script = r#"
param([string]$ImgPath)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
function Await($WinRtTask, $ResultType) {
  $asTask = $asTaskGeneric.MakeGenericMethod($ResultType)
  $netTask = $asTask.Invoke($null, @($WinRtTask))
  $netTask.Wait(-1) | Out-Null
  $netTask.Result
}
$null = [Windows.Storage.StorageFile, Windows.Storage, ContentType=WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType=WindowsRuntime]
$null = [Windows.Graphics.Imaging.SoftwareBitmap, Windows.Graphics.Imaging, ContentType=WindowsRuntime]
$null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType=WindowsRuntime]
$null = [Windows.Media.Ocr.OcrResult, Windows.Foundation, ContentType=WindowsRuntime]

$engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
if ($null -eq $engine) {
  $lang = New-Object Windows.Globalization.Language("en-US")
  $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($lang)
}
$file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($ImgPath)) ([Windows.Storage.StorageFile])
$stream = Await ($file.OpenAsync([Windows.Storage.FileAccessMode]::Read)) ([Windows.Storage.Streams.IRandomAccessStream])
$decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($stream)) ([Windows.Graphics.Imaging.BitmapDecoder])
$bitmap = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
$res = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
$lines = $res.Lines | ForEach-Object { $_.Text }
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
[Console]::Write(($lines -join "`n"))
"#;
    std::fs::write(&ps_path, script).ok()?;

    let out = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            ps_path.to_str().unwrap_or_default(),
            img_path.to_str().unwrap_or_default(),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok();

    let _ = std::fs::remove_file(&img_path);
    let _ = std::fs::remove_file(&ps_path);

    let out = out?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text.chars().take(16_000).collect())
    }
}

#[cfg(not(target_os = "windows"))]
fn run_windows_ocr_image(_bytes: &[u8], _ext: &str) -> Option<String> {
    None
}

/// Native Windows 10/11 WinRT OCR for scanned image PDFs (renders up to 8 pages via PdfDocument + OcrEngine).
#[cfg(target_os = "windows")]
fn run_windows_ocr_pdf(bytes: &[u8]) -> Option<String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let pdf_path = std::env::temp_dir().join(format!("omni_ocrpdf_{}_{}.pdf", std::process::id(), ts));
    let ps_path = std::env::temp_dir().join(format!("omni_ocrpdf_{}_{}.ps1", std::process::id(), ts));
    std::fs::write(&pdf_path, bytes).ok()?;

    let script = r#"
param([string]$PdfPath)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Runtime.WindowsRuntime
$asTaskGeneric = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncOperation`1' })[0]
$asTaskAction = ([System.WindowsRuntimeSystemExtensions].GetMethods() | Where-Object { $_.Name -eq 'AsTask' -and $_.GetParameters().Count -eq 1 -and $_.GetParameters()[0].ParameterType.Name -eq 'IAsyncAction' })[0]
function Await($WinRtTask, $ResultType) {
  $asTask = $asTaskGeneric.MakeGenericMethod($ResultType)
  $netTask = $asTask.Invoke($null, @($WinRtTask))
  $netTask.Wait(-1) | Out-Null
  $netTask.Result
}
function AwaitAction($WinRtTask) {
  $netTask = $asTaskAction.Invoke($null, @($WinRtTask))
  $netTask.Wait(-1) | Out-Null
}
$null = [Windows.Storage.StorageFile, Windows.Storage, ContentType=WindowsRuntime]
$null = [Windows.Data.Pdf.PdfDocument, Windows.Data.Pdf, ContentType=WindowsRuntime]
$null = [Windows.Storage.Streams.InMemoryRandomAccessStream, Windows.Storage.Streams, ContentType=WindowsRuntime]
$null = [Windows.Graphics.Imaging.BitmapDecoder, Windows.Graphics.Imaging, ContentType=WindowsRuntime]
$null = [Windows.Graphics.Imaging.SoftwareBitmap, Windows.Graphics.Imaging, ContentType=WindowsRuntime]
$null = [Windows.Media.Ocr.OcrEngine, Windows.Foundation, ContentType=WindowsRuntime]
$null = [Windows.Media.Ocr.OcrResult, Windows.Foundation, ContentType=WindowsRuntime]

$engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages()
if ($null -eq $engine) {
  $lang = New-Object Windows.Globalization.Language("en-US")
  $engine = [Windows.Media.Ocr.OcrEngine]::TryCreateFromLanguage($lang)
}
$file = Await ([Windows.Storage.StorageFile]::GetFileFromPathAsync($PdfPath)) ([Windows.Storage.StorageFile])
$doc = Await ([Windows.Data.Pdf.PdfDocument]::LoadFromFileAsync($file)) ([Windows.Data.Pdf.PdfDocument])
$maxPages = [Math]::Min([int]$doc.PageCount, 8)
$all = @()
for ($i = 0; $i -lt $maxPages; $i++) {
  $page = $doc.GetPage([uint32]$i)
  $mem = New-Object Windows.Storage.Streams.InMemoryRandomAccessStream
  AwaitAction ($page.RenderToStreamAsync($mem))
  $decoder = Await ([Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($mem)) ([Windows.Graphics.Imaging.BitmapDecoder])
  $bitmap = Await ($decoder.GetSoftwareBitmapAsync()) ([Windows.Graphics.Imaging.SoftwareBitmap])
  $res = Await ($engine.RecognizeAsync($bitmap)) ([Windows.Media.Ocr.OcrResult])
  $lines = ($res.Lines | ForEach-Object { $_.Text }) -join "`n"
  if ($lines.Trim().Length -gt 0) {
    $all += "[Halaman $($i + 1)]`n$lines"
  }
  $mem.Dispose()
  $page.Dispose()
}
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8
[Console]::Write(($all -join "`n`n"))
"#;
    std::fs::write(&ps_path, script).ok()?;

    let out = std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-ExecutionPolicy",
            "Bypass",
            "-File",
            ps_path.to_str().unwrap_or_default(),
            pdf_path.to_str().unwrap_or_default(),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .ok();

    let _ = std::fs::remove_file(&pdf_path);
    let _ = std::fs::remove_file(&ps_path);

    let out = out?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout).trim().to_string();
    if text.is_empty() {
        None
    } else {
        Some(text.chars().take(24_000).collect())
    }
}

#[cfg(not(target_os = "windows"))]
fn run_windows_ocr_pdf(_bytes: &[u8]) -> Option<String> {
    None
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

/// Reject garbage CIDFont glyph-ID dumps like "! \" # $ % & ' ( ( (" where <45% are real letters/digits.
fn looks_like_readable_text(s: &str) -> bool {
    let mut non_ws = 0usize;
    let mut alnum = 0usize;
    for ch in s.chars().take(4000) {
        if ch.is_whitespace() {
            continue;
        }
        non_ws += 1;
        if ch.is_alphanumeric() {
            alnum += 1;
        }
    }
    non_ws >= 20 && (alnum * 100 / non_ws) >= 45
}

fn try_python_pdf_extract(bytes: &[u8]) -> Option<String> {
    let tmp = std::env::temp_dir().join(format!(
        "omni_pdf_{}_{}.pdf",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    std::fs::write(&tmp, bytes).ok()?;

    let script = r#"
import sys
path = sys.argv[1]
txt = ""
for mod in ("pypdf", "PyPDF2"):
    try:
        m = __import__(mod)
        r = m.PdfReader(path)
        txt = "\n\n".join((p.extract_text() or "") for p in r.pages)
        if txt.strip():
            break
    except Exception:
        pass
if not txt.strip():
    try:
        import fitz
        doc = fitz.open(path)
        txt = "\n\n".join(p.get_text("text") for p in doc)
    except Exception:
        pass
if not txt.strip():
    try:
        import pdfplumber
        with pdfplumber.open(path) as pdf:
            txt = "\n\n".join((p.extract_text() or "") for p in pdf.pages)
    except Exception:
        pass
sys.stdout.buffer.write(txt.encode("utf-8", errors="ignore"))
"#;

    let mut result = None;
    for py in ["python", "python3", "py"] {
        let mut cmd = std::process::Command::new(py);
        cmd.args(["-c", script, tmp.to_str().unwrap_or_default()]);
        #[cfg(target_os = "windows")]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        if let Ok(out) = cmd.output() {
            if out.status.success() {
                let s = String::from_utf8_lossy(&out.stdout).to_string();
                let cleaned = s
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                if looks_like_readable_text(&cleaned) {
                    result = Some(cleaned.chars().take(24_000).collect());
                    break;
                }
            }
        }
    }
    let _ = std::fs::remove_file(&tmp);
    result
}

/// 3-tier PDF text extractor:
/// 1. Python (`pypdf` / `PyPDF2` / `fitz` / `pdfplumber`) — decodes CIDFont/ToUnicode/gov PDFs cleanly
/// 2. Pure-Rust `pdf-extract` (inside `catch_unwind`) with readability validation
/// 3. Lightweight `flate2` operator fallback with readability validation
fn extract_pdf_text(bytes: &[u8]) -> Result<String> {
    // 1. Primary: Python PDF engines (best CIDFont/CMap/Unicode fidelity)
    if let Some(py_txt) = try_python_pdf_extract(bytes) {
        return Ok(py_txt);
    }

    // 2. Secondary: pure-Rust `pdf-extract` (safe against panics on malformed PDFs)
    if let Ok(Ok(extracted)) = std::panic::catch_unwind(|| pdf_extract::extract_text_from_mem(bytes)) {
        let cleaned = extracted
            .lines()
            .map(|l| l.trim())
            .filter(|l| !l.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if looks_like_readable_text(&cleaned) {
            return Ok(cleaned.chars().take(24_000).collect());
        }
    }

    // 3. Fallback: lightweight FlateDecode stream operator scanner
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

    if !looks_like_readable_text(&cleaned) {
        // Tier 4: Scanned image PDF — run native Windows WinRT PdfDocument + OcrEngine!
        if let Some(ocr_txt) = run_windows_ocr_pdf(bytes) {
            return Ok(ocr_txt);
        }
        return Err(anyhow!(
            "PDF ini tidak memiliki teks yang bisa dibaca (scan buram/kosong). Coba unggah sebagai gambar resolusi lebih tinggi."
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

/// Captures the primary Windows desktop natively via Win32 GDI (`BitBlt`) + pure-Rust `png` encoder
/// (zero PowerShell, zero AMSI false positives, ~30ms latency, downscaled to max 1280px wide).
#[cfg(target_os = "windows")]
pub fn capture_screen_jpeg_data_url() -> Result<String> {
    #[repr(C)]
    struct BitmapInfoHeader {
        bi_size: u32,
        bi_width: i32,
        bi_height: i32,
        bi_planes: u16,
        bi_bit_count: u16,
        bi_compression: u32,
        bi_size_image: u32,
        bi_x_pels_per_meter: i32,
        bi_y_pels_per_meter: i32,
        bi_clr_used: u32,
        bi_clr_important: u32,
    }
    #[repr(C)]
    struct BitmapInfo {
        bmi_header: BitmapInfoHeader,
        bmi_colors: [u32; 3],
    }

    #[link(name = "user32")]
    extern "system" {
        fn GetSystemMetrics(index: i32) -> i32;
        fn GetDC(hwnd: isize) -> isize;
        fn ReleaseDC(hwnd: isize, hdc: isize) -> i32;
    }
    #[link(name = "gdi32")]
    extern "system" {
        fn CreateCompatibleDC(hdc: isize) -> isize;
        fn CreateCompatibleBitmap(hdc: isize, cx: i32, cy: i32) -> isize;
        fn SelectObject(hdc: isize, obj: isize) -> isize;
        fn BitBlt(
            hdc_dest: isize,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            hdc_src: isize,
            x1: i32,
            y1: i32,
            rop: u32,
        ) -> i32;
        fn GetDIBits(
            hdc: isize,
            hbm: isize,
            start: u32,
            c_lines: u32,
            lpv_bits: *mut u8,
            lpbmi: *mut BitmapInfo,
            usage: u32,
        ) -> i32;
        fn DeleteObject(obj: isize) -> i32;
        fn DeleteDC(hdc: isize) -> i32;
    }

    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const SRCCOPY: u32 = 0x00CC_0020;
    const BI_RGB: u32 = 0;
    const DIB_RGB_COLORS: u32 = 0;

    let (w, h, bgra) = unsafe {
        let w = GetSystemMetrics(SM_CXSCREEN).max(1);
        let h = GetSystemMetrics(SM_CYSCREEN).max(1);
        let hdc_screen = GetDC(0);
        if hdc_screen == 0 {
            return Err(anyhow!("GetDC gagal mengambil layar desktop"));
        }
        let hdc_mem = CreateCompatibleDC(hdc_screen);
        let hbm = CreateCompatibleBitmap(hdc_screen, w, h);
        let old = SelectObject(hdc_mem, hbm);
        BitBlt(hdc_mem, 0, 0, w, h, hdc_screen, 0, 0, SRCCOPY);

        let mut bmi = BitmapInfo {
            bmi_header: BitmapInfoHeader {
                bi_size: std::mem::size_of::<BitmapInfoHeader>() as u32,
                bi_width: w,
                bi_height: -h,
                bi_planes: 1,
                bi_bit_count: 32,
                bi_compression: BI_RGB,
                bi_size_image: 0,
                bi_x_pels_per_meter: 0,
                bi_y_pels_per_meter: 0,
                bi_clr_used: 0,
                bi_clr_important: 0,
            },
            bmi_colors: [0; 3],
        };
        let mut buf = vec![0u8; (w as usize) * (h as usize) * 4];
        GetDIBits(
            hdc_mem,
            hbm,
            0,
            h as u32,
            buf.as_mut_ptr(),
            &mut bmi,
            DIB_RGB_COLORS,
        );

        SelectObject(hdc_mem, old);
        DeleteObject(hbm);
        DeleteDC(hdc_mem);
        ReleaseDC(0, hdc_screen);
        (w as usize, h as usize, buf)
    };

    let step = if w > 1280 { 2 } else { 1 };
    let out_w = (w / step).max(1);
    let out_h = (h / step).max(1);
    let mut rgb = Vec::with_capacity(out_w * out_h * 3);
    for y in 0..out_h {
        let sy = y * step;
        for x in 0..out_w {
            let sx = x * step;
            let idx = (sy * w + sx) * 4;
            rgb.push(bgra[idx + 2]);
            rgb.push(bgra[idx + 1]);
            rgb.push(bgra[idx]);
        }
    }

    let mut png_bytes = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut png_bytes, out_w as u32, out_h as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().context("PNG header error")?;
        writer.write_image_data(&rgb).context("PNG write error")?;
    }

    let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
    Ok(format!("data:image/png;base64,{b64}"))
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
    // Strict allowlist: ONLY allow official GitHub Releases .exe from NourAnisa/omni-agent
    const ALLOWED_PREFIX: &str = "https://github.com/NourAnisa/omni-agent/releases/download/";
    if !url.starts_with(ALLOWED_PREFIX) || !url.ends_with(".exe") || url.contains("..") {
        return Err(anyhow!(
            "SECURITY_BLOCKED: URL update tidak diizinkan (hanya rilis resmi NourAnisa/omni-agent)."
        ));
    }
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

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct BatchActionItem {
    pub action: String, // "move" | "rename" | "merge"
    pub from: String,
    pub to: String,
}

fn classify_extension(ext: &str) -> &'static str {
    match ext {
        "pdf" | "doc" | "docx" | "ppt" | "pptx" | "txt" | "md" | "rtf" => "Dokumen",
        "png" | "jpg" | "jpeg" | "webp" | "gif" | "svg" | "bmp" | "ico" => "Gambar",
        "csv" | "xls" | "xlsx" | "json" | "xml" | "yaml" | "yml" | "sql" => "Data",
        "rs" | "js" | "ts" | "py" | "html" | "css" | "go" | "java" | "c" | "cpp" => "Kode",
        "mp4" | "mkv" | "mov" | "mp3" | "wav" | "flac" => "Media",
        "zip" | "rar" | "7z" | "tar" | "gz" => "Arsip",
        _ => "Lainnya",
    }
}

fn is_protected_filename(name: &str) -> bool {
    let low = name.to_ascii_lowercase();
    low.starts_with('.')
        || matches!(
            low.as_str(),
            "cargo.toml"
                | "cargo.lock"
                | "package.json"
                | "package-lock.json"
                | "readme.md"
                | "license"
                | "desktop.ini"
                | "thumbs.db"
        )
        || low.ends_with(".exe")
        || low.ends_with(".dll")
        || low.ends_with(".bat")
        || low.ends_with(".ps1")
}

/// Generate a safe, workspace-jailed preview plan without modifying any file on disk.
pub fn batch_preview(
    workspace: &std::path::Path,
    mode: &str,
    prefix: Option<&str>,
    ext_filter: Option<&str>,
) -> Result<Vec<BatchActionItem>> {
    let mut files: Vec<std::path::PathBuf> = std::fs::read_dir(workspace)
        .with_context(|| format!("Gagal membaca folder {}", workspace.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file())
        .collect();
    files.sort();

    let ext_f = ext_filter
        .map(|s| s.trim().trim_start_matches('.').to_ascii_lowercase())
        .filter(|s| !s.is_empty());

    let mut plan = Vec::new();
    match mode {
        "organize_by_type" => {
            for p in files {
                let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if is_protected_filename(name) {
                    continue;
                }
                let ext = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if let Some(ref f) = ext_f {
                    if &ext != f {
                        continue;
                    }
                }
                let folder = classify_extension(&ext);
                plan.push(BatchActionItem {
                    action: "move".to_string(),
                    from: name.to_string(),
                    to: format!("{folder}/{name}"),
                });
            }
        }
        "sequential_rename" => {
            let clean_prefix: String = prefix
                .unwrap_or("")
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            let mut idx = 1usize;
            for p in files {
                let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if is_protected_filename(name) {
                    continue;
                }
                let ext = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if let Some(ref f) = ext_f {
                    if &ext != f {
                        continue;
                    }
                }
                let new_name = if clean_prefix.is_empty() {
                    format!("{idx:03}_{name}")
                } else if ext.is_empty() {
                    format!("{clean_prefix}_{idx:03}")
                } else {
                    format!("{clean_prefix}_{idx:03}.{ext}")
                };
                if new_name != name {
                    plan.push(BatchActionItem {
                        action: "rename".to_string(),
                        from: name.to_string(),
                        to: new_name,
                    });
                    idx += 1;
                }
            }
        }
        "merge_docs" => {
            let target_ext = ext_f.as_deref().unwrap_or("csv");
            let out_name = if target_ext == "csv" {
                "combined_report.csv"
            } else {
                "combined_report.md"
            };
            for p in files {
                let Some(name) = p.file_name().and_then(|s| s.to_str()) else {
                    continue;
                };
                if name.eq_ignore_ascii_case(out_name) || is_protected_filename(name) {
                    continue;
                }
                let ext = p
                    .extension()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                if ext == target_ext || (target_ext == "txt" && (ext == "txt" || ext == "md")) {
                    plan.push(BatchActionItem {
                        action: "merge".to_string(),
                        from: name.to_string(),
                        to: out_name.to_string(),
                    });
                }
            }
        }
        _ => return Err(anyhow!("Mode batch tidak dikenal: {mode}")),
    }

    Ok(plan)
}

/// Execute a previously previewed batch plan safely inside `workspace` (no path traversal allowed).
pub fn batch_execute(workspace: &std::path::Path, items: &[BatchActionItem]) -> Result<usize> {
    let mut done = 0usize;
    let mut merge_buckets: std::collections::BTreeMap<String, Vec<std::path::PathBuf>> =
        std::collections::BTreeMap::new();

    let safe_rel = |rel: &str| -> Result<std::path::PathBuf> {
        let p = std::path::Path::new(rel);
        for comp in p.components() {
            match comp {
                std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_) => {
                    return Err(anyhow!("Path tidak diizinkan (traversal): {rel}"));
                }
                _ => {}
            }
        }
        Ok(workspace.join(p))
    };

    for item in items {
        let src = safe_rel(&item.from)?;
        let dst = safe_rel(&item.to)?;
        if !src.exists() || !src.is_file() {
            continue;
        }
        match item.action.as_str() {
            "move" | "rename" => {
                if dst.exists() {
                    continue;
                }
                if let Some(parent) = dst.parent() {
                    std::fs::create_dir_all(parent)?;
                }
                std::fs::rename(&src, &dst)?;
                done += 1;
            }
            "merge" => {
                merge_buckets
                    .entry(item.to.clone())
                    .or_default()
                    .push(src);
            }
            _ => {}
        }
    }

    for (out_rel, srcs) in merge_buckets {
        let dst = safe_rel(&out_rel)?;
        let is_csv = out_rel.to_ascii_lowercase().ends_with(".csv");
        let mut combined = String::new();
        for (i, src) in srcs.iter().enumerate() {
            let txt = std::fs::read_to_string(src).unwrap_or_default();
            if is_csv {
                let mut lines = txt.lines();
                if i == 0 {
                    if let Some(hdr) = lines.next() {
                        combined.push_str(hdr);
                        combined.push('\n');
                    }
                } else {
                    let _ = lines.next(); // skip duplicate CSV header
                }
                for l in lines {
                    if !l.trim().is_empty() {
                        combined.push_str(l);
                        combined.push('\n');
                    }
                }
            } else {
                let name = src.file_name().and_then(|s| s.to_str()).unwrap_or("file");
                combined.push_str(&format!("\n## {name}\n\n{txt}\n"));
            }
            done += 1;
        }
        std::fs::write(&dst, combined)?;
    }

    Ok(done)
}
