//! Lightweight native Browser Control via Chrome DevTools Protocol (CDP) — Hybrid Mode.
//!
//! - **Lightpanda Turbo Mode (auto-detected on `127.0.0.1:9222` or `OMNI_LIGHTPANDA_URL`):**
//!   Automatically connects to Lightpanda (Docker / WSL / Linux / macOS) for ultra-fast,
//!   ultra-low-RAM JS/SPA rendering, DOM reading, clicking, and form filling.
//! - **Chromium Visual Fallback (`127.0.0.1:9229`, Edge / Chrome / Brave / Thorium):**
//!   Automatically used whenever Lightpanda isn't running, or whenever `screenshot` / visual
//!   rendering is requested — even seamlessly syncing the last URL opened in Lightpanda!

use anyhow::{anyhow, Context, Result};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

const LIGHTPANDA_PORT: u16 = 9222;
const CDP_PORT: u16 = 9229;

static LAST_URL: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn remember_url(url: &str) {
    let lock = LAST_URL.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = lock.lock() {
        *guard = Some(url.to_string());
    }
}

fn get_last_url() -> Option<String> {
    let lock = LAST_URL.get_or_init(|| Mutex::new(None));
    lock.lock().ok().and_then(|g| g.clone())
}

/// Locate an installed Chromium-based browser (Edge / Chrome / Brave / Thorium).
pub fn find_chromium_binary() -> Option<PathBuf> {
    #[cfg(target_os = "windows")]
    {
        let mut candidates = vec![
            PathBuf::from(r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe"),
            PathBuf::from(r"C:\Program Files\Microsoft\Edge\Application\msedge.exe"),
            PathBuf::from(r"C:\Program Files\Google\Chrome\Application\chrome.exe"),
            PathBuf::from(r"C:\Program Files (x86)\Google\Chrome\Application\chrome.exe"),
            PathBuf::from(r"C:\Program Files\BraveSoftware\Brave-Browser\Application\brave.exe"),
        ];
        if let Some(local) = dirs::data_local_dir() {
            candidates.push(local.join(r"Google\Chrome\Application\chrome.exe"));
            candidates.push(local.join(r"Thorium\Application\thorium.exe"));
            candidates.push(local.join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
        }
        for c in candidates {
            if c.is_file() {
                return Some(c);
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        for p in [
            "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
            "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
            "/Applications/Brave Browser.app/Contents/MacOS/Brave Browser",
        ] {
            let pb = PathBuf::from(p);
            if pb.is_file() {
                return Some(pb);
            }
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for bin in [
            "google-chrome",
            "chromium",
            "chromium-browser",
            "microsoft-edge",
            "brave-browser",
        ] {
            if std::process::Command::new("which")
                .arg(bin)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|s| s.success())
                .unwrap_or(false)
            {
                return Some(PathBuf::from(bin));
            }
        }
    }

    None
}

/// Locate a native Lightpanda binary on Linux / macOS (if installed locally).
#[cfg(unix)]
pub fn find_lightpanda_binary() -> Option<PathBuf> {
    let mut candidates = vec![
        PathBuf::from("/usr/local/bin/lightpanda"),
        PathBuf::from("/usr/bin/lightpanda"),
    ];
    if let Some(home) = dirs::home_dir() {
        candidates.push(home.join(".local/bin/lightpanda"));
        candidates.push(home.join("lightpanda"));
    }
    for c in candidates {
        if c.is_file() {
            return Some(c);
        }
    }
    if std::process::Command::new("which")
        .arg("lightpanda")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
    {
        return Some(PathBuf::from("lightpanda"));
    }
    None
}

/// Probe a running Lightpanda CDP endpoint (Docker / WSL / Linux / macOS on port 9222,
/// or custom `OMNI_LIGHTPANDA_URL` / `OMNI_BROWSER_CDP_URL`).
pub async fn detect_lightpanda_ws(client: &reqwest::Client) -> Option<String> {
    // 1. Explicit env override
    if let Ok(custom) = std::env::var("OMNI_LIGHTPANDA_URL")
        .or_else(|_| std::env::var("OMNI_BROWSER_CDP_URL"))
    {
        let trimmed = custom.trim();
        if trimmed.starts_with("ws://") || trimmed.starts_with("wss://") {
            return Some(trimmed.to_string());
        }
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            let base = trimmed.trim_end_matches('/');
            if let Some(ws) = probe_cdp_http(client, base).await {
                return Some(ws);
            }
        }
    }

    let base = format!("http://127.0.0.1:{LIGHTPANDA_PORT}");
    if let Some(ws) = probe_cdp_http(client, &base).await {
        return Some(ws);
    }

    // 2. Direct TCP probe on 127.0.0.1:9222 (Lightpanda accepts direct WS on root)
    if tokio::time::timeout(
        Duration::from_millis(350),
        tokio::net::TcpStream::connect(("127.0.0.1", LIGHTPANDA_PORT)),
    )
    .await
    .map(|r| r.is_ok())
    .unwrap_or(false)
    {
        return Some(format!("ws://127.0.0.1:{LIGHTPANDA_PORT}"));
    }

    // 3. On Linux/macOS, auto-launch local `lightpanda serve` if binary is installed
    #[cfg(unix)]
    {
        if let Some(bin) = find_lightpanda_binary() {
            let _ = std::process::Command::new(&bin)
                .args(["serve", "--host", "127.0.0.1", "--port", &LIGHTPANDA_PORT.to_string()])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            for _ in 0..10 {
                tokio::time::sleep(Duration::from_millis(250)).await;
                if let Some(ws) = probe_cdp_http(client, &base).await {
                    return Some(ws);
                }
                if tokio::time::timeout(
                    Duration::from_millis(200),
                    tokio::net::TcpStream::connect(("127.0.0.1", LIGHTPANDA_PORT)),
                )
                .await
                .map(|r| r.is_ok())
                .unwrap_or(false)
                {
                    return Some(format!("ws://127.0.0.1:{LIGHTPANDA_PORT}"));
                }
            }
        }
    }

    None
}

async fn probe_cdp_http(client: &reqwest::Client, base: &str) -> Option<String> {
    if let Ok(resp) = client
        .get(format!("{base}/json/list"))
        .timeout(Duration::from_millis(900))
        .send()
        .await
    {
        if let Ok(tabs) = resp.json::<Vec<Value>>().await {
            for t in &tabs {
                if let Some(ws) = t["webSocketDebuggerUrl"].as_str() {
                    return Some(ws.to_string());
                }
            }
        }
    }
    if let Ok(resp) = client
        .get(format!("{base}/json/version"))
        .timeout(Duration::from_millis(900))
        .send()
        .await
    {
        if let Ok(v) = resp.json::<Value>().await {
            if let Some(ws) = v["webSocketDebuggerUrl"].as_str() {
                return Some(ws.to_string());
            }
        }
    }
    None
}

/// Returns a JSON status object describing available browser engines (Lightpanda Turbo + Chromium Visual).
pub async fn browser_engine_status() -> Value {
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(2))
        .build()
        .unwrap_or_default();
    let lp_ws = detect_lightpanda_ws(&client).await;
    let chrome_bin = find_chromium_binary().map(|p| p.display().to_string());
    let chrome_running = get_active_page_ws_url(&client).await.is_some();
    json!({
        "ok": true,
        "mode": if lp_ws.is_some() { "hybrid_lightpanda_turbo" } else { "chromium_native" },
        "lightpanda_turbo": {
            "active": lp_ws.is_some(),
            "ws_url": lp_ws,
            "port": LIGHTPANDA_PORT
        },
        "chromium_visual": {
            "available": chrome_bin.is_some(),
            "running": chrome_running,
            "binary": chrome_bin,
            "port": CDP_PORT
        }
    })
}

async fn get_active_page_ws_url(client: &reqwest::Client) -> Option<String> {
    let url = format!("http://127.0.0.1:{CDP_PORT}/json/list");
    let resp = client.get(&url).send().await.ok()?;
    let tabs: Vec<Value> = resp.json().await.ok()?;
    for t in &tabs {
        if t["type"].as_str() == Some("page") {
            if let Some(ws) = t["webSocketDebuggerUrl"].as_str() {
                return Some(ws.to_string());
            }
        }
    }
    None
}

/// Ensure our isolated Chromium automation browser is running on CDP_PORT and return the active page's WebSocket URL.
async fn ensure_browser_ws(client: &reqwest::Client, initial_url: Option<&str>) -> Result<String> {
    if let Some(ws) = get_active_page_ws_url(client).await {
        return Ok(ws);
    }

    let bin = find_chromium_binary().ok_or_else(|| {
        anyhow!("Browser Chrome/Edge tidak ditemukan di sistem. Pastikan Microsoft Edge atau Google Chrome terpasang.")
    })?;

    let profile_dir = dirs::home_dir()
        .unwrap_or_else(std::env::temp_dir)
        .join(".omni-agent")
        .join("browser-profile");
    let _ = std::fs::create_dir_all(&profile_dir);

    let start_url = initial_url.unwrap_or("about:blank");
    let mut cmd = std::process::Command::new(&bin);
    cmd.args([
        format!("--remote-debugging-port={CDP_PORT}"),
        format!("--user-data-dir={}", profile_dir.display()),
        "--no-first-run".to_string(),
        "--no-default-browser-check".to_string(),
        "--window-size=1280,820".to_string(),
        start_url.to_string(),
    ]);
    cmd.stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd.spawn()
        .with_context(|| format!("Gagal membuka browser {}", bin.display()))?;

    for _ in 0..30 {
        tokio::time::sleep(Duration::from_millis(250)).await;
        if let Some(ws) = get_active_page_ws_url(client).await {
            return Ok(ws);
        }
    }

    Err(anyhow!(
        "Browser terbuka namun port CDP 127.0.0.1:{CDP_PORT} belum merespons dalam 7,5 detik."
    ))
}

/// Send a sequence of CDP JSON-RPC commands over a SINGLE WebSocket session (ideal for Lightpanda
/// where context lives per-connection, and also faster for multi-step commands).
async fn cdp_session_run(
    ws_url: &str,
    commands: &[(&str, Value, u64)],
) -> Result<Value> {
    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(8),
        tokio_tungstenite::connect_async(ws_url),
    )
    .await
    .map_err(|_| anyhow!("Timeout koneksi CDP WebSocket"))?
    .context("Gagal menyambung ke CDP WebSocket")?;

    let mut last_result = Value::Null;
    for (idx, (method, params, wait_after_ms)) in commands.iter().enumerate() {
        let req_id = (idx as u64) + 1;
        let payload = json!({
            "id": req_id,
            "method": method,
            "params": params
        });
        ws.send(Message::Text(payload.to_string())).await?;

        let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
        let mut got_reply = false;
        while tokio::time::Instant::now() < deadline {
            let next = tokio::time::timeout(Duration::from_secs(10), ws.next()).await;
            match next {
                Ok(Some(Ok(Message::Text(txt)))) => {
                    if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                        if val["id"].as_u64() == Some(req_id) {
                            if let Some(err) = val.get("error") {
                                let _ = ws.close(None).await;
                                return Err(anyhow!("CDP error ({method}): {err}"));
                            }
                            last_result = val["result"].clone();
                            got_reply = true;
                            break;
                        }
                    }
                }
                Ok(Some(Ok(Message::Close(_)))) | Ok(None) => break,
                Ok(Some(Err(e))) => return Err(anyhow!("CDP WS read error: {e}")),
                Err(_) => break,
                _ => {}
            }
        }
        if !got_reply {
            let _ = ws.close(None).await;
            return Err(anyhow!("Timeout menunggu respons CDP untuk {method}"));
        }
        if *wait_after_ms > 0 {
            tokio::time::sleep(Duration::from_millis(*wait_after_ms)).await;
        }
    }

    let _ = ws.close(None).await;
    Ok(last_result)
}

