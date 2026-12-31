pub mod browser;
pub mod undo;

use agent_memory::MemoryStore;
use agent_proto::{Artifact, ArtifactKind, SecurityConfig, ToolSchema};
use agent_sandbox::{LocalWorkspace, WorkspaceSandbox};
use anyhow::{anyhow, Context, Result};
use async_trait::async_trait;
use chrono::Utc;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::process::Command;
use uuid::Uuid;

pub struct ToolContext {
    pub workspace_dir: PathBuf,
    pub session_id: String,
    pub memory: MemoryStore,
    pub security: SecurityConfig,
    pub sandbox: Arc<dyn WorkspaceSandbox>,
}

impl ToolContext {
    pub fn local(
        workspace_dir: PathBuf,
        session_id: String,
        memory: MemoryStore,
        security: SecurityConfig,
    ) -> Self {
        let sandbox = Arc::new(LocalWorkspace::new(workspace_dir.clone()));
        Self {
            workspace_dir,
            session_id,
            memory,
            security,
            sandbox,
        }
    }
}

#[async_trait]
pub trait Tool: Send + Sync {
    fn schema(&self) -> ToolSchema;
    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String>;
}

pub struct ToolRegistry {
    tools: HashMap<String, Box<dyn Tool>>,
}

impl ToolRegistry {
    pub fn with_builtins() -> Self {
        let mut reg = Self {
            tools: HashMap::new(),
        };
        reg.register(Box::new(ReadFileHashlineTool));
        reg.register(Box::new(WriteFileTool));
        reg.register(Box::new(EditFileAnchoredTool));
        reg.register(Box::new(ListDirTool));
        reg.register(Box::new(RepoMapTool));
        reg.register(Box::new(SearchTextTool));
        reg.register(Box::new(RunShellTool));
        reg.register(Box::new(GitCheckpointTool));
        reg.register(Box::new(SaveMemoryTool));
        reg.register(Box::new(SaveSkillTool));
        reg.register(Box::new(WriteArtifactTool));
        reg.register(Box::new(FetchUrlTool));
        reg.register(Box::new(WebSearchTool));
        reg.register(Box::new(RunPythonDataTool));
        reg.register(Box::new(EditVideoTool));
        reg.register(Box::new(BrowserControlTool));
        reg.register(Box::new(VerifyProjectTool));
        reg.register(Box::new(UndoEditTool));
        reg
    }

    pub fn register(&mut self, tool: Box<dyn Tool>) {
        let name = tool.schema().name;
        self.tools.insert(name, tool);
    }

    pub fn schemas(&self) -> Vec<ToolSchema> {
        let mut list: Vec<ToolSchema> = self.tools.values().map(|t| t.schema()).collect();
        list.sort_by(|a, b| a.name.cmp(&b.name));
        list
    }

    pub async fn execute(&self, ctx: &ToolContext, name: &str, args: Value) -> Result<String> {
        let tool = self
            .tools
            .get(name)
            .ok_or_else(|| anyhow!("unknown tool: {name}"))?;
        tool.execute(ctx, args).await
    }
}

fn resolve_safe_path(workspace: &Path, rel: &str) -> Result<PathBuf> {
    let candidate = if Path::new(rel).is_absolute() {
        PathBuf::from(rel)
    } else {
        workspace.join(rel)
    };
    Ok(candidate)
}

/// Computes a short 4-hex-char anchor hash for a line (omp.sh hashline-inspired).
pub fn line_hash(line: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(line.as_bytes());
    let digest = hasher.finalize();
    hex::encode(&digest[..2])
}

/// 1. Read file with line numbers and short line hashes for safe anchored edits.
struct ReadFileHashlineTool;

#[async_trait]
impl Tool for ReadFileHashlineTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "read_file".into(),
            description:
                "Read a file with line numbers and short hashline anchors (L<num>:<hash>|content)."
                    .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Relative or absolute path to file" },
                    "start_line": { "type": "integer", "description": "1-based start line (optional)" },
                    "end_line": { "type": "integer", "description": "1-based end line (optional)" }
                },
                "required": ["path"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        let path_str = args["path"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'path'"))?;
        let path = resolve_safe_path(&ctx.workspace_dir, path_str)?;
        let content = fs::read_to_string(&path)
            .with_context(|| format!("failed to read {}", path.display()))?;
        let lines: Vec<&str> = content.lines().collect();
        let start = args["start_line"].as_u64().unwrap_or(1).max(1) as usize;
        let end = args["end_line"]
            .as_u64()
            .map(|v| v as usize)
            .unwrap_or(lines.len().min(start + 250))
            .min(lines.len());

        let mut out = String::new();
        for (idx, line) in lines.iter().enumerate().take(end).skip(start - 1) {
            out.push_str(&format!("{}:{}|{}\n", idx + 1, line_hash(line), line));
        }
        Ok(out)
    }
}

/// 2. Write or create a file.
struct WriteFileTool;

