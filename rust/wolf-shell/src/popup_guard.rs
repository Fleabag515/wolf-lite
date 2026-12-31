//! What a tab's page does with your clicks: gathered here, one of these for each tab, from
//! the web engine's events and from assets/clicks.js. What may happen is decided by
//! wl_demo::popups.

use std::cell::RefCell;
use std::time::{Duration, Instant};

use wl_demo::popups::{verdict, Ask, Click, Verdict, What};
use wl_demo::{packed, ServerHandle, ShellCommand};

/// How long after a click on a link the tab may go anywhere.
const JUST_NOW: Duration = Duration::from_millis(1500);
/// For so long a click lets a page open a window (the engine's own limit is 5 s).
const COUNTS: Duration = Duration::from_secs(6);
/// How long it takes at most until a click that opened a window sends the tab somewhere too.
const WAIT: Duration = Duration::from_millis(250);

struct Clicked {
    /// Pressed, and let go of.
    down: Instant,
    up: Instant,
    on: Click,
}

#[derive(Default)]
struct State {
    click: Option<Clicked>,
    /// Windows the page asked for with clicks on anything but a link to them.
    so_far: u32,
    /// When it last opened one, and when it last sent the tab somewhere.
    opened: Option<Instant>,
    went: Option<Instant>,
    /// WolfLite itself is about to send the tab somewhere: you typed an address, say.
    expected: Option<Instant>,
    /// (The first page of a tab always is.)
    begun: bool,
    /// The way the tab is on: its number, and whether you chose it.
    way: Option<(u64, bool)>,
    /// Did it begin with a click, on anything, or did you choose it?
    acted: bool,
    /// How many ways there were.
    ways: u64,
    /// The address `encrypted_only` sends the tab to instead. That is no choice of yours.
    instead: Option<String>,
    /// A window that opens in a moment, unless ... : the page, and its address.
    waiting: Option<(String, String)>,
    /// Linux: when WolfLite last ran a script in the page, which to WebKit is like a click.
    #[cfg(target_os = "linux")]
    ran: Option<Instant>,
    /// When something was last blocked.
    blocked: Option<Instant>,
}

pub struct Guard {
    tab_id: u64,
    win: u64,
    server: ServerHandle,
    proxy: crate::Teller,
    key: String,
    s: RefCell<State>,
}

impl Guard {
    /// `key`: something no page can know.
    pub fn new(tab_id: u64, win: u64, server: ServerHandle, proxy: crate::Teller) -> Self {
        Guard { tab_id, win, server, proxy, key: wl_demo::random_name(), s: RefCell::default() }
    }

    pub fn script(&self) -> String {
        packed!("clicks.js").text().replace("/*KEY*/", &self.key)
    }

    /// A message from a page. Is it one of clicks.js?
    pub fn heard(&self, message: &str) -> bool {
        let Some(rest) = message.strip_prefix("wlclick") else { return false };
        let Some(m) = rest.strip_prefix(self.key.as_str()) else { return true }; // (a page that tries)
        let (Some(phase), Some(what)) = (m.get(..1), m.get(1..)) else { return true };
        let link = |aside| Click::Link { to: what[1..].to_string(), aside };
        let on = match what.get(..1) {
            Some("L") => link(false),
            Some("A") => link(true),
            Some("B") => Click::Button,
            Some("E") => Click::Elsewhere,
            _ => Click::Unknown,
        };
        let (mut s, now) = (self.s.borrow_mut(), Instant::now());
        let down = s.click.as_ref().map(|c| c.down).filter(|_| phase == "C").unwrap_or(now);
        s.click = Some(Clicked { down, up: now, on });
        true
    }

    fn ask(&self, what: What, page: &str, to: &str) -> Verdict {
        let s = self.s.borrow();
        let since = |t: Option<Instant>| s.click.as_ref().is_some_and(|c| t.is_some_and(|t| t >= c.down));
        let (fresh, both) = match what {
            What::Window { .. } => (COUNTS, since(s.went)),
            What::Leave { .. } => (JUST_NOW, since(s.opened)),
        };
        let click = s.click.as_ref().filter(|c| c.up.elapsed() < fresh).map_or(Click::Unknown, |c| c.on.clone());
        let (on, allowed) = self.server.popup_rules(page);
        verdict(&Ask { what, page, to, on, trusted: allowed || crate::own_page(page).is_some(), click: &click, so_far: s.so_far, both })
    }

    #[cfg(target_os = "linux")]
    pub fn ran(&self) {
        self.s.borrow_mut().ran = Some(Instant::now());
    }
    /// The engine takes something for a click. Can it only be a script of WolfLite's?
    #[cfg(target_os = "linux")]
    pub fn only_ours(&self) -> bool {
        let s = self.s.borrow();
        s.click.is_none() && s.ran.is_some_and(|t| t.elapsed() < COUNTS)
    }

