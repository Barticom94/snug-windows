// The exe's icon (Explorer, taskbar pin) and the window icon, which app.rs loads back as resource 1.
fn main() {
    println!("cargo:rerun-if-changed=res/snug.ico");
    // net::ASSETS and hud.rs embed these at compile time: a change to them alone must rebuild the exe.
    println!("cargo:rerun-if-changed=../Streamed TV/assets");
    println!("cargo:rerun-if-changed=hud");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("res/snug.ico");
    r.compile().expect("icon resource");
}