#[async_trait]
impl Tool for WriteFileTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "write_file".into(),
            description: "Create or overwrite a file with the given content.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["path", "content"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        let path_str = args["path"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'path'"))?;
        let content = args["content"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'content'"))?;
        let path = resolve_safe_path(&ctx.workspace_dir, path_str)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let diff = undo::record_snapshot(&path, "write_file", content);
        fs::write(&path, content)?;
        Ok(format!(
            "Wrote {} bytes to {} [Smart Diff: {} | Undo siap]",
            content.len(),
            path.display(),
            diff
        ))
    }
}

/// 3. Anchored / exact target replacement edit (rejects stale/missing anchors).
struct EditFileAnchoredTool;

#[async_trait]
impl Tool for EditFileAnchoredTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "edit_file".into(),
            description: "Replace an exact target snippet in a file. Fails safely if target is missing or ambiguous.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string" },
                    "target": { "type": "string", "description": "Exact text to replace" },
                    "replacement": { "type": "string", "description": "Replacement text" }
                },
                "required": ["path", "target", "replacement"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        let path_str = args["path"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'path'"))?;
        let target = args["target"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'target'"))?;
        let replacement = args["replacement"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'replacement'"))?;
        let path = resolve_safe_path(&ctx.workspace_dir, path_str)?;
        let content = fs::read_to_string(&path)?;

        let count = content.matches(target).count();
        if count == 0 {
            return Err(anyhow!("target snippet not found in {}", path.display()));
        }
        if count > 1 {
            return Err(anyhow!(
                "target snippet matched {count} times in {}; provide more surrounding context",
                path.display()
            ));
        }

        let updated = content.replacen(target, replacement, 1);
        let diff = undo::record_snapshot(&path, "edit_file", &updated);
        fs::write(&path, updated)?;
        Ok(format!(
            "Successfully edited {} [Smart Diff: {} | Undo siap]",
            path.display(),
            diff
        ))
    }
}

/// 4. List directory contents.
struct ListDirTool;

#[async_trait]
impl Tool for ListDirTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "list_dir".into(),
            description: "List files and folders inside a directory.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory path (default: workspace root)" }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        let rel = args["path"].as_str().unwrap_or(".");
        let dir = resolve_safe_path(&ctx.workspace_dir, rel)?;
        let mut entries = Vec::new();
        for entry in fs::read_dir(&dir)? {
            let entry = entry?;
            let meta = entry.metadata()?;
            let kind = if meta.is_dir() { "dir " } else { "file" };
            entries.push(format!("[{kind}] {}", entry.file_name().to_string_lossy()));
        }
        entries.sort();
        Ok(entries.join("\n"))
    }
}

/// 5. Run shell command via the active swappable WorkspaceSandbox (Local, Docker, or Git Worktree).
struct RunShellTool;

#[async_trait]
impl Tool for RunShellTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "run_shell".into(),
            description: "Execute a shell command inside the active workspace sandbox (local, docker, or git-worktree).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to execute" }
                },
                "required": ["command"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        let cmd = args["command"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'command'"))?;

        let out = ctx.sandbox.exec(cmd).await?;
        Ok(format!(
            "sandbox: {}\nexit_code: {}\n--- stdout ---\n{}\n--- stderr ---\n{}",
            ctx.sandbox.kind(),
            out.exit_code,
            out.stdout,
            out.stderr
        ))
    }
}

/// 5b. Fast multi-language symbol map (Rust, JS/TS, Python, Go) for code intelligence.
struct RepoMapTool;

#[async_trait]
impl Tool for RepoMapTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "repo_map".into(),
            description: "Generate a compact map of source files and top-level symbols (fn, struct, trait, impl, class, def) in the workspace.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Subdirectory to scan (default: workspace root)" },
                    "max_files": { "type": "integer", "description": "Max files to inspect (default: 40)" }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        let rel = args["path"].as_str().unwrap_or(".");
        let max_files = args["max_files"].as_u64().unwrap_or(40) as usize;
        let root = resolve_safe_path(&ctx.workspace_dir, rel)?;
        let mut files = Vec::new();
        collect_source_files(&root, &mut files, max_files);

        let mut out = String::new();
        for file in files {
            let display = file
                .strip_prefix(&ctx.workspace_dir)
                .unwrap_or(&file)
                .display();
            if let Ok(content) = fs::read_to_string(&file) {
                let symbols = extract_symbols(&content);
                if !symbols.is_empty() {
                    out.push_str(&format!("\n## {display}\n"));
                    for sym in symbols.into_iter().take(25) {
                        out.push_str(&format!("  {sym}\n"));
                    }
                }
            }
        }

        if out.is_empty() {
            Ok("(no source symbols found)".into())
        } else {
            Ok(out)
        }
    }
}

/// 5c. Fast recursive text search across workspace files.
struct SearchTextTool;

