fn main() {
    #[cfg(target_os = "windows")]
    {
        let ico_path = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..")
            .join("images")
            .join("latch_logo.ico");
        println!("cargo:rerun-if-changed={}", ico_path.display());

        let mut res = winresource::WindowsResource::new();
        if ico_path.is_file() {
            res.set_icon(&ico_path.to_string_lossy());
        }
        res.set("ProductName", "Latch");
        res.set(
            "FileDescription",
            "Latch — Native MCP Workspace Manager & Local Coding Harness",
        );
        res.set("OriginalFilename", "Latch.exe");
        res.set("InternalName", "Latch");
        res.set("CompanyName", "Latch");
        res.set("LegalCopyright", "MIT License");
        if let Err(err) = res.compile() {
            panic!("Failed compiling Windows resource metadata: {err}");
        }
    }
}
