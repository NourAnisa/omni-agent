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
    ToggleSpotlight,
    ShowWindow,
    QuitApp,
}

#[cfg(target_os = "windows")]
static TRAY_PROXY: std::sync::OnceLock<tao::event_loop::EventLoopProxy<UserEvent>> =
    std::sync::OnceLock::new();

#[cfg(target_os = "windows")]
fn spawn_windows_system_tray(proxy: tao::event_loop::EventLoopProxy<UserEvent>) {
    let _ = TRAY_PROXY.set(proxy);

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
    #[repr(C)]
    struct WndClassW {
        style: u32,
        lpfn_wnd_proc: unsafe extern "system" fn(isize, u32, usize, isize) -> isize,
        cb_cls_extra: i32,
        cb_wnd_extra: i32,
        h_instance: isize,
        h_icon: isize,
        h_cursor: isize,
        hbr_background: isize,
        lpsz_menu_name: *const u16,
        lpsz_class_name: *const u16,
    }
    #[repr(C)]
    struct NotifyIconDataW {
        cb_size: u32,
        hwnd: isize,
        u_id: u32,
        u_flags: u32,
        u_callback_message: u32,
        h_icon: isize,
        sz_tip: [u16; 128],
    }

    const WM_APP_TRAY: u32 = 0x8001;
    const WM_LBUTTONUP: isize = 0x0202;
    const WM_LBUTTONDBLCLK: isize = 0x0203;
    const WM_RBUTTONUP: isize = 0x0205;
    const WM_COMMAND: u32 = 0x0111;
    const NIM_ADD: u32 = 0x0000_0000;
    const NIF_MESSAGE: u32 = 0x0000_0001;
    const NIF_ICON: u32 = 0x0000_0002;
    const NIF_TIP: u32 = 0x0000_0004;
    const MF_STRING: u32 = 0x0000_0000;
    const TPM_RIGHTBUTTON: u32 = 0x0002;
    const IDM_OPEN: usize = 1001;
    const IDM_SPOTLIGHT: usize = 1002;
    const IDM_QUIT: usize = 1003;

    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleW(lp_module_name: *const u16) -> isize;
    }
    #[link(name = "user32")]
    extern "system" {
        fn RegisterClassW(lp_wnd_class: *const WndClassW) -> u16;
        fn CreateWindowExW(
            dw_ex_style: u32,
            lp_class_name: *const u16,
            lp_window_name: *const u16,
            dw_style: u32,
            x: i32,
            y: i32,
            n_width: i32,
            n_height: i32,
            hwnd_parent: isize,
            h_menu: isize,
            h_instance: isize,
            lp_param: *mut core::ffi::c_void,
        ) -> isize;
        fn DefWindowProcW(hwnd: isize, msg: u32, wparam: usize, lparam: isize) -> isize;
        fn LoadIconW(h_instance: isize, lp_icon_name: *const u16) -> isize;
        fn CreatePopupMenu() -> isize;
        fn AppendMenuW(h_menu: isize, u_flags: u32, u_id: usize, lp_new_item: *const u16) -> i32;
        fn GetCursorPos(lp_point: *mut Point) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn TrackPopupMenu(
            h_menu: isize,
            u_flags: u32,
            x: i32,
            y: i32,
            n_reserved: i32,
            hwnd: isize,
            prc_rect: *const core::ffi::c_void,
        ) -> i32;
        fn DestroyMenu(h_menu: isize) -> i32;
        fn GetMessageW(lp_msg: *mut Msg, hwnd: isize, min: u32, max: u32) -> i32;
        fn TranslateMessage(lp_msg: *const Msg) -> i32;
        fn DispatchMessageW(lp_msg: *const Msg) -> isize;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn Shell_NotifyIconW(dw_message: u32, lp_data: *const NotifyIconDataW) -> i32;
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: isize,
        msg: u32,
        wparam: usize,
        lparam: isize,
    ) -> isize {
        if msg == WM_APP_TRAY {
            if lparam == WM_LBUTTONUP || lparam == WM_LBUTTONDBLCLK {
                if let Some(p) = TRAY_PROXY.get() {
                    let _ = p.send_event(UserEvent::ShowWindow);
                }
                return 0;
            } else if lparam == WM_RBUTTONUP {
                let hmenu = CreatePopupMenu();
                if hmenu != 0 {
                    let s1 = to_wide("Buka Omni Agent");
                    let s2 = to_wide("Spotlight Cepat (Alt+Shift+Space)");
                    let s3 = to_wide("Keluar Omni Agent");
                    AppendMenuW(hmenu, MF_STRING, IDM_OPEN, s1.as_ptr());
                    AppendMenuW(hmenu, MF_STRING, IDM_SPOTLIGHT, s2.as_ptr());
                    AppendMenuW(hmenu, MF_STRING, IDM_QUIT, s3.as_ptr());
                    let mut pt = Point { x: 0, y: 0 };
                    GetCursorPos(&mut pt);
                    SetForegroundWindow(hwnd);
                    TrackPopupMenu(hmenu, TPM_RIGHTBUTTON, pt.x, pt.y, 0, hwnd, core::ptr::null());
                    DestroyMenu(hmenu);
                }
                return 0;
            }
        } else if msg == WM_COMMAND {
            let cmd = wparam & 0xFFFF;
            if let Some(p) = TRAY_PROXY.get() {
                match cmd {
                    IDM_OPEN => {
                        let _ = p.send_event(UserEvent::ShowWindow);
                    }
                    IDM_SPOTLIGHT => {
                        let _ = p.send_event(UserEvent::ToggleSpotlight);
                    }
                    IDM_QUIT => {
                        let _ = p.send_event(UserEvent::QuitApp);
                    }
                    _ => {}
                }
            }
            return 0;
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    std::thread::spawn(move || unsafe {
        let hinst = GetModuleHandleW(core::ptr::null());
        let cls = to_wide("OmniAgentTrayClass");
        let wc = WndClassW {
            style: 0,
            lpfn_wnd_proc: tray_wnd_proc,
            cb_cls_extra: 0,
            cb_wnd_extra: 0,
            h_instance: hinst,
            h_icon: 0,
            h_cursor: 0,
            hbr_background: 0,
            lpsz_menu_name: core::ptr::null(),
            lpsz_class_name: cls.as_ptr(),
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            cls.as_ptr(),
            0,
            0,
            0,
            0,
            0,
            0,
            0,
            hinst,
            core::ptr::null_mut(),
        );
        if hwnd == 0 {
            return;
        }
        // Load embedded PE icon resource ID 1 (fallback to standard app icon IDI_APPLICATION = 32512)
        let mut hicon = LoadIconW(hinst, 1usize as *const u16);
        if hicon == 0 {
            hicon = LoadIconW(0, 32512usize as *const u16);
        }
        let mut tip = [0u16; 128];
        for (i, ch) in "Omni Agent (Alt+Space)".encode_utf16().take(127).enumerate() {
            tip[i] = ch;
        }
        let nid = NotifyIconDataW {
            cb_size: std::mem::size_of::<NotifyIconDataW>() as u32,
            hwnd,
            u_id: 1,
            u_flags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            u_callback_message: WM_APP_TRAY,
            h_icon: hicon,
            sz_tip: tip,
        };
        Shell_NotifyIconW(NIM_ADD, &nid);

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
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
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
    const MOD_SHIFT: u32 = 0x0004;
    const MOD_NOREPEAT: u32 = 0x4000;
    const VK_SPACE: u32 = 0x20;
    const WM_HOTKEY: u32 = 0x0312;

    std::thread::spawn(move || unsafe {
        let ok1 = RegisterHotKey(0, 1, MOD_ALT | MOD_NOREPEAT, VK_SPACE) != 0;
        let ok2 = RegisterHotKey(0, 2, MOD_ALT | MOD_SHIFT | MOD_NOREPEAT, VK_SPACE) != 0;
        if !ok1 && !ok2 {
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
            if msg.message == WM_HOTKEY {
                if msg.wparam == 1 {
                    let _ = proxy.send_event(UserEvent::ToggleWindow);
                } else if msg.wparam == 2 {
                    let _ = proxy.send_event(UserEvent::ToggleSpotlight);
                }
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
    spawn_global_alt_space_hotkey(proxy.clone());
    spawn_windows_system_tray(proxy);

    let mut builder = WindowBuilder::new()
        .with_title("Omni Agent")
        .with_inner_size(LogicalSize::new(1320.0, 840.0))
        .with_min_inner_size(LogicalSize::new(560.0, 360.0));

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
    let webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_url(&url)
        .build(&window)?;

    let mut is_mini_spotlight = false;
    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                // Minimize smoothly to Windows System Tray so Alt+Space remains instant (<0.1s)
                window.set_visible(false);
            }
            Event::UserEvent(UserEvent::ShowWindow) => {
                window.set_minimized(false);
                window.set_visible(true);
                window.set_focus();
            }
            Event::UserEvent(UserEvent::QuitApp) => {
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
            Event::UserEvent(UserEvent::ToggleSpotlight) => {
                is_mini_spotlight = !is_mini_spotlight;
                window.set_minimized(false);
                window.set_visible(true);
                if is_mini_spotlight {
                    window.set_always_on_top(true);
                    window.set_inner_size(LogicalSize::new(660.0, 440.0));
                    let _ = webview.evaluate_script(
                        "window.__omniOpenSpotlight && window.__omniOpenSpotlight(true);",
                    );
                } else {
                    window.set_always_on_top(false);
                    window.set_inner_size(LogicalSize::new(1320.0, 840.0));
                    let _ = webview.evaluate_script(
                        "window.__omniOpenSpotlight && window.__omniOpenSpotlight(false);",
                    );
                }
                window.set_focus();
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
        // `open -na` fails asynchronously: spawn() succeeds even when the app is missing, so
        // check the exit status and try the Chromium-family apps actually installed.
        for name in [
            "Google Chrome",
            "Thorium",
            "Brave Browser",
            "Microsoft Edge",
            "Chromium",
        ] {
            let ok = std::process::Command::new("open")
                .args(["-na", name, "--args", &app_arg])
                .stderr(std::process::Stdio::null())
                .status()
                .is_ok_and(|s| s.success());
            if ok {
                // LaunchServices may place the new app window on a background Space; bring it forward.
                let _ = std::process::Command::new("open").args(["-a", name]).status();
                return;
            }
        }
        let _ = std::process::Command::new("open").arg(url).spawn();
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
    // A Finder-launched .app bundle starts with cwd "/"; never make the whole filesystem the
    // workspace (it would turn the path-traversal guard into a no-op).
    let workspace_dir = if workspace_dir.parent().is_none() {
        dirs::home_dir().unwrap_or(workspace_dir)
    } else {
        workspace_dir
    };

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
