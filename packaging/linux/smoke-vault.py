#!/usr/bin/env python3
"""Tests the password service as the .deb installs it, on a computer with systemd. As root:

    smoke-vault.py WOLFLITE.deb USER

USER is an ordinary account; another one is made for the test and deleted. The package is
installed, updated, removed and purged, which deletes all vaults: not for a computer in use.
"""
import json
import os
import pwd
import socket
import struct
import subprocess
import sys
import time

SOCKET = "/run/wolflite-vault.sock"
STATE = "/var/lib/wolflite-vault"
KEY = "/var/lib/wolflite-vault-key"
PROGRAM = "/usr/lib/wolflite/wolflite-vault"
MASTER = "made up master"
OTHER = "wolflite-test"


def run(*command):
    print("$", *command, flush=True)
    return subprocess.run(command, check=True, text=True, stdout=subprocess.PIPE).stdout.strip()


def quiet(*command):
    return subprocess.run(command, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode


def check(what, good):
    print(("ok    " if good else "FAILED"), what, flush=True)
    if not good:
        subprocess.run(["journalctl", "--no-pager", "-n", "60", "-u", "wolflite-vault.service", "-u", "wolflite-vault.socket"])
        sys.exit(1)


class Connection:
    """One connection to the service, made as `user`."""

    def __init__(self, user):
        uid = pwd.getpwnam(user).pw_uid
        os.seteuid(uid)  # (the service sees who connects, not who made the socket)
        try:
            self.s = socket.socket(socket.AF_UNIX)
            self.s.settimeout(60)
            self.s.connect(SOCKET)
        finally:
            os.seteuid(0)

    def ask(self, what, **with_):
        text = json.dumps({what: with_} if with_ else what).encode()
        self.s.sendall(struct.pack("<BI", 1, len(text)) + text)
        version, length = struct.unpack("<BI", self.get(5))
        assert version == 1
        return json.loads(self.get(length))

    def get(self, n):
        data = b""
        while len(data) < n:
            more = self.s.recv(n - len(data))
            if not more:
                raise ConnectionError("the service hung up")
            data += more
        return data

    def state(self):
        return self.ask("status")["Ok"]["status"]["state"]


def denied(user, *command):
    """Not allowed for this user, and for that reason."""
    done = subprocess.run(["runuser", "-u", user, "--", *command], text=True, capture_output=True)
    return done.returncode != 0 and "ermission denied" in done.stderr


def install(deb):
    run("apt-get", "install", "-y", "--reinstall", "--allow-downgrades", deb)


def main():
    deb, user = os.path.abspath(sys.argv[1]), sys.argv[2]
    os.environ["DEBIAN_FRONTEND"] = "noninteractive"
    uid = str(pwd.getpwnam(user).pw_uid)
    if quiet("id", OTHER) != 0:
        run("useradd", "--create-home", OTHER)

    install(deb)
    account = pwd.getpwnam("wolflite-vault")
    check("the account can't log in", account.pw_shell == "/usr/sbin/nologin" and account.pw_uid < 1000)
    check("the socket waits", run("systemctl", "is-active", "wolflite-vault.socket") == "active")
    check("and will after a restart of the computer", run("systemctl", "is-enabled", "wolflite-vault.socket") == "enabled")
    status = json.loads(run("runuser", "-u", user, "--", PROGRAM, "--status"))
    print(status)
    check("the service answers", status["state"] == "none" and status["protection"] == "service")
    version = int(run("systemctl", "--version").split()[1])
    kinds = ["file"] if version < 250 else ["host", "tpm"]
    check(f"systemd {version} keeps the device secret: {status['device_key']}", status["device_key"] in kinds)

    mine = Connection(user)
    recovery = mine.ask("create", master=MASTER)["Ok"]["recovery_key"]
    login = {"urls": ["https://a.example.com"], "username": "me", "password": "made up"}
    id_ = mine.ask("add", login=login)["Ok"]["id"]
    fill = lambda origin: mine.ask("reveal", id=id_, purpose={"fill": {"origin": origin, "other_host_ok": False}})
    check("a password for its page", fill("https://a.example.com") == {"Ok": {"secret": "made up"}})
    check("and for no other", fill("https://a.example.com.evil.net") == {"Err": "wrong_site"})
    second = Connection(user)
    check("another connection is locked", second.state() == "locked" and second.ask("list", filter="") == {"Err": "locked"})
    check("another user has no vault", Connection(OTHER).state() == "none")

    pid = run("systemctl", "show", "-P", "MainPID", "wolflite-vault.service")
    runs_as = int(next(l for l in open(f"/proc/{pid}/status") if l.startswith("Uid:")).split()[1])
    check("the service runs as its account", runs_as == account.pw_uid)
    for name in (user, OTHER):
        check(f"{name} can't read the files", denied(name, "ls", STATE) and denied(name, "cat", f"{STATE}/{uid}/vault"))
        check(f"{name} can't read the device secret", denied(name, "ls", KEY) and denied(name, "ls", "/run/wolflite-vault"))
        check(f"{name} can't read its memory", denied(name, "head", "-c1", f"/proc/{pid}/mem") and denied(name, "cat", f"/proc/{pid}/maps"))
    check("nor can the service's account read the device secret", denied("wolflite-vault", "ls", KEY))
    check("it was handed over and taken away", os.listdir("/run/wolflite-vault") == [])
    modes = {f: oct(os.stat(os.path.join(d, f)).st_mode & 0o777) for d, _, fs in os.walk(STATE) for f in fs}
    check(f"files are for their owner only: {modes}", modes and set(modes.values()) == {"0o600"})
    locked = next(l for l in open(f"/proc/{pid}/status") if l.startswith("VmLck:"))
    check(f"its memory stays out of the swap file ({locked.strip()})", int(locked.split()[1]) > 1000)

    install(deb)  # an update
    try:
        mine.state()
        check("an update ends the old service", False)
    except OSError:
        check("an update ends the old service", True)
    mine = Connection(user)
    check("what was unlocked is locked", mine.state() == "locked")
    check("and can be unlocked", mine.ask("unlock", master=MASTER) == {"Ok": "done"})
    check("with all in it", len(mine.ask("list", filter="")["Ok"]["list"]) == 1)
    check("a wrong master password has to wait", mine.ask("unlock", master="not the master") == {"Err": {"wrong_password": {"wait_seconds": 1}}})
    run("systemctl", "kill", "-s", "KILL", "wolflite-vault.service")
    time.sleep(1.5)
    check("it comes back after it was killed", Connection(user).state() == "locked")

    print(run("systemd-analyze", "security", "--no-pager", "wolflite-vault.service").splitlines()[-1])
    run("apt-get", "remove", "-y", "wolflite-shell")
    check("removing WolfLite stops it", not os.path.exists(SOCKET) and not os.path.exists(PROGRAM))
    check("and keeps the vaults", os.path.exists(f"{STATE}/{uid}/vault"))
    install(deb)
    mine = Connection(user)
    check("they open when it is installed again", mine.ask("unlock", master=MASTER) == {"Ok": "done"})
    # Another device secret, as on another computer.
    run("systemctl", "stop", "wolflite-vault.service")
    for name in os.listdir(KEY):
        os.remove(os.path.join(KEY, name))
    mine = Connection(user)
    check("without the device secret the master password is no use", mine.ask("unlock", master=MASTER) == {"Err": "other_device"})
    check("the recovery key is", mine.ask("unlock_with_recovery", key=recovery, new_master="another master") == {"Ok": "done"})
    log = run("journalctl", "--no-pager", "-u", "wolflite-vault.service")
    print(log)
    check("nothing secret in the log", not any(w in log for w in (MASTER, "another master", "made up", recovery)))
    run("apt-get", "purge", "-y", "wolflite-shell")
    check("purging it deletes them", not os.path.exists(STATE) and not os.path.exists(KEY))
    check("and the account", quiet("id", "wolflite-vault") != 0)
    run("userdel", "-r", OTHER)
    print("VAULT TEST OK")


main()
