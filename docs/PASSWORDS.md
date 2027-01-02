# Passwords

LiteWolf keeps passwords in an encrypted vault on your computer. There is no account, no outside
service and nothing to pay. The code is in `rust/wl-vault`.

## Two ways of keeping them

| | **With the service** | **Without it** |
|---|---|---|
| Where | Linux, installed from the .deb | Windows, macOS, and Linux from the .tar.gz |
| Who has the file | a system account of its own, `litewolf-vault` | your account |
| Other programs of yours can copy the file | no | yes, but it is encrypted |
| Other programs of yours can read the memory of who opens it | no | Linux: no. Windows and macOS: yes, while it is unlocked |

The passwords page says which one you have. Without the service everything else is the same, but
the protection is **weaker**: a program that runs as you can take the vault file and the secret of
this computer that goes with it, guess master passwords elsewhere as fast as it can, and wait
until you unlock. On Windows the secret is encrypted for your Windows account, which helps against
a stolen disk and not against programs that run as you.

## What it protects against (with the service)

- **Somebody in your account, for example over SSH, or a program you started.** They can't read
  the vault file, the memory of the service, or the secret of this computer. They can ask the
  service, like LiteWolf does, and hear that the vault is locked: being unlocked belongs to one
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
  that runs as you can put a changed LiteWolf in the place of the real one in your menu, which then
  asks for your master password. No password manager on such a system can prevent this.
- **A program that reads the web engine's memory.** The master password goes through the process
  of the toolbar or of the passwords page when you type it, and each password you fill in through
  that of its page. On Linux, LiteWolf hides the memory of its main process from your other programs,
  but not that of the engine's. Ubuntu and Linux Mint don't let programs of the same user read each
  other's memory (`kernel.yama.ptrace_scope` is 1); Debian and others do.
- **The page that a password was filled into**, and every script on it. Once it is there, it is theirs.
- **Somebody at your computer while the vault is unlocked.** They can use it as you can.
- **A weak master password**, if somebody has the whole disk and no security chip was used, or
  has root, or if you have no service.
- **An old copy of the vault put back by root.** It opens with the master password it had then.
- The names of sites and usernames are encrypted in the file, but not the size of the file and
  when it was changed.

## Filling in and saving

