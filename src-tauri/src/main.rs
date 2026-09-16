// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() == Some(openprompt_lib::CLAUDE_HOOK_FLAG) {
        openprompt_lib::run_claude_hook(args.next());
        return;
    }
    openprompt_lib::run()
}
