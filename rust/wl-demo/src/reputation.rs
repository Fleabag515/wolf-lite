//! Windows: Microsoft Defender SmartScreen, off unless you switch it on in Settings.

use std::sync::OnceLock;

/// Does the engine check? Never in a window that goes through Tor.
fn wanted(chosen: bool, windows: bool, tor: bool) -> bool {
    chosen && windows && !tor
}

/// The same for this process, for as long as it runs: every webview has to be started alike.
pub fn runs() -> bool {
    static RUNS: OnceLock<bool> = OnceLock::new();
    *RUNS.get_or_init(|| wanted(crate::Settings::load().smartscreen, cfg!(windows), crate::tor::port().is_some()))
}

/// The engine's features that are switched off. With the last one off SmartScreen can't run.
pub fn features_off(checks: bool) -> &'static str {
    if checks { "msWebOOUI,msPdfOOUI" } else { "msWebOOUI,msPdfOOUI,msSmartScreenProtection" }
}

/// What Settings shows. (A private window: what it runs with, as it can't change the choice.)
pub fn state(chosen: bool, running: bool, supported: bool, private: bool, tor: bool) -> serde_json::Value {
    serde_json::json!({
        "supported": supported,
        "on": if private { running } else { chosen },
        "running": running,
        "restart": supported && !private && chosen != running,
        "private": private,
        "tor": tor,
        "error": null,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_only_where_it_was_chosen_and_never_through_tor() {
        for n in 0..8 {
            let (chosen, windows, tor) = (n & 1 != 0, n & 2 != 0, n & 4 != 0);
            assert_eq!(wanted(chosen, windows, tor), n == 3, "{chosen} {windows} {tor}");
        }
        assert!(features_off(false).split(',').any(|f| f == "msSmartScreenProtection"));
        assert_eq!(features_off(true), "msWebOOUI,msPdfOOUI");
    }

    #[test]
    fn settings_offers_a_restart_only_if_it_changes_something() {
        let s = |chosen, running, supported, private| state(chosen, running, supported, private, false);
        for (chosen, running) in [(true, false), (false, true)] {
            assert_eq!(s(chosen, running, true, false)["restart"], true);
            assert_eq!(s(chosen, running, true, false)["on"], chosen);
            assert_eq!(s(chosen, running, true, true)["restart"], false, "a private window");
            assert_eq!(s(chosen, running, true, true)["on"], running, "a private window");
            assert_eq!(s(chosen, running, false, false)["restart"], false, "Linux");
            assert_eq!(s(chosen, chosen, true, false)["restart"], false);
        }
    }
}
