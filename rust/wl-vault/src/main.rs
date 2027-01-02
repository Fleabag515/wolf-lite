//! `litewolf-vault`: keeps the password vaults of everybody on this computer, as a system
//! account of its own, so that no other program gets at them. systemd starts it when LiteWolf
//! asks for it (packaging/linux/litewolf-vault.socket). See docs/PASSWORDS.md.

#[cfg(target_os = "linux")]
#[path = "service.rs"]
mod service;

#[cfg(target_os = "linux")]
fn main() -> std::process::ExitCode {
    service::main()
}

#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("litewolf-vault is for Linux only");
    std::process::exit(1);
}