/// Send a single CDP JSON-RPC command over WebSocket and wait for its matching response ID.
async fn cdp_call(ws_url: &str, method: &str, params: Value) -> Result<Value> {
    cdp_session_run(ws_url, &[(method, params, 0)]).await
}

async fn eval_js_value(ws_url: &str, expression: &str) -> Result<Value> {
    let res = cdp_call(
        ws_url,
        "Runtime.evaluate",
        json!({
            "expression": expression,
            "returnByValue": true,
            "awaitPromise": true
        }),
    )
    .await?;
    Ok(res["result"]["value"].clone())
}

const READ_PAGE_JS: &str = r#"(() => {
    const title = document.title || '';
    const url = location.href || '';
    const text = (document.body ? document.body.innerText : '').replace(/\s+\n/g, '\n').trim().slice(0, 5500);
    const interactives = [...document.querySelectorAll('a,button,input,textarea')]
        .slice(0, 20)
        .map(el => {
            const t = (el.innerText || el.placeholder || el.value || el.getAttribute('aria-label') || '').trim().slice(0, 50);
            const id = el.id ? '#' + el.id : '';
            return t ? `${el.tagName.toLowerCase()}${id}: "${t}"` : '';
        })
        .filter(Boolean)
        .join(' | ');
    return JSON.stringify({ title, url, text, interactives });
})()"#;

