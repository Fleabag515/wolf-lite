//! Password files that browsers and password managers export: CSV by its column names, and
//! the JSON or ZIP of Bitwarden and Proton Pass.

use crate::passwords::{Passwords, SavedLogin, Secret};
use serde_json::Value;
use std::io::Read;
use zeroize::{Zeroize, Zeroizing};

const ENCRYPTED: &str = "This export is encrypted, so it can't be read here. Export again without encryption (or without a password), choose that file, and delete it afterwards.";
const DAMAGED: &str = "This file is damaged or not complete. Export it again.";
/// More than any real list of passwords needs.
const MOST: u64 = 200 << 20;

/// Read an exported file. `name` is only used to say what is wrong with it.
pub fn passwords_from_file(bytes: &[u8], name: &str) -> Result<Passwords, String> {
    if bytes.len() as u64 > MOST {
        return Err(format!("{name} is too big to be a list of passwords."));
    }
    if bytes.starts_with(b"PK\x03\x04") {
        return zip(bytes, name);
    }
    if bytes.starts_with(&[0x03, 0xd9, 0xa2, 0x9a]) {
        return Err("This is a KeePass database, which is encrypted. In KeePassXC, choose Database, then Export, then CSV File, and choose that file.".into());
    }
    let text = decode(bytes).ok_or_else(|| if name.to_ascii_lowercase().ends_with(".pgp") { ENCRYPTED.into() } else { not_known(name) })?;
    let text = text.trim_start_matches('\u{feff}');
    if text.trim_start().starts_with("-----BEGIN PGP") {
        return Err(ENCRYPTED.into());
    }
    if text.trim_start().starts_with('{') {
        return json(text, name);
    }
    csv(text, name)
}

fn not_known(name: &str) -> String {
    format!("{name} is not a list of passwords LiteWolf knows. It reads CSV files from Chrome, Edge, Brave, Firefox, Safari, Bitwarden, 1Password, KeePassXC, LastPass and Proton Pass, and the JSON or ZIP of Bitwarden and Proton Pass.")
}

fn decode(bytes: &[u8]) -> Option<Zeroizing<String>> {
    let wide = |of: fn([u8; 2]) -> u16| String::from_utf16(&bytes[2..].chunks_exact(2).map(|c| of([c[0], c[1]])).collect::<Vec<_>>()).ok();
    match bytes {
        [0xff, 0xfe, ..] => wide(u16::from_le_bytes),
        [0xfe, 0xff, ..] => wide(u16::from_be_bytes),
        _ => std::str::from_utf8(bytes).ok().map(str::to_string),
    }
    .map(Zeroizing::new)
}

// ---- What all of them share

#[derive(Default)]
struct Found {
    out: Passwords,
    other: usize,
    empty: usize,
    passkeys: usize,
    deleted: usize,
}

impl Found {
    fn add(&mut self, login: SavedLogin) {
        if login.password.is_empty() {
            self.empty += 1;
        } else {
            self.out.logins.push(login);
        }
    }
    fn done(mut self) -> Passwords {
        self.out.left_out("Notes, cards and other entries that are not logins, left out", self.other);
        self.out.left_out("Entries without a password left out", self.empty);
        self.out.left_out("Passkeys left out (they can't be moved this way)", self.passkeys);
        self.out.left_out("Entries in the trash left out", self.deleted);
        self.out
    }
}

/// Addresses without the beginning get one; "http://" alone is what some write for none.
fn address(u: &str) -> Option<String> {
    let u = u.trim();
    match u.split_once("://") {
        Some((_, rest)) => (!rest.is_empty()).then(|| u.to_string()),
        None if u.is_empty() => None,
        None if u.contains('.') && !u.contains(char::is_whitespace) && !u.contains(':') => Some(format!("https://{u}")),
        None => Some(u.to_string()),
    }
}

