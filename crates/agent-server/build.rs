fn main() {
    #[cfg(target_os = "windows")]
    {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("../../assets/logo.ico");
        res.set("ProductName", "Omni Agent");
        res.set("FileDescription", "Omni Agent — Unified Rust Autonomous AI Desktop");
        let _ = res.compile();
    }
}