fn format_page_summary(val: &Value, engine_label: &str) -> String {
    let parsed: Value = val
        .as_str()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_else(|| json!({}));

    let title = parsed["title"].as_str().unwrap_or("");
    let url = parsed["url"].as_str().unwrap_or("");
    let text = parsed["text"].as_str().unwrap_or("");
    let interactives = parsed["interactives"].as_str().unwrap_or("");

    format!(
        "[Engine: {engine_label}]\nURL: {url}\nTitle: {title}\n\n--- Isi Halaman (Rendered JS) ---\n{text}\n\n--- Elemen Interaktif ---\n{interactives}"
    )
}

fn is_unsafe_browser_url(url: &str) -> bool {
    let low = url.trim().to_ascii_lowercase();
    if !(low.starts_with("http://") || low.starts_with("https://")) {
        return true;
    }
    // Block cloud metadata SSRF
    low.contains("169.254.169.254") || low.contains("metadata.google.internal")
}

/// Main entrypoint for both the `browser_control` AI tool and `/api/browser/action`.
pub async fn execute_browser_action(workspace: &Path, args: &Value) -> Result<String> {
    let action = args["action"]
        .as_str()
        .ok_or_else(|| anyhow!("missing 'action' (open|read|click|type|scroll|screenshot|status|close)"))?
        .trim()
        .to_ascii_lowercase();

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .build()?;

    if action == "status" {
        let st = browser_engine_status().await;
        return Ok(serde_json::to_string_pretty(&st)?);
    }

    if action == "close" {
        if let Some(ws) = get_active_page_ws_url(&client).await {
            let _ = cdp_call(&ws, "Browser.close", json!({})).await;
            return Ok("Browser otomasi Omni Agent berhasil ditutup.".to_string());
        }
        return Ok("Browser otomasi tidak sedang berjalan.".to_string());
    }

    let url_arg = args["url"].as_str().map(|s| s.trim());
    if let Some(u) = url_arg {
        if !u.is_empty() && is_unsafe_browser_url(u) {
            return Err(anyhow!("URL tidak diizinkan untuk browser_control: {u}"));
        }
    }

    let force_visual = matches!(
        args["engine"].as_str().unwrap_or("").to_ascii_lowercase().as_str(),
        "chrome" | "edge" | "visual" | "chromium"
    );

    // Hybrid Mode: Try Lightpanda Turbo first for non-screenshot actions (fast, ultra-low RAM),
    // and automatically fall back to Edge/Chrome if Lightpanda is unavailable or returns an error!
    if !force_visual && action != "screenshot" {
        if let Some(lp_ws) = detect_lightpanda_ws(&client).await {
            if let Ok(out) = run_action_on_ws(&lp_ws, &action, url_arg, args, workspace, "Lightpanda Turbo CDP").await {
                return Ok(out);
            }
        }
    }

    // Visual / Screenshot / Default Fallback: Edge / Chrome / Brave / Thorium on port 9229
    let fallback_url = url_arg.filter(|u| !u.is_empty()).map(|s| s.to_string()).or_else(get_last_url);
    let was_running = get_active_page_ws_url(&client).await.is_some();
    let ws_url = ensure_browser_ws(&client, fallback_url.as_deref()).await?;

    // If screenshot was requested after browsing in Lightpanda, sync Chromium to the last URL first!
    if action == "screenshot" {
        if let Some(target) = fallback_url.as_deref() {
            if !was_running || url_arg.is_some() {
                let _ = cdp_session_run(
                    &ws_url,
                    &[
                        ("Page.enable", json!({}), 0),
                        ("Page.navigate", json!({ "url": target }), 2000),
                    ],
                )
                .await;
            }
        }
    }

    run_action_on_ws(&ws_url, &action, url_arg, args, workspace, "Chromium Native CDP").await
}

