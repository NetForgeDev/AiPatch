fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    #[cfg(windows)]
    {
        if std::path::Path::new("assets/icon.ico").exists() {
            let mut res = winresource::WindowsResource::new();
            res.set_icon("assets/icon.ico");
            res.set("ProductName", "AiPatch");
            res.set("FileDescription", "AiPatch — Portable AI Code Patcher");
            res.set("LegalCopyright", "Copyright (c) 2026 NetForgeDev");
            res.compile().expect("Failed to embed Windows icon resource");
        }
    }
}