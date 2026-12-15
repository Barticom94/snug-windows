// The exe's icon (Explorer, taskbar pin) and the window icon, which app.rs loads back as resource 1.
fn main() {
    println!("cargo:rerun-if-changed=res/snug.ico");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("res/snug.ico");
    r.compile().expect("icon resource");
}