/// Several addresses in one field: "a, b" (Proton Pass), "a,b" (Bitwarden) or one per line.
/// An address may have a comma of its own, after the site's name.
fn addresses(field: &str) -> Vec<String> {
    let mut parts: Vec<String> = vec![];
    for line in field.lines() {
        let mut first = true;
        for p in line.split(',') {
            let host_only = |s: &str| !s.split_once("://").map_or(s, |x| x.1).contains(['/', '?', '#']);
            let starts = p.trim_start().split_once("://").is_some_and(|(s, _)| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c)));
            match parts.last_mut() {
                Some(last) if !first && !starts && !host_only(last) => {
                    last.push(',');
                    last.push_str(p);
                }
                _ => parts.push(p.to_string()),
            }
            first = false;
        }
    }
    set(parts.iter().map(|p| p.as_str()))
}

fn set<'a>(all: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<String> = vec![];
    for u in all.filter_map(address) {
        if !out.contains(&u) {
            out.push(u);
        }
    }
    out
}

fn with_addresses(mut login: SavedLogin, mut urls: Vec<String>) -> SavedLogin {
    if !urls.is_empty() {
        login.url = urls.remove(0);
    }
    login.more_urls = urls;
    login
}

/// Put `text` under the notes.
fn note(login: &mut SavedLogin, text: &str) {
    if !text.trim().is_empty() {
        login.notes = match login.notes.trim_end() {
            "" => text.into(),
            n => format!("{n}\n{text}").into(),
        };
    }
}

/// An account with both keeps the email address in the notes.
fn who(login: &mut SavedLogin, username: &str, email: &str) {
    login.username = if username.is_empty() { email } else { username }.to_string();
    if !username.is_empty() && !email.is_empty() && email != username {
        note(login, &format!("Email: {email}"));
    }
}

/// A one-time code's key, or into the notes if it is something else.
fn totp(login: &mut SavedLogin, t: &str) {
    let t = t.trim();
    let bare = |c: char| c.is_ascii_alphanumeric() || " -=".contains(c);
    if t.contains("://") || (t.len() >= 8 && t.chars().all(bare)) {
        login.totp = Some(t.into());
    } else if !t.is_empty() {
        note(login, &format!("One-time code: {t}"));
    }
}

/// Seconds or milliseconds since 1970, or "2024-02-29T12:30:00Z".
fn time(t: &str) -> Option<u64> {
    if let Ok(n) = t.trim().parse::<u64>() {
        return match n {
            0 => None,
            n if n > 100_000_000_000 => Some(n / 1000),
            n => Some(n),
        };
    }
    let n = |from: usize, to: usize| t.get(from..to)?.parse::<u64>().ok();
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    if !(1970..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let leap = |y: u64| y / 4 - y / 100 + y / 400;
    let before = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334][m as usize - 1];
    let today = (m > 2 && y % 4 == 0 && (y % 100 != 0 || y % 400 == 0)) as u64;
    let days = (y - 1970) * 365 + leap(y - 1) - leap(1969) + before + today + d - 1;
    Some(days * 86400 + n(11, 13).unwrap_or(0) * 3600 + n(14, 16).unwrap_or(0) * 60 + n(17, 19).unwrap_or(0))
}

// ---- CSV

/// Rows of fields: quotes, doubled quotes, and line breaks inside quotes.
fn rows(text: &str, comma: char) -> Result<Vec<Vec<Secret>>, String> {
    let (mut rows, mut row) = (vec![], vec![]);
    let mut field = Zeroizing::new(String::new());
    let mut quoted = false;
    let mut c = text.chars().peekable();
    while let Some(ch) = c.next() {
        match ch {
            '"' if quoted && c.peek() == Some(&'"') => field.push(c.next().unwrap()),
            '"' if quoted => quoted = false,
            _ if quoted => field.push(ch),
            '"' if field.is_empty() => quoted = true,
            '\r' if c.peek() == Some(&'\n') => {}
            _ if ch == comma => row.push(Secret::from(std::mem::take(&mut *field))),
            '\n' | '\r' => {
                row.push(Secret::from(std::mem::take(&mut *field)));
                rows.push(std::mem::take(&mut row));
            }
            _ => field.push(ch),
        }
    }
    if quoted {
        return Err(DAMAGED.into());
    }
    if !field.is_empty() || !row.is_empty() {
        row.push(Secret::from(std::mem::take(&mut *field)));
        rows.push(row);
    }
    rows.retain(|r| r.iter().any(|f| !f.is_empty()));
    Ok(rows)
}

