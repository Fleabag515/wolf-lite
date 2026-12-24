//! Where add-ons come from: Mozilla's catalogue (its public API) and, for add-ons only
//! made for Chrome, the Chrome Web Store's download address.
//!
//! Nothing is asked until you open the Add-ons page or add something, and no request says
//! who is asking. A Firefox package must match the checksum in Mozilla's catalogue; a
//! Chrome one must be signed with the key its id is made from.

use std::io::Read;
use std::time::Duration;

use serde_json::Value;
use sha2::{Digest, Sha256};

const MOZILLA: &str = "https://addons.mozilla.org/api/v5/addons";
const CHROME: &str = "https://clients2.google.com/service/update2/crx";
const MAX_PACKAGE: u64 = 120 * 1024 * 1024;

/// Well-known add-ons that were tried in WolfLite, offered before you search for anything.
pub const PICKS: &[&str] = &[
    "uBlock0@raymondhill.net",
    "addon@darkreader.org",
    "{446900e4-71c2-419f-a6a7-df9c091e268b}", // Bitwarden
    "{762f9885-5a13-4abd-9c77-433dcd38b8fd}", // Return YouTube Dislike
    "{aecec67f-0d10-4fa7-b7c7-609a2db280cf}", // Violentmonkey
    "{7a7a4a92-a2a0-41d1-9fd7-1e92480d612d}", // Stylus
    "{74145f27-f039-47ce-a470-a662b129930a}", // ClearURLs
    "idcac-pub@guus.ninja",                   // I still don't care about cookies
];

#[derive(Debug, Clone, serde::Serialize)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub by: String,
    pub users: u64,
    pub rating: f64,
    pub icon: String,
}

/// A package, and what the catalogue says about it.
pub struct Package {
    /// Its folder name in WolfLite's data, and its name in requests.
    pub key: String,
    pub guid: String,
    pub zip: Vec<u8>,
    /// Chrome only: the public key its id comes from.
    pub public_key: Option<Vec<u8>>,
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        // The older kind of address first: where the newer kind (IPv6) is offered but goes
        // nowhere, every request would wait for it to time out.
        .resolver(|host: &str| {
            let mut all: Vec<std::net::SocketAddr> = std::net::ToSocketAddrs::to_socket_addrs(host)?.collect();
            all.sort_by_key(|a| a.is_ipv6());
            Ok(all)
        })
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(30))
        .user_agent("WolfLite")
        .build()
}

