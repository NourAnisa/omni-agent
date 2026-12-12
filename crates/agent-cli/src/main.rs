use agent_core::swarm::SwarmOrchestrator;
use agent_core::AgentSession;
use agent_proto::{AgentConfig, McpServerConfig, ModelRole, ProviderConfig};
use agent_sandbox::{DockerWorkspace, LocalWorkspace, WorkspaceSandbox};
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use std::collections::HashMap;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Parser)]
#[command(
    name = "omni",
    version,
    about = "Omni Agent — Local-First Unified Rust AI Agent (omp.sh + Antigravity + OpenHands + Hermes + OpenClaw)"
)]
struct Cli {
    /// Path to config.toml (defaults to ~/.omni-agent/config.toml)
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Target workspace directory (defaults to current working directory)
    #[arg(short, long)]
    workspace: Option<PathBuf>,

    /// Initial model role: coding, reasoning, fast, vision, long_ctx
    #[arg(short, long, default_value = "coding")]
    role: String,

    /// Sandbox mode: local or docker
    #[arg(long, default_value = "local")]
    sandbox: String,

    /// Docker image to use when --sandbox docker is set
    #[arg(long, default_value = "alpine:latest")]
    docker_image: String,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Run a single one-shot prompt and print the response
    Ask {
        /// Prompt text to send to the agent
        prompt: String,
    },
    /// Run parallel Swarm workers across subtasks (optionally isolated in Git worktrees)
    Swarm {
        /// High-level shared goal for the swarm
        goal: String,
        /// Comma-separated subtasks to fan out in parallel
        #[arg(long)]
        tasks: String,
        /// Isolate each worker in its own Git worktree branch
        #[arg(long, default_value_t = false)]
        worktrees: bool,
    },
    /// Check connectivity to all configured LLM endpoints
    Health,
    /// Manage OpenAI-compatible LLM endpoints (9Router, Bansos, Ollama, OpenRouter, etc.)
    Provider {
        #[command(subcommand)]
        action: ProviderAction,
    },
    /// Manage model role routing chains (coding, reasoning, fast, vision, long_ctx)
    Role {
        #[command(subcommand)]
        action: RoleAction,
    },
    /// Manage external MCP (Model Context Protocol) stdio servers
    Mcp {
        #[command(subcommand)]
        action: McpAction,
    },
    /// Show active configuration file path
    ConfigPath,
    /// Start interactive chat REPL (default when no subcommand is given)
    Chat,
}

#[derive(Subcommand)]
enum ProviderAction {
    /// List all configured endpoints
    List,
    /// Add or update an OpenAI-compatible endpoint
    Add {
        /// Unique provider name (e.g. local_9router, local_bansos, ollama, openrouter)
        name: String,
        /// Base URL ending with /v1 (e.g. http://127.0.0.1:20128/v1)
        #[arg(long)]
        url: String,
        /// API key (use "local" or "bansos" for local routers)
        #[arg(long, default_value = "local")]
        api_key: String,
        /// Request timeout in seconds
        #[arg(long, default_value_t = 90)]
        timeout_secs: u64,
        /// Whether this provider supports native OpenAI tool_calls (false uses XML fallback)
        #[arg(long, default_value_t = true)]
        native_tools: bool,
    },
    /// Remove a configured endpoint by name
    Remove {
        /// Provider name to remove
        name: String,
    },
}

#[derive(Subcommand)]
enum RoleAction {
    /// Show model routing chains for every role
    List,
    /// Set fallback chain for a role (comma-separated provider/model entries)
    Set {
        /// Role name: coding, reasoning, fast, vision, long_ctx
        role: String,
        /// Comma-separated candidates, e.g. "local_9router/Super_Fast_Coding,local_bansos/codestral-latest"
        candidates: String,
    },
}

#[derive(Subcommand)]
enum McpAction {
    /// List configured MCP servers
    List,
    /// Register an external MCP stdio server
    Add {
        /// Server name (e.g. filesystem, github, postgres)
        name: String,
        /// Executable command (e.g. npx, uvx, node)
        #[arg(long)]
        command: String,
        /// Comma-separated arguments (e.g. "-y,@modelcontextprotocol/server-filesystem,.")
        #[arg(long, default_value = "")]
        args: String,
    },
    /// Remove a configured MCP server
    Remove { name: String },
}

