#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

const DESKTOP_EXE: &[u8] = include_bytes!("../../../bin/omni-desktop.exe");
const WEBVIEW2_DLL: &[u8] = include_bytes!("../../../bin/WebView2Loader.dll");
const VERSION_TAG: &str = "v2.3.0";

fn main() {
    let base_dir = env::var_os("LOCALAPPDATA")
        .or_else(|| env::var_os("USERPROFILE"))
        .map(PathBuf::from)
        .unwrap_or_else(env::temp_dir)
        .join("OmniAgent")
        .join(VERSION_TAG);

    let _ = fs::create_dir_all(&base_dir);

    let exe_path = base_dir.join("omni-desktop.exe");
    let dll_path = base_dir.join("WebView2Loader.dll");

    // Extract once per version (instant on subsequent runs)
    if fs::metadata(&exe_path).map(|m| m.len()).unwrap_or(0) != DESKTOP_EXE.len() as u64 {
        let _ = fs::write(&exe_path, DESKTOP_EXE);
    }
    if fs::metadata(&dll_path).map(|m| m.len()).unwrap_or(0) != WEBVIEW2_DLL.len() as u64 {
        let _ = fs::write(&dll_path, WEBVIEW2_DLL);
    }

    let cwd = env::current_dir().unwrap_or_else(|_| base_dir.clone());
    let args: Vec<String> = env::args().skip(1).collect();

    let _ = Command::new(&exe_path)
        .args(&args)
        .current_dir(&cwd)
        .spawn();
}
