//! fork, exec and wait by hand, to see what Command does for you.
use std::ffi::CString;
use std::process::Command;

// ANCHOR: all
fn main() {
    println!("parent pid {}", std::process::id());
    // SAFETY: we're single-threaded here, and the child only calls async-signal-safe
    // functions (getpid, execvp, _exit) before replacing itself.
    let pid = unsafe { libc::fork() };
    match pid {
        -1 => panic!("fork failed: {}", std::io::Error::last_os_error()),
        0 => {
            // Child: same code, same memory (copied), same descriptors.
            let prog = CString::new("echo").unwrap();
            // SAFETY: getpid has no preconditions.
            let me = unsafe { libc::getpid() };
            let msg = CString::new(format!("hello from child, pid {me}")).unwrap();
            let argv = [prog.as_ptr(), msg.as_ptr(), std::ptr::null()];
            // SAFETY: argv is a NULL-terminated array of valid C strings.
            unsafe { libc::execvp(prog.as_ptr(), argv.as_ptr()) };
            // SAFETY: _exit ends the child immediately, without running the parent's destructors.
            unsafe { libc::_exit(127) }; // only reached if exec failed
        }
        child => {
            // Parent: don't wait yet. The child exits, but its entry stays: a zombie.
            std::thread::sleep(std::time::Duration::from_millis(300));
            let ps = Command::new("ps").args(["-o", "pid,ppid,stat,command", "-p", &child.to_string()]).output().unwrap();
            print!("before wait:\n{}", String::from_utf8_lossy(&ps.stdout));
            let mut status = 0;
            // SAFETY: status is a valid out-pointer.
            unsafe { libc::waitpid(child, &mut status, 0) };
            println!("waitpid: exited={} code={}", libc::WIFEXITED(status), libc::WEXITSTATUS(status));
            let ps = Command::new("ps").args(["-o", "pid,stat", "-p", &child.to_string()]).output().unwrap();
            print!("after wait:\n{}", String::from_utf8_lossy(&ps.stdout));
        }
    }
}
// ANCHOR_END: all