fn parse_role(s: &str) -> ModelRole {
    match s.to_ascii_lowercase().as_str() {
        "reasoning" | "plan" => ModelRole::Reasoning,
        "fast" | "chat" => ModelRole::Fast,
        "vision" | "browser" => ModelRole::Vision,
        "long_ctx" | "long" | "dreaming" => ModelRole::LongCtx,
        _ => ModelRole::Coding,
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();

    let cli = Cli::parse();
    let (mut config, config_path) = AgentConfig::load_or_init(cli.config)?;

    match cli.command.unwrap_or(Commands::Chat) {
        Commands::ConfigPath => {
            println!("{}", config_path.display());
            return Ok(());
        }
        Commands::Provider { action } => match action {
            ProviderAction::List => {
                println!("Config: {}\n", config_path.display());
                let mut entries: Vec<_> = config.providers.iter().collect();
                entries.sort_by(|a, b| a.0.cmp(b.0));
                for (name, p) in entries {
                    println!(
                        "  - {name}\n      url: {}\n      native_tools: {} | timeout: {}s",
                        p.base_url, p.native_tools, p.timeout_secs
                    );
                }
                return Ok(());
            }
            ProviderAction::Add {
                name,
                url,
                api_key,
                timeout_secs,
                native_tools,
            } => {
                config.upsert_provider(
                    name.clone(),
                    ProviderConfig {
                        base_url: url.clone(),
                        api_key,
                        timeout_secs,
                        native_tools,
                    },
                );
                config.save(&config_path)?;
                println!(
                    "Saved provider '{name}' ({url}) to {}",
                    config_path.display()
                );
                return Ok(());
            }
            ProviderAction::Remove { name } => {
                if config.remove_provider(&name) {
                    config.save(&config_path)?;
                    println!("Removed provider '{name}' from {}", config_path.display());
                } else {
                    println!("Provider '{name}' not found.");
                }
                return Ok(());
            }
        },
        Commands::Role { action } => match action {
            RoleAction::List => {
                println!("Config: {}\n", config_path.display());
                for role in [
                    ModelRole::Coding,
                    ModelRole::Reasoning,
                    ModelRole::Fast,
                    ModelRole::Vision,
                    ModelRole::LongCtx,
                ] {
                    println!(
                        "  - {:<10} => {}",
                        role.to_string(),
                        config.roles.candidates_for(role).join("  ->  ")
                    );
                }
                return Ok(());
            }
            RoleAction::Set { role, candidates } => {
                let parsed = parse_role(&role);
                let list: Vec<String> = candidates
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                config.set_role_candidates(parsed, list.clone());
                config.save(&config_path)?;
                println!(
                    "Updated role '{}' => {} (saved to {})",
                    parsed,
                    list.join(" -> "),
                    config_path.display()
                );
                return Ok(());
            }
        },
        Commands::Mcp { action } => match action {
            McpAction::List => {
                println!("Config: {}\n", config_path.display());
                if config.mcp_servers.is_empty() {
                    println!("  (no MCP servers configured)");
                } else {
                    let mut entries: Vec<_> = config.mcp_servers.iter().collect();
                    entries.sort_by(|a, b| a.0.cmp(b.0));
                    for (name, srv) in entries {
                        println!(
                            "  - {name} [{}]: {} {}",
                            if srv.enabled { "enabled" } else { "disabled" },
                            srv.command,
                            srv.args.join(" ")
                        );
                    }
                }
                return Ok(());
            }
            McpAction::Add {
                name,
                command,
                args,
            } => {
                let arg_list: Vec<String> = args
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect();
                config.mcp_servers.insert(
                    name.clone(),
                    McpServerConfig {
                        command,
                        args: arg_list,
                        env: HashMap::new(),
                        enabled: true,
                    },
                );
                config.save(&config_path)?;
                println!("Saved MCP server '{name}' to {}", config_path.display());
                return Ok(());
            }
            McpAction::Remove { name } => {
                if config.mcp_servers.remove(&name).is_some() {
                    config.save(&config_path)?;
                    println!("Removed MCP server '{name}'");
                } else {
                    println!("MCP server '{name}' not found.");
                }
                return Ok(());
            }
        },
        Commands::Swarm {
            goal,
            tasks,
            worktrees,
        } => {
            let workspace = cli
                .workspace
                .unwrap_or(std::env::current_dir().context("failed to get cwd")?);
            let task_list: Vec<String> = tasks
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            println!(
                "Launching Swarm ({} workers, worktrees={worktrees}) for goal: {goal}",
                task_list.len()
            );
            let swarm = SwarmOrchestrator::new(config, workspace, None);
            let reports = swarm.run_parallel(&goal, task_list, worktrees).await?;
            for rep in reports {
                println!("\n=== {} ===", rep.worker_id);
                if let Some(br) = rep.branch {
                    println!("Branch: {br}");
                }
                if let Some(err) = rep.error {
                    println!("ERROR: {err}");
                } else {
                    println!(
                        "[{} / {} | tool steps: {}]\n{}",
                        rep.provider, rep.model, rep.tool_steps, rep.reply
                    );
                }
            }
            return Ok(());
        }
        cmd => {
            let workspace = cli
                .workspace
                .unwrap_or(std::env::current_dir().context("failed to get cwd")?);
            let role = parse_role(&cli.role);
            let sandbox: Arc<dyn WorkspaceSandbox> = if cli.sandbox.eq_ignore_ascii_case("docker") {
                Arc::new(DockerWorkspace::new(
                    workspace.clone(),
                    cli.docker_image,
                    false,
                ))
            } else {
                Arc::new(LocalWorkspace::new(workspace.clone()))
            };

            let mut session =
                AgentSession::new_with_sandbox(config, workspace, None, role, sandbox)?;

            match cmd {
                Commands::Health => {
                    println!(
                        "Checking LLM endpoint health ({})...",
                        config_path.display()
                    );
                    for (name, ok, msg) in session.health_check().await {
                        let badge = if ok { "OK" } else { "FAIL" };
                        println!("  [{badge}] {name}: {msg}");
                    }
                    let docker_ok = DockerWorkspace::is_available().await;
                    println!(
                        "  [{}] docker-sandbox: {}",
                        if docker_ok { "OK" } else { "INFO" },
                        if docker_ok {
                            "available"
                        } else {
                            "not detected (local sandbox active)"
                        }
                    );
                }
                Commands::Ask { prompt } => {
                    let res = session.send_user_message(prompt).await?;
                    println!(
                        "[{} / {} | tools: {}]\n{}",
                        res.provider, res.model, res.tool_steps, res.reply
                    );
                }
                Commands::Chat => {
                    println!("============================================================");
                    println!(" Omni Agent (Rust) — Session: {}", &session.session_id[..8]);
                    println!(
                        " Role: {} | Sandbox: {} | Config: {}",
                        session.role,
                        cli.sandbox,
                        config_path.display()
                    );
                    println!(
                        " Commands: /role <coding|reasoning|fast|vision|long_ctx>, /health, /skills, /exit"
                    );
                    println!("============================================================");

                    let stdin = io::stdin();
                    loop {
                        print!("\n[omni:{}] > ", session.role);
                        io::stdout().flush()?;

                        let mut line = String::new();
                        if stdin.read_line(&mut line)? == 0 {
                            break;
                        }
                        let input = line.trim();
                        if input.is_empty() {
                            continue;
                        }

                        if input == "/exit" || input == "/quit" {
                            println!("Bye!");
                            break;
                        }
                        if input == "/health" {
                            for (name, ok, msg) in session.health_check().await {
                                let badge = if ok { "OK" } else { "FAIL" };
                                println!("  [{badge}] {name}: {msg}");
                            }
                            continue;
                        }
                        if input == "/skills" {
                            let skills = session.memory().list_skills()?;
                            if skills.is_empty() {
                                println!("  (no skills saved yet)");
                            } else {
                                for (name, path) in skills {
                                    println!("  - {name} ({})", path.display());
                                }
                            }
                            continue;
                        }
                        if let Some(new_role) = input.strip_prefix("/role ") {
                            let parsed = parse_role(new_role.trim());
                            session.set_role(parsed);
                            println!("Switched active role to: {}", session.role);
                            continue;
                        }

                        match session.send_user_message(input).await {
                            Ok(res) => {
                                println!(
                                    "\n[{} / {} | tool steps: {}]\n{}",
                                    res.provider, res.model, res.tool_steps, res.reply
                                );
                            }
                            Err(err) => {
                                eprintln!("\n[ERROR] {err}");
                            }
                        }
                    }
                }
                _ => unreachable!(),
            }
        }
    }

    Ok(())
}
