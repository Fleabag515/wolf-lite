//! The key a Chromium browser keeps in the desktop's keyring (GNOME, Cinnamon, …), through
//! libsecret, which the web engine brings along. Loaded only when it is needed.

use crate::passwords::{NeedsHelp, Secret};

#[cfg(not(target_os = "linux"))]
pub fn secrets(_: &[&str]) -> Result<Vec<Secret>, NeedsHelp> {
    Ok(vec![])
}

/// What the keyring has under the first of these names that is there. The system asks the user
/// to unlock it if need be, and this waits for the answer.
#[cfg(target_os = "linux")]
pub fn secrets(applications: &[&str]) -> Result<Vec<Secret>, NeedsHelp> {
    for a in applications {
        let found = libsecret::search(a)?;
        if !found.is_empty() {
            return Ok(found);
        }
    }
    Ok(vec![])
}

#[cfg(target_os = "linux")]
mod libsecret {
    use super::*;
    use std::ffi::{c_char, c_int, c_void, CString};
    use std::ptr::{null, null_mut};

    type P = *mut c_void;
    extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> P;
        fn dlsym(lib: P, name: *const c_char) -> P;
    }

    #[repr(C)]
    struct List {
        data: P,
        next: *mut List,
        prev: *mut List,
    }
    macro_rules! get {
        ($lib:expr, $name:literal as $t:ty) => {{
            let f = dlsym($lib, $name.as_ptr());
            if f.is_null() {
                return Ok(vec![]);
            }
            std::mem::transmute::<P, $t>(f)
        }};
    }

    pub fn search(application: &str) -> Result<Vec<Secret>, NeedsHelp> {
        const NOW: c_int = 2;
        const ALL_UNLOCK_LOAD: c_int = 1 << 1 | 1 << 2 | 1 << 3;
        let Ok(value) = CString::new(application) else { return Ok(vec![]) };
        // (glib's functions are found through it too)
        unsafe {
            let lib = dlopen(c"libsecret-1.so.0".as_ptr(), NOW);
            if lib.is_null() {
                return Ok(vec![]);
            }
            let table_new = get!(lib, c"g_hash_table_new" as unsafe extern "C" fn(P, P) -> P);
            let insert = get!(lib, c"g_hash_table_insert" as unsafe extern "C" fn(P, *const c_char, *const c_char) -> c_int);
            let table_done = get!(lib, c"g_hash_table_unref" as unsafe extern "C" fn(P));
            let list_done = get!(lib, c"g_list_free" as unsafe extern "C" fn(*mut List));
            let object_done = get!(lib, c"g_object_unref" as unsafe extern "C" fn(P));
            let error_done = get!(lib, c"g_error_free" as unsafe extern "C" fn(P));
            let find = get!(lib, c"secret_service_search_sync" as unsafe extern "C" fn(P, *const c_void, P, c_int, P, *mut P) -> *mut List);
            let locked = get!(lib, c"secret_item_get_locked" as unsafe extern "C" fn(P) -> c_int);
            let secret = get!(lib, c"secret_item_get_secret" as unsafe extern "C" fn(P) -> P);
            let bytes = get!(lib, c"secret_value_get" as unsafe extern "C" fn(P, *mut usize) -> *const u8);
            let secret_done = get!(lib, c"secret_value_unref" as unsafe extern "C" fn(P));

            let table = table_new(dlsym(lib, c"g_str_hash".as_ptr()), dlsym(lib, c"g_str_equal".as_ptr()));
            insert(table, c"application".as_ptr(), value.as_ptr());
            let mut error: P = null_mut();
            let found = find(null_mut(), null(), table, ALL_UNLOCK_LOAD, null_mut(), &mut error);
            table_done(table);
            if !error.is_null() {
                // No keyring is running, as on KDE, where the browser uses KDE's own wallet.
                error_done(error);
                return Ok(vec![]);
            }
            let (mut out, mut closed, mut at) = (vec![], false, found);
            while let Some(item) = at.as_ref() {
                closed |= locked(item.data) != 0;
                let value = secret(item.data);
                if !value.is_null() {
                    let mut len = 0;
                    let p = bytes(value, &mut len);
                    if !p.is_null() {
                        out.extend(std::str::from_utf8(std::slice::from_raw_parts(p, len)).ok().map(Secret::from));
                    }
                    secret_done(value);
                }
                object_done(item.data);
                at = item.next;
            }
            list_done(found);
            if out.is_empty() && closed { Err(NeedsHelp::KeyringLocked) } else { Ok(out) }
        }
    }
}