    /// Would a window be blocked in any case, whether it is small or not? (Linux only knows
    /// that later.)
    #[cfg(target_os = "linux")]
    pub fn never(&self, page: &str, to: &str, clicked: bool) -> bool {
        self.ask(What::Window { clicked, sized: true }, page, to) == Verdict::Block
    }

    /// The page wants a new window. May it open now? If not, it was blocked, or it opens in a
    /// moment by itself, as a tab.
    pub fn may_open(&self, page: &str, to: &str, clicked: bool, sized: bool) -> bool {
        let v = self.ask(What::Window { clicked, sized }, page, to);
        let mut s = self.s.borrow_mut();
        if clicked && !s.click.as_ref().is_some_and(|c| c.on.is_link() && c.up.elapsed() < COUNTS) || v != Verdict::Allow {
            s.so_far += clicked as u32;
        }
        match v {
            Verdict::Allow => s.opened = Some(Instant::now()),
            Verdict::Block => self.block(&mut s, page, to, false),
            Verdict::Wait => {
                s.waiting = Some((page.to_string(), to.to_string()));
                let (proxy, tab_id) = (self.proxy.clone(), self.tab_id);
                std::thread::spawn(move || {
                    std::thread::sleep(WAIT);
                    let _ = proxy.send_event(ShellCommand::PopupWaited { tab_id });
                });
            }
        }
        v == Verdict::Allow
    }

    fn block(&self, s: &mut State, page: &str, to: &str, redirect: bool) {
        s.blocked = Some(Instant::now());
        self.server.popup_blocked(self.tab_id, page, to, redirect);
    }

    /// The moment is over.
    pub fn waited(&self) {
        let Some((page, to)) = self.s.borrow_mut().waiting.take() else { return };
        let mut s = self.s.borrow_mut();
        let went = s.click.as_ref().is_some_and(|c| s.went.is_some_and(|t| t >= c.down));
        if went {
            self.block(&mut s, &page, &to, false);
        } else {
            s.opened = Some(Instant::now());
            self.server.open_in_new_tab(self.win, to);
        }
    }

    /// WolfLite sends the tab to `url` next, for you.
    pub fn expect(&self, url: &str) {
        let mut s = self.s.borrow_mut();
        if s.instead.take().is_none_or(|i| i != url) {
            s.expected = Some(Instant::now());
        }
    }
    /// It is sent there because the page asked for the same without encryption.
    pub fn instead(&self, url: &str) {
        self.s.borrow_mut().instead = Some(url.to_string());
    }

    /// The tab is about to go to `to`. May it? `way`: the same number for all addresses that
    /// one leads on to (`led_on`). `chosen`: the engine says that you went back or reloaded.
    pub fn may_leave(&self, page: &str, to: &str, way: u64, led_on: bool, chosen: bool) -> bool {
        let before = self.s.borrow().way;
        if !led_on {
            self.s.borrow_mut().ways += 1;
        }
        let chosen = match before.filter(|(w, _)| led_on && *w == way) {
            Some((_, chosen)) => chosen,
            None => {
                let mut s = self.s.borrow_mut();
                let expected = s.expected.take().is_some_and(|t| t.elapsed() < Duration::from_secs(3));
                let first = !std::mem::replace(&mut s.begun, true);
                if !(chosen || expected || first) {
                    s.went = Some(Instant::now());
                }
                chosen || expected || first
            }
        };
        let may = self.ask(What::Leave { chosen }, page, to) == Verdict::Allow;
        let mut s = self.s.borrow_mut();
        // A link you clicked may lead on through anything, too.
        let link = !led_on && s.click.as_ref().is_some_and(|c| c.on.is_link() && c.up.elapsed() < JUST_NOW) && !s.click.as_ref().is_some_and(|c| s.opened.is_some_and(|t| t >= c.down));
        s.way = Some((way, chosen || link));
        if !led_on {
            s.acted = chosen || s.click.as_ref().is_some_and(|c| c.up.elapsed() < JUST_NOW);
        }
        if !may {
            self.block(&mut s, page, to, true);
        }
        may
    }

    /// Did you choose the way the tab is on, or click the link it began with?
    pub fn chosen(&self) -> bool {
        self.s.borrow().way.is_some_and(|(_, chosen)| chosen)
    }
    /// Did it begin with a click of yours on anything, or did you choose it? (A script that
    /// clicks has no part in this. And a site may take its time before it leads on.)
    pub fn acted(&self) -> bool {
        self.s.borrow().acted
    }
    /// The number of ways the tab was on: does one begin?
    pub fn ways(&self) -> u64 {
        self.s.borrow().ways
    }

    /// Another page is there.
    pub fn new_page(&self) {
        self.waited();
        let mut s = self.s.borrow_mut();
        let since = |t: Option<Instant>| s.click.as_ref().is_some_and(|c| t.is_some_and(|t| t >= c.down));
        self.server.popup_page(self.tab_id, since(s.went) && since(s.blocked));
        (s.click, s.so_far, s.opened, s.went, s.blocked) = (None, 0, None, None, None);
    }
}
