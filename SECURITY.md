# Security and privacy

Credentials use macOS Keychain, Windows Credential Manager or Linux Secret Service. If secure storage fails, saving fails; users can choose a session-only password. Connection URLs are parsed and stripped of embedded passwords before local persistence. Only supported URL parameters are accepted.

PostgreSQL and MySQL/MariaDB use certificate and hostname verification with OS trust roots. TLS is required by default, without plaintext fallback. `sslmode=disable` (PostgreSQL) or `tls=disabled` (MySQL/MariaDB) is an explicit opt-out for trusted local development. Optional PEM/DER CA certificates are loaded and validated by Rust from a saved file path; server certificate and hostname checks remain enabled. A custom CA or client identity requires TLS without plaintext fallback. Explicit PostgreSQL `sslmode=prefer` can fall back to plaintext when no certificate files are set. PKCS#12 client identities are supported; their archive passwords use separate OS keychain entries or the immediate session. Private keys stay in Rust/native TLS. See [TLS configuration](docs/TLS.md).

SSH tunneling uses native libssh2/OpenSSL with an explicitly pinned SHA256 host key, checked before credentials or agent signatures. Separate SSH secrets use the OS keychain or immediate session; draft tests retrieve stored secrets only when SSH settings match the saved connection. Private-key bytes stay in Rust/native SSH and are bounded to 1 MiB. No shell, agent forwarding or trust-on-first-use is used. SHA-1 host signatures, weak DH groups and CBC ciphers are excluded. The listener binds only to loopback and closes with its owning connection. Native key parsing cannot be forcibly interrupted; use trusted key files. See [SSH configuration and current limits](docs/SSH.md).

The frontend has no shell or general filesystem permissions. Database paths are explicit user inputs. Export paths come from Rust native dialogs. Export writes a temporary file and replaces the destination only after success. The production CSP restricts scripts and connections to packaged UI and IPC; there is no remote content, CDN, telemetry or schema upload.

Read-only mode and destructive SQL confirmations reduce accidents. They do not replace database roles, permissions, backups or DBA review. SQL parsing rejects unrecognized syntax rather than silently bypassing validation. Production connections are labeled. Actual manual transaction state is displayed; further safeguards remain on the roadmap.

Executable MySQL/MariaDB comments (`/*!...*/`, `/*M!...*/`, including version guards) are rejected before query submission because their meaning depends on the server and version. Write the SQL explicitly so read-only and destructive-query validation can inspect it. Ordinary comments, optimizer hints and SQL strings remain supported.

Runtime ANALYZE always requires confirmation, including SELECT plans and PostgreSQL's parenthesized ANALYZE option. It can execute writes and side effects; Klyndb does not automatically roll back the statement. Read-only connections disable runtime analysis. Estimated plans remain non-executing requests; server read-only restrictions also apply.

Local state includes SQL history, editor text and saved queries. MongoDB query/namespace drafts and Redis commands/key patterns are excluded by default. The opt-in restart-restoration setting saves those literals without encryption in the same local workspace database; they may contain sensitive data. Connection credentials continue to use the separate native keychain/session path. NoSQL results, catalogs, cursors, original BSON write targets and document-edit dialogs are excluded. Turning restoration off omits saved drafts on the next successful save, but does not promise secure erasure of database/file-system remnants. Restored requests never execute automatically. These may contain sensitive SQL literals even though connection passwords are excluded. Avoid putting credentials in queries. Clear history when appropriate. Result spools are private temporary directories removed when released or on normal shutdown; unexpected termination may leave files for OS temporary-directory cleanup.

Logs record engine type, timings and failure booleans; they omit submitted SQL and credentials. Dependency checks use `cargo audit` and `npm audit`. Advisory exceptions, if any, must be documented rather than silently ignored.

Saved credential reads run on a bounded blocking worker and share the connection setup deadline. An expired caller cannot insert a session from a late lookup result. The OS read itself may continue waiting for authorization; its permit stays held so retries cannot accumulate blocked readers. Credential writes/deletions still require OS completion before metadata is reported saved or deleted. No Keychain ACL or authorization setting is bypassed.

Report vulnerabilities privately through GitHub's security reporting for OthmaneBlial/klyndb. Do not publish credentials or exploitable database dumps in public issues.

## Current transitive advisories

On 26 December 2026 `cargo audit` reported zero vulnerabilities, and `npm audit` too. No advisories are suppressed. The remaining warnings have no compatible fix yet:

- `glib` 0.18 ([RUSTSEC-2024-0429](https://rustsec.org/advisories/RUSTSEC-2024-0429)), an unsound iterator that Klyndb does not call itself. It comes with Tauri's Linux GTK stack.
- Unmaintained crates pulled in by dependencies: `chrono`, `chrono-tz`, `paste`, `proc-macro-error`, `zbus_names`, `zvariant` and `zvariant_derive`.

Staged MySQL/MariaDB editing checks the actual InnoDB table engine and binds all values. Conversion warnings abort the batch. Nontransactional trigger effects cannot be rolled back by the server; unconfirmed rollback/interruption closes the connection and asks the user to verify data before retrying. COMMIT is never deliberately interrupted after submission.

CSV/JSON imports use private immutable snapshots, opaque IPC IDs and bound insert values. Native file selection, Rust production/read-only checks, bounded retention and whole-file deadlines protect the write path. Disconnect and Quit wait for cancellation cleanup. Server transaction aborts and nontransactional effects can prevent savepoint restoration; unconfirmed rollback closes the session and requires verification. The [import contract](docs/IMPORTS.md) documents limits and nontransactional effects.

PostgreSQL cancellation also covers blocked result sends and consumer loss. Completed responses are drained without sending a late cancellation packet. If an issued cancellation cannot be synchronized with the current query, the session is closed and the error asks users to verify writes. A read-only cleanup failure also closes the session. SQLite cancellation under lock contention can wait for the five-second native busy timeout.
