//! Just enough of SQLite to read another browser's files, from the copy the system has:
//! Windows comes with one, and on Linux the web engine brings it. It is loaded when an
//! import needs it, not when WolfLite starts.

use std::ffi::{c_char, c_int, c_void, CStr, CString};
use std::path::Path;
use std::ptr::null_mut;
use std::sync::OnceLock;

type Handle = *mut c_void;

/// The functions used, by their names in SQLite.
macro_rules! functions {
    ($($name:ident: fn($($arg:ty),*) -> $ret:ty;)*) => {
        #[allow(non_snake_case, dead_code)] // (one is only for the tests)
        struct Sqlite { $($name: unsafe extern "C" fn($($arg),*) -> $ret),* }
        impl Sqlite {
            unsafe fn load(lib: Handle) -> Option<Self> {
                $(
                    let f = system::function(lib, concat!(stringify!($name), "\0"))?;
                    let $name = std::mem::transmute::<Handle, unsafe extern "C" fn($($arg),*) -> $ret>(f);
                )*
                Some(Sqlite { $($name),* })
            }
        }
    };
}
functions! {
    sqlite3_open_v2: fn(*const c_char, *mut Handle, c_int, *const c_char) -> c_int;
    sqlite3_close: fn(Handle) -> c_int;
    sqlite3_exec: fn(Handle, *const c_char, *const c_void, *const c_void, *const c_void) -> c_int;
    sqlite3_errmsg: fn(Handle) -> *const c_char;
    sqlite3_prepare_v2: fn(Handle, *const c_char, c_int, *mut Handle, *mut *const c_char) -> c_int;
    sqlite3_bind_int64: fn(Handle, c_int, i64) -> c_int;
    sqlite3_step: fn(Handle) -> c_int;
    sqlite3_finalize: fn(Handle) -> c_int;
    sqlite3_column_int64: fn(Handle, c_int) -> i64;
    sqlite3_column_blob: fn(Handle, c_int) -> *const u8;
    sqlite3_column_bytes: fn(Handle, c_int) -> c_int;
    sqlite3_column_text: fn(Handle, c_int) -> *const c_char;
}

#[cfg(windows)]
mod system {
    use super::*;
    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryExA(name: *const c_char, file: Handle, flags: u32) -> Handle;
        fn GetProcAddress(lib: Handle, name: *const c_char) -> Handle;
    }
    /// From Windows' own folder only.
    pub unsafe fn library() -> Handle {
        const SEARCH_SYSTEM32: u32 = 0x800;
        LoadLibraryExA(c"winsqlite3.dll".as_ptr(), null_mut(), SEARCH_SYSTEM32)
    }
    pub unsafe fn function(lib: Handle, name: &str) -> Option<Handle> {
        Some(GetProcAddress(lib, name.as_ptr().cast())).filter(|f| !f.is_null())
    }
}

#[cfg(not(windows))]
mod system {
    use super::*;
    extern "C" {
        fn dlopen(name: *const c_char, flags: c_int) -> Handle;
        fn dlsym(lib: Handle, name: *const c_char) -> Handle;
    }
    pub unsafe fn library() -> Handle {
        const NOW: c_int = 2;
        dlopen(if cfg!(target_os = "macos") { c"libsqlite3.dylib" } else { c"libsqlite3.so.0" }.as_ptr(), NOW)
    }
    pub unsafe fn function(lib: Handle, name: &str) -> Option<Handle> {
        Some(dlsym(lib, name.as_ptr().cast())).filter(|f| !f.is_null())
    }
}

fn sqlite() -> Result<&'static Sqlite, String> {
    static S: OnceLock<Option<Sqlite>> = OnceLock::new();
    S.get_or_init(|| unsafe {
        let lib = system::library();
        if lib.is_null() { None } else { Sqlite::load(lib) }
    })
    .as_ref()
    .ok_or_else(|| "this computer has no SQLite, which the other browser's files need".into())
}

const ROW: c_int = 100;
const DONE: c_int = 101;

/// An open database file.
pub struct Db {
    db: Handle,
    s: &'static Sqlite,
}

impl Db {
    /// `make`: the file may be written to, and is made if there is none.
    pub fn open(file: &Path, make: bool) -> Result<Db, String> {
        const READ_ONLY: c_int = 1;
        const READ_WRITE_CREATE: c_int = 2 | 4;
        let s = sqlite()?;
        let name = CString::new(file.to_string_lossy().into_owned()).map_err(|e| e.to_string())?;
        let mut db = Db { db: null_mut(), s };
        // (SQLite wants it closed even if it couldn't be opened.)
        match unsafe { (s.sqlite3_open_v2)(name.as_ptr(), &mut db.db, if make { READ_WRITE_CREATE } else { READ_ONLY }, std::ptr::null()) } {
            0 => Ok(db),
            _ => Err(db.error()),
        }
    }

