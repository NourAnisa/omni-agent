use agent_proto::AgentConfig;
use agent_server::run_server;
use anyhow::{Context, Result};
use clap::Parser;
use std::path::PathBuf;
use std::process::Command;
use std::time::Duration;

#[derive(Parser)]
#[command(
    name = "omni-desktop",
    version,
    about = "Omni Agent Desktop — Launches the local Rust daemon and opens the native App-mode Desktop Window (OpenHands + Antigravity style)"
)]
struct Args {
    /// Path to config.toml (defaults to ~/.omni-agent/config.toml)
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Target workspace directory
    #[arg(short, long)]
    workspace: Option<PathBuf>,

    /// Override port (defaults to config daemon.port = 18790)
    #[arg(short, long)]
    port: Option<u16>,

    /// Also allow Android/iPhone on the same Wi-Fi/Tailscale to connect (binds 0.0.0.0)
    #[arg(long, default_value_t = false)]
    lan: bool,
}

fn open_desktop_app_window(url: &str) {
    let app_arg = format!("--app={url}");
    let profile_dir = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
        .join(".omni-agent")
        .join("app-profile");
    let _ = std::fs::create_dir_all(&profile_dir);
    let profile_arg = format!("--user-data-dir={}", profile_dir.display());

    #[cfg(target_os = "windows")]
    {
        let candidates = [
            "msedge",
            r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
            r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
            "chrome",
            r"C:\Program Files\Google\Chrome\Application\chrome.exe",
        ];
        for bin in candidates {
            if Command::new(bin)
                .args([
                    &app_arg,
                    &profile_arg,
                    "--no-first-run",
                    "--no-default-browser-check",
                    "--window-size=1360,860",
                ])
                .spawn()
                .is_ok()
            {
                return;
            }
        }
        let _ = Command::new("cmd").args(["/C", "start", "", url]).spawn();
    }

    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open")
            .args(["-na", "Google Chrome", "--args", &app_arg, &profile_arg])
            .spawn()
            .or_else(|_| Command::new("open").arg(url).spawn());
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let candidates = [
            "google-chrome",
            "chromium",
            "chromium-browser",
            "brave-browser",
        ];
        for bin in candidates {
            if Command::new(bin)
                .args([&app_arg, &profile_arg, "--class=OmniAgent"])
                .spawn()
                .is_ok()
            {
                return;
            }
        }
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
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
    let port = args.port.unwrap_or(config.daemon.port);
    let host = if args.lan {
        "0.0.0.0".to_string()
    } else {
        config.daemon.host.clone()
    };
    let url = format!("http://127.0.0.1:{port}/");

    // If omni-server is already running in the background (e.g. via Autostart),
    // reuse it and open the Desktop App Window immediately without port conflict.
    if tokio::net::TcpStream::connect(("127.0.0.1", port))
        .await
        .is_ok()
    {
        println!("Omni Agent daemon already running on {url} — opening Desktop Window...");
        open_desktop_app_window(&url);
        return Ok(());
    }

    let launch_url = url.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(450)).await;
        println!("Opening Omni Agent Desktop Window -> {launch_url}");
        open_desktop_app_window(&launch_url);
    });

    run_server(config, config_path, workspace_dir, &host, port).await
}
