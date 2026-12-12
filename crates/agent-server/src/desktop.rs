#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use agent_proto::AgentConfig;
use agent_server::run_server;
use anyhow::{Context, Result};
use clap::Parser;
use std::path::PathBuf;
use std::time::Duration;

#[derive(Parser)]
#[command(
    name = "omni-desktop",
    version,
    about = "Omni Agent Desktop — Lightweight Native Rust Desktop App (WebView2, no Edge/Chrome browser process)"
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

#[cfg(target_os = "windows")]
const LOGO_PNG: &[u8] = include_bytes!("../../../assets/logo.png");

#[cfg(target_os = "windows")]
fn load_native_window_icon() -> Option<tao::window::Icon> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(LOGO_PNG));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];

    let rgba = match info.color_type {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for chunk in bytes.chunks_exact(3) {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            out
        }
        _ => return None,
    };

    tao::window::Icon::from_rgba(rgba, info.width, info.height).ok()
}

#[cfg(target_os = "windows")]
fn run_native_window(url: String) -> Result<()> {
    use tao::dpi::LogicalSize;
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoop};
    use tao::window::WindowBuilder;
    use wry::WebViewBuilder;

    let event_loop = EventLoop::new();
    let mut builder = WindowBuilder::new()
        .with_title("Omni Agent — Unified Rust AI")
        .with_inner_size(LogicalSize::new(1320.0, 840.0))
        .with_min_inner_size(LogicalSize::new(760.0, 520.0));

    if let Some(icon) = load_native_window_icon() {
        builder = builder.with_window_icon(Some(icon));
    }

    let window = builder.build(&event_loop)?;
    let _webview = WebViewBuilder::new().with_url(&url).build(&window)?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    });
}

#[cfg(not(target_os = "windows"))]
fn open_unix_window(url: &str) {
    let app_arg = format!("--app={url}");
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .args(["-na", "Google Chrome", "--args", &app_arg])
            .spawn()
            .or_else(|_| std::process::Command::new("open").arg(url).spawn());
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        for bin in [
            "google-chrome",
            "chromium",
            "chromium-browser",
            "brave-browser",
        ] {
            if std::process::Command::new(bin)
                .arg(&app_arg)
                .spawn()
                .is_ok()
            {
                return;
            }
        }
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
}

#[cfg(target_os = "windows")]
fn try_autostart_local_bansos(workspace_dir: &std::path::Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    // Already running on port 17070? Nothing to do.
    if std::net::TcpStream::connect(("127.0.0.1", 17070)).is_ok() {
        return;
    }

    // 1. Prefer global `bansos start --bg` (latest npm global v0.6.5+)
    let mut spawned = false;
    if std::process::Command::new("cmd")
        .args(["/C", "bansos", "start", "--bg"])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .is_ok()
    {
        spawned = true;
    }

    // 2. Fallback: check sibling / common local locations for bansos-router-main/dist/cli/index.js
    if !spawned {
        let mut candidates = vec![
            workspace_dir.join("bansos-router-main/dist/cli/index.js"),
            workspace_dir
                .parent()
                .map(|p| p.join("bansos-router-main/dist/cli/index.js"))
                .unwrap_or_default(),
        ];
        if let Some(profile) = std::env::var_os("USERPROFILE") {
            let home = PathBuf::from(profile);
            candidates
                .push(home.join("Downloads/bansos 9router/bansos-router-main/dist/cli/index.js"));
            candidates.push(home.join("Downloads/bansos-router-main/dist/cli/index.js"));
            candidates.push(home.join("bansos-router-main/dist/cli/index.js"));
        }
        for script in candidates {
            if script.exists()
                && std::process::Command::new("node")
                    .args([script.to_str().unwrap_or_default(), "daemon"])
                    .creation_flags(CREATE_NO_WINDOW)
                    .spawn()
                    .is_ok()
            {
                spawned = true;
                break;
            }
        }
    }

    // 3. Briefly wait (up to 1.8s) for Bansos port 17070 to bind so UI sees all Bansos models immediately
    if spawned {
        for _ in 0..12 {
            if std::net::TcpStream::connect(("127.0.0.1", 17070)).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(150));
        }
    }
}

fn main() -> Result<()> {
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

    #[cfg(target_os = "windows")]
    try_autostart_local_bansos(&workspace_dir);
    let port = args.port.unwrap_or(config.daemon.port);
    let host = if args.lan {
        "0.0.0.0".to_string()
    } else {
        config.daemon.host.clone()
    };
    let url = format!("http://127.0.0.1:{port}/");

    // Start local Rust server on a lightweight 2-thread background Tokio runtime
    // unless a daemon is already listening on this port.
    let server_url = url.clone();
    std::thread::spawn(move || {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .expect("failed to build Tokio runtime");

        rt.block_on(async move {
            if tokio::net::TcpStream::connect(("127.0.0.1", port))
                .await
                .is_ok()
            {
                println!("Reusing active Omni Agent daemon on {server_url}");
                return;
            }
            if let Err(err) = run_server(config, config_path, workspace_dir, &host, port).await {
                eprintln!("Omni server error: {err}");
            }
        });
    });

    // Brief wait so localhost HTTP server is bound before WebView loads
    std::thread::sleep(Duration::from_millis(350));

    #[cfg(target_os = "windows")]
    {
        println!("Opening Native Rust WebView2 Window -> {url}");
        run_native_window(url)?;
        Ok(())
    }

    #[cfg(not(target_os = "windows"))]
    {
        open_unix_window(&url);
        loop {
            std::thread::sleep(Duration::from_secs(60));
        }
    }
}