#[async_trait]
impl Tool for SearchTextTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "search_text".into(),
            description: "Search for a text substring across workspace source files (skips target/, .git/, node_modules/).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Substring to search for" },
                    "path": { "type": "string", "description": "Optional subdirectory" }
                },
                "required": ["query"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        let query = args["query"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'query'"))?;
        let rel = args["path"].as_str().unwrap_or(".");
        let root = resolve_safe_path(&ctx.workspace_dir, rel)?;

        let mut files = Vec::new();
        collect_source_files(&root, &mut files, 200);
        let mut matches = Vec::new();

        for file in files {
            if let Ok(content) = fs::read_to_string(&file) {
                let display = file
                    .strip_prefix(&ctx.workspace_dir)
                    .unwrap_or(&file)
                    .display()
                    .to_string();
                for (idx, line) in content.lines().enumerate() {
                    if line.contains(query) {
                        matches.push(format!("{}:{}: {}", display, idx + 1, line.trim()));
                        if matches.len() >= 50 {
                            break;
                        }
                    }
                }
            }
            if matches.len() >= 50 {
                break;
            }
        }

        if matches.is_empty() {
            Ok(format!("No matches for '{query}'"))
        } else {
            Ok(matches.join("\n"))
        }
    }
}

fn collect_source_files(dir: &Path, out: &mut Vec<PathBuf>, limit: usize) {
    if out.len() >= limit {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();

    for path in paths {
        if out.len() >= limit {
            break;
        }
        let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if name.starts_with('.')
            || matches!(
                name,
                "target" | "node_modules" | "dist" | "build" | "__pycache__" | "vendor"
            )
        {
            continue;
        }
        if path.is_dir() {
            collect_source_files(&path, out, limit);
        } else if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
            if matches!(
                ext,
                "rs" | "ts" | "tsx" | "js" | "jsx" | "mjs" | "py" | "go" | "toml" | "md"
            ) {
                out.push(path);
            }
        }
    }
}

pub fn extract_symbols(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    for (idx, line) in content.lines().enumerate() {
        let trimmed = line.trim();
        let is_sym = trimmed.starts_with("pub fn ")
            || trimmed.starts_with("pub async fn ")
            || trimmed.starts_with("fn ")
            || trimmed.starts_with("async fn ")
            || trimmed.starts_with("pub struct ")
            || trimmed.starts_with("struct ")
            || trimmed.starts_with("pub enum ")
            || trimmed.starts_with("enum ")
            || trimmed.starts_with("pub trait ")
            || trimmed.starts_with("trait ")
            || trimmed.starts_with("impl ")
            || trimmed.starts_with("export function ")
            || trimmed.starts_with("export class ")
            || trimmed.starts_with("def ")
            || trimmed.starts_with("class ");
        if is_sym {
            let preview: String = trimmed.chars().take(90).collect();
            out.push(format!("L{}: {preview}", idx + 1));
        }
    }
    out
}

/// 6. Git checkpoint & rollback (Hermes-inspired).
struct GitCheckpointTool;

