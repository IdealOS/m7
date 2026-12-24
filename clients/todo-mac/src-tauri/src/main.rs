// No console window on release builds (Windows; harmless on the Mac).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    todo_mac::run()
}
