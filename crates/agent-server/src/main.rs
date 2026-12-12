use agent_proto::AgentConfig;
use agent_server::run_server;
use anyhow::{Context, Result};
use clap::Parser;
use std::path::PathBuf;

#[derive(Parser)]
#[command(
    name = "omni-server",
    version,
    about = "Omni Agent Local Daemon, Mobile PWA & Self-Hosted Website Server"
)]
struct Args {
    /// Path to config.toml (defaults to ~/.omni-agent/config.toml)
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Target workspace directory
    #[arg(short, long)]
    workspace: Option<PathBuf>,

    /// Bind host address (defaults to 127.0.0.1; use 0.0.0.0 or --lan for Android/iPhone/Web)
    #[arg(long)]
    host: Option<String>,

    /// Expose on 0.0.0.0 so Android/iPhone on the same Wi-Fi/Tailscale can connect
    #[arg(long, default_value_t = false)]
    lan: bool,

    /// Override port (defaults to config daemon.port = 18790)
    #[arg(short, long)]
    port: Option<u16>,
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    let (config, config_path) = AgentConfig::load_or_init(args.config)?;
    let workspace_dir = args
        .workspace
        .unwrap_or(std::env::current_dir().context("failed to get cwd")?);
    let host = if args.lan {
        "0.0.0.0".to_string()
    } else {
        args.host.unwrap_or_else(|| config.daemon.host.clone())
    };
    let port = args.port.unwrap_or(config.daemon.port);

    run_server(config, config_path, workspace_dir, &host, port).await
}