    fn error(&self) -> String {
        if self.db.is_null() {
            return "out of memory".into();
        }
        unsafe { CStr::from_ptr((self.s.sqlite3_errmsg)(self.db)) }.to_string_lossy().into_owned()
    }

    #[cfg(test)]
    pub fn run(&self, sql: &str) {
        let sql = CString::new(sql).unwrap();
        let done = unsafe { (self.s.sqlite3_exec)(self.db, sql.as_ptr(), std::ptr::null(), std::ptr::null(), std::ptr::null()) };
        assert_eq!(done, 0, "{}", self.error());
    }

    /// What `read` makes of each row; `number` is ?1 in the question. A row it can't use
    /// (None) is left out.
    pub fn rows<T>(&self, sql: &str, number: Option<i64>, mut read: impl FnMut(&Row) -> Option<T>) -> Result<Vec<T>, String> {
        let sql = CString::new(sql).map_err(|e| e.to_string())?;
        let mut row = Row { question: null_mut(), s: self.s };
        unsafe {
            if (self.s.sqlite3_prepare_v2)(self.db, sql.as_ptr(), -1, &mut row.question, null_mut()) != 0 {
                return Err(self.error());
            }
            if let Some(n) = number {
                (self.s.sqlite3_bind_int64)(row.question, 1, n);
            }
            let mut out = Vec::new();
            loop {
                match (self.s.sqlite3_step)(row.question) {
                    ROW => out.extend(read(&row)),
                    DONE => return Ok(out),
                    _ => return Err(self.error()),
                }
            }
        }
    }
}

impl Drop for Db {
    fn drop(&mut self) {
        unsafe { (self.s.sqlite3_close)(self.db) };
    }
}

pub struct Row {
    question: Handle,
    s: &'static Sqlite,
}

impl Row {
    pub fn int(&self, column: c_int) -> i64 {
        unsafe { (self.s.sqlite3_column_int64)(self.question, column) }
    }
    /// The bytes as they are; empty if there is nothing there.
    pub fn bytes(&self, column: c_int) -> Vec<u8> {
        unsafe {
            let b = (self.s.sqlite3_column_blob)(self.question, column);
            let n = (self.s.sqlite3_column_bytes)(self.question, column);
            if b.is_null() || n <= 0 { vec![] } else { std::slice::from_raw_parts(b, n as usize).to_vec() }
        }
    }
    /// None if there is nothing there.
    pub fn text(&self, column: c_int) -> Option<String> {
        unsafe {
            let t = (self.s.sqlite3_column_text)(self.question, column);
            (!t.is_null()).then(|| CStr::from_ptr(t).to_string_lossy().into_owned())
        }
    }
}

impl Drop for Row {
    fn drop(&mut self) {
        unsafe { (self.s.sqlite3_finalize)(self.question) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_systems_sqlite_answers_and_says_what_is_wrong() {
        let f = std::env::temp_dir().join(format!("wl-sqlite-{} ü.db", std::process::id()));
        let _ = std::fs::remove_file(&f);
        assert!(Db::open(&f, false).is_err(), "nothing there to read");
        let db = Db::open(&f, true).unwrap();
        db.run("CREATE TABLE t(a INTEGER, b TEXT); INSERT INTO t VALUES (1, 'eins'), (2, NULL), (3, 'drei ü')");
        let all = db.rows("SELECT b, a FROM t ORDER BY a", None, |r| Some((r.int(1), r.text(0)))).unwrap();
        assert_eq!(all, [(1, Some("eins".into())), (2, None), (3, Some("drei ü".into()))]);
        assert_eq!(db.rows("SELECT b FROM t ORDER BY a LIMIT ?1", Some(2), |r| r.text(0)).unwrap(), ["eins"]);
        assert!(db.rows("SELECT nothing FROM t", None, |r| r.text(0)).unwrap_err().contains("nothing"));
        drop(db);
        assert_eq!(Db::open(&f, false).unwrap().rows("SELECT count(*) FROM t", None, |r| Some(r.int(0))).unwrap(), [3]);
        std::fs::remove_file(f).unwrap();
    }
}
