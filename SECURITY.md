# Security policy

ginZO is a Matrix client focused on privacy and end-to-end encryption, so security reports are very welcome.

## Reporting a vulnerability

Please **do not open a public issue** for security problems.
Use GitHub's private reporting instead: **Security → Report a vulnerability** on this repository.

Include, if you can:

- what an attacker can do (read messages, run code, crash the app, …) and what they need (a malicious server, a message in a shared room, local access, …)
- steps or a minimal test case to reproduce it
- the ginZO version or commit, and your Linux distribution

You should get a reply within a week. Please give us a reasonable time to fix the problem before disclosing it.

## Scope

In scope: this repository's code — local storage encryption, the duress passphrase, media handling,
the OAuth sign-in flow, device verification, and anything a remote party (server or room member) can trigger.

Out of scope: bugs in matrix-rust-sdk, egui or other dependencies (please report those upstream),
and attacks that need full control of the unlocked user account on the computer.
