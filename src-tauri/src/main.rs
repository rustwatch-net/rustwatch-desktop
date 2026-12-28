#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        // Avoids WebKitGTK Wayland transparent-surface frame ghosting / partial
        // damage artifacts on NVIDIA, AMD, and COSMIC compositors.
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }

    rustwatch_desktop_lib::run()
}
