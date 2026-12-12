// Prevents an additional console window on Windows in release builds (desktop UI development).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    btest_android_lib::run()
}