#[async_trait]
impl Tool for GitCheckpointTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "git_checkpoint".into(),
            description: "Create a lightweight git stash checkpoint or inspect git status before risky edits.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["status", "snapshot"] },
                    "label": { "type": "string" }
                },
                "required": ["action"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        let action = args["action"].as_str().unwrap_or("status");
        let output = match action {
            "snapshot" => {
                let label = args["label"].as_str().unwrap_or("omni-checkpoint");
                Command::new("git")
                    .args(["stash", "push", "-u", "-m", label])
                    .current_dir(&ctx.workspace_dir)
                    .output()
                    .await?
            }
            _ => {
                Command::new("git")
                    .args(["status", "--short"])
                    .current_dir(&ctx.workspace_dir)
                    .output()
                    .await?
            }
        };
        Ok(format!(
            "{}{}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    }
}

/// 7. Save curated long-term memory entry to MEMORY.md.
struct SaveMemoryTool;

#[async_trait]
impl Tool for SaveMemoryTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "save_memory".into(),
            description: "Persist an important user preference or project fact into MEMORY.md."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "entry": { "type": "string" }
                },
                "required": ["entry"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        let entry = args["entry"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'entry'"))?;
        ctx.memory.append_memory(entry, true)?;
        Ok("Saved entry to MEMORY.md".into())
    }
}

/// 8. Save a reusable skill (Hermes self-improving skill loop).
struct SaveSkillTool;

#[async_trait]
impl Tool for SaveSkillTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "save_skill".into(),
            description: "Save a solved multi-step workflow as a reusable Markdown skill under skills/learned/.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "content": { "type": "string" }
                },
                "required": ["name", "content"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        let name = args["name"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'name'"))?;
        let content = args["content"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'content'"))?;
        let path = ctx.memory.save_learned_skill(name, content)?;
        Ok(format!("Saved learned skill to {}", path.display()))
    }
}

/// 9. Write structured artifact (Antigravity-inspired).
struct WriteArtifactTool;

#[async_trait]
impl Tool for WriteArtifactTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "write_artifact".into(),
            description: "Write a structured session artifact (plan.md, checklist.md, report.md)."
                .into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "name": { "type": "string" },
                    "kind": { "type": "string", "enum": ["plan", "checklist", "diff", "report"] },
                    "content": { "type": "string" }
                },
                "required": ["name", "content"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        let name = args["name"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'name'"))?;
        let content = args["content"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'content'"))?;
        let kind = match args["kind"].as_str().unwrap_or("report") {
            "plan" => ArtifactKind::Plan,
            "checklist" => ArtifactKind::Checklist,
            "diff" => ArtifactKind::Diff,
            _ => ArtifactKind::Report,
        };
        let artifact = Artifact {
            id: Uuid::new_v4(),
            name: name.to_string(),
            kind,
            content: content.to_string(),
            created_at: Utc::now(),
        };
        let path = ctx.memory.save_artifact(&ctx.session_id, &artifact)?;
        Ok(format!("Saved artifact to {}", path.display()))
    }
}

/// 10. Fetch a web page or YouTube video metadata/description cleanly.
struct FetchUrlTool;

#[async_trait]
impl Tool for FetchUrlTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "fetch_url".into(),
            description: "Fetch and read the text content of a web URL, article, API, or YouTube video link (title, channel, description).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "url": { "type": "string", "description": "Full http:// or https:// URL to fetch" }
                },
                "required": ["url"]
            }),
        }
    }

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<String> {
        let url = args["url"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'url'"))?
            .trim();
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err(anyhow!("URL must start with http:// or https://"));
        }
        if is_blocked_ssrf_url(url) {
            return Err(anyhow!(
                "SECURITY_BLOCKED: Access to localhost, private LAN, or cloud metadata URLs is forbidden (SSRF protection)."
            ));
        }

        let client = reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (compatible; OmniAgent/1.0)")
            .timeout(std::time::Duration::from_secs(15))
            .build()?;

        // Smart YouTube handling: fetch oEmbed + page meta description
        if url.contains("youtube.com/watch") || url.contains("youtu.be/") {
            let mut info = String::from("[YouTube Video Info]\n");
            let oembed_url = format!(
                "https://www.youtube.com/oembed?url={}&format=json",
                url.replace('&', "%26")
            );
            if let Ok(resp) = client.get(&oembed_url).send().await {
                if let Ok(val) = resp.json::<Value>().await {
                    if let Some(t) = val["title"].as_str() {
                        info.push_str(&format!("Title: {t}\n"));
                    }
                    if let Some(a) = val["author_name"].as_str() {
                        info.push_str(&format!("Channel: {a}\n"));
                    }
                }
            }
            if let Ok(resp) = client.get(url).send().await {
                if let Ok(html) = resp.text().await {
                    if let Some(desc) = extract_meta_tag(&html, "description") {
                        info.push_str(&format!("Description: {desc}\n"));
                    }
                    if let Some(kw) = extract_meta_tag(&html, "keywords") {
                        info.push_str(&format!("Keywords: {kw}\n"));
                    }
                    // Extract full timestamped subtitle/transcript (prefers Indonesian 'id', then 'en', then first track)
                    if let Some(cap_url) = extract_youtube_caption_url(&html) {
                        if let Ok(cap_resp) = client.get(&cap_url).send().await {
                            if let Ok(xml) = cap_resp.text().await {
                                let transcript = parse_youtube_timedtext_xml(&xml);
                                if !transcript.trim().is_empty() {
                                    let clipped: String = transcript.chars().take(9000).collect();
                                    info.push_str(&format!(
                                        "\n[YouTube Full Transcript with Timestamps]\n{clipped}\n"
                                    ));
                                }
                            }
                        }
                    }
                }
            }
            return Ok(info);
        }

        let resp = client.get(url).send().await?;
        let status = resp.status();
        let body = resp.text().await?;
        let clean = strip_html_to_text(&body);
        let clipped: String = clean.chars().take(8000).collect();
        Ok(format!("URL: {url}\nHTTP: {status}\n\n{clipped}"))
    }
}

/// 11. Keyless live web search via DuckDuckGo HTML endpoint.
struct WebSearchTool;

#[async_trait]
impl Tool for WebSearchTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "web_search".into(),
            description: "Search the live web for up-to-date information, news, or documentation (no API key required).".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "query": { "type": "string", "description": "Search query" }
                },
                "required": ["query"]
            }),
        }
    }

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<String> {
        let query = args["query"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'query'"))?
            .trim();
        let encoded = query.replace(' ', "+");
        let url = format!("https://html.duckduckgo.com/html/?q={encoded}");

        let client = reqwest::Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) OmniAgent/1.0")
            .timeout(std::time::Duration::from_secs(15))
            .build()?;

        let html = client.get(&url).send().await?.text().await?;
        let clean = strip_html_to_text(&html);
        let clipped: String = clean.chars().take(5000).collect();
        Ok(format!("Search results for '{query}':\n\n{clipped}"))
    }
}

fn extract_meta_tag(html: &str, name: &str) -> Option<String> {
    let needle = format!("name=\"{name}\" content=\"");
    let idx = html.find(&needle)?;
    let rest = &html[idx + needle.len()..];
    let end = rest.find('"')?;
    Some(rest[..end].to_string())
}

pub fn is_blocked_ssrf_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    let rest = lower
        .strip_prefix("https://")
        .or_else(|| lower.strip_prefix("http://"))
        .unwrap_or("");
    let authority = rest.split('/').next().unwrap_or("");
    // Strip userinfo@ if present
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port
        .trim_start_matches('[')
        .split(']')
        .next()
        .unwrap_or(host_port)
        .split(':')
        .next()
        .unwrap_or("");

    if host.is_empty()
        || host == "localhost"
        || host == "::1"
        || host == "0.0.0.0"
        || host.ends_with(".local")
        || host.ends_with(".internal")
        || host == "metadata.google.internal"
        || host.starts_with("127.")
        || host.starts_with("10.")
        || host.starts_with("192.168.")
        || host.starts_with("169.254.")
    {
        return true;
    }
    if let Some(r) = host.strip_prefix("172.") {
        if let Some(oct) = r.split('.').next().and_then(|s| s.parse::<u8>().ok()) {
            if (16..=31).contains(&oct) {
                return true;
            }
        }
    }
    false
}

