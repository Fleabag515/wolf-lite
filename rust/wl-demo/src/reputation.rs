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

/// Asks the engine's error page whether it is the one for a failed connection, once it is there.
/// (Chromium's has this element. SmartScreen's warning is an error page too, and has not.)
pub const IS_IT_THE_NETWORK: &str = "new Promise(tell => {
  const look = () => {
    if (location.protocol !== 'chrome-error:') tell(false);
    else if (document.getElementById('main-frame-error')) tell(true);
    else if (document.readyState === 'complete') tell(false);
    else setTimeout(look, 50);
  };
  look();
})";

/// An error page is there, and the engine can't say why. Did the site refuse the connection?
/// With checks it can be SmartScreen's warning, which must stay: then only if the page `said` so
/// (what `Runtime.evaluate` returns for `IS_IT_THE_NETWORK`).
pub fn refused(checks: bool, said: Option<&str>) -> bool {
    let yes = |s: &str| serde_json::from_str::<serde_json::Value>(s).is_ok_and(|v| v["result"]["value"] == true && v.get("exceptionDetails").is_none());
    !checks || said.is_some_and(yes)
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
    fn a_warning_of_smartscreens_is_not_taken_for_a_refused_connection() {
        assert!(refused(false, None), "without checks there is no such warning");
        assert!(refused(true, Some(r#"{"result":{"type":"boolean","value":true}}"#)));
        for said in [
            None,
            Some(""), // (the page has gone)
            Some(r#"{"result":{"type":"boolean","value":false}}"#),
            Some(r#"{"result":{"type":"object"},"exceptionDetails":{"text":"Uncaught"}}"#),
            Some(r#"{"result":{"type":"string","value":"true"}}"#),
        ] {
            assert!(!refused(true, said), "{said:?}");
        }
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
