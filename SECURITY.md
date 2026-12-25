# Security

Netrai opens pages written by strangers, so its safety matters.

**Found a hole?** Please report it privately through [Report a vulnerability](https://github.com/MadhuKoppu/netrai/security/advisories/new), not in a public issue. Include the page or command that shows it. Fixes go into the newest version.

These count as security problems:

- a page that reaches this computer or a private network without `--allow-private`
- a page that reads or writes files, or runs anything outside its own scripts
- cookies or stored data of one site reaching another
- a page that makes `prove` answer `visible`, with no `caution`, for text no person can see

A page that only uses a lot of time or memory is an ordinary bug. Please open an issue.

## What Netrai does

- It refuses private, loopback and link-local addresses, also after a redirect or a name lookup.
- It limits page size, script memory, running time and nesting.
- It is one process and has no sandbox around it. To open pages you strongly distrust, run it in a container or a virtual machine.
- `netrai serve` listens on this computer only, without a password. Any program on the computer can use it.
- Session files and tapes hold sign-ins. Treat them like passwords.

## Check a download

Every program on the [Releases](https://github.com/MadhuKoppu/netrai/releases) page is built by GitHub from the tagged code, then downloaded again and tried on each system before the release goes public. Check one yourself with the [GitHub command line](https://cli.github.com):

```sh
gh attestation verify netrai-linux-x64 --repo MadhuKoppu/netrai
```

Version 0.1.0 came out before these checks existed.
