//! Embeds the Rustune logo as the Windows executable icon resource.

fn main() {
    #[cfg(target_os = "windows")]
    {
        println!("cargo:rerun-if-changed=assets/rustune-logo.ico");
        let mut resource = winresource::WindowsResource::new();
        resource.set_icon("assets/rustune-logo.ico");
        resource.set("ProductName", "Rustune");
        if let Err(error) = resource.compile() {
            panic!("failed to embed Windows icon resource: {error}");
        }
    }
}