fn csv(text: &str, name: &str) -> Result<Passwords, String> {
    let first = text.lines().next().unwrap_or("");
    // (a spreadsheet may have saved it again with semicolons)
    let comma = if first.contains(',') { ',' } else { ';' };
    let rows = rows(text, comma)?;
    let Some((head, rows)) = rows.split_first() else { return Err(format!("{name} is empty.")) };
    let head: Vec<String> = head.iter().map(|h| h.trim().to_lowercase()).collect();
    // Each thing under the names it has in the different files.
    let column = |names: &[&str]| names.iter().find_map(|n| head.iter().position(|h| h == n));
    let password = column(&["password", "login_password"]);
    let url = column(&["url", "login_uri", "website", "urls"]);
    let username = column(&["username", "login_username"]);
    let email = column(&["email"]);
    let title = column(&["title", "name"]);
    if password.is_none() || (url.is_none() && title.is_none()) || (username.is_none() && email.is_none()) {
        return Err(not_known(name));
    }
    let notes = column(&["notes", "note", "extra", "notesplain"]);
    let more = column(&["fields"]);
    let code = column(&["totp", "otpauth", "login_totp"]);
    let kind = column(&["type"]);
    let all_urls = column(&["autofillurls"]);
    let created = column(&["createtime", "timecreated", "created"]);
    let changed = column(&["modifytime", "timepasswordchanged", "last modified"]);
    let mut found = Found::default();
    for row in rows {
        let get = |c: Option<usize>| c.and_then(|c| row.get(c)).map_or("", |f| &f[..]);
        // (LastPass marks its notes with this address)
        if !["", "login", "password"].contains(&get(kind).to_lowercase().as_str()) || get(url) == "http://sn" {
            found.other += 1;
            continue;
        }
        // (the browser's own, as in firefox.rs)
        if get(url).starts_with("chrome://") {
            found.other += 1;
            continue;
        }
        let mut login = SavedLogin {
            password: get(password).into(),
            title: get(title).to_string(),
            notes: get(notes).into(),
            created: time(get(created)),
            changed: time(get(changed)),
            ..Default::default()
        };
        who(&mut login, get(username), get(email));
        note(&mut login, get(more));
        totp(&mut login, get(code));
        let urls = match serde_json::from_str(get(all_urls)) {
            Ok(Value::Array(all)) => set(proton_urls(&all)),
            _ => addresses(get(url)),
        };
        found.add(with_addresses(login, urls));
    }
    Ok(found.done())
}

// ---- JSON and ZIP

fn json(text: &str, name: &str) -> Result<Passwords, String> {
    let mut all: Value = serde_json::from_str(text).map_err(|_| DAMAGED.to_string())?;
    let found = if all["encrypted"] == true {
        Err(ENCRYPTED.into())
    } else if all["vaults"].is_object() {
        Ok(proton(&all))
    } else if all["items"].is_array() {
        Ok(bitwarden(&all))
    } else {
        Err(not_known(name))
    };
    wipe(&mut all);
    found
}

fn wipe(v: &mut Value) {
    match v {
        Value::String(s) => s.zeroize(),
        Value::Array(a) => a.iter_mut().for_each(wipe),
        Value::Object(o) => o.values_mut().for_each(wipe),
        _ => {}
    }
}

fn str_of<'a>(v: &'a Value, key: &str) -> &'a str {
    v[key].as_str().unwrap_or("")
}

fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v[key].as_array().map_or(&[], |a| a)
}

fn bitwarden(all: &Value) -> Passwords {
    const LOGIN: u64 = 1;
    let mut found = Found::default();
    for item in list(all, "items") {
        if item["type"].as_u64() != Some(LOGIN) {
            found.other += 1;
            continue;
        }
        if !item["deletedDate"].is_null() {
            found.deleted += 1;
            continue;
        }
        let l = &item["login"];
        found.passkeys += list(l, "fido2Credentials").len();
        let mut login = SavedLogin {
            username: str_of(l, "username").into(),
            password: str_of(l, "password").into(),
            title: str_of(item, "name").into(),
            notes: str_of(item, "notes").into(),
            created: time(str_of(item, "creationDate")),
            changed: time(l["passwordRevisionDate"].as_str().unwrap_or(str_of(item, "revisionDate"))),
            ..Default::default()
        };
        for f in list(item, "fields") {
            note(&mut login, &format!("{}: {}", str_of(f, "name"), str_of(f, "value")));
        }
        totp(&mut login, str_of(l, "totp"));
        // (4: a pattern, not an address. 5: never fill in there)
        let urls = list(l, "uris").iter().filter(|u| !matches!(u["match"].as_u64(), Some(4 | 5)));
        found.add(with_addresses(login, set(urls.map(|u| str_of(u, "uri")))));
    }
    found.done()
}

