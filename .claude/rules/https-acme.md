---
paths:
  - "crates/iem-server/src/https.rs"
  - "crates/iem-server/src/https/**"
  - "crates/iem-server/src/cf_token.rs"
  - "crates/iem-server/tests/cloudflare_cli.rs"
---

# HTTPS and its certificate (#91, #189)

- **The keeper is wstack's** (`wstack-https`, feature `serve`, by git tag): `keep` and `config` on our own listener, not its `serve`, because of the ordered stop and the redirect. It renews with less than 30 days left, looks every 12 h, tries again after 1 min doubling to 6 h, and every 5 min while there is no usable token. A fault or a wish goes to zbynekdrlik/wstack; `https.rs` holds only what is ours.
- **What the listener shows:** the keeper's certificate; while it has none, the site's `tls_cert`/`tls_key`, whatever name they are for; else, with a keeper, a self-signed stand-in. Without `[acme]` only the site's files; without usable ones there is no HTTPS listener and plain port 80 stays. HTTP/1.1 only.
- **`[acme]`:** its presence starts the keeper. The keys stay because an older binary refuses unknown ones and may need these, but `contact` and `propagation_s` have no effect (wstack waits 20 s) and a `directory` other than Let's Encrypt's production starts no keeper and is told as `last_error`. There is no staging directory any more.
- **The store** is `secrets/https/` next to the site file (`/data` on the box): `certificate.sealed` (chain and key), `account.sealed`, and `order.sealed` while one is ordered and not here yet (fetched at the next attempt, not ordered anew); owner-only files, plain text on Linux.
- **Carried over once:** a store without a certificate takes the one in `tls_cert`/`tls_key`. Those files are never written any more. They and `secrets/acme_account.private`, the account of the versions before, stay for `deploy.sh --back`; once no deploy can go back to one of those, delete them, and `carry_over` too. While the store has a certificate, a newer one in the files is not looked at (one put there by hand, or renewed by an older binary): remove `secrets/https/certificate.sealed` and restart the server, and it is taken.
- **Status:** `GET /api/site` → `certificate: {expires, last_error}` (`AppState.cert_status`), absent while no keeper runs. The route is public: errors name calls, files and HTTP statuses, never a token or key. The keeper logs as `wstack_https`: `asking for a new certificate`, `the certificate is shown`.
- **The token** is the systemd credential `iemmixer-cloudflare` (`cf_token::CREDENTIAL`), read from `$CREDENTIALS_DIRECTORY` with no fall back to a file; a server start decrypts it, so a new token needs a restart. The unit uses `ImportCredential=`: `LoadCredentialEncrypted=` with an absolute path stops the unit when the file is absent (tried on systemd 255), `ImportCredential=` only leaves the keeper without a token (`NO_TOKEN`). Made from dev with the value on stdin only (`airuleset.py secret exec --file <token file> --stdin -- ssh <box> sudo -n systemd-creds encrypt --name=iemmixer-cloudflare --with-key=auto - /etc/credstore.encrypted/iemmixer-cloudflare`), then `chmod 0600` and a server restart; `sudo-lines.txt` holds the lines. `iem-server cloudflare set-token` exits 1, names the credential and stores nothing.
- **Tests never give the keeper a usable token together with a due certificate:** it would ask the real Cloudflare and Let's Encrypt, wstack's doubles are private to it. Token-shaped test values stay low-entropy (`"t".repeat(24)`) so gitleaks stays quiet; names are `example.org` only.
- **LAN DNS** (not code): the public name is a CNAME to a local-only name holding the server's A record on the router, never an A on the public name (fohmixer#26: iOS follows Cloudflare's HTTPS record hints otherwise). Real names live only in the ops repo.
