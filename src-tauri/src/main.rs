#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        // SAFETY: Called on the main thread before Tauri, GTK, or WebKitGTK spawns worker threads.
        // Disabling WebKitGTK's DMABUF compositor by default prevents framebuffer and WebGL texture
        // corruption across Linux GPU drivers while allowing explicit opt-in via the environment.
        unsafe {
            std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
        }
    }
    typologue::run();
}