fn remove_html_block(html: &str, open_tag: &str, close_tag: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut pos = 0usize;
    while let Some(start_rel) = lower[pos..].find(open_tag) {
        let start = pos + start_rel;
        out.push_str(&html[pos..start]);
        if let Some(end_rel) = lower[start..].find(close_tag) {
            pos = start + end_rel + close_tag.len();
        } else {
            pos = html.len();
            break;
        }
    }
    if pos < html.len() {
        out.push_str(&html[pos..]);
    }
    out
}

fn extract_html_tag_inner(html: &str, open_tag: &str, close_tag: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let start = lower.find(open_tag)?;
    let gt = lower[start..].find('>')? + start + 1;
    let end = lower[gt..].find(close_tag)? + gt;
    let inner = html[gt..end].trim();
    if inner.is_empty() {
        None
    } else {
        Some(inner.to_string())
    }
}

fn extract_meta_description(html: &str) -> Option<String> {
    let lower = html.to_ascii_lowercase();
    let mut pos = 0usize;
    while let Some(rel) = lower[pos..].find("<meta") {
        let start = pos + rel;
        let end = lower[start..].find('>')? + start + 1;
        let tag_l = &lower[start..end];
        let tag_orig = &html[start..end];
        if tag_l.contains("name=\"description\"")
            || tag_l.contains("name='description'")
            || tag_l.contains("property=\"og:description\"")
        {
            if let Some(cidx) = tag_l.find("content=") {
                let after = &tag_orig[cidx + 8..];
                let quote = after.chars().next()?;
                if quote == '"' || quote == '\'' {
                    if let Some(close) = after[1..].find(quote) {
                        let desc = after[1..1 + close].trim();
                        if !desc.is_empty() {
                            return Some(desc.to_string());
                        }
                    }
                }
            }
        }
        pos = end;
    }
    None
}

fn strip_html_to_text(html: &str) -> String {
    let title = extract_html_tag_inner(html, "<title", "</title>");
    let meta_desc = extract_meta_description(html);

    // Strip non-visible blocks completely so JS/CSS/Analytics never pollute the AI context!
    let mut cleaned = remove_html_block(html, "<script", "</script>");
    cleaned = remove_html_block(&cleaned, "<style", "</style>");
    cleaned = remove_html_block(&cleaned, "<noscript", "</noscript>");
    cleaned = remove_html_block(&cleaned, "<svg", "</svg>");
    cleaned = remove_html_block(&cleaned, "<!--", "-->");

    let mut out = String::with_capacity(cleaned.len().min(16384));
    if let Some(t) = title {
        out.push_str(&format!("Title: {t}\n"));
    }
    if let Some(d) = meta_desc {
        out.push_str(&format!("Description: {d}\n\n"));
    }

    let mut in_tag = false;
    let mut last_space = false;

    for ch in cleaned.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => {
                in_tag = false;
                if !last_space {
                    out.push(' ');
                    last_space = true;
                }
            }
            _ if !in_tag => {
                if ch.is_whitespace() {
                    if !last_space {
                        out.push(' ');
                        last_space = true;
                    }
                } else {
                    out.push(ch);
                    last_space = false;
                }
            }
            _ => {}
        }
    }

    out.replace("&amp;", "&")
        .replace("&nbsp;", " ")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .trim()
        .to_string()
}

