//! Tries the vault by hand: `cargo run -p wl-vault --example client`. It uses the service if the
//! .deb is installed, otherwise a folder in the temporary files. Use made-up passwords: what you
//! type is shown.

use std::io::{BufRead, Write};
use wl_vault::*;

fn main() -> Result<(), Error> {
    let vault = Vault::open(&std::env::temp_dir().join("wolflite-vault-example"))?;
    println!("{:?}", vault.status()?);
    println!("create MASTER | unlock MASTER | recover NEW-MASTER KEY | lock | add URL USER | list | site URL | show ID | fill ID URL | quit");
    let mut line = String::new();
    loop {
        print!("> ");
        std::io::stdout().flush()?;
        line.clear();
        if std::io::stdin().lock().read_line(&mut line)? == 0 {
            return Ok(());
        }
        let words: Vec<&str> = line.split_whitespace().collect();
        if words == ["quit"] {
            return Ok(());
        }
        match run(&vault, &words) {
            Ok(answer) => println!("{answer}"),
            Err(e) => println!("no: {e}"),
        }
    }
}

fn run(vault: &Vault, words: &[&str]) -> Result<String, Error> {
    Ok(match *words {
        ["create", master] => format!("recovery key: {}", vault.create(&Secret::new(master))?.expose()),
        ["unlock", master] => format!("{:?}", vault.unlock(&Secret::new(master))?),
        ["recover", master, key] => {
            format!("{:?}", vault.unlock_with_recovery(&Secret::new(key), &Secret::new(master))?)
        }
        ["lock"] => format!("{:?}", vault.lock()?),
        ["add", url, username] => {
            let password = generate(20, Kinds::default())?;
            vault.add(Login { urls: vec![url.into()], username: username.into(), password, ..Login::default() })?
        }
        ["list"] => format!("{:#?}", vault.list("")?),
        ["site", url] => format!("{:#?}", vault.for_site(url)?),
        ["show", id] => vault.reveal(id, Purpose::Show)?.expose().to_owned(),
        ["fill", id, url] => {
            vault.reveal(id, Purpose::Fill { origin: url.into(), other_host_ok: false })?.expose().to_owned()
        }
        _ => "?".into(),
    })
}
