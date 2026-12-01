//! Prints tool detection as the app sees it, after the startup PATH fix.
//! Simulate a Finder launch: env -i HOME="$HOME" SHELL="$SHELL" PATH=/usr/bin:/bin cargo run ...
fn main() {
    println!("PATH before: {}", std::env::var("PATH").unwrap_or_default());
    let fixed = warden_core::shell_env::fix_path();
    println!("PATH after:  {}", fixed.to_string_lossy());
    for t in warden_core::checks::detect_tools() {
        println!("{:<16} {:<5} {}", t.name, t.installed, t.version.unwrap_or_default());
    }
}