/// Extracts the best available caption track URL from YouTube's watch page HTML (`captionTracks` JSON).
fn extract_youtube_caption_url(html: &str) -> Option<String> {
    let marker = "\"captionTracks\":[";
    let start = html.find(marker)? + marker.len();
    let rest = &html[start..];
    // Find matching closing bracket of captionTracks array
    let mut depth = 1usize;
    let mut end_idx = None;
    for (i, ch) in rest.char_indices() {
        match ch {
            '[' => depth += 1,
            ']' => {
                depth -= 1;
                if depth == 0 {
                    end_idx = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let arr_str = format!("[{}]", &rest[..end_idx?]);
    let tracks: Vec<Value> = serde_json::from_str(&arr_str).ok()?;
    let pick = tracks
        .iter()
        .find(|t| t["languageCode"].as_str() == Some("id"))
        .or_else(|| {
            tracks
                .iter()
                .find(|t| t["languageCode"].as_str() == Some("en"))
        })
        .or_else(|| tracks.first())?;
    let raw_url = pick["baseUrl"].as_str()?;
    Some(raw_url.replace("\\u0026", "&"))
}

/// Parses YouTube timedtext XML `<text start="12.5" ...>caption</text>` into `[MM:SS] caption` lines.
fn parse_youtube_timedtext_xml(xml: &str) -> String {
    let mut out = String::new();
    let mut rest = xml;
    while let Some(pos) = rest.find("<text ") {
        rest = &rest[pos + 6..];
        let Some(gt) = rest.find('>') else { break };
        let attrs = &rest[..gt];
        let start_secs: f64 = attrs
            .split("start=\"")
            .nth(1)
            .and_then(|s| s.split('"').next())
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0);
        rest = &rest[gt + 1..];
        let Some(close) = rest.find("</text>") else {
            break;
        };
        let caption = rest[..close]
            .replace("&amp;", "&")
            .replace("&#39;", "'")
            .replace("&quot;", "\"")
            .replace("&lt;", "<")
            .replace("&gt;", ">")
            .replace('\n', " ");
        let trimmed = caption.trim();
        if !trimmed.is_empty() {
            let mins = (start_secs as u64) / 60;
            let secs = (start_secs as u64) % 60;
            out.push_str(&format!("[{mins:02}:{secs:02}] {trimmed}\n"));
        }
        rest = &rest[close + 7..];
    }
    out
}

/// 12. Sandboxed Python Data & Math Precision Tool (supports CSV/finance math + optional chart.png output).
struct RunPythonDataTool;

#[async_trait]
impl Tool for RunPythonDataTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "run_python_data".into(),
            description: "Run a safe local Python script for exact math, financial calculations, CSV/table statistics, or generating a chart saved as 'chart.png' in the working directory.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "code": { "type": "string", "description": "Python code to execute (save any chart to 'chart.png')" },
                    "csv_data": { "type": "string", "description": "Optional CSV content written to 'data.csv' before execution" }
                },
                "required": ["code"]
            }),
        }
    }

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<String> {
        let code = args["code"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'code'"))?;
        let lower = code.to_ascii_lowercase();
        const BLOCKED_CALLS: &[&str] = &[
            "os.system",
            "subprocess",
            "shutil.rmtree",
            "os.remove",
            "os.unlink",
            "os.rmdir",
            "__import__('os')",
            "__import__(\"os\")",
            "eval(",
            "exec(",
            "socket.",
            "urllib.request",
            "requests.",
        ];
        if BLOCKED_CALLS.iter().any(|b| lower.contains(b)) {
            return Err(anyhow!(
                "SECURITY_BLOCKED: Destructive/network calls are forbidden in run_python_data sandbox."
            ));
        }

        let work_dir = std::env::temp_dir().join(format!("omni_pydata_{}", Uuid::new_v4()));
        fs::create_dir_all(&work_dir)?;
        if let Some(csv) = args["csv_data"].as_str() {
            if !csv.trim().is_empty() {
                let _ = fs::write(work_dir.join("data.csv"), csv);
            }
        }
        let script_path = work_dir.join("analyze.py");
        fs::write(&script_path, code)?;

        let mut cmd = Command::new("python");
        cmd.arg(&script_path).current_dir(&work_dir);
        #[cfg(target_os = "windows")]
        {
            cmd.creation_flags(0x0800_0000);
        }

        let out_res = tokio::time::timeout(std::time::Duration::from_secs(15), cmd.output()).await;
        let mut result_text = match out_res {
            Ok(Ok(out)) => {
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if out.status.success() {
                    if stdout.is_empty() {
                        "(Python script completed with no stdout)".to_string()
                    } else {
                        stdout.chars().take(8000).collect()
                    }
                } else {
                    format!("Python error:\n{stderr}")
                }
            }
            Ok(Err(e)) => format!("Python tidak ditemukan di sistem: {e}"),
            Err(_) => "Python sandbox timeout (15s).".to_string(),
        };

        // If the script produced chart.png, embed it directly as inline Markdown image!
        let chart_path = work_dir.join("chart.png");
        if let Ok(png_bytes) = fs::read(&chart_path) {
            if !png_bytes.is_empty() && png_bytes.len() <= 2 * 1024 * 1024 {
                let b64 = encode_base64_simple(&png_bytes);
                result_text.push_str(&format!(
                    "\n\n![Grafik Analisis Data](data:image/png;base64,{b64})"
                ));
            }
        }

        let _ = fs::remove_dir_all(&work_dir);
        Ok(result_text)
    }
}

/// 13. Local AI Video Editor Tool (FFmpeg) — lets the AI trim, convert to 9:16 Reels, compress,
/// extract MP3, mute, change speed, make GIF, or auto-jumpcut videos inside the active workspace.
struct EditVideoTool;

