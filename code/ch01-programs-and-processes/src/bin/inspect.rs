//! Print what the kernel handed this process at startup.
use std::env;
use std::os::unix::process::parent_id;

// ANCHOR: all
fn main() {
    println!("pid       {}", std::process::id());
    println!("ppid      {}", parent_id());
    println!("exe       {:?}", env::current_exe().unwrap());
    println!("cwd       {:?}", env::current_dir().unwrap());
    for (i, arg) in env::args_os().enumerate() {
        println!("argv[{i}]   {arg:?}");
    }
    println!("env vars  {}", env::vars_os().count());
    if let Some(home) = env::var_os("HOME") {
        println!("HOME      {home:?}");
    }
}
// ANCHOR_END: all