fn proton_urls(all: &[Value]) -> impl Iterator<Item = &str> {
    // (2: never fill in there. 4, 5: patterns, not addresses)
    all.iter().filter(|u| !matches!(u["mode"].as_u64(), Some(2 | 4 | 5))).map(|u| str_of(u, "url"))
}

fn proton(all: &Value) -> Passwords {
    const TRASH: u64 = 2;
    let mut found = Found::default();
    for item in all["vaults"].as_object().into_iter().flatten().flat_map(|(_, v)| list(v, "items")) {
        let (data, content) = (&item["data"], &item["data"]["content"]);
        if str_of(data, "type") != "login" {
            found.other += 1;
            continue;
        }
        if item["state"].as_u64() == Some(TRASH) {
            found.deleted += 1;
            continue;
        }
        found.passkeys += list(content, "passkeys").len();
        let mut login = SavedLogin {
            password: str_of(content, "password").into(),
            title: str_of(&data["metadata"], "name").into(),
            notes: str_of(&data["metadata"], "note").into(),
            created: item["createTime"].as_u64(),
            changed: item["modifyTime"].as_u64(),
            ..Default::default()
        };
        // ("username" alone is from before 1.18)
        let username = content["itemUsername"].as_str().unwrap_or(str_of(content, "username"));
        who(&mut login, username, str_of(content, "itemEmail"));
        for f in list(data, "extraFields") {
            let value = f["data"]["content"].as_str().unwrap_or(str_of(&f["data"], "totpUri"));
            note(&mut login, &format!("{}: {value}", str_of(f, "fieldName")));
        }
        totp(&mut login, str_of(content, "totpUri"));
        let urls = match list(content, "autofillUrls") {
            [] => set(list(content, "urls").iter().filter_map(Value::as_str)),
            all => set(proton_urls(all)),
        };
        found.add(with_addresses(login, urls));
    }
    found.done()
}

/// The list inside a ZIP: "Proton Pass/data.json", or Bitwarden's "data.json".
fn zip(bytes: &[u8], name: &str) -> Result<Passwords, String> {
    let (mut list, mut sealed) = (None, false);
    for f in contents(bytes).ok_or(DAMAGED)? {
        match f.name.rsplit('/').next().unwrap_or("") {
            "data.json" => list = Some(f),
            "data.pgp" => sealed = true,
            "export.data" => return Err("This is 1Password's own format. In 1Password, export again and choose CSV.".into()),
            _ => {}
        }
    }
    let Some(f) = list else {
        return Err(if sealed { ENCRYPTED.into() } else { not_known(name) });
    };
    if f.encrypted {
        return Err(ENCRYPTED.into());
    }
    let text = decode(&f.read(bytes).ok_or(DAMAGED)?).ok_or(DAMAGED)?;
    json(text.trim_start_matches('\u{feff}'), name)
}

struct Inside {
    name: String,
    encrypted: bool,
    packed: bool,
    len: usize,
    at: usize,
}

fn number(bytes: &[u8], at: usize, len: usize) -> Option<usize> {
    Some(bytes.get(at..at.checked_add(len)?)?.iter().rev().fold(0, |n, b| n << 8 | *b as usize))
}