#[async_trait]
impl Tool for EditVideoTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "edit_video".into(),
            description: "Edit a video file inside the active workspace using local FFmpeg. Supports actions: trim, reels_9_16, compress, extract_mp3, mute, speed, to_gif, auto_jumpcut.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["trim", "reels_9_16", "compress", "extract_mp3", "mute", "speed", "to_gif", "auto_jumpcut"] },
                    "input_file": { "type": "string", "description": "Relative filename of the video in workspace (e.g. promo.mp4)" },
                    "start": { "type": "string", "description": "Optional start time for trim/to_gif (e.g. 00:05)" },
                    "end": { "type": "string", "description": "Optional end time for trim/to_gif (e.g. 00:25)" },
                    "speed": { "type": "number", "description": "Optional playback speed multiplier (0.5 to 2.0) for speed action" }
                },
                "required": ["action", "input_file"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        let action = args["action"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'action'"))?;
        let input_file = args["input_file"]
            .as_str()
            .ok_or_else(|| anyhow!("missing 'input_file'"))?;

        let rel_p = Path::new(input_file);
        for c in rel_p.components() {
            match c {
                std::path::Component::ParentDir
                | std::path::Component::RootDir
                | std::path::Component::Prefix(_) => {
                    return Err(anyhow!("Path video tidak diizinkan (traversal): {input_file}"));
                }
                _ => {}
            }
        }
        let in_path = ctx.workspace_dir.join(rel_p);
        if !in_path.is_file() {
            return Err(anyhow!("File video tidak ditemukan: {input_file}"));
        }

        let ffmpeg = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
        let stem = in_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("video");
        let ext = match action {
            "extract_mp3" => "mp3",
            "to_gif" => "gif",
            _ => "mp4",
        };
        let out_name = format!("{stem}_{action}.{ext}");
        let out_path = ctx.workspace_dir.join(&out_name);

        let mut ff_args: Vec<String> = vec!["-y".into()];
        if let Some(s) = args["start"].as_str().filter(|s| !s.trim().is_empty()) {
            let clean: String = s.chars().filter(|c| c.is_ascii_digit() || *c == ':' || *c == '.').collect();
            if !clean.is_empty() {
                ff_args.extend(["-ss".into(), clean]);
            }
        }
        ff_args.extend(["-i".into(), in_path.to_string_lossy().to_string()]);
        if let Some(e) = args["end"].as_str().filter(|s| !s.trim().is_empty()) {
            let clean: String = e.chars().filter(|c| c.is_ascii_digit() || *c == ':' || *c == '.').collect();
            if !clean.is_empty() {
                ff_args.extend(["-to".into(), clean]);
            }
        }

        match action {
            "trim" => ff_args.extend(["-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(), "-c:a".into(), "aac".into()]),
            "reels_9_16" => ff_args.extend(["-vf".into(), "scale=1080:1920:force_original_aspect_ratio=increase,crop=1080:1920".into(), "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(), "-c:a".into(), "aac".into()]),
            "compress" => ff_args.extend(["-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(), "-crf".into(), "28".into(), "-c:a".into(), "aac".into(), "-b:a".into(), "128k".into()]),
            "extract_mp3" => ff_args.extend(["-vn".into(), "-acodec".into(), "libmp3lame".into(), "-q:a".into(), "2".into()]),
            "mute" => ff_args.extend(["-c:v".into(), "copy".into(), "-an".into()]),
            "speed" => {
                let spd = args["speed"].as_f64().unwrap_or(1.5).clamp(0.5, 2.0);
                let vpts = 1.0 / spd;
                ff_args.extend(["-filter_complex".into(), format!("[0:v]setpts={vpts:.3}*PTS[v];[0:a]atempo={spd:.2}[a]"), "-map".into(), "[v]".into(), "-map".into(), "[a]".into(), "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into()]);
            }
            "to_gif" => ff_args.extend(["-vf".into(), "fps=12,scale=480:-1:flags=lanczos".into()]),
            "auto_jumpcut" => ff_args.extend(["-af".into(), "silenceremove=stop_periods=-1:stop_duration=0.6:stop_threshold=-35dB".into(), "-c:v".into(), "libx264".into(), "-preset".into(), "veryfast".into(), "-c:a".into(), "aac".into()]),
            _ => return Err(anyhow!("Aksi video tidak didukung: {action}")),
        }
        ff_args.push(out_path.to_string_lossy().to_string());

        let out = tokio::process::Command::new(ffmpeg)
            .args(&ff_args)
            .output()
            .await
            .map_err(|_| anyhow!("FFmpeg belum terpasang. Buka menu '+' -> Edit video -> klik 'Pasang FFmpeg Otomatis'."))?;

        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            return Err(anyhow!("FFmpeg gagal: {}", err.lines().last().unwrap_or("error")));
        }
        let kb = fs::metadata(&out_path).map(|m| m.len() / 1024).unwrap_or(0);
        Ok(format!("Video berhasil diedit ({action}) dan disimpan ke `{out_name}` ({kb} KB)."))
    }
}

/// 14. Native Browser Control Tool (Chrome DevTools Protocol / CDP).
/// Drives the user's installed Edge/Chrome/Brave in an isolated profile without external downloads.
struct BrowserControlTool;

#[async_trait]
impl Tool for BrowserControlTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "browser_control".into(),
            description: "Control a real Chrome/Edge browser via native CDP to open websites (including JS/SPA pages), read rendered DOM text & interactive elements, click buttons/links, type into forms, scroll, take screenshots, or close the automation browser.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": {
                        "type": "string",
                        "enum": ["open", "read", "click", "type", "scroll", "screenshot", "status", "close"],
                        "description": "Browser action to perform (auto-uses Lightpanda Turbo on port 9222 when running, and falls back to Edge/Chrome for screenshots)"
                    },
                    "url": {
                        "type": "string",
                        "description": "URL to open (required for action='open')"
                    },
                    "selector": {
                        "type": "string",
                        "description": "Optional CSS selector for 'click' or 'type'"
                    },
                    "text": {
                        "type": "string",
                        "description": "Button/link text for 'click', or text to enter for 'type'"
                    },
                    "submit": {
                        "type": "boolean",
                        "description": "If true on 'type', press Enter / submit form"
                    },
                    "direction": {
                        "type": "string",
                        "enum": ["down", "up", "top", "bottom"],
                        "description": "Scroll direction for action='scroll'"
                    }
                },
                "required": ["action"]
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        browser::execute_browser_action(&ctx.workspace_dir, &args).await
    }
}

/// 15. Auto-Verify & Self-Heal Project Tool — detects Rust/Node/TS/Python/Go/PHP in the active workspace
/// and runs the fastest syntax/type/build check so the agent can self-heal any error before reporting done.
struct VerifyProjectTool;

#[async_trait]
impl Tool for VerifyProjectTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "verify_project".into(),
            description: "Automatically detect the project type (Rust, Node/TS, Python, Go, PHP) in the active workspace and run a fast compile/syntax check so you can self-heal any errors before finishing.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "subdir": { "type": "string", "description": "Optional relative subdirectory to verify" }
                }
            }),
        }
    }

    async fn execute(&self, ctx: &ToolContext, args: Value) -> Result<String> {
        let dir = match args["subdir"].as_str() {
            Some(s) if !s.trim().is_empty() => resolve_safe_path(&ctx.workspace_dir, s.trim())?,
            _ => ctx.workspace_dir.clone(),
        };

        let (label, program, cmd_args): (&str, &str, Vec<&str>) = if dir.join("Cargo.toml").is_file() {
            ("Rust (cargo check)", "cargo", vec!["check", "--message-format=short"])
        } else if dir.join("tsconfig.json").is_file() {
            ("TypeScript (tsc --noEmit)", "npx", vec!["tsc", "--noEmit"])
        } else if dir.join("package.json").is_file() {
            ("Node.js (npm run build)", "npm", vec!["run", "build", "--if-present"])
        } else if dir.join("go.mod").is_file() {
            ("Go (go build ./...)", "go", vec!["build", "./..."])
        } else if dir.join("pyproject.toml").is_file() || dir.join("requirements.txt").is_file() {
            ("Python (compileall)", "python", vec!["-m", "compileall", "-q", "."])
        } else {
            return Ok(format!(
                "Tidak ditemukan manifest proyek (Cargo.toml / package.json / go.mod / pyproject.toml) di `{}`.",
                dir.display()
            ));
        };

        let mut cmd = Command::new(program);
        cmd.args(&cmd_args).current_dir(&dir);
        #[cfg(target_os = "windows")]
        {
            cmd.creation_flags(0x0800_0000);
        }

        let res = tokio::time::timeout(std::time::Duration::from_secs(45), cmd.output()).await;
        match res {
            Ok(Ok(out)) => {
                let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
                let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
                if out.status.success() {
                    Ok(format!("VERIFY_PASS [{label}]: Tidak ada error kompilasi/syntax."))
                } else {
                    let combined = format!("{stdout}\n{stderr}");
                    let clipped: String = combined.chars().take(4000).collect();
                    Ok(format!(
                        "VERIFY_FAILED [{label}] (exit {}):\n{clipped}\n\nSegera perbaiki error di atas lalu jalankan `verify_project` ulang.",
                        out.status.code().unwrap_or(-1)
                    ))
                }
            }
            Ok(Err(e)) => Ok(format!("VERIFY_SKIPPED [{label}]: tool `{program}` tidak tersedia ({e}).")),
            Err(_) => Ok(format!("VERIFY_TIMEOUT [{label}]: pemeriksaan melebihi 45 detik.")),
        }
    }
}

