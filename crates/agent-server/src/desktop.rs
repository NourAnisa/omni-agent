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
const LOGO_PNG: &[u8] = include_bytes!("../../../assets/icon_64.png");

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
#[derive(Debug, Clone, Copy)]
enum UserEvent {
    ToggleWindow,
}

#[cfg(target_os = "windows")]
fn spawn_global_alt_space_hotkey(proxy: tao::event_loop::EventLoopProxy<UserEvent>) {
    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }
    #[repr(C)]
    struct Msg {
        hwnd: isize,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        pt: Point,
        lprivate: u32,
    }
    #[link(name = "user32")]
    extern "system" {
        fn RegisterHotKey(hwnd: isize, id: i32, fs_modifiers: u32, vk: u32) -> i32;
        fn GetMessageW(lp_msg: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32;
    }

    const MOD_ALT: u32 = 0x0001;
    const MOD_NOREPEAT: u32 = 0x4000;
    const VK_SPACE: u32 = 0x20;
    const WM_HOTKEY: u32 = 0x0312;

    std::thread::spawn(move || unsafe {
        if RegisterHotKey(0, 1, MOD_ALT | MOD_NOREPEAT, VK_SPACE) == 0 {
            return;
        }
        let mut msg = Msg {
            hwnd: 0,
            message: 0,
            wparam: 0,
            lparam: 0,
            time: 0,
            pt: Point { x: 0, y: 0 },
            lprivate: 0,
        };
        while GetMessageW(&mut msg, 0, 0, 0) > 0 {
            if msg.message == WM_HOTKEY && msg.wparam == 1 {
                let _ = proxy.send_event(UserEvent::ToggleWindow);
            }
        }
    });
}

#[cfg(target_os = "windows")]
fn run_native_window(url: String) -> Result<()> {
    use tao::dpi::LogicalSize;
    use tao::event::{Event, WindowEvent};
    use tao::event_loop::{ControlFlow, EventLoopBuilder};
    use tao::window::WindowBuilder;
    use wry::WebViewBuilder;

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();
    spawn_global_alt_space_hotkey(proxy);

    let mut builder = WindowBuilder::new()
        .with_title("Omni Agent — Unified Rust AI (Alt+Space)")
        .with_inner_size(LogicalSize::new(1320.0, 840.0))
        .with_min_inner_size(LogicalSize::new(760.0, 520.0));

    let native_icon = load_native_window_icon();
    if let Some(icon) = native_icon.clone() {
        builder = builder.with_window_icon(Some(icon));
    }

    let window = builder.build(&event_loop)?;
    if let Some(icon) = native_icon {
        window.set_window_icon(Some(icon));
    }

    // Always store WebView2 user data in a writable per-user directory (%LOCALAPPDATA%\OmniAgent\WebView2)
    // so running from read-only folders like C:\Program Files\Omni Agent never fails without Admin rights.
    let webview_data_dir = dirs::data_local_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(std::env::temp_dir)
        .join("OmniAgent")
        .join("WebView2");
    let _ = std::fs::create_dir_all(&webview_data_dir);
    std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", &webview_data_dir);
    let mut web_context = wry::WebContext::new(Some(webview_data_dir));
    let _webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_url(&url)
        .build(&window)?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                *control_flow = ControlFlow::Exit;
            }
            Event::UserEvent(UserEvent::ToggleWindow) => {
                if window.is_minimized() || !window.is_visible() {
                    window.set_minimized(false);
                    window.set_visible(true);
                    window.set_focus();
                } else if window.is_focused() {
                    window.set_minimized(true);
                } else {
                    window.set_focus();
                }
            }
            _ => {}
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
    let requested_port = args.port.unwrap_or(config.daemon.port);
    let host = if args.lan {
        "0.0.0.0".to_string()
    } else {
        config.daemon.host.clone()
    };

    // Check if requested_port is already taken. Only reuse it if the running daemon is the EXACT
    // same Omni Agent version; otherwise pick a fresh free local port so stale old daemons never
    // hijack the new UI/backend.
    let mut port = requested_port;
    let mut reuse_existing = false;
    if let Ok(mut stream) = std::net::TcpStream::connect(("127.0.0.1", requested_port)) {
        use std::io::{Read, Write};
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        let req = format!(
            "GET /health HTTP/1.1\r\nHost: 127.0.0.1:{requested_port}\r\nConnection: close\r\n\r\n"
        );
        let mut buf = String::new();
        let same_ver = stream.write_all(req.as_bytes()).is_ok()
            && stream.read_to_string(&mut buf).is_ok()
            && buf.contains(&format!("\"version\":\"{}\"", env!("CARGO_PKG_VERSION")));
        if same_ver {
            reuse_existing = true;
        } else if let Ok(l) = std::net::TcpListener::bind("127.0.0.1:0") {
            if let Ok(addr) = l.local_addr() {
                port = addr.port();
            }
        }
    }

    let url = format!("http://127.0.0.1:{port}/");

    // Start local Rust server on a lightweight 2-thread background Tokio runtime
    // unless a matching-version daemon is already listening on this port.
    let server_url = url.clone();
    if !reuse_existing {
        std::thread::spawn(move || {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("failed to build Tokio runtime");

            rt.block_on(async move {
                if let Err(err) = run_server(config, config_path, workspace_dir, &host, port).await {
                    eprintln!("Omni server error on {server_url}: {err}");
                }
            });
        });
    }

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
