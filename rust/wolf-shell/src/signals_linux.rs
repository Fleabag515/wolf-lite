//! Linux: being asked to end (logging out, shutting down, `kill`, Ctrl+C in a terminal) is closing
//! WolfLite like any other way: what is open and was visited is written down first.

use std::time::Duration;

use gtk::glib;

/// SIGHUP, SIGINT, SIGTERM
const ALL: [i32; 3] = [1, 2, 15];
/// Closing may take this long. After that it is ended from here: the window hangs.
const PATIENCE: Duration = Duration::from_secs(10);

/// Calls `close` when WolfLite is asked to end, on a thread of its own, as the one that runs the
/// window may be busy.
pub fn end_well(close: impl Fn() + Clone + Send + 'static) {
    let ignored = std::fs::read_to_string("/proc/self/status").map_or(0, |s| ignored(&s));
    std::thread::spawn(move || {
        let context = glib::MainContext::new();
        let _ = context.with_thread_default(|| {
            let all = glib::MainLoop::new(Some(&context), false);
            // (What whoever started it had it ignore stays ignored, as with nohup.)
            for signal in ALL.into_iter().filter(|s| ignored & (1 << (s - 1)) == 0) {
                let (close, asked) = (close.clone(), all.clone());
                let act = move || {
                    close();
                    asked.quit();
                    glib::ControlFlow::Continue
                };
                glib::source::unix_signal_source_new(signal, None, glib::Priority::DEFAULT, act).attach(Some(&context));
            }
            all.run();
            std::thread::sleep(PATIENCE);
            eprintln!("WolfLite: it does not close, so it is ended");
            std::process::exit(1);
        });
    });
}

/// The signals that this process ignores, one bit for each.
fn ignored(status: &str) -> u64 {
    status.lines().find_map(|l| l.strip_prefix("SigIgn:")).and_then(|v| u64::from_str_radix(v.trim(), 16).ok()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_is_ignored_is_known() {
        let ignored = super::ignored("Name:\tx\nSigBlk:\t0000000000000000\nSigIgn:\t0000000000001001\n");
        assert_eq!((ignored & 1, ignored >> 12 & 1, ignored >> 14 & 1), (1, 1, 0));
        assert_eq!(super::ignored("nothing"), 0);
    }
}
