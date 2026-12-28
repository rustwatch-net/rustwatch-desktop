#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    rustwatch_desktop_lib::init_process_env();
    rustwatch_desktop_lib::run()
}
