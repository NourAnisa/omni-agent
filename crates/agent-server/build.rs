fn main() {
    #[cfg(target_os = "windows")]
    {
        use std::path::PathBuf;
        use std::process::Command;

        println!("cargo:rerun-if-changed=../../assets/logo.ico");
        let out_dir = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
        let ico_path = std::fs::canonicalize("../../assets/logo.ico")
            .expect("assets/logo.ico not found")
            .to_string_lossy()
            .replace("\\\\?\\", "")
            .replace('\\', "/");

        let rc_path = out_dir.join("app_icon.rc");
        let obj_path = out_dir.join("app_icon.o");
        let rc_content = format!("1 ICON \"{ico_path}\"\n");
        std::fs::write(&rc_path, rc_content).expect("write rc file");

        let status = Command::new("windres")
            .args([
                "-i",
                rc_path.to_str().unwrap(),
                "-O",
                "coff",
                "-o",
                obj_path.to_str().unwrap(),
            ])
            .status()
            .expect("failed to execute windres");
        assert!(status.success(), "windres failed to compile logo.ico");
        println!("cargo:rustc-link-arg={}", obj_path.display());
    }
}