async fn run_action_on_ws(
    ws_url: &str,
    action: &str,
    url_arg: Option<&str>,
    args: &Value,
    workspace: &Path,
    engine_label: &str,
) -> Result<String> {
    match action {
        "open" | "navigate" => {
            let target = url_arg.ok_or_else(|| anyhow!("missing 'url' for action 'open'"))?;
            remember_url(target);
            let eval_res = cdp_session_run(
                ws_url,
                &[
                    ("Page.enable", json!({}), 0),
                    ("Page.navigate", json!({ "url": target }), 2200),
                    (
                        "Runtime.evaluate",
                        json!({
                            "expression": READ_PAGE_JS,
                            "returnByValue": true,
                            "awaitPromise": true
                        }),
                        0,
                    ),
                ],
            )
            .await?;
            Ok(format_page_summary(&eval_res["result"]["value"], engine_label))
        }
        "read" => {
            let val = eval_js_value(ws_url, READ_PAGE_JS).await?;
            Ok(format_page_summary(&val, engine_label))
        }
        "click" => {
            let selector = args["selector"].as_str().unwrap_or("").trim();
            let text = args["text"].as_str().unwrap_or("").trim();
            if selector.is_empty() && text.is_empty() {
                return Err(anyhow!("Berikan 'selector' CSS atau 'text' tombol/link yang ingin diklik."));
            }
            let js = format!(
                r#"(() => {{
                    const sel = {};
                    const txt = {}.toLowerCase();
                    let el = sel ? document.querySelector(sel) : null;
                    if (!el && txt) {{
                        const all = [...document.querySelectorAll('a,button,[role="button"],input[type="submit"],input[type="button"]')];
                        el = all.find(e => (e.innerText || e.value || e.getAttribute('aria-label') || '').toLowerCase().includes(txt));
                    }}
                    if (!el) return "NOT_FOUND";
                    el.scrollIntoView({{ block: 'center' }});
                    el.click();
                    return "CLICKED:" + (el.innerText || el.value || el.tagName).trim().slice(0, 80);
                }})()"#,
                serde_json::to_string(selector)?,
                serde_json::to_string(text)?
            );
            let res = eval_js_value(ws_url, &js).await?;
            tokio::time::sleep(Duration::from_millis(1200)).await;
            let status = res.as_str().unwrap_or("UNKNOWN");
            if status == "NOT_FOUND" {
                return Err(anyhow!("Elemen tidak ditemukan di halaman (selector='{selector}', text='{text}')."));
            }
            let val = eval_js_value(ws_url, READ_PAGE_JS).await.unwrap_or(Value::Null);
            let summary = format_page_summary(&val, engine_label);
            Ok(format!("Berhasil klik ({status}).\n\n{summary}"))
        }
        "type" => {
            let selector = args["selector"].as_str().unwrap_or("input,textarea").trim();
            let text = args["text"]
                .as_str()
                .ok_or_else(|| anyhow!("missing 'text' for action 'type'"))?;
            let submit = args["submit"].as_bool().unwrap_or(false);
            let js = format!(
                r#"(() => {{
                    const sel = {};
                    const val = {};
                    const doSubmit = {};
                    let el = document.querySelector(sel);
                    if (!el) el = document.querySelector('input[type="search"],input[type="text"],textarea,input:not([type="hidden"])');
                    if (!el) return "NOT_FOUND";
                    el.focus();
                    const proto = el.tagName === 'TEXTAREA' ? HTMLTextAreaElement.prototype : HTMLInputElement.prototype;
                    const setter = Object.getOwnPropertyDescriptor(proto, 'value')?.set;
                    if (setter) setter.call(el, val); else el.value = val;
                    el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                    el.dispatchEvent(new Event('change', {{ bubbles: true }}));
                    if (doSubmit) {{
                        const form = el.closest('form');
                        if (form) form.requestSubmit ? form.requestSubmit() : form.submit();
                        else el.dispatchEvent(new KeyboardEvent('keydown', {{ key: 'Enter', code: 'Enter', bubbles: true }}));
                    }}
                    return "TYPED";
                }})()"#,
                serde_json::to_string(selector)?,
                serde_json::to_string(text)?,
                if submit { "true" } else { "false" }
            );
            let res = eval_js_value(ws_url, &js).await?;
            if res.as_str() != Some("TYPED") {
                return Err(anyhow!("Kotak input tidak ditemukan (selector='{selector}')."));
            }
            if submit {
                tokio::time::sleep(Duration::from_millis(1800)).await;
                let val = eval_js_value(ws_url, READ_PAGE_JS).await.unwrap_or(Value::Null);
                let summary = format_page_summary(&val, engine_label);
                return Ok(format!("Berhasil mengetik & submit.\n\n{summary}"));
            }
            Ok(format!("Berhasil mengetik teks ke '{selector}' ({engine_label})."))
        }
        "scroll" => {
            let dir = args["direction"].as_str().unwrap_or("down");
            let js = match dir {
                "up" => "window.scrollBy(0, -650); 'SCROLLED_UP'",
                "top" => "window.scrollTo(0, 0); 'SCROLLED_TOP'",
                "bottom" => "window.scrollTo(0, document.body.scrollHeight); 'SCROLLED_BOTTOM'",
                _ => "window.scrollBy(0, 650); 'SCROLLED_DOWN'",
            };
            let _ = eval_js_value(ws_url, js).await?;
            tokio::time::sleep(Duration::from_millis(500)).await;
            let val = eval_js_value(ws_url, READ_PAGE_JS).await?;
            Ok(format_page_summary(&val, engine_label))
        }
        "screenshot" => {
            let res = cdp_call(
                ws_url,
                "Page.captureScreenshot",
                json!({ "format": "png" }),
            )
            .await?;
            let b64 = res["data"]
                .as_str()
                .ok_or_else(|| anyhow!("CDP tidak mengembalikan data screenshot"))?;
            let bytes = base64::engine::general_purpose::STANDARD.decode(b64)?;
            let out_path = workspace.join("browser_screenshot.png");
            std::fs::write(&out_path, &bytes)?;
            let kb = bytes.len() / 1024;
            Ok(format!(
                "[Engine: {engine_label}]\nScreenshot halaman browser berhasil disimpan ke `{}` ({kb} KB).",
                out_path.display()
            ))
        }
        other => Err(anyhow!(
            "Aksi browser tidak dikenal: '{other}'. Gunakan: open, read, click, type, scroll, screenshot, status, atau close."
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_ssrf_and_file_urls() {
        assert!(is_unsafe_browser_url("http://169.254.169.254/latest/meta-data/"));
        assert!(is_unsafe_browser_url("http://metadata.google.internal/"));
        assert!(is_unsafe_browser_url("file:///etc/passwd"));
        assert!(!is_unsafe_browser_url("https://github.com/NourAnisa/omni-agent"));
    }

    #[test]
    fn remembers_last_url_for_screenshot_sync() {
        remember_url("https://example.com");
        assert_eq!(get_last_url().as_deref(), Some("https://example.com"));
    }
}
