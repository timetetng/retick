// Windows 下不弹控制台；其他平台无影响
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    qg_app_lib::run()
}