/// 16. 1-Click Undo Edit Tool — rolls back the last file edit(s) made by `write_file` or `edit_file`.
struct UndoEditTool;

#[async_trait]
impl Tool for UndoEditTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: "undo_edit".into(),
            description: "Roll back the last 1 or more file edits/creations made by write_file or edit_file, or list recent undoable edits.".into(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "action": { "type": "string", "enum": ["undo", "list"], "description": "Default: 'undo'" },
                    "count": { "type": "integer", "description": "Number of recent edits to roll back (default: 1)" },
                    "id": { "type": "string", "description": "Optional specific snapshot ID to restore" }
                }
            }),
        }
    }

    async fn execute(&self, _ctx: &ToolContext, args: Value) -> Result<String> {
        let action = args["action"].as_str().unwrap_or("undo");
        if action == "list" {
            let items = undo::list_recent_edits(15);
            return Ok(serde_json::to_string_pretty(&items)?);
        }
        let count = args["count"].as_u64().unwrap_or(1) as usize;
        let id = args["id"].as_str();
        undo::undo_edits(count, id)
    }
}

fn encode_base64_simple(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn line_hash_is_deterministic_4_chars() {
        let h1 = line_hash("fn main() {}");
        let h2 = line_hash("fn main() {}");
        assert_eq!(h1, h2);
        assert_eq!(h1.len(), 4);
    }
}