/// The list of files at a ZIP's end. (The one at each file may lack the sizes.)
fn contents(zip: &[u8]) -> Option<Vec<Inside>> {
    let end = (0..=zip.len().checked_sub(22)?).rev().take(70_000).find(|i| zip[*i..].starts_with(b"PK\x05\x06"))?;
    let (count, mut at) = (number(zip, end + 10, 2)?, number(zip, end + 16, 4)?);
    let mut out = vec![];
    for _ in 0..count {
        if !zip.get(at..)?.starts_with(b"PK\x01\x02") {
            return None;
        }
        let n = |from, len| number(zip, at + from, len);
        let name_len = n(28, 2)?;
        out.push(Inside {
            name: String::from_utf8_lossy(zip.get(at + 46..at + 46 + name_len)?).into_owned(),
            encrypted: n(8, 2)? & 1 != 0,
            packed: n(10, 2)? != 0,
            len: n(20, 4)?,
            at: n(42, 4)?,
        });
        at += 46 + name_len + n(30, 2)? + n(32, 2)?;
    }
    Some(out)
}

impl Inside {
    fn read(&self, zip: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        let start = self.at + 30 + number(zip, self.at + 26, 2)? + number(zip, self.at + 28, 2)?;
        let data = zip.get(start..start.checked_add(self.len)?)?;
        let mut out = Zeroizing::new(vec![]);
        if self.packed {
            let n = flate2::read::DeflateDecoder::new(data).take(MOST + 1).read_to_end(&mut out).ok()?;
            (n as u64 <= MOST).then_some(())?;
        } else {
            out.extend_from_slice(data);
        }
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(text: &str) -> Passwords {
        passwords_from_file(text.as_bytes(), "x.csv").unwrap()
    }
    fn short(p: &Passwords) -> Vec<(&str, &str, &str)> {
        p.logins.iter().map(|l| (&l.url[..], &l.username[..], &l.password[..])).collect()
    }

    #[test]
    fn csv_of_the_browsers() {
        // Chrome, Edge, Brave: with a mark at the start, quotes, commas and lines in the note.
        let p = read("\u{feff}name,url,username,password,note\r\none.test,https://one.test/a,ann,\"made \"\"up\"\", 1\",\"two\r\nlines\"\r\n\r\nApp,android://key@com.app/,bob, pass ,\r\n");
        assert_eq!(short(&p), [("https://one.test/a", "ann", "made \"up\", 1"), ("android://key@com.app/", "bob", " pass ")]);
        assert_eq!((&p.logins[0].title[..], &p.logins[0].notes[..]), ("one.test", "two\r\nlines"));
        // Firefox: as its own export writes it.
        let p = read("\"url\",\"username\",\"password\",\"httpRealm\",\"formActionOrigin\",\"guid\",\"timeCreated\",\"timeLastUsed\",\"timePasswordChanged\"\r\n\"https://one.test\",\"ann\",\"made-up-1 ü€\",,\"https://one.test\",\"{b7}\",\"1798766816441\",\"1798766816441\",\"1798766817441\"\r\n\"chrome://FirefoxAccounts\",\"x\",\"not-a-password\",\"Firefox Accounts credentials\",,\"{c1}\",\"1\",\"1\",\"1\"");
        assert_eq!(short(&p), [("https://one.test", "ann", "made-up-1 ü€")]);
        assert_eq!((p.logins[0].created, p.logins[0].changed), (Some(1798766816), Some(1798766817)));
        // Safari and Apple's Passwords.
        let p = read("Title,URL,Username,Password,Notes,OTPAuth\none.test (ann),https://one.test/,ann,pw,n,otpauth://totp/x?secret=ABC\n");
        assert_eq!(short(&p), [("https://one.test/", "ann", "pw")]);
        assert_eq!(p.logins[0].totp.as_deref(), Some("otpauth://totp/x?secret=ABC"));
    }

    #[test]
    fn csv_of_the_password_managers() {
        // Bitwarden
        let p = read("folder,favorite,type,name,notes,fields,reprompt,archivedDate,login_uri,login_username,login_password,login_totp\n,1,login,One,note,\"pin: 12\nb: c\",0,,\"https://one.test/a,b,https://two.test,three.test\",ann,pw,JBSWY3DPEHPK3PXP\n,,note,N,text,,0,,,,,\n,,login,None,,,0,,,x,,\n");
        assert_eq!(short(&p), [("https://one.test/a,b", "ann", "pw")]);
        assert_eq!(p.logins[0].more_urls, ["https://two.test", "https://three.test"]);
        assert_eq!(&p.logins[0].notes[..], "note\npin: 12\nb: c");
        assert_eq!(p.why.len(), 2, "{:?}", p.why);
        // 1Password
        let p = read("Title,Url,Username,Password,OTPAuth,Favorite,Archived,Tags,Notes\nOne,https://one.test,ann,pw,,false,false,,hi\n");
        assert_eq!((short(&p), &p.logins[0].notes[..]), (vec![("https://one.test", "ann", "pw")], "hi"));
        // KeePassXC
        let p = read("\"Group\",\"Title\",\"Username\",\"Password\",\"URL\",\"Notes\",\"TOTP\",\"Icon\",\"Last Modified\",\"Created\"\n\"Root\",\"One\",\"ann\",\"pw\",\"one.test\",\"\",\"30;6\",\"0\",\"2024-03-01T12:30:05Z\",\"2023-12-31T23:59:59Z\"\n");
        assert_eq!(short(&p), [("https://one.test", "ann", "pw")]);
        assert_eq!((p.logins[0].created, p.logins[0].changed), (Some(1704067199), Some(1709296205)));
        assert_eq!((&p.logins[0].totp, &p.logins[0].notes[..]), (&None, "One-time code: 30;6"));
        // LastPass
        let p = read("url,username,password,totp,extra,name,grouping,fav\nhttps://one.test,ann,pw,,more,One,(none),0\nhttp://sn,,,,secret note,Note,,0\n");
        assert_eq!((short(&p), &p.logins[0].notes[..], p.why.len()), (vec![("https://one.test", "ann", "pw")], "more", 1));
        // Proton Pass, now and before it had an email column
        let p = read("type,name,url,autofillUrls,email,username,password,note,totp,createTime,modifyTime,vault\nlogin,One,https://one.test/,\"[{\"\"url\"\":\"\"https://one.test/\"\",\"\"mode\"\":0},{\"\"url\"\":\"\"https://not.test/\"\",\"\"mode\"\":2},{\"\"url\"\":\"\"https://two.test/\"\",\"\"mode\"\":1}]\",ann@one.test,ann,pw,n,,1707735320,1707735349,Personal\nalias,A,,,a@b.test,,,,,1,1,Personal\n");
        assert_eq!(short(&p), [("https://one.test/", "ann", "pw")]);
        assert_eq!((&p.logins[0].more_urls[..], &p.logins[0].notes[..], p.logins[0].changed), (&["https://two.test/".to_string()][..], "n\nEmail: ann@one.test", Some(1707735349)));
        let p = read("type,name,url,username,password,note,totp,createTime,modifyTime\nlogin,One,\"https://one.test/, https://two.test/\",ann@one.test,pw,,,1,1\n");
        assert_eq!((short(&p), &p.logins[0].more_urls[..]), (vec![("https://one.test/", "ann@one.test", "pw")], &["https://two.test/".to_string()][..]));
    }

    const BITWARDEN: &str = r#"{"encrypted":false,"folders":[],"items":[
        {"type":1,"name":"One","notes":null,"fields":[{"name":"pin","value":"12","type":1}],"creationDate":"2024-03-01T12:30:05.123Z","revisionDate":"2024-03-01T12:30:05.123Z","deletedDate":null,
         "login":{"uris":[{"match":null,"uri":"https://one.test"},{"match":5,"uri":"https://never.test"}],"username":"ann","password":"pw","totp":null,"fido2Credentials":[{"credentialId":"x"}]}},
        {"type":2,"name":"Note","notes":"n"}]}"#;
    const PROTON: &str = r#"{"encrypted":false,"userId":"u","version":"1.30.0","vaults":{"v":{"name":"Personal","items":[
        {"state":1,"createTime":1707735320,"modifyTime":1707735349,"data":{"type":"login","metadata":{"name":"One","note":"n"},"extraFields":[{"fieldName":"pin","type":"hidden","data":{"content":"12"}}],
         "content":{"itemEmail":"ann@one.test","itemUsername":"","password":"pw","urls":["https://one.test/"],"totpUri":"otpauth://totp/x?secret=A","passkeys":[{}]}}},
        {"state":2,"data":{"type":"login","metadata":{},"content":{"password":"old"}}},
        {"state":1,"data":{"type":"login","metadata":{},"content":{"username":"before","password":"pw2","urls":[]}}},
        {"state":1,"data":{"type":"alias","metadata":{},"content":{}}}]}}}"#;

    #[test]
    fn json_of_bitwarden_and_proton() {
        let p = read(BITWARDEN);
        assert_eq!(short(&p), [("https://one.test", "ann", "pw")]);
        assert_eq!((&p.logins[0].notes[..], p.logins[0].created, p.logins[0].more_urls.len()), ("pin: 12", Some(1709296205), 0));
        assert!(p.why.iter().any(|w| w.starts_with("Passkeys") && w.ends_with(": 1")), "{:?}", p.why);
        let p = read(PROTON);
        assert_eq!(short(&p), [("https://one.test/", "ann@one.test", "pw"), ("", "before", "pw2")]);
        assert_eq!((&p.logins[0].notes[..], p.logins[0].created), ("n\npin: 12", Some(1707735320)));
        assert_eq!(p.why.len(), 3, "{:?}", p.why);
    }

    /// A ZIP as Proton Pass writes it: the sizes only in the list at the end.
    fn zip_of(name: &str, data: &[u8], packed: bool) -> Vec<u8> {
        let body = if packed {
            let mut e = flate2::read::DeflateEncoder::new(data, flate2::Compression::default());
            let mut out = vec![];
            e.read_to_end(&mut out).unwrap();
            out
        } else {
            data.to_vec()
        };
        let method = if packed { 8u8 } else { 0 };
        let mut z = [b"PK\x03\x04\x14\0\x08\0", &[method, 0][..], &[0; 16], &[name.len() as u8, 0, 0, 0], name.as_bytes(), &body].concat();
        let at = z.len() as u32;
        let (len, full) = ((body.len() as u32).to_le_bytes(), (data.len() as u32).to_le_bytes());
        z.extend([b"PK\x01\x02\x14\0\x14\0\x08\0", &[method, 0][..], &[0; 8], &len, &full, &[name.len() as u8, 0], &[0; 16], name.as_bytes()].concat());
        let size = z.len() as u32 - at;
        z.extend([b"PK\x05\x06\0\0\0\0\x01\0\x01\0", &size.to_le_bytes()[..], &at.to_le_bytes(), &[0, 0]].concat());
        z
    }

    #[test]
    fn zip_files() {
        for packed in [false, true] {
            let z = zip_of("Proton Pass/data.json", PROTON.as_bytes(), packed);
            assert_eq!(passwords_from_file(&z, "x.zip").unwrap().logins.len(), 2);
            for cut in [0, 10, 40, z.len() / 2, z.len() - 1] {
                assert!(passwords_from_file(&z[..cut], "x.zip").is_err());
            }
        }
        assert_eq!(passwords_from_file(&zip_of("Proton Pass/data.pgp", b"x", false), "x.zip").unwrap_err(), ENCRYPTED);
        assert!(passwords_from_file(&zip_of("export.data", b"x", false), "x.1pux").unwrap_err().contains("CSV"));
        assert!(passwords_from_file(&zip_of("holiday.jpg", b"x", false), "x.zip").unwrap_err().contains("x.zip"));
    }

    #[test]
    fn what_can_not_be_read_is_said_plainly() {
        let no = |t: &[u8]| passwords_from_file(t, "x").unwrap_err();
        assert_eq!(no(br#"{"encrypted":true,"passwordProtected":true,"data":"2.x"}"#), ENCRYPTED);
        assert_eq!(no(b"-----BEGIN PGP MESSAGE-----\n\nabc"), ENCRYPTED);
        assert!(no(&[0x03, 0xd9, 0xa2, 0x9a, 0x67]).contains("KeePass"));
        assert!(no(b"first,last\na,b\n").contains("not a list"));
        assert!(no(b"").contains("empty"));
        assert_eq!(no(b"url,username,password\na,b,\"open"), DAMAGED);
        // (again from a spreadsheet, and as Windows' "Unicode")
        assert_eq!(read("url;username;password\none.test;ann;pw\n").logins[0].url, "https://one.test");
        let wide: Vec<u8> = [0xff, 0xfe].into_iter().chain("url,username,password\none.test,ann,pü\n".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        assert_eq!(&passwords_from_file(&wide, "x").unwrap().logins[0].password[..], "pü");
    }
}
