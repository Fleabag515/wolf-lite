<p align="center">
  <img src="docs/brand/litewolf-icon.svg" width="96" alt="">
</p>

<h1 align="center">LiteWolf</h1>

<p align="center">
  <b>A small, private web browser for Windows and Linux.</b><br>
  One 3 MB file. YouTube without ads. The big ad and tracking networks blocked. Nothing sent home.
</p>

<p align="center">
  <a href="https://github.com/Fleabag515/litewolf/releases/latest/download/LiteWolf.exe"><img src="docs/brand/download-windows.svg" width="300" height="60" alt="Download LiteWolf for Windows"></a>
  &nbsp;
  <a href="https://github.com/Fleabag515/litewolf/releases/latest/download/litewolf-linux-x86_64.deb"><img src="docs/brand/download-linux.svg" width="300" height="60" alt="Download LiteWolf for Linux (.deb)"></a>
  <br>
  <sub>Free. New to this? See the <a href="#download">step-by-step help</a>, with a one-line install you can copy and paste.</sub>
</p>

<p align="center">
  <a href="https://github.com/Fleabag515/litewolf/actions/workflows/rust.yml"><img alt="Tests" src="https://img.shields.io/github/actions/workflow/status/Fleabag515/litewolf/rust.yml?branch=main&label=tests"></a>
  <a href="https://github.com/Fleabag515/litewolf/actions/workflows/shell-linux.yml"><img alt="Linux build" src="https://img.shields.io/github/actions/workflow/status/Fleabag515/litewolf/shell-linux.yml?branch=main&label=linux%20build"></a>
  <img alt="Windows and Linux" src="https://img.shields.io/badge/runs%20on-Windows%20%7C%20Linux-6e7bff">
  <img alt="License: MPL-2.0" src="https://img.shields.io/badge/license-MPL--2.0-blue">
</p>

<p align="center">
  <img src="docs/media/tour.gif" width="900" alt="Screen recording of LiteWolf: YouTube opened from the address bar with no ads, a hover preview, a video playing in the pop-out player and another added to its queue; then a Wikipedia article dimmed with the toolbar button, its strength slider and the images switch; then split view, where the thumbnail size slider in Settings shrinks and grows YouTube's grid in the other pane">
</p>
<p align="center">
  <sub>Recorded from the real app on Windows, clicking everything on screen. <a href="docs/media/tour.mp4"><b>Sharper version (MP4, 4 MB, 1:54)</b></a></sub>
</p>

---

> **LiteWolf was called WolfLite** up to version 0.4.3. If you have that, its Update button brings LiteWolf, with all your bookmarks, tabs, settings and logins.

## Why LiteWolf

