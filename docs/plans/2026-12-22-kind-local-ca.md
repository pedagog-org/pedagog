# Kind: a trustable local CA for workspace hosts

Kind's workspace hosts (`<assignment>-<code>.ws.localhost:18443`) get the wildcard `ws-tls` certificate from a CA that cert-manager makes inside the cluster, new with each cluster. The browser warns on every session's new host, and the beta's testers use kind too ([#253](https://github.com/pedagog-org/pedagog/issues/253)).

- **Status:** decided by the user (Q294): one CA kept by xtask, limited to `.localhost` by name constraints; `cargo xtask kind-ca` writes its PEM and prints how to trust it; the user does the trusting. First kept under `target/kind`; on review of #257 the user chose openssl over cert-manager and moved the CA out of `target/`, so `cargo clean` can't delete it.

## Rationale

- **One CA that outlives clusters.** Trusted once, it covers every session host on every cluster made from this checkout: `kind-up`, `kind-deploy`, `review --fresh`.
- **Name constraints make trusting it safe.** The CA may only vouch for `localhost` and its subdomains (DNS), and for no IP address. A leaked key can't sign for a real site that a browser would accept.
  - Checked locally: OpenSSL (LibreSSL 3.3 and OpenSSL 4.1), macOS's verifier (`security verify-cert`, what Safari uses) and rustls (what the e2e uses) accept `*.ws.localhost` and `localhost` from it and refuse `example.com`, `localhost.example.com` and `8.8.8.8`.
  - Chrome (and Edge) enforce constraints in locally trusted roots since 112, and always since 128 (the `EnforceLocalAnchorConstraintsEnabled` policy's history).
  - Firefox's verifier (mozilla::pkix, `pkixbuild.cpp`) checks every issuer's name constraints, the trust anchor included.

## Decisions

- **Made with the `openssl` command** (no new dependency): an ECDSA P-256 key (named curve), a self-signed CA certificate valid ten years, `basicConstraints = critical, CA:true, pathlen:0`, `keyUsage = critical, keyCertSign, cRLSign`, `nameConstraints = critical, permitted;DNS:localhost, excluded;IP:0.0.0.0/0.0.0.0, excluded;IP:0:0:0:0:0:0:0:0/0:0:0:0:0:0:0:0` (every IPv4 and IPv6 address). Common name "Pedagog kind local CA (.localhost only)", so it can't be confused with the old per-cluster "Pedagog kind sessions CA".
- **Where:** `ws-ca.crt` and `ws-ca.key` (mode 0600) in the user's data directory, `pedagog/kind-ca` (mode 0700): `~/Library/Application Support/pedagog/kind-ca` on macOS, `$XDG_DATA_HOME/pedagog/kind-ca` elsewhere (by default `~/.local/share/pedagog/kind-ca`). `$HOME` and an OS check find it; no new dependency.
  - Every checkout, worktree and review checkout shares it, so deploying from one doesn't replace the CA the browser trusts, and `cargo clean` can't delete it.
  - `PEDAGOG_KIND_CA_DIR` puts it elsewhere. CI's e2e sets it to `target/kind-ca` in its workspace, so each run has a throwaway CA and xtask writes nothing in the runner's home.
  - A CA at the old place (the main checkout's `target/kind/ws-ca.*`, found through git's common dir as `seed-target` does) moves over once, when the new place has none, so a CA already trusted carries across.
- **Into the cluster:** `kind-deploy` (and `review`, `kind-upgrade`, which call it) makes the CA if it's missing, then, when the cluster's `ws-ca` Secret isn't this CA:
  - deletes the old in-cluster CA's `Certificate/ws-ca` and `Issuer/self-signed` (else cert-manager would overwrite the Secret);
  - replaces the `ws-ca` Secret (`kubectl create secret tls`, so the key never sits in a `last-applied` annotation) and deletes `ws-tls`, so cert-manager reissues it from the new CA.
  - The overlay keeps only the `ws-ca` Issuer (a CA Issuer on that Secret) and the `ws-tls` Certificate.
- **The deploy key covers the CA's certificate**, so `review` redeploys when the CA changed under an unchanged overlay.
- **`cargo xtask kind-ca`:** makes the CA if missing, prints its path, its SHA-256 fingerprint and the trust steps (macOS keychain for Chrome and Safari; Firefox/Zen's Authorities import), and says when the cluster runs another CA (`kind-deploy` then). It never touches a trust store.
- **The e2e is unchanged:** it trusts the `ca.crt` of the `ws-tls` Secret, which cert-manager's CA Issuer fills with this CA.
- **The key stays private:** it lives outside the repository (nothing to commit or put in an image); on CI it's under `target/`, which is in `.gitignore` and `.containerignore`, and rust-cache deletes loose files there (anything outside a profile directory) before saving; that CA is a throwaway nobody trusts.

## Alternatives considered

- **cert-manager makes the CA with `nameConstraints`, xtask saves and restores its Secret.** Needs the `NameConstraints` feature gate, alpha and off by default in our pinned v1.16.2, on both the controller and the webhook (a patch to cert-manager's upstream Deployments). cert-manager would also renew the CA (rotating the certificate the browser trusts) unless its duration is set very long, and the first deploy would need a save step after the Secret appears. More moving parts than generating the CA once.
- **A Rust crate (rcgen):** a new dependency; openssl is already on macOS and the CI runners.
- **mkcert:** a new tool, and it installs into trust stores itself, which this change must not do.
- **A CA per worktree** (`root()/target/kind`): deploying from a worktree would replace the trusted CA.
- **The main checkout's `target/kind`** (the first version of this PR): shared by worktrees, but `cargo clean` there deletes it and the browser needs the new one trusted.
- **The `dirs` crate** for the data directory: a new dependency for two paths.

## Open questions

- **Beta testers on Linux:** Chrome there uses its own NSS database (`certutil`, or Settings → Privacy and security → Security → Manage certificates). `kind-ca` prints macOS steps and Firefox's; Linux's can follow if testers need them.

## Rollback plan

- Revert the PR: the overlay's self-signed Issuer and `ws-ca` Certificate come back. On a cluster that has the local CA, cert-manager won't overwrite the `ws-ca` Secret it didn't make; delete `secret/ws-ca` and `secret/ws-tls` in `pedagog-sessions` (or `kind-up` again) to return to a per-cluster CA.
- Remove the trusted CA from the keychain and Firefox ("Pedagog kind local CA (.localhost only)") and delete the `pedagog/kind-ca` data directory.

## Implementation

1. This plan.
2. **xtask `kind_ca` module:** locate (the user's data directory, or `PEDAGOG_KIND_CA_DIR`; an old `target/kind` CA moves over once), make with openssl (key created 0600 first, temporary config removed, partial files removed on failure), friendly errors (openssl missing, one of the two files missing, an unreadable certificate). Tests: the made CA verifies a `*.ws.localhost` leaf and refuses `example.com` and an IP (`openssl verify`); deciding whether the cluster needs the CA; the data directory per OS; the move from `target/kind` (once, keeping the modes, never over an existing CA); the trust steps name the path.
3. **`kind-deploy`:** make the CA before the deploy key, install it before the overlay; drop the self-signed Issuer and `ws-ca` Certificate from `sessions-tls.yaml`; the deploy key includes the CA certificate.
4. **`cargo xtask kind-ca`.**
5. **Docs:** ARCHITECTURE.md's TLS line, SETUP.md's kind section, README's task table.