fn encode(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn catalogue(path: &str) -> Result<Value, String> {
    let r = agent().get(&format!("{MOZILLA}{path}")).call().map_err(|e| match e {
        ureq::Error::Status(404, _) => "Mozilla's catalogue doesn't have that add-on".to_string(),
        ureq::Error::Status(429, _) => "Mozilla's catalogue is busy. Try again in a minute".into(),
        ureq::Error::Status(c, _) => format!("Mozilla's catalogue answered with error {c}"),
        ureq::Error::Transport(_) => "couldn't reach Mozilla's catalogue. Check your internet connection".into(),
    })?;
    let mut text = String::new();
    r.into_reader().take(8 * 1024 * 1024).read_to_string(&mut text).map_err(|e| e.to_string())?;
    serde_json::from_str(&text).map_err(|_| "Mozilla's catalogue sent something unreadable".to_string())
}

/// A text the catalogue gives per language.
fn text(v: &Value) -> String {
    let t = v.as_str().or_else(|| v["en-US"].as_str()).or_else(|| v.as_object()?.values().find_map(Value::as_str)).unwrap_or("");
    crate::clean_text(t, 300)
}

fn found(v: &Value) -> Option<Found> {
    (v["type"] == "extension").then(|| Found {
        id: format!("firefox:{}", v["slug"].as_str().unwrap_or("")),
        name: text(&v["name"]),
        summary: text(&v["summary"]),
        by: text(&v["authors"][0]["name"]),
        users: v["average_daily_users"].as_u64().unwrap_or(0),
        rating: v["ratings"]["average"].as_f64().unwrap_or(0.0),
        icon: v["icon_url"].as_str().filter(|u| u.starts_with("https://addons.mozilla.org/")).unwrap_or("").to_string(),
    })
}

pub fn search(q: &str) -> Result<Vec<Found>, String> {
    let v = catalogue(&format!("/search/?app=firefox&type=extension&lang=en-US&page_size=20&q={}", encode(q)))?;
    Ok(v["results"].as_array().into_iter().flatten().filter_map(found).collect())
}

/// Several add-ons at once, by the ids their makers gave them, in that order.
fn by_guid(guids: &[&str]) -> Result<Vec<Value>, String> {
    let v = catalogue(&format!("/search/?app=firefox&lang=en-US&page_size=50&guid={}", guids.iter().map(|g| encode(g)).collect::<Vec<_>>().join(",")))?;
    let all: Vec<Value> = v["results"].as_array().cloned().unwrap_or_default();
    Ok(guids.iter().filter_map(|g| all.iter().find(|v| v["guid"] == *g).cloned()).collect())
}

pub fn picks() -> Result<Vec<Found>, String> {
    Ok(by_guid(PICKS)?.iter().filter_map(found).collect())
}

/// (guid, id to `fetch` it by, version) of the newest version of each of these.
pub fn newest(guids: &[&str]) -> Result<Vec<(String, String, String)>, String> {
    let s = |v: &Value| v.as_str().unwrap_or("").to_string();
    Ok(by_guid(guids)?.iter().map(|v| (s(&v["guid"]), format!("firefox:{}", s(&v["slug"])), s(&v["current_version"]["version"]))).collect())
}

/// The same for extensions from the Chrome Web Store, by their ids.
pub fn newest_chrome(ids: &[&str]) -> Result<Vec<(String, String, String)>, String> {
    let each: String = ids.iter().map(|id| format!("&x=id%3D{id}%26uc")).collect();
    let xml = download(&format!("{CHROME}?response=updatecheck&prodversion=150.0.0.0&acceptformat=crx3{each}"))?;
    Ok(chrome_versions(&String::from_utf8_lossy(&xml)))
}

/// Its answer: <app appid="..." ...><updatecheck ... version="1.2" .../></app> for each.
fn chrome_versions(xml: &str) -> Vec<(String, String, String)> {
    let value = |part: &str, name: &str| -> Option<String> {
        let rest = part.split_once(&format!(" {name}="))?.1;
        let quote = rest.chars().next().filter(|c| "\"'".contains(*c))?;
        rest[1..].split_once(quote).map(|(v, _)| v.to_string())
    };
    xml.split("<app ")
        .skip(1)
        .filter_map(|app| {
            let (head, check) = app.split_once("<updatecheck")?;
            let id = value(&format!(" {head}"), "appid").filter(|id| parse_id(&format!("chrome:{id}")).is_some())?;
            Some((id.clone(), format!("chrome:{id}"), value(check.split('>').next()?, "version")?))
        })
        .collect()
}

fn download(url: &str) -> Result<Vec<u8>, String> {
    let r = agent().get(url).call().map_err(|e| match e {
        ureq::Error::Status(c, _) => format!("the download failed (error {c})"),
        ureq::Error::Transport(_) => "the download failed. Check your internet connection".to_string(),
    })?;
    let mut out = Vec::new();
    r.into_reader().take(MAX_PACKAGE + 1).read_to_end(&mut out).map_err(|_| "the download was cut off. Try again".to_string())?;
    if out.len() as u64 > MAX_PACKAGE {
        return Err("it is too big".into());
    }
    Ok(out)
}

/// `firefox:<name in the catalogue>` or `chrome:<32 letters>`: what links to an add-on become.
pub fn parse_id(id: &str) -> Option<(&str, &str)> {
    let (from, name) = id.split_once(':')?;
    let ok = match from {
        "firefox" => !name.is_empty() && name.len() <= 100 && name.chars().all(|c| c.is_alphanumeric() || "-_.~@{}+".contains(c)) && !name.starts_with('.'),
        "chrome" => name.len() == 32 && name.bytes().all(|b| (b'a'..=b'p').contains(&b)),
        _ => false,
    };
    ok.then_some((from, name))
}

const NOT_THERE: &str = "the Chrome Web Store doesn't have it, or not for this kind of browser";

pub fn fetch(id: &str) -> Result<Package, String> {
    match parse_id(id).ok_or("that isn't an add-on")? {
        ("firefox", slug) => {
            let v = catalogue(&format!("/addon/{}/?app=firefox&lang=en-US", encode(slug)))?;
            let file = &v["current_version"]["file"];
            let url = file["url"].as_str().filter(|u| u.starts_with("https://addons.mozilla.org/")).ok_or("Mozilla's catalogue has no download for it")?;
            let want = file["hash"].as_str().and_then(|h| h.strip_prefix("sha256:")).ok_or("Mozilla's catalogue has no checksum for it")?;
            let zip = download(url)?;
            if !wl_update::hex(&Sha256::digest(&zip)).eq_ignore_ascii_case(want) {
                return Err("the download doesn't match Mozilla's checksum, so it wasn't used. Try again".into());
            }
            let key = format!("ff-{}", v["id"].as_u64().ok_or("Mozilla's catalogue sent something unreadable")?);
            Ok(Package { key, guid: v["guid"].as_str().unwrap_or("").to_string(), zip, public_key: None })
        }
        (_, letters) => {
            let crx = download(&format!(
                "{CHROME}?response=redirect&prodversion=150.0.0.0&acceptformat=crx3&x=id%3D{letters}%26installsource%3Dondemand%26uc"
            ))
            .map_err(|e| if e.contains("404") { NOT_THERE.to_string() } else { e })?;
            if crx.is_empty() {
                return Err(NOT_THERE.into());
            }
            let (public_key, zip) = open_crx(&crx, letters)?;
            Ok(Package { key: format!("cw-{letters}"), guid: letters.to_string(), zip: zip.to_vec(), public_key: Some(public_key) })
        }
    }
}

/// The fields of a protobuf message that hold bytes: (number, content).
fn fields(mut b: &[u8]) -> Option<Vec<(u64, &[u8])>> {
    fn varint(b: &mut &[u8]) -> Option<u64> {
        let (mut v, mut shift) = (0u64, 0);
        loop {
            let (first, rest) = b.split_first()?;
            *b = rest;
            v |= u64::from(first & 0x7f).checked_shl(shift)?;
            if first & 0x80 == 0 {
                return Some(v);
            }
            shift += 7;
        }
    }
    let mut out = Vec::new();
    while !b.is_empty() {
        let tag = varint(&mut b)?;
        match tag & 7 {
            0 => drop(varint(&mut b)?),
            2 => {
                let n = usize::try_from(varint(&mut b)?).ok()?;
                out.push((tag >> 3, b.get(..n)?));
                b = &b[n..];
            }
            _ => return None,
        }
    }
    Some(out)
}

/// An extension's id: the first half of its public key's checksum, spelled with a to p.
fn id_of(public_key: &[u8]) -> String {
    Sha256::digest(public_key)[..16].iter().flat_map(|b| [b >> 4, b & 15]).map(|n| (b'a' + n) as char).collect()
}

/// A .crx file: a header with the maker's signature over what follows, then a .zip.
fn open_crx<'a>(crx: &'a [u8], id: &str) -> Result<(Vec<u8>, &'a [u8]), String> {
    let bad = || "the file from the Chrome Web Store is damaged".to_string();
    let word = |at: usize| crx.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().unwrap()) as usize);
    if crx.get(..4) != Some(b"Cr24") || word(4) != Some(3) {
        return Err(bad());
    }
    let header = word(8).and_then(|n| crx.get(12..12usize.checked_add(n)?)).ok_or_else(bad)?;
    let zip = &crx[12 + header.len()..];
    let top = fields(header).ok_or_else(bad)?;
    let signed = top.iter().find(|(n, _)| *n == 10_000).map(|(_, b)| *b).ok_or_else(bad)?;
    let message = [b"CRX3 SignedData\0".as_slice(), &(signed.len() as u32).to_le_bytes(), signed, zip].concat();
    for (_, proof) in top.iter().filter(|(n, _)| *n == 2) {
        let part = fields(proof).ok_or_else(bad)?;
        let get = |k| part.iter().find(|(n, _)| *n == k).map(|(_, b)| *b);
        let (Some(key), Some(signature)) = (get(1), get(2)) else { continue };
        if id_of(key) != id {
            continue; // the store's own signature
        }
        // (some of the oldest extensions still have 1024-bit keys)
        let raw = rsa_key(key).ok_or_else(bad)?;
        return ring::signature::UnparsedPublicKey::new(&ring::signature::RSA_PKCS1_1024_8192_SHA256_FOR_LEGACY_USE_ONLY, raw)
            .verify(&message, signature)
            .map(|()| (key.to_vec(), zip))
            .map_err(|_| "the file from the Chrome Web Store isn't signed by its maker, so it wasn't used".to_string());
    }
    Err("the Chrome Web Store sent a different add-on, so it wasn't used".into())
}

