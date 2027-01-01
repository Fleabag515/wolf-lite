# Passwords

WolfLite keeps passwords in an encrypted vault on your computer. There is no account, no outside
service and nothing to pay. The code is in `rust/wl-vault`.

## Two ways of keeping them

| | **With the service** | **Without it** |
|---|---|---|
| Where | Linux, installed from the .deb | Windows, macOS, and Linux from the .tar.gz |
| Who has the file | a system account of its own, `wolflite-vault` | your account |
| Other programs of yours can copy the file | no | yes, but it is encrypted |
| Other programs of yours can read the memory of who opens it | no | on many systems yes, while it is unlocked |

The passwords page says which one you have. Without the service everything else is the same, but
the protection is **weaker**: a program that runs as you can take the vault file and the secret of
this computer that goes with it, guess master passwords elsewhere as fast as it can, and wait
until you unlock. On Windows the secret is encrypted for your Windows account, which helps against
a stolen disk and not against programs that run as you.

## What it protects against (with the service)

- **Somebody in your account, for example over SSH, or a program you started.** They can't read
  the vault file, the memory of the service, or the secret of this computer. They can ask the
  service, like WolfLite does, and hear that the vault is locked: being unlocked belongs to one
  connection, and another one needs the master password again. Wrong ones have to wait, up to a
  minute each, and a restart doesn't change that. The service also turns away logins from another
  computer where it can tell; that is an extra hurdle and can be got around.
- **Other people with an account on this computer.** Everybody gets at their own vault only.
- **A stolen disk or a copied vault file.** The file is encrypted, and the master password alone
  doesn't open it: the secret of this computer is needed too. Where there is a security chip
  (TPM) and systemd 250 or newer, that secret can't be read from the disk alone. Otherwise it can
  be by who has the whole disk, and then the master password is what protects you. Encrypt the
  disk as well.
- **Web pages that ask for what isn't theirs.** A password is filled in only on an encrypted page
  (https, or a page on your own computer) of the host it was saved for. Another host of the same
  site (`www.` and `login.`) needs your yes. `bank.com.evil.net`, names that look alike, another
  port, and somebody else's page on a shared address such as `github.io` get nothing. The service
  checks this itself.
- **A program that takes over an unlocked connection and wants everything at once.** There is no
  "give me all": passwords go out one by one, at most 30 a minute, and an export needs the master
  password.
- **Changes to the file.** Any changed byte is noticed, and a damaged file is never written over.

## What it does not protect against

- **Root**, or anybody who can become root, such as a program that learns your `sudo` password.
  Root can read everything on a computer.
- **A program in your own session that watches you or changes what you start.** On X11 (Linux
  Mint's usual desktop) every program can record all keys, your master password too. And a program
  that runs as you can put a changed WolfLite in the place of the real one in your menu, which then
  asks for your master password. No password manager on such a system can prevent this.
- **A program that reads WolfLite's own memory.** The master password goes through it when you
  type it, and so does each password you use. Ubuntu and Linux Mint don't let programs of the same
  user read each other's memory (`kernel.yama.ptrace_scope` is 1); Debian and others do.
- **The page that a password was filled into**, and every script on it. Once it is there, it is theirs.
- **Somebody at your computer while the vault is unlocked.** They can use it as you can.
- **A weak master password**, if somebody has the whole disk and no security chip was used, or
  has root, or if you have no service.
- **An old copy of the vault put back by root.** It opens with the master password it had then.
- The names of sites and usernames are encrypted in the file, but not the size of the file and
  when it was changed.

## The recovery key

It is shown once, when the vault is made. Write it down and keep it somewhere else than on this
computer. It opens the vault file without the master password and without the secret of this
computer, so whoever has it and the file has everything. You need it if

- you forgot the master password,
- this computer lost its secret (a new mainboard, a cleared security chip), or
- you take the vault file to another computer.

Without the master password and without the recovery key, nobody can open the vault. We can't either.

## Removing WolfLite

- `sudo apt remove wolflite-shell` **keeps** everybody's vaults. They are there again when
  WolfLite is installed again.
- `sudo apt purge wolflite-shell` **deletes the vaults of everybody on this computer**, and the
  secret of this computer. There is no way back. Export your passwords first.

An update stops the service, which locks the vault. Unlock it again; nothing is lost.

## For the curious

- **The file** (`/var/lib/wolflite-vault/<uid>/vault`, or `vault` in WolfLite's folder). The logins
  are one piece, encrypted with XChaCha20-Poly1305 under a random 256-bit key, with a new random
  nonce for every write. Everything else in the file is covered by the same seal.
- **That key** is in the file twice: wrapped under HKDF-SHA256 of Argon2id(master password) and
  the 256-bit secret of this computer, and wrapped under the 256-bit recovery key. Argon2id uses
  256 MiB, 3 rounds and 1 lane. A file that asks for less than 64 MiB or 2 rounds is refused.
- **Quantum computers.** There is no public-key cryptography in this, so there is nothing for one
  to break beyond halving the strength of 256-bit keys.
- **Writing.** A new file is written as a whole, and then takes the place of the old one, which
  stays as `vault.bak`. A new master password replaces that one too. Copies you made yourself
  still open with the old one.
- **The secret of this computer** is in `/var/lib/wolflite-vault-key`, which only root can open. Its
  name says how it is kept: `.tpm` (encrypted by the security chip and a key of the system,
  `systemd-creds`), `.host` (by that key alone) or `.key` (not encrypted; systemd older than 250,
  as in Ubuntu 22.04 and Linux Mint 21). `/usr/lib/wolflite/wolflite-vault --status` shows it as well.
- **The service** starts when WolfLite asks for it and ends a minute after the last one hung up.
  It has no network, no rights beyond its own folder, and none of its memory goes to the swap
  file or into crash dumps. See `packaging/linux/wolflite-vault.service`.
- **Starting over** without master password and recovery key: `sudo rm -r /var/lib/wolflite-vault/$(id -u)`.
- **Trying it by hand:** `cargo run -p wl-vault --example client`.
