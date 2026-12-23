# Encrypting the mail archive at rest with the login password

Status: **investigation and design — nothing here is implemented yet.**
Scope: fork `johanneswilm/rave`. Upstream is the full-trust server described below.

The wish: the message archive stored on the server should be encrypted with a key that needs
the user's login password (of which, ideally, the server only keeps a hash), instead of lying
on disk as plaintext.

## 1. What Rave stores today, and where

Rave is, by design, a server that can read everything. A copy of the data directory (plus, for
Dovecot, the mail directory) is enough to read all mail, all connected-account passwords and
all chat sessions.

| What | Where | Protection at rest today |
| --- | --- | --- |
| The mailbox (store of record for fetched mail too) | Dovecot Maildir (`/data/mail`, or the existing mail server) | **Plaintext files** |
| Per-user database: headers, list previews, cached bodies (30 days by default), contacts, calendars, fetch ledger, outbox, … | `DATA_DIR/<user_hash>/db.sqlite` (+ `-wal`, `-shm`) | **Plaintext** (SQLite) |
| Search indexes: full text of mail, attachment text, OCR output, chat index | `DATA_DIR/<user_hash>/tantivy*` | **Plaintext** (Tantivy / mmap files) |
| Draft attachments, rendered previews, video/thumbnail caches, Files | `DATA_DIR/<user_hash>/…`, `files/` | **Plaintext** |
| PGP private keys, TOTP secrets | user DB / `mfa.key` etc. | Server-key encrypted |
| Connected-account credentials (Gmail, mailbox.org app passwords / OAuth tokens, identity SMTP, CalDAV, …) | user DB, sealed with keys derived from files in `DATA_DIR` (`fetch_account.key`, `identity_smtp.key`, `google_token.key`, …) | Encrypted, but the key is next to the ciphertext → **anyone with `DATA_DIR` can decrypt** |
| The mailbox login, kept for background watch (`BACKGROUND_WATCH`, default **true**) | `background_login` row in user DB, encrypted with `DATA_DIR/background.key` | Same: "Whoever has the whole data directory can decrypt it; that is the price of watching without a browser." (`backend/src/realtime/background.rs`) |
| Sessions across restarts (`SESSION_PERSIST`, default true in the all-in-one image) | `DATA_DIR/sessions/<hash>` | AES-GCM encrypted with a key from the session token in the user's cookie; a copy of `DATA_DIR` alone cannot open them |
| Login hash | `/data/auth/passwd` (Dovecot passwd-file) | **ARGON2ID hash only** |
| Chat (internal homeserver, bridges, Rave's Matrix store) | `/data/chat`, `DATA_DIR/<user>/matrix` | **Plaintext** (the internal homeserver is not federated and its rooms are not E2E encrypted; bridges hold network sessions) |

### The password is not "only a hash" at run time

Rave keeps the plaintext mailbox password in `AccountSession.password`
(`backend/src/auth/session.rs`) because every IMAP command to the mailbox is made with it via
LOGIN; there is no long-lived per-user IMAP connection. So while a user is signed in, the
server has the password in memory. With `BACKGROUND_WATCH=true` (default) it also keeps it
encrypted under `background.key` on disk so it can watch the mailbox without a browser. With
`SESSION_PERSIST` the whole session (password included) is saved under the browser's session
token.

Consequences for the wish:

* Deriving an encryption key from the password at login is possible — the server sees the
  password at login anyway (including passwordless passkeys, which hand it over for IMAP; OIDC
  sessions do not have it and would need a separate unlock prompt).
* But **as long as `background.key`, `fetch_account.key`, `background_login` and plaintext
  Maildir/SQLite/Tantivy exist, at-rest encryption with the password buys nothing**: a data
  directory copy still contains both the ciphertext and the keys.
* A meaningful design therefore has to change the lifecycle: keys only in memory (and only
  while unlocked), long-lived copy of the password removed or sealed under the unlocked key,
  and every data store actually encrypted. That is an architectural change, not a file-format
  tweak.

## 2. Threat model (what the design can and cannot promise)

**Protects against**

* Theft of the NAS, disks or a backup, or a copy of the data/mail directories (e.g. a
  Hyper Backup, a snapshot, a compromised cloud backup).
* Someone with file access to `/data` (an SMB/File Station user, a misconfigured share, a
  stolen backup drive) who does not know the login password.
* A driven-off old disk after replacement.

**Does not protect against**

* Root or a malicious process on the **running, unlocked** server: it can read RAM and the
  in-memory key, and the server receives the password at login anyway.
* A compromised or malicious Rave build (it sees the password at login).
* Traffic analysis / metadata: file sizes and counts, timestamps, folder names if not hidden,
  contact/calendar structures unless encrypted too.
* An account with a weak password: use Argon2id with sane parameters and a strong password,
  plus an offline-bruteforce-resistant KDF.

**Operational consequence**

* **While nobody is unlocked, the server cannot read or write the archive.** No background
  fetch from Gmail/mailbox.org, no IMAP IDLE, no push notification with sender/subject, no
  filters at the mailbox server, no MCP agents / badge API / webhooks that read mail. Options:
  * strict: everything starts when the user signs in and stops when the last session ends
    (or after an idle timeout), or
  * practical: the key is unwrapped on the first login after a server start and stays in
    memory until restart or an explicit "lock" (the server still runs background jobs while
    unlocked; a reboot requires one login before anything resumes). This protects data at
    rest, not a running unlocked server.
* **No admin export without unlock**: today an administrator can export a user's mailbox
  (Dovecot API + read-only mail mount) without knowing the password
  (`deploy/stack/README.md`, "Exporting a mailbox"). Under the key model the archive can only
  be exported while the user (or someone with the password/recovery key) unlocks it.
* **Forgotten password = lost archive** unless a recovery key is generated at setup and kept
  offline. Password change must re-wrap the vault key (Rave has both passwords during a change,
  so it can).
* **Existing data** has to be migrated once (encrypt in place); old plaintext copies in
  backups, SQLite free pages and disk slack must be dealt with (VACUUM, fresh backups).

## 3. Proposed key hierarchy

```
password ──Argon2id(salt, params)──▶ KEK (32 bytes, only in memory, derived at login)
random 256-bit UDK (user data key) ──wrapped by KEK (AES-256-GCM, AAD="rave-vault|<user>")──▶ vault.json
                                                       │
                    ┌───────────────┬──────────────────┼────────────────────┐
               HKDF-INFO "db"  HKDF-INFO "index"  HKDF-INFO "files"  HKDF-INFO "secrets"
                 SQLCipher key    index key        file key          account-credential key
```

* `vault.json` in `DATA_DIR/<user_hash>/`: KDF parameters, salt, wrapped UDK, vault format
  version, recovery-key wrapper (if enabled). No key material usable without the password.
* Login flow: IMAP LOGIN succeeds (Dovecot still holds the ARGON2ID hash in
  `/data/auth/passwd`) → derive KEK from the submitted password → unwrap UDK → register the
  UDK in an in-memory vault registry keyed by user, reference-counted by live sessions (and
  kept until restart/lock in the "practical" mode) → all stores use subkeys from the UDK.
* Password change / reset (Rave's helper writes a new hash and knows the old and new password):
  re-wrap UDK, and re-key Dovecot mail_crypt keys. (An admin reset does not know the old
  password: the reset must either invalidate the vault or keep it wrapped with a recovery key
  the user holds; needs a decision.)
* Passkey-only (PRF) sign-in already recovers the password via the passkey; the same unlock
  works. OIDC sign-in has no mailbox password: prompt for the mailbox password once to unlock.
* Sessions (`SESSION_PERSIST`) currently store the password under the cookie token; the UDK can
  instead be unwrapped at restore only if the password is kept there — or restore requires a
  fresh login. Needs a decision (simplest: vault mode implies no persisted sessions).

## 4. What has to change, in phases

### Phase 1 — Vault and unlock lifecycle (foundation, no data encrypted yet)

* New `backend/src/vault.rs`: Argon2id KDF, UDK generate/wrap/unwrap, per-user in-memory
  registry with ref-counted lock/unlock, zeroize on drop, recovery key (optional).
* Create the vault at first sign-in/user creation; unlock on login; lock on last sign-out,
  idle timeout, and restart; expose an "unlocked" flag to feature gates.
* Password change: re-wrap. Admin password reset: policy decision above.
* Config switch `ARCHIVE_ENCRYPTION=true` (off by default) so upstream-shaped installs keep
  working during migration.
* Tests: wrong password/KEK fails closed; no key material in logs; lock drops the key.

### Phase 2 — Seal server-held secrets under the UDK

* Replace `SecretBox` server-key files for per-user secrets with wrappers under the user's UDK:
  `fetch_account.key`, `identity_smtp.key`, `google_token.key`, `calendar_source.key`,
  `oidc_mailbox.key`, `shared_mailbox.key`, `webhook.key`, matrix session keys, PGP/TOTP keys
  where practical.
* Move `background_login` into the same wrapper and make background watch / fetch workers
  depend on the vault being unlocked (pause while locked; resume on unlock).
* Remove/disable the plaintext-equivalent paths when `ARCHIVE_ENCRYPTION=true`; keep the
  old file-key fallback only until migration succeeds.
* Feature gates: MCP, badge API, webhooks, Android push, and background jobs check unlocked
  state; notifications only while unlocked.

### Phase 3 — Encrypt the mail store

Two viable routes:

1. **Dovecot `mail_crypt`** (least code in Rave): per-user encryption keys generated for the
   user, private key wrapped with a password-derived key (`crypt_user_key_password` /
   `crypt_user_key_require_encrypted` in Dovecot 2.4); public key in the userdb so LMTP
   delivery can encrypt even when locked. Needs changes in the bundled Dovecot config
   (`deploy/stack/dovecot/`, the all-in-one image's Dovecot start scripts and user creation),
   key generation/wrapping at user creation/password change, and a migration pass
   (`doveadm mailbox cryptokey` / re-saving existing mail). Caveat: mail_crypt is a Dovecot
   plugin with its own history (per-folder keys not production quality; per-user keys are) and
   would need testing against Dovecot 2.4 as shipped.
2. **Own encrypted store**: make the store of record Rave's own (encrypted Maildir-style files
   or SQLite blobs) and retire Dovecot as the primary mailbox for vault mode. This also solves
   the "search index must be encrypted" problem better, but touches every IMAP code path
   (`backend/src/imap/*`, sync workers, filters/Sieve, shared mailboxes, caldav, exports).
   Much larger.

Recommendation: route 1 for an incremental start; evaluate route 2 if/when Rave's IMAP
abstraction is refactored.

### Phase 4 — Encrypt Rave's own data

* **SQLite → SQLCipher**: `rusqlite` is built from source; switch to `bundled-sqlcipher`
  (or the vendored-openssl variant) and `PRAGMA key` / `PRAGMA rekey` with an HKDF subkey of the
  UDK. Every pooled connection needs the key → `DbPoolManager` gets the unlocked subkey; DB
  opening while locked fails cleanly; startup migrations wait for unlock. WAL/SHM and temp
  files need care (`temp_store=MEMORY` is already set; secure_delete; VACUUM existing DBs
  once). A small plaintext meta DB (or plain JSON) would hold only non-sensitive flags.
* **Tantivy index**: no encryption support. Options: (a) keep the index as an encrypted blob
  on disk, decrypt into a tmpfs working directory on unlock and seal on change/lock (must be
  crash-safe; index is rebuildable from the mailbox if lost); (b) rebuild the index on unlock
  (minutes for a large archive; simplest correctness); (c) leave the index plaintext (leaks
  all search terms — not acceptable for the stated goal).
* **Files, drafts attachments, previews, video caches, files-share blobs**: per-file AES-GCM
  envelope with the HKDF "files" subkey, random nonces, AAD including path/user; cache dirs
  (previews/thumbnails/video) can simply be dropped on lock and rebuilt on demand.
* **PGP private keys / TOTP**: already server-encrypted; re-seal under the UDK.

### Phase 5 — Chat and remaining stores (out of scope for a first version)

* Internal Matrix homeserver (Continuwuity), bridge DBs (`/data/chat`), and Rave's Matrix store
  are plaintext and not keyed by the user's mail password. Either leave chat disabled in vault
  mode, or put `/data/chat` on a separately encrypted volume / extend the key model to bridges.
* Chat rooms are not E2E encrypted on the internal homeserver and the search index holds
  decrypted chat text; the same encryption/rebuild rules would apply.

## 5. Locked-state behaviour (summary)

| Feature | While unlocked | While locked |
| --- | --- | --- |
| Read/search/send mail, calendars, contacts, files | yes | no (sign-in required) |
| Background fetch Gmail/mailbox.org, IMAP IDLE, filters | yes | paused |
| Push notifications (subject/sender), badge, webhooks, MCP tokens | yes | paused / refused |
| Admin export / user data operations | yes (while user unlocked) | no |
| Dovecot LMTP delivery of already-fetched mail | yes (public key) | can still write encrypted mail if using mail_crypt |
| User deletion | yes | yes (delete encrypted data without key) |

## 6. Interim mitigations available before any of this is built

* **Keep the providers as the store of record** (Gmail / mailbox.org) and do not enable
  "Clean up at the source" — a lost local archive is then recoverable. (Already the plan.)
* `BACKGROUND_WATCH=false` + `SESSION_PERSIST=false`: removes the long-lived copy of the
  mailbox password under `DATA_DIR/background.key` and on-disk sessions; the cost is no push
  notifications while no Rave window is open and no background fetch-on-arrival semantics that
  need the login (check current behaviour per feature).
* Isolate `/data` (DSM ACLs / admin-only share; no SMB/File Station access for other users) and
  keep backups as private as the mail (encrypt backups; Synology encrypted shared folder /
  encrypted backup target).
* Synology supports **encrypted shared folders** (AES) with optional passphrase unlock after
  reboot. Mounting `/volume1/containers/rave` from an encrypted shared folder gives
  "encrypted on the disk" immediately — without tying the key to the Rave login password and
  without changing Rave. It protects against disk theft; it does not protect against access to
  a running/unlocked NAS.
* A strong, unique Rave login password (Argon2id is already used for the hash); 2FA on the
  account.

## 7. Open questions for the fork owner

1. Strict lock (no background anything when no session) vs practical unlock (key stays in RAM
   from first login until restart / manual lock)?
2. Accept no push notifications / no background fetch while locked?
3. Recovery key at vault creation (print once) — yes/no? What happens on admin password reset?
4. Is the search index required while locked (i.e. must it be an encrypted working copy) or is
   "rebuild on unlock" acceptable?
5. Chat in scope eventually, or keep chat off in vault mode?
6. Dovecot `mail_crypt` (less Rave code, depends on Dovecot plugin) vs Rave-owned encrypted
   mail store (more code, cleaner end state)?