/// The RSA key inside a SubjectPublicKeyInfo structure: its last part, a BIT STRING.
fn rsa_key(spki: &[u8]) -> Option<&[u8]> {
    fn part(b: &[u8]) -> Option<(u8, &[u8], &[u8])> {
        let (tag, first) = (*b.first()?, *b.get(1)? as usize);
        let (len, at) = if first < 0x80 { (first, 2) } else {
            let n = first & 0x7f;
            (b.get(2..2 + n).filter(|_| n <= 4)?.iter().fold(0, |a, x| a << 8 | *x as usize), 2 + n)
        };
        Some((tag, b.get(at..at.checked_add(len)?)?, &b[at + len..]))
    }
    let (_, inner, _) = part(spki).filter(|p| p.0 == 0x30)?;
    let (_, _, rest) = part(inner)?; // the kind of key
    let (_, bits, _) = part(rest).filter(|p| p.0 == 3)?;
    bits.split_first().filter(|(unused, _)| **unused == 0).map(|(_, key)| key)
}

pub fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    b.chunks(3)
        .flat_map(|c| {
            let n = (c[0] as u32) << 16 | (*c.get(1).unwrap_or(&0) as u32) << 8 | *c.get(2).unwrap_or(&0) as u32;
            (0..4).map(move |i| if i <= c.len() { A[(n >> (18 - 6 * i)) as usize & 63] as char } else { '=' })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_proper_ids_are_fetched() {
        for good in ["firefox:ublock-origin", "firefox:7tv", "firefox:adblock-für-youtube", "chrome:cjpalhdlnbpafiamejdnhcphjbkeiagm"] {
            assert!(parse_id(good).is_some(), "{good}");
        }
        for bad in ["", "firefox:", "firefox:a/b", "firefox:../x", "firefox:a?b", "chrome:short", "chrome:zjpalhdlnbpafiamejdnhcphjbkeiagm", "file:x", "ublock-origin"] {
            assert!(parse_id(bad).is_none(), "{bad}");
        }
        assert_eq!(encode("dark reader/ü"), "dark%20reader%2F%C3%BC");
    }

    #[test]
    fn catalogue_entries_are_read_in_any_language() {
        let v = serde_json::json!({ "type": "extension", "slug": "x", "name": { "de": "Name" }, "summary": { "en-US": "Sum\nmary", "de": "Z" }, "authors": [{ "name": "Ann" }],
            "average_daily_users": 5, "ratings": { "average": 4.5 }, "icon_url": "https://evil.example/i.png" });
        let f = found(&v).unwrap();
        assert_eq!((f.id.as_str(), f.name.as_str(), f.summary.as_str(), f.by.as_str(), f.icon.as_str()), ("firefox:x", "Name", "Summary", "Ann", ""));
        assert!(found(&serde_json::json!({ "type": "statictheme" })).is_none());
    }

    #[test]
    fn the_chrome_web_stores_versions_are_read() {
        let (a, b) = ("ddkjiahejlhfcafbddmgiahcphecmpfh", "dhdgffkkebhmkfjojejmpbldmpobfkfo");
        let xml = format!(r#"<?xml version="1.0"?><gupdate protocol="2.0"><app appid="{a}" cohort="1:" status="ok"><updatecheck codebase="https://x/a.crx" hash_sha256="0" version="2026.1" status="ok"/></app><app appid="{b}" status="ok"><updatecheck status="noupdate"/></app></gupdate>"#);
        assert_eq!(chrome_versions(&xml), [(a.to_string(), format!("chrome:{a}"), "2026.1".to_string())]);
        assert!(chrome_versions("<app appid='x'>").is_empty() && chrome_versions("").is_empty());
    }

    #[test]
    fn base64_matches_the_standard() {
        for (a, b) in [("", ""), ("f", "Zg=="), ("fo", "Zm8="), ("foo", "Zm9v"), ("foobar", "Zm9vYmFy")] {
            assert_eq!(base64(a.as_bytes()), b);
        }
    }

    #[test]
    fn a_crx_that_is_damaged_or_someone_elses_is_refused() {
        let field = |n: u64, b: &[u8]| {
            let mut out = Vec::new();
            for mut v in [n << 3 | 2, b.len() as u64] {
                while v > 127 {
                    out.push(v as u8 | 128);
                    v >>= 7;
                }
                out.push(v as u8);
            }
            out.extend(b);
            out
        };
        let key = b"not a real key";
        let proof = [field(1, key), field(2, b"nonsense")].concat();
        let header = [field(2, &proof), field(10_000, &field(1, &[0; 16]))].concat();
        let crx = [b"Cr24".as_slice(), &3u32.to_le_bytes(), &(header.len() as u32).to_le_bytes(), &header, b"PK"].concat();
        assert!(open_crx(&crx, &"a".repeat(32)).unwrap_err().contains("different add-on"));
        assert!(open_crx(&crx, &id_of(key)).unwrap_err().contains("damaged"), "its key isn't one");
        for cut in [0, 4, 11, 20, header.len()] {
            assert!(open_crx(&crx[..cut], &id_of(key)).is_err());
        }
        assert_eq!(id_of(key).len(), 32);
        assert!(parse_id(&format!("chrome:{}", id_of(key))).is_some());
    }
}