- **Small.** The whole browser is a single file of about 3 MB. It uses the web engine your system already has (Microsoft Edge WebView2 on Windows, WebKitGTK on Linux), so there is nothing else to download.
- **Quick.** Ads and trackers are stopped before they are asked for, so pages full of them load sooner. A new tab is there at once, and tabs you aren't looking at take up less memory.
- **Private by default.** No telemetry, no account, no usage IDs. History, bookmarks and search suggestions stay on your computer. A [private window](#private-windows) keeps nothing at all, and can hide your address from the sites you visit.
- **Blocking built in.** LiteWolf stops requests to about 120 ad and tracking networks before they are made (Google Analytics and Tag Manager, DoubleClick, Criteo, Taboola, Outbrain and others), with no extension to find and trust. It's a short list of the big ones, kept by hand. If you want more, [add uBlock Origin](#add-ons-the-ones-made-for-firefox-included) on Windows. YouTube's ads are removed separately ([see below](#youtube-without-ads)).
- **No pop-up ads, no forced redirects.** A click that a page misuses to open an ad, or a page that sends your tab to an ad network by itself, is stopped. The toolbar says what was blocked, with **Open it** if you did want it and **Always allow on this site** for an exception. Sign-in windows, payment pages and ordinary links work as usual. The switch and the list of exceptions are in Settings.
- **Easy on the eyes.** Bright pages can be dimmed, at the strength you choose, without breaking their images or colors.
- **A calmer YouTube.** No video ads or sponsored videos, an even grid at the thumbnail size you choose, Shorts and clutter gone, and sponsor segments skipped.

## Features

### Start page and search

<img src="docs/media/start.jpg" width="900" alt="LiteWolf's start page after a restart: the bookmarks bar, a large clock over a night sky, a search box, a row of site shortcuts, the tabs from last time, and four YouTube videos with progress bars under Continue watching">

Every new tab opens on a night sky with the time, one search box and a row of shortcuts. Below that:

- **Continue watching:** the YouTube videos you were watching, on their pages or in the pop-out player, each with a bar showing how far you got. Click one to pick up where you stopped.
- **Tabs from last time** and **recently closed** ones, with a picture and how far you got if it's a YouTube video.
- **Recently visited:** the pages you opened last, with their titles.
- **Bookmarks.**

After a restart you find all of that again. It stays on your computer, clearing your history clears it, and websites can't read it. If you'd rather have LiteWolf forget it all when it closes, there's a switch in Settings → Tabs and history.

Type an address to go there, or type anything else and press Enter to search the web with DuckDuckGo. There's nothing special to learn. As you type, in the address bar or on the start page, LiteWolf suggests:

- **The site you're typing, completed for you.** Type "git" and it fills in "github.com/" if that's where you go. Keep typing to ignore it, or press Backspace to remove it.
- **Open tabs** to switch to.
- **Search predictions** from DuckDuckGo.
- **Pages from your history and bookmarks.** The ones you visit most, and most recently, come first.

Use the arrow keys to move through the list. Everything except the search predictions is worked out on your computer. For the predictions, what you type is sent to DuckDuckGo, but never a web address. You can turn them off in Settings → Search.

### Light or dark

LiteWolf looks light or dark like the rest of your computer. To have it always one of the two, choose **BriteWolf** (light) or **NiteWolf** (dark) in Settings → Display → Theme. Websites that have a dark mode of their own follow it, as they do in other browsers. For sites that only come in white, there's dimming.

### Dim bright pages

<img src="docs/media/dim-compare.jpg" width="900" alt="The same Wikipedia article, left half with dimming off and right half with dimming on">

This is not a dark mode that repaints sites. LiteWolf only lowers the brightness of light backgrounds, and the whiter the background, the more it dims. Text colors stay exactly as the site made them, and so do photos and video unless you choose otherwise. The whole page changes at once, with no flicker. Light divider lines, the page's scrollbar and large drawings used as a background follow along.

- The **dim button** in the toolbar turns it on and off.
- The **arrow next to it** opens a panel with a **strength** slider, which changes open pages as you drag, and a switch to **dim images and videos too**.
- The same settings are in Settings → Display.

### Add-ons, the ones made for Firefox included

On Windows, LiteWolf runs browser add-ons. Press the **puzzle button** in the toolbar, then **Get add-ons**:

- **Search Mozilla's add-on catalogue** and press **Add**. LiteWolf shows what the add-on may do and asks first.
- **Or browse the stores themselves.** On an add-on's page at [addons.mozilla.org](https://addons.mozilla.org/firefox/) or in the Chrome Web Store, press **Add to LiteWolf**. You can also paste an add-on's link into the search box.
- **Your add-ons sit behind the puzzle button.** A click opens an add-on's window, as in other browsers. Switch them off, open their settings or remove them on the Add-ons page.
- **They stay up to date.** Newer versions are fetched once a day and used from the next start. A version that wants to do more than you agreed to is never used by itself.

uBlock Origin, Dark Reader, Bitwarden, Violentmonkey, Stylus, Privacy Badger, ClearURLs, Return YouTube Dislike and others were tried and load. Add-ons that need something only Firefox has, such as containers or its sidebar, can't work here, and LiteWolf tells you before you add them. A Firefox package must match the checksum in Mozilla's catalogue, and a Chrome one must be signed by its maker. Add-ons can't see or change LiteWolf's own pages, so your history and settings stay out of their reach.

### Tabs you can get back

- **<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd>** reopens the tab you closed last, in its old place.
- **After a restart**, the start page offers the tabs you had open: all of them at once, or just the ones you want. Each one loads when you switch to it, so getting thirty tabs back takes no time.
- **Settings → Tabs and history** makes LiteWolf start with them right away, or turns remembering them off.
- The **History page** lists recently closed tabs too.

Only addresses, titles and how far each video got are kept, on your computer. Clearing your history clears them.

### Several windows

- **<kbd>Ctrl</kbd>+<kbd>N</kbd>** opens another window, and so does starting LiteWolf once more. History, bookmarks and settings are the same in all of them.
- **Right-click LiteWolf's icon** in the taskbar or the dock for **New window** and **New private window**.
- **Right-click a tab** to move it to a window of its own, duplicate it, or close the others.
- **Drag a tab** to sort it, drop it into another LiteWolf window, or drag it out for a new window. In a private window, dragging only sorts the tabs.
- LiteWolf opens where you left it and as big as it was. After an update, every window comes back with its tabs.

### Bookmarks

<img src="docs/media/bookmarks.jpg" width="900" alt="The bookmarks bar under LiteWolf's toolbar, with a folder open as a menu over the Rust website: three bookmarks, a folder inside it, and a line that opens all of them in tabs">

The **star** in the address bar (<kbd>Ctrl</kbd>+<kbd>D</kbd>) saves the page, in the folder you choose. The **bookmarks bar** under the toolbar holds the ones you want at hand:

- **Folders** open as menus, with folders in them if you like. One click opens everything in a folder as tabs.
- **Drag a tab onto the bookmarks** to save its page: between two of them, into a folder, or onto the star or the bookmark button. The tab stays open.
- **Drag** bookmarks to sort them or to put them in a folder. A right-click edits or removes one, or opens it in a private window.
- **Hide the bar** or show it with the bookmark button in the toolbar, or with <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd>.

The **Bookmarks page** has all of them, to search and tidy up. Bookmarks imported from another browser keep their folders.

### Private windows

<img src="docs/media/private.jpg" width="900" alt="A private window, in violet, with the switch Hide my address turned on and the label Private, through Tor in its title bar">

<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>N</kbd> (or <kbd>P</kbd>) opens a second window, in violet so that you can't mix the two up. It keeps nothing: no history, cookies, logins, searches or closed tabs, and it's all gone when you close it. Only the bookmarks you add and the files you download stay.

Add-ons don't run there unless you let them: tick **Also in private windows** for a password manager or a VPN on the Add-ons page. It then sees the pages in private windows. It keeps its own data, so you stay signed in to it there, apart from your other windows. Add-ons never run in a window that hides your address.

On Windows it also looks up the names of sites over an encrypted connection, so your internet provider and the Wi-Fi you're on can't read them on the way, and it blocks trackers more strictly than usual.

**Hide my address** is a switch on the window's first page. The window then goes through the [Tor network](https://www.torproject.org/), which is free and run by volunteers: sites see one of its addresses instead of yours, and your provider sees only that you use Tor.

- The first time, LiteWolf gets the Tor Project's own program from them (24 MB, on Linux 34 MB) and accepts only exactly the file it knows. After that, connecting takes a few seconds.
- Pages load more slowly, and some sites ask whether you're human.
- Where Tor isn't connected, nothing loads: there's no other way out of that window. Unencrypted pages are opened at their encrypted address.
- It isn't Tor Browser. Sites can still recognise your computer by how its browser looks, and you by what you sign in to. If your safety depends on not being found, use [Tor Browser](https://www.torproject.org/download/).

### Split view

<img src="docs/media/split.jpg" width="900" alt="Split view: the Rust website on the left and a Wikipedia article on the right">

Two tabs side by side, from the split button in the toolbar: this one, and the one you used before it, or a new one if there is no other. The half you click is the one in front: the address bar is for it, and a line over it says so. Click the button again to go back to one page.

### YouTube without ads

<img src="docs/media/youtube.webp" width="900" alt="Dragging the thumbnail size slider in Settings: the preview card grows and shrinks, and the YouTube grid goes from 3 to 2 to 4 videos per row">

**Ads are removed**, which is on by default:

- **Video ads never start, and videos start at once.** LiteWolf asks YouTube for each video's data without ads. If ad data comes anyway, LiteWolf removes it before YouTube's player reads it, and an ad that still plays is skipped.
- **Sponsored videos, search ads, banners and promos are hidden**, with no gaps left in the grid.
- **Sponsor segments** inside videos are skipped with SponsorBlock. Self-promotion, intros and more can be skipped too, if you turn that on in Settings.
- **No "Ad blockers are not allowed" popup.** YouTube plants made-up ad data in its pages and checks whether something removes it. LiteWolf leaves that alone and only touches a video's real data. If YouTube shows the message anyway, LiteWolf closes it and your video keeps playing.

YouTube changes how it delivers ads, and how it spots ad blockers, from time to time, so this may need a LiteWolf update when it does. If YouTube stops honoring the no-ads request, LiteWolf notices and falls back by itself: ads stay removed, but videos take a few seconds longer to start until an update. Ad removal is LiteWolf's own code, not uBlock Origin's, though how YouTube behaves was partly learned from uBlock Origin's public rules.

YouTube's home and channel pages also become an even grid. You pick the **thumbnail size** (120 to 480 px), and LiteWolf fits as many videos per row as your window allows, then re-fits when you resize the window. Below 240 px, each card's title and avatar shrink along with it, so small thumbnails still show readable titles. A preview under the slider shows the real size as you drag. Everything is in **Settings → YouTube**, and changes apply to open tabs right away:

- **Remove ads**, as above
- **Clicking a video** opens it, or plays it in YouTube's pop-out player without leaving the page
- **Hide** Shorts, Playables, "Explore more topics", community posts and Mixes (each one separately). Shorts still show when you choose YouTube's own **Shorts** button in a search or on a channel
- **Pop-out player controls**: play, captions and fullscreen in the pop-out
- A **Watch later list** in the top bar, so you can queue a video in one click
- **Sound on hover previews**, only for the video under your mouse
- **Even volume on YouTube Music**, so the volume slider feels even across its range
- **SponsorBlock**: choose which kinds of segments are skipped

<details>
<summary>See the YouTube settings</summary>
<br>
<img src="docs/media/settings-youtube.jpg" width="900" alt="The YouTube section of LiteWolf's settings: click behavior, fixed layout, thumbnail size slider with a preview card, and switches for each hidden section">
</details>

### History that stays home

<img src="docs/media/history.jpg" width="900" alt="LiteWolf's history page: a filter box, a clear button and a list of visited pages">

History is stored on your computer only. LiteWolf remembers the last 1,000 pages after it closes, or none if you prefer. Filter it, or clear all of it with one button. History you imported from another browser is cleared along with it.

### Passwords, kept on your computer

LiteWolf keeps your passwords encrypted on your computer, without an account and without an outside service. Press the key in the toolbar (<kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>L</kbd>) to fill in the login for the site you are on. Nothing is filled in by itself, and another site gets nothing, even if its name looks the same. After you log in somewhere, LiteWolf offers to save it; private windows never do. It also makes up passwords and shows one-time codes.

**Import** your passwords from your old browser, or from a file of Proton Pass, Bitwarden, 1Password, KeePassXC or LastPass, on the Import page.

On Linux, installed from the .deb, a service with a system account of its own keeps them from your other programs and from somebody who logs in over the network. On Windows and from the .tar.gz the protection is weaker. [What it protects against, and what it doesn't](docs/PASSWORDS.md).

### And also

- **Import** bookmarks, with their folders, and history from Chrome, Edge, Brave, Vivaldi, Opera, Firefox and LibreWolf. On Linux this includes their Flatpak and Snap versions.
- **One-click updates.** When there's a newer version, a small pop-up says what changed and an **Update** button stays in the toolbar. One click installs it whenever it suits you: LiteWolf closes, opens again a few seconds later, and your tabs are back. LiteWolf checks at most once a day and only installs an update whose signature matches a key built into the app. You can turn the check off in Settings.
- **Each tab shows its site's own icon,** also one that the site changes while it is open, such as a mail site's count of unread messages.
- **Start menu entry** on Windows, so pressing the Windows key and typing "LiteWolf" finds it. It's a switch in Settings → Updates.
- **Keyboard shortcuts:** <kbd>Ctrl</kbd>+<kbd>T</kbd> new tab, <kbd>Ctrl</kbd>+<kbd>W</kbd> close tab, <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>T</kbd> reopen it, <kbd>Ctrl</kbd>+<kbd>Tab</kbd> next tab, <kbd>Ctrl</kbd>+<kbd>1</kbd> to <kbd>9</kbd> that tab, <kbd>Ctrl</kbd>+<kbd>N</kbd> new window, <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>N</kbd> private window, <kbd>Ctrl</kbd>+<kbd>L</kbd> address bar, <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>L</kbd> passwords, <kbd>Ctrl</kbd>+<kbd>F</kbd> find in page, <kbd>Ctrl</kbd>+<kbd>D</kbd> bookmark, <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>B</kbd> bookmarks bar, <kbd>Ctrl</kbd>+<kbd>+</kbd> and <kbd>-</kbd> zoom, <kbd>Ctrl</kbd>+<kbd>R</kbd> or <kbd>F5</kbd> reload. They work wherever you are.
- **LiteWolf can be your default browser:** press **Make LiteWolf my default browser** at the top of Settings, and links from other programs open in it. Windows asks you for the last click, on a page that opens.
- **Links that open a new window open as tabs**, with ad blocking and dimming like any other tab. Sign-in windows still open as small pop-ups, and pop-ups you didn't ask for are blocked.
- **Copy a YouTube video's link from the address bar.** Copying the whole address gives just the video, plus its start time if it has one, without the playlist or Watch Later list it's playing from. The address bar follows you from video to video, and shows the video's address while it plays in the small player.

## What leaves your computer

| What | When | Your control |
|---|---|---|
| The pages you visit | When you visit them | Requests to the blocked ad and tracking networks never go out |
| One request for `latest.json` on GitHub, with no identifiers | About 20 seconds after start, then at most once a day | Settings → Updates |
| The first 4 characters of a hash of the YouTube video ID, so the video itself stays private | When a YouTube video plays | Settings → SponsorBlock |
| Requests for the thumbnails of videos you were watching, from YouTube's image server | When the start page shows Continue watching | Clear your history, or close LiteWolf |
| Requests to Mozilla's add-on catalogue, with no identifiers. For an add-on from the Chrome Web Store, to Google | When you open the Add-ons page, search there or add something. Once a day if you have add-ons, to look for newer versions: that one names the add-ons | Don't use add-ons; Settings → Updates turns off the daily check |
| In a private window on Windows: the names of the sites you open, to Cloudflare or Quad9, encrypted | When you open them there | Use a normal window |
| In a private window that hides your address: everything, to the Tor network. The first time, one download from the Tor Project | Once you switch it on | Leave it off |
| Whatever your add-ons send | Up to each add-on | Switch it off or remove it on the Add-ons page |
| What you type in the address bar or the start page's search box, except web addresses, for search predictions from DuckDuckGo | As you type | Settings → Search |

That's all. There's no telemetry, crash reporting or account. Websites can't read your history or bookmarks, and they can't change your settings: only the app itself can. The one exception is that YouTube's own pages can read the YouTube settings, which they need in order to apply them.

## Download

LiteWolf is free, and getting it takes about a minute.

### Windows 10 and 11

**Option 1: download it and open it**

1. Click **[Download LiteWolf for Windows](https://github.com/Fleabag515/litewolf/releases/latest/download/LiteWolf.exe)**.
2. Open **LiteWolf.exe** once it has downloaded.
   - If your browser says the file isn't commonly downloaded, choose to keep it. In Edge: click **⋯** next to the file, then **Keep**, then **Show more**, then **Keep anyway**.
   - If a blue box says **"Windows protected your PC"**, click **More info**, then **Run anyway**.
3. LiteWolf opens. There's nothing to install: it runs from that file, and it adds itself to your Start menu.

Windows shows those warnings for new apps that aren't signed with a paid certificate. All of LiteWolf's code is here for anyone to read.

**Option 2: copy and paste one line.** This installs LiteWolf properly, and skips those warnings.

1. Click **Start**, type **PowerShell** and press **Enter**.
2. Copy this line (the copy button is at its right), paste it into PowerShell with **Ctrl+V** and press **Enter**:

   ```powershell
   irm https://github.com/Fleabag515/litewolf/releases/latest/download/install.ps1 | iex
   ```

3. LiteWolf installs and opens. It's in your Start menu and on your desktop.

When there's a newer version, LiteWolf offers it by itself. To uninstall, go to **Settings → Apps → Installed apps → LiteWolf → Uninstall**. Your bookmarks, history and settings are kept in case you come back (they're in `%APPDATA%\LiteWolf`). The installer is [`packaging/windows/install.ps1`](packaging/windows/install.ps1). It installs LiteWolf for your account only, so it needs no admin rights, and it checks the download against the release's checksums before installing anything.

LiteWolf needs Microsoft Edge WebView2, which comes with Windows 11 and with up-to-date Windows 10. The installer tells you if it's missing.

### Linux

**Ubuntu, Linux Mint, Debian:** copy and paste one line.

1. Press <kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>T</kbd> to open the Terminal.
2. Copy this line, paste it with <kbd>Ctrl</kbd>+<kbd>Shift</kbd>+<kbd>V</kbd> and press <kbd>Enter</kbd>:

   ```sh
   wget -qO- https://github.com/Fleabag515/litewolf/releases/latest/download/litewolf-linux-x86_64.tar.gz | tar -xz -C /tmp && /tmp/litewolf-linux-x86_64/install.sh
   ```

3. If it asks for your password, type it and press <kbd>Enter</kbd>. Nothing shows while you type.

LiteWolf opens when it's done, and it's among your apps from then on. To uninstall it, paste the same line with ` --uninstall` added at the end.

Rather not use the Terminal? Click **[Download for Linux](https://github.com/Fleabag515/litewolf/releases/latest/download/litewolf-linux-x86_64.deb)**, open the file and click **Install**. That installs it for everyone who uses the computer, so updating it asks for your password. To uninstall it: `sudo apt remove litewolf`.

**Other Linux systems:** first install WebKitGTK 4.1 (`webkit2gtk4.1` on Fedora, `webkit2gtk-4.1` on Arch). Then paste this:

```sh
curl -fsSL https://github.com/Fleabag515/litewolf/releases/latest/download/litewolf-linux-x86_64.tar.gz | tar -xz -C /tmp && /tmp/litewolf-linux-x86_64/install.sh
```

LiteWolf runs on Ubuntu 22.04, Linux Mint 21, Debian 12 and newer, on computers with an Intel or AMD processor.

Every file is also on the [Releases page](https://github.com/Fleabag515/litewolf/releases), with `SHA256SUMS` to check them against.

## Build from source

You need [Rust](https://rustup.rs/) (stable).

```sh
git clone https://github.com/Fleabag515/litewolf
cd litewolf/rust
cargo build --release -p wolf-shell
```

The app is `rust/target/release/wolf-shell.exe` on Windows, or `wolf-shell` on Linux.

On Linux, install the build libraries first (Debian and Ubuntu):

```sh
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev
```

To try it without touching your real browsing data, point it at a throwaway folder:

```powershell
$env:WOLFLITE_DATA_DIR = "$env:TEMP\litewolf-test"; .\target\release\wolf-shell.exe
```

```sh
WOLFLITE_DATA_DIR=/tmp/litewolf-test ./target/release/wolf-shell
```

Set `WOLFLITE_PORT` as well (to 8190, say) to run it next to the LiteWolf you use. Such a copy leaves your Start menu entry alone. On Windows it uses that port or none; on Linux LiteWolf has no port, and the number only tells the copies apart. `WOLFLITE_HIDDEN=1` keeps its window from showing and its sound off, and `WOLFLITE_DEVTOOLS_PORT` opens it to developer tools, for automatic tests.

## How it's built

LiteWolf's window is written in Rust with [tao](https://github.com/tauri-apps/tao) and [wry](https://github.com/tauri-apps/wry). Each tab is a system web view. The toolbar, start page, settings and history are small pages inside the app. On Linux it hands them to the web view itself, under an address of its own (`wolf://localhost`), and opens no network port at all. On Windows it serves them on `127.0.0.1:8090`, or on another port if a program on your computer has that one already. Either way, websites are refused when they try to get at them.

| Part | What it does |
|---|---|
| `rust/wolf-shell` | The browser window: tabs, split view, toolbar, updates, Start menu entry |
| `rust/wl-demo` | What is behind the browser's own pages and settings (the name is historical) |
| `rust/wl-demo/src/blocking.rs` | What is blocked: the list of ad and tracking networks (`assets/ad-networks.txt`) and its rules. The shell applies them to every request, before it's made |
| `rust/wl-demo/src/tor.rs` | "Hide my address": gets the Tor Project's program and runs it for a private window |
| `rust/wl-search/src/suggest.rs` | Address bar suggestions from your history, bookmarks and tabs |
| `rust/wl-sponsorblock` | Private SponsorBlock lookups (hash prefixes only) with a local cache |
| `rust/wl-import` | Finds other browsers on your computer and imports their bookmarks and history; can also read their saved passwords and exported password files |
| `rust/wl-vault` | The password vault, and the Linux service that keeps it ([how passwords are kept](docs/PASSWORDS.md)) |
| `rust/wl-net` | The one way out for LiteWolf's own requests |
| `rust/wl-channel` | How LiteWolf's processes on one computer ask each other for something, without a network port |
| `rust/wl-update` | Signed update check and in-place install ([how updates work](docs/UPDATES.md)) |
| `rust/wl-demo/src/addons/` | Add-ons: Mozilla's catalogue and the Chrome Web Store, unpacking, and adapting Firefox add-ons to the engine (with `assets/addon-shim.js`) |
| `rust/wolf-shell/assets/*.js` | Scripts added to pages: empty ad boxes and sponsor segments (`defense.js`), dimming (`dim.js`), YouTube ad removal and features (`youtube.js`), "Add to LiteWolf" on store pages (`stores.js`) |

## The Firefox-based edition

LiteWolf began as **"LibreWolf, minus the weight"**: a trimmed Firefox build with blocking built into the engine instead of added as an extension. That build still exists and is compiled in CI. The window above is the part you can download and use today.

- **Engine-level blocking.** Firefox ships an ad-block engine in its own source (`etp_engine`, from Firefox 158) that is switched off. LiteWolf turns it on with EasyList, EasyPrivacy and uBlock Origin lists. The patches are in [`patches/wl-native-blocking/`](patches/wl-native-blocking/).
- **Its parts.** `rust/wl-adblock` (the MPL-licensed [`adblock`](https://crates.io/crates/adblock) engine with the full filter lists), `rust/wl-search` (local search; the window above uses its address bar suggestions only) and `rust/wl-session` (compressed session storage, and import of Firefox sessions) are for that edition. The window above doesn't use the rest.
- **Smaller.** LiteWolf packages one language (en-US) instead of about 100, and adds a trimmed build configuration ([`firefox/mozconfig.lite`](firefox/mozconfig.lite)).

First full CI build (Linux x86_64) compared with LibreWolf 161.0-1:

| Package | LiteWolf | LibreWolf | Difference |
|---|---|---|---|
| tar.xz | **84 MB** | 102.4 MB | −18% |
| AppImage | **107 MB** | 142.3 MB | −25% |
| deb / rpm | **111 MB** | 148.3 MB | −25% |

<sub>LibreWolf bundles about 100 languages and LiteWolf ships one, which accounts for part of the difference.</sub>

Speed figures, measured on release builds:
- Blocking check per request: 4.1 µs at the 95th percentile, on the full EasyList and EasyPrivacy (137,607 lines).
- Building the blocking engine: 103 ms.
- Restoring a 50-tab session file: 74–122 µs.

The build pipeline, plan and research notes are in [`docs/`](docs/), starting with [`docs/PLAN.md`](docs/PLAN.md).

## Development

```sh
cd rust
cargo test --workspace                       # all Rust tests
node --test wolf-shell/js-tests/*.test.js    # tests for the page scripts
cargo run --release -p wl-adblock --example bench
```

CI runs the tests on Windows and Linux for every change, installs and uninstalls the app the way the [Download](#download) steps do, and builds Linux packages and release drafts.

CI also starts the app on both and uses it: `packaging/linux/smoke*` and [`packaging/windows/smoke.ps1`](packaging/windows/smoke.ps1). To run the Windows one, close your own LiteWolf and then:

```powershell
pwsh -File packaging\windows\smoke.ps1 -Exe rust\target\release\wolf-shell.exe -Out out
```

Without a Windows computer, push your branch to `wintest/NAME` and GitHub runs it.

Two checks run the page scripts in a real, hidden browser instead of a fake page: dimming on a local test page, and ad removal on real YouTube. They aren't part of CI. Reach for the second one when YouTube's ads or slow starts come back: see [`rust/wolf-shell/js-tests/live/`](rust/wolf-shell/js-tests/live/). To publish a release, see [`docs/UPDATES.md`](docs/UPDATES.md).

## License

LiteWolf is licensed under the **Mozilla Public License 2.0** (see [LICENSE](LICENSE) and [NOTICE](NOTICE)). No GPL code from uBlock Origin is included: the list of ad networks is LiteWolf's own, the Firefox-based edition uses the MPL-licensed `adblock` crate, and filter lists are loaded as data.

LiteWolf uses [SponsorBlock](https://sponsor.ajay.app/) data licensed under CC BY-NC-SA 4.0. LiteWolf is not affiliated with Mozilla, the LibreWolf project, the Tor Project, Google or YouTube. Tor is a trademark of The Tor Project; it isn't part of LiteWolf and comes from them when you switch it on. The screenshots and tour show public pages from Wikipedia, rust-lang.org and YouTube (its signed-out home page and NASA's channel), recorded with a throwaway test profile.