- **Nothing is filled in by itself.** You choose a login, in the list at the field or under the key in the toolbar. The
  web engine says which site the page is from, the vault checks that the login is for it, and the
  page is asked once more, in the same step that fills it, that it is still the same page. If it
  went elsewhere in between, nothing is filled in. Nor is it on a page that its server put in a
  sandbox (somebody's upload, say), though that has the address of the site.
- **The list at the field.** With the cursor in a field of a login, the logins you have for the site are right under it:
  click one, or take the arrow keys and Enter. What you type makes the list shorter, Escape closes it for that page.
  With a locked vault there is one row, and the master password is asked for right there (LiteWolf can't know then
  whether you have a login for the site). It is no part of the page but LiteWolf's own, laid over it: the page isn't told
  of it, and sees nothing of what is in it. It never covers the toolbar. Only a page that is encrypted, or on your own computer, gets
  one. A click in the first 0.4 seconds after it came or moved doesn't count, since a page could bring it under your mouse.
  On Linux the page doesn't get the keys that are for the list; on Windows a page can notice that they were pressed.
  Switch it off on the passwords page; then a dot at the key says that there is a login for the site (while the vault is open).
- **Only fields that can be seen**, in the page itself or in a frame of the same origin. If the form
  says that it sends to another site, you are asked; if it would send without encryption, it is
  refused. Where a page's script sends it can't be known.
- **The page's scripts** don't see the script that does this, and see the password only once it is
  in the field. From then on it is theirs, and add-ons that run on the page can read it too.
- **Names that look alike.** If you have a login for a site whose name looks like the one you are
  on, a red line says so. That is a help, not a promise: not every imitation is noticed.
- **The offer to save** is made after a login that seems to have worked. Until you click, what you
  typed is only in LiteWolf's memory, for two minutes at most. Private windows never offer.
- **A password for a new account** is suggested right at the field when the cursor is in one
  for a new password: the page says so itself, has a field to repeat it, or calls its form "sign up" or the like.
  Some pages are missed; "Make up a password" under the key does the same. The page sees nothing of it
  until you press "Use this password". Under "Options" you choose the length (8 to 64), capitals, numbers and
  symbols, which is remembered. Escape closes it for that page, and it can be switched off on the
  passwords page. It works with a locked vault, too.
- **A password that was made up and filled in** is offered to be saved even if LiteWolf didn't notice that
  the form was sent. Until then it is only in LiteWolf's memory, for an hour at most, and the offer stays for
  ten minutes. Closing the tab or LiteWolf before that loses it. In a private window, or where you
  don't want to be asked, nothing is offered: copy it.
- **Who may ask the vault:** the toolbar, the passwords page and the import page. That doesn't go
  through LiteWolf's local port on Windows, which other programs can reach.
- **The clipboard** is cleared 30 seconds after you copied a password there, if it is still in it, and
  clipboard managers that heed the mark for secrets leave it out. Others keep it.
- **It locks** after 15 minutes without use (you can change that), when the screen is locked (where the
  system says so), when the computer sleeps, and when LiteWolf closes. Each private window unlocks
  for itself.
- **An export** is not encrypted. So is the file that another browser or password manager gives you
  for the import: delete it afterwards. The import page has a button for that.
- There is no automatic exchange with Proton Pass or others: you import a file of theirs.

## Getting your passwords back

Two things together bring them back on any computer: the **recovery key** and an **encrypted copy**.
The key alone is no use if the disk is gone, and the copy alone can't be opened.

**The recovery key** is made with the vault. Save it as a text file or as a card with its QR code (a picture),
copy it into another password manager, print it or write it down. Then LiteWolf asks you to show that
you have it; until you did, the passwords page says so each time. You can see it again there at any
time, with your master password. You need it if

- you forgot the master password,
- this computer lost its secret (a new mainboard, a cleared security chip), or
- you restore an encrypted copy.

**The encrypted copy** (`litewolf-passwords-DATE.wolfvault`) is the vault file as it is. It opens with the
recovery key, or with the master password on the computer it is from. So it can lie in a cloud
drive. It has what was in the vault on that day: the passwords page reminds you when 10 or more
things changed since, or when it is older than 30 days and anything did. Restore it on the passwords page of a LiteWolf that has no vault yet
or a damaged one (the damaged file is kept next to it),
or add it to the vault you have on the import page.

**Backup sync** saves such a copy by itself, into a folder you choose on the passwords page: one that a cloud
program syncs, a USB stick, another disk.

- **When:** after every change (gathered for about a minute), daily, weekly or monthly, and only if
  something changed. Or switched off, with "Back up now". The vault has to be unlocked for it: if it was
  locked or LiteWolf was closed before, it is made after the next unlock. Private windows don't do it.
- **What:** `litewolf-backup.wolfvault`, and the one before as `litewolf-backup-previous.wolfvault`. Not more.
  The new one is written next to them as a whole and read back before it takes its place. If the disk is
  full or the stick is pulled out, the old one stays as it was.
- **A second folder** is used while the first isn't there. Once the first is back, it gets the newest one.
  A folder that isn't there is never made.
- **Nothing of another vault is replaced**, nor a file that is no backup or is damaged: then yours is called
  `litewolf-backup-2.wolfvault`, and so on. That also goes for two computers that went on from the same copy.
  A restored vault goes on in the file that it is from if everything in that file is in it.
- **If many logins are gone:** an empty vault is never saved. If fewer than half of the logins are left, the
  backup from before stays until you press "Back up now".
- **After a new recovery key** a new backup is made at once. The one that opens with the old key stays until
  you have shown that you have the new one, and is then deleted.
- If it failed for three days while there were changes, the passwords page says so at the top.

- **Whoever has both has all your passwords.** Keep them in different places, best three: on paper or a USB
  stick, in a cloud drive or another password manager, and on another device.
- **Don't leave the key file on this computer.** Only you can read it, but so can every program that runs in
  your account, and with the key it can open the vault, through the service too. Files you saved land
  in your downloads. The clipboard is cleared 2 minutes after you copied the key.
- **A new recovery key** ends the old one for the vault. Copies from before still open with the **old** key
  only. Save a new copy, and delete the older ones if somebody may have seen that key.
- **A picture of the QR code** can be read from a file, also a photo. There is no camera in this.

Without the master password and without the recovery key, nobody can open the vault. We can't either.

## Removing LiteWolf

- `sudo apt remove litewolf` **keeps** everybody's vaults. They are there again when
  LiteWolf is installed again.
- `sudo apt purge litewolf` **deletes the vaults of everybody on this computer**, and the
  secret of this computer. There is no way back. Export your passwords first.

An update stops the service, which locks the vault. Unlock it again; nothing is lost.

## For the curious

- **The file** (`/var/lib/litewolf-vault/<uid>/vault`, or `vault` in LiteWolf's folder). The logins,
  the recovery key, the dates of its last check and of the last copy and a count of all changes are one piece, encrypted with XChaCha20-Poly1305 under a random 256-bit key, with a new random
  nonce for every write. Everything else in the file is covered by the same seal.
- **That key** is in the file twice: wrapped under HKDF-SHA256 of Argon2id(master password) and
  the 256-bit secret of this computer, and wrapped under the 256-bit recovery key. A restored copy gets a
  new wrapping for the new computer and master password, whatever numbers it says. Argon2id uses
  256 MiB, 3 rounds and 1 lane. A file that asks for less than 64 MiB or 2 rounds is refused.
- **Quantum computers.** There is no public-key cryptography in this, so there is nothing for one
  to break beyond halving the strength of 256-bit keys.
- **Writing.** A new file is written as a whole, and then takes the place of the old one, which
  stays as `vault.bak`. A new master password replaces that one too. Copies you made yourself
  still open with the old one.
- **The secret of this computer** is in `/var/lib/litewolf-vault-key`, which only root can open. Its
  name says how it is kept: `.tpm` (encrypted by the security chip and a key of the system,
  `systemd-creds`), `.host` (by that key alone) or `.key` (not encrypted; systemd older than 250,
  as in Ubuntu 22.04 and Linux Mint 21). `/usr/lib/litewolf/litewolf-vault --status` shows it as well.
- **The service** starts when LiteWolf asks for it and ends a minute after the last one hung up.
  It has no network, no rights beyond its own folder, and none of its memory goes to the swap
  file or into crash dumps. See `packaging/linux/litewolf-vault.service`.
- **Starting over** without master password and recovery key: `sudo rm -r /var/lib/litewolf-vault/$(id -u)`.
- **Trying it by hand:** `cargo run -p wl-vault --example client`.
