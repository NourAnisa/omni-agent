//! Lightweight native Browser Control via Chrome DevTools Protocol (CDP).
//! Drives the user's already-installed Edge / Chrome / Brave / Thorium in an isolated profile
//! (`~/.omni-agent/browser-profile`) on `127.0.0.1:9229` — zero 300 MB Chromium download needed!

use anyhow::{anyhow, Context, Result};
use base64::Engine as _;
use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio_tungstenite::tungstenite::Message;

const CDP_PORT: u16 = 9229;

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

/// Ensure our isolated automation browser is running on CDP_PORT and return the active page's WebSocket URL.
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

/// Send a single CDP JSON-RPC command over WebSocket and wait for its matching response ID.
async fn cdp_call(ws_url: &str, method: &str, params: Value) -> Result<Value> {
    let (mut ws, _) = tokio::time::timeout(
        Duration::from_secs(8),
        tokio_tungstenite::connect_async(ws_url),
    )
    .await
    .map_err(|_| anyhow!("Timeout koneksi CDP WebSocket"))?
    .context("Gagal menyambung ke CDP WebSocket")?;

    let req_id = 1u64;
    let payload = json!({
        "id": req_id,
        "method": method,
        "params": params
    });
    ws.send(Message::Text(payload.to_string())).await?;

    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    while tokio::time::Instant::now() < deadline {
        let next = tokio::time::timeout(Duration::from_secs(10), ws.next()).await;
        match next {
            Ok(Some(Ok(Message::Text(txt)))) => {
                if let Ok(val) = serde_json::from_str::<Value>(&txt) {
                    if val["id"].as_u64() == Some(req_id) {
                        if let Some(err) = val.get("error") {
                            return Err(anyhow!("CDP error ({method}): {err}"));
                        }
                        let _ = ws.close(None).await;
                        return Ok(val["result"].clone());
                    }
                }
            }
            Ok(Some(Ok(Message::Close(_)))) | Ok(None) => break,
            Ok(Some(Err(e))) => return Err(anyhow!("CDP WS read error: {e}")),
            Err(_) => break,
            _ => {}
        }
    }
    Err(anyhow!("Timeout menunggu respons CDP untuk {method}"))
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
        .ok_or_else(|| anyhow!("missing 'action' (open|read|click|type|scroll|screenshot|close)"))?
        .trim()
        .to_ascii_lowercase();

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .build()?;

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

    let ws_url = ensure_browser_ws(&client, url_arg).await?;

    match action.as_str() {
        "open" | "navigate" => {
            let target = url_arg.ok_or_else(|| anyhow!("missing 'url' for action 'open'"))?;
            let _ = cdp_call(&ws_url, "Page.enable", json!({})).await;
            cdp_call(&ws_url, "Page.navigate", json!({ "url": target })).await?;
            // Wait briefly for JS/SPA hydration
            tokio::time::sleep(Duration::from_millis(2200)).await;
            read_page_summary(&ws_url).await
        }
        "read" => read_page_summary(&ws_url).await,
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
            let res = eval_js_value(&ws_url, &js).await?;
            tokio::time::sleep(Duration::from_millis(1200)).await;
            let status = res.as_str().unwrap_or("UNKNOWN");
            if status == "NOT_FOUND" {
                return Err(anyhow!("Elemen tidak ditemukan di halaman (selector='{selector}', text='{text}')."));
            }
            let summary = read_page_summary(&ws_url).await.unwrap_or_default();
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
            let res = eval_js_value(&ws_url, &js).await?;
            if res.as_str() != Some("TYPED") {
                return Err(anyhow!("Kotak input tidak ditemukan (selector='{selector}')."));
            }
            if submit {
                tokio::time::sleep(Duration::from_millis(1800)).await;
                let summary = read_page_summary(&ws_url).await.unwrap_or_default();
                return Ok(format!("Berhasil mengetik & submit.\n\n{summary}"));
            }
            Ok(format!("Berhasil mengetik teks ke '{selector}'."))
        }
        "scroll" => {
            let dir = args["direction"].as_str().unwrap_or("down");
            let js = match dir {
                "up" => "window.scrollBy(0, -650); 'SCROLLED_UP'",
                "top" => "window.scrollTo(0, 0); 'SCROLLED_TOP'",
                "bottom" => "window.scrollTo(0, document.body.scrollHeight); 'SCROLLED_BOTTOM'",
                _ => "window.scrollBy(0, 650); 'SCROLLED_DOWN'",
            };
            let _ = eval_js_value(&ws_url, js).await?;
            tokio::time::sleep(Duration::from_millis(500)).await;
            read_page_summary(&ws_url).await
        }
        "screenshot" => {
            let res = cdp_call(
                &ws_url,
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
                "Screenshot halaman browser berhasil disimpan ke `{}` ({kb} KB).",
                out_path.display()
            ))
        }
        other => Err(anyhow!(
            "Aksi browser tidak dikenal: '{other}'. Gunakan: open, read, click, type, scroll, screenshot, atau close."
        )),
    }
}

async fn read_page_summary(ws_url: &str) -> Result<String> {
    let js = r#"(() => {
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

    let val = eval_js_value(ws_url, js).await?;
    let parsed: Value = val
        .as_str()
        .and_then(|s| serde_json::from_str(s).ok())
        .unwrap_or_else(|| json!({}));

    let title = parsed["title"].as_str().unwrap_or("");
    let url = parsed["url"].as_str().unwrap_or("");
    let text = parsed["text"].as_str().unwrap_or("");
    let interactives = parsed["interactives"].as_str().unwrap_or("");

    Ok(format!(
        "URL: {url}\nTitle: {title}\n\n--- Isi Halaman (Rendered JS) ---\n{text}\n\n--- Elemen Interaktif ---\n{interactives}"
    ))
}
