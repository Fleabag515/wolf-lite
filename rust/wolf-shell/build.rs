//! Embeds the app icon in the Windows executable (Explorer, taskbar, Alt-Tab, Start).
//! The resource file is written here straight from assets/litewolf.ico, so no
//! resource compiler (rc.exe, windres) is needed: the MSVC linker takes a .res file
//! as an input. The icon group is resource 1, which the window also loads at runtime.
use std::{env, fs, path::PathBuf};

#[path = "../pack.rs"]
mod pack;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const LANG_EN_US: u16 = 0x0409;

fn main() {
    pack::pack(&["assets/defense.js", "assets/clicks.js", "assets/dim.js", "assets/youtube.js", "assets/stores.js", "assets/addon-window.js", "assets/addon-api.js", "assets/icon.js", "assets/login.js"]);
    println!("cargo:rerun-if-changed=assets/litewolf.ico");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        println!("cargo:warning=the app icon is only embedded when building with the MSVC toolchain");
        return;
    }
    let ico = fs::read("assets/litewolf.ico").expect("read assets/litewolf.ico");
    let res = ico_to_res(&ico).expect("assets/litewolf.ico is not a valid .ico file");
    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("litewolf.res");
    fs::write(&out, res).expect("write litewolf.res");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

/// One entry of a .res file: a fixed 32-byte header (numeric type and name), then the data.
fn resource(out: &mut Vec<u8>, typ: u16, name: u16, flags: u16, data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_le_bytes()); // DataSize
    out.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    out.extend_from_slice(&[0xFF, 0xFF]);
    out.extend_from_slice(&typ.to_le_bytes());
    out.extend_from_slice(&[0xFF, 0xFF]);
    out.extend_from_slice(&name.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&flags.to_le_bytes()); // MemoryFlags
    out.extend_from_slice(&LANG_EN_US.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);
    while out.len() % 4 != 0 {
        out.push(0);
    }
}

fn ico_to_res(ico: &[u8]) -> Option<Vec<u8>> {
    let u16_at = |i: usize| Some(u16::from_le_bytes(ico.get(i..i + 2)?.try_into().ok()?));
    let u32_at = |i: usize| Some(u32::from_le_bytes(ico.get(i..i + 4)?.try_into().ok()?));
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return None;
    }
    let count = u16_at(4)? as usize;
    // A .res file starts with an empty entry.
    let mut out = vec![0, 0, 0, 0, 32, 0, 0, 0, 0xFF, 0xFF, 0, 0, 0xFF, 0xFF, 0, 0];
    out.extend_from_slice(&[0; 16]);
    let mut group = Vec::new();
    group.extend_from_slice(&0u16.to_le_bytes());
    group.extend_from_slice(&1u16.to_le_bytes());
    group.extend_from_slice(&(count as u16).to_le_bytes());
    for i in 0..count {
        let e = 6 + 16 * i;
        let size = u32_at(e + 8)? as usize;
        let offset = u32_at(e + 12)? as usize;
        let image = ico.get(offset..offset + size)?;
        let id = (i + 1) as u16;
        resource(&mut out, RT_ICON, id, 0x1010, image);
        group.extend_from_slice(ico.get(e..e + 8)?); // width, height, colors, reserved, planes, bit count
        group.extend_from_slice(&(size as u32).to_le_bytes());
        group.extend_from_slice(&id.to_le_bytes());
    }
    resource(&mut out, RT_GROUP_ICON, 1, 0x1030, &group);
    Some(out)
}
