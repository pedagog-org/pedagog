# Mirroring Open VSX, and an extension registry for recipes

Research, 2026-12-19. Facts and options; the decision belongs to the user (the extension work is PR 3 of [the workspace-sessions plan](../plans/2026-12-15-workspace-sessions.md), building on [#121](https://github.com/pedagog-org/pedagog/issues/121)).

**Question:** can Open VSX be downloaded or mirrored so that extensions stay current on local machines, merge with the recipes repo, and update automatically? What works best, how fast a local copy is, how to stay clear of licensing problems, how to keep it simple, and what model would later take other marketplaces.

**Evidence labels:** *Source* means the cited document or code says it. *Measured* means it was run here on 2026-12-19. *Inferred* is my reasoning, not something a source states.

## Summary

- **A full mirror doesn't give you the files.** Open VSX's mirror mode copies metadata only. It downloads each package to verify it, then throws it away, and it must point at object storage that already holds upstream's files (*source*: [`doc/mirror.md`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/doc/mirror.md), confirmed in the code). It also needs a Java server, Postgres and, optionally, Elasticsearch. Every version of every extension comes to roughly **6 TB** (95% CI 3–9 TB; 402k files). Only the latest version of each is roughly **165 GB** (*measured* estimate, § 1).
- **The free rate limit is under 3 requests/s and 10,800/hour per client** (*source*: [open-vsx.org wiki](https://github.com/EclipseFdn/open-vsx.org/wiki/Rate-limiting); *measured*: uncached API responses carry `x-ratelimit-limit: 10800`). A full copy would take 2–6 days of requests at that rate and about two weeks of transfer at the speeds measured here. Pinning a few dozen extensions takes a few hundred requests.
- **Licensing:** each extension is licensed by its publisher. The licence may be proprietary, and Eclipse grants no licence of its own (*source*: [Open VSX Terms of Use](https://open-vsx.org/terms-of-use)). Copying the whole registry means holding thousands of licences no one has read. Copying a reviewed list doesn't.
- **Speed (*measured*):** the same three files (34.4 MB) took 6.1–9.7 s from open-vsx.org on good runs, with one 86 s run where a connection stalled for 75 s. From a local HTTP server they took 0.02–0.03 s.
- **Recommendation: (b), a curated lockfile in the recipes repo.** Its files are vended as ordinary ingredients into Garage. A scheduled job opens update PRs that pick the newest *stable* version whose engine fits our code-server. Garage is then the local mirror, holding exactly what builds need. If lab students ever need an in-IDE gallery, Coder's `code-marketplace` can be added later, serving the same files.
- **Model:** a `Source` trait resolves `id@version` for a target to {url, sha256, size, licence, dependencies, engine}. Each lock entry names its source, so another gallery is a new `Source` implementation.

## 1. A full mirror

### What Open VSX's mirror mode does

- **Turning it on:** set `ovsx.data.mirror.enabled`, `server-url`, `user-name`, a cron `schedule` and `requests-per-second`. `read-only.*` blocks publishing, and `ovsx.upstream.url` forwards requests the mirror can't answer (*source*: [`doc/mirror.md`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/doc/mirror.md), [`doc/configuration.md` § Mirror Mode](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/doc/configuration.md#mirror-mode)). A working example is [`application-mirror.yml`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/server/src/dev/resources/application-mirror.yml):
  ```yaml
  ovsx:
    data:
      mirror:
        enabled: true
        server-url: https://open-vsx.org
        requests-per-second: 5
        user-name: mirror_user
        schedule: '0/1 * * * *'
        exclude-extensions: [vscode.*]
    storage:
      primary-service: azure-blob
      azure:
        service-endpoint: https://openvsxorg.blob.core.windows.net/   # open-vsx.org's own blob store
    upstream:
      url: https://open-vsx.org
  ```
  - Note that the example's `requests-per-second: 5` is above open-vsx.org's free tier of under 3/s (§ 2).
- **What a run does** (*source*: [`DataMirrorJobRequestHandler`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/server/src/main/java/org/eclipse/openvsx/mirror/DataMirrorJobRequestHandler.java), [`MirrorExtensionService`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/server/src/main/java/org/eclipse/openvsx/mirror/MirrorExtensionService.java)):
  - it reads upstream's `sitemap.xml`;
  - for each matched extension that has changed, it lists every version on every target platform and verifies each VSIX's signature (`.sigzip` and the public key);
  - it records the files, copies reviews and download counts, and **deletes any local extension that isn't in the matched set**.
- **Choosing what to mirror:** `include-extensions` / `exclude-extensions` accept `ns.name` or `ns.*`. There's **no version selector**: every version on every platform of a matched extension is mirrored. Narrowing the list purges what was already mirrored, and anything published locally is purged too. A mirror can't also be your own registry (*source*: `doc/mirror.md` § "A partial mirror deletes everything it does not match").
- **Bytes aren't copied:**
  - "The packages themselves are **not** copied. The job downloads each one to read and verify it, records what it found, and throws the file away" (*source*: `doc/mirror.md`).
  - The code agrees. `PublishExtensionVersionService.mirrorResource` records size and storage type and never uploads ("mirror mode serves resources on the fly") ([source](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/server/src/main/java/org/eclipse/openvsx/publish/PublishExtensionVersionService.java)).
  - So the mirror must use **object storage that already holds upstream's files under the same keys**. The example points at open-vsx.org's Azure container.
  - **Local file storage doesn't work in mirror mode:** versions stay inactive and log "vsix is invalid" (*source*: `doc/mirror.md` § Storage).
- **Air-gapped:** mirror mode needs upstream on every run. For an isolated copy, the doc's advice is to publish VSIX files you already hold into an ordinary registry with `ovsx publish` (*source*: `doc/mirror.md` § Air-gapped machines).
- **Inferred:** to get local bytes from a mirror, we'd have to copy open-vsx.org's blobs into our own S3 bucket (Garage) ourselves, under Open VSX's key layout, then run the mirror over them. The mirror job doesn't do that copy, and there's no documented tool for it.

### What it needs

- **Server:** the `openvsx-server` Spring Boot image, plus `application.yml` (*source*: [wiki: Deploying Open VSX](https://github.com/eclipse/openvsx/wiki/Deploying-Open-VSX)). Release v1.5.0 came out 2026-12-10 (*source*: GitHub releases API).
- **PostgreSQL** for metadata (*source*: same wiki page).
- **Search:** Elasticsearch by default. Database search or no search also work (`ovsx.elasticsearch.enabled`, `ovsx.databasesearch.enabled`) (*source*: wiki, [`configuration.md`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/doc/configuration.md)).
- **File storage:** `azure-blob`, `google-cloud` or `aws`, which "also covers S3-compatible stores", with `path-style-access`. Local storage is out in mirror mode (*source*: `doc/mirror.md`). **Inferred:** Garage should work as the `aws` backend, but this is untested.
- **Login:** OAuth (GitHub by default), needed only for publishing.
- **open-vsx.org's own deployment, as a scale reference:**
  - 2 server pods (up to 5 CPU and 8 GB each) and 3 Elasticsearch pods (up to 4 CPU and 6 GB each);
  - Postgres at 39 GB and Azure Blob at **1.5 TB**.
  - (*source*: [open-vsx.org wiki: Deployment Details](https://github.com/EclipseFdn/open-vsx.org/wiki/Deployment-Details).) The page lists Spring Boot 3.1.0 and Java 17, so it dates from about 2023 and the numbers are old.

### How big it is

No current published total exists. The 1.5 TB above is about three years old and counts every file type. So I estimated from the live API (*measured*, 2026-12-19):

- **Counting:**
  - `/api/v2/-/query?includeAllVersions=true&size=1` reports `totalSize` **401,970** active files, where a file is one version for one target platform.
  - 271,236 of them are `universal` and 130,734 are platform builds (linux-arm64 16,767; linux-x64 20,810; darwin-arm64 20,901; win32-x64 20,990; …).
  - With `includeAllVersions=false`, the latest file per extension and platform comes to **29,565**.
  - `/api/-/search` reports 25,525 extensions.
- **Sizing:**
  - 60 random files per stratum (universal or platform, all or latest), each picked by a random `offset` within its platform's count.
  - Each file's size comes from `downloadSizes` in its version metadata.
  - About 480 requests, paced under the free tier.

| Population | Files | Mean size (median) | Estimate (95% CI) |
| --- | --- | --- | --- |
| All versions, universal | 271,236 | 9.8 MB (1.2 MB) | 2.7 TB |
| All versions, platform builds | 130,734 | 25.8 MB (13.5 MB) | 3.4 TB |
| **All versions** | **401,970** | | **≈ 6.0 TB (3.2–8.8 TB)** |
| Latest only, universal | 24,954 | 0.9 MB (0.2 MB) | 23 GB |
| Latest only, platform builds | 4,611 | 30.8 MB (12.0 MB) | 142 GB |
| **Latest only** | **29,565** | | **≈ 165 GB (107–224 GB)** |

- **The distribution is heavy-tailed.** One 114 MB sample moved the all-versions universal estimate by about 1 TB, which is why the interval is wide. The order of magnitude, terabytes for all versions and about 0.1–0.2 TB for the latest only, is solid.
- **Pre-releases** were 22% of all sampled files (26 of 120). rust-analyzer alone publishes a pre-release every day for 9 platforms.
- **What our own copy would hold (inferred):**
  - 20–40 extensions;
  - 2 targets;
  - 2–3 versions each kept while recipes name them;
  - at the measured 6–17 MB each, that's **under 2 GB**.
- **Time for a full copy (inferred):**
  - It takes 1 request per file just to download (mirror mode also fetches metadata, the signature and the key), so 400k–1.6M requests. At 10,800/hour that's **about 1.5–6 days** of requests.
  - 6 TB at the 3–7 MB/s measured here is **about 10–23 days** of transfer.

## 2. Rate limits on open-vsx.org

- **Free tier: "< 3 requests per second (RPS) / <10,800 Requests Per Hour"**. Pacing must stay under 3/s as well as under the hourly total. It covers "extension searches, metadata retrievals, and downloads via IDEs or CLI tools". Over the limit, the API returns 429 with an RFC 9457 body (*source*: [open-vsx.org wiki: Rate Limits and Usage Tiers](https://github.com/EclipseFdn/open-vsx.org/wiki/Rate-limiting)).
- **Paid tiers:** Enterprise < 15 RPS, Enterprise XL ≤ 50 RPS, Platform > 50 RPS, assigned by token or network configuration (*source*: same page).
- **OSS projects** "that require higher usage limits for build systems or CI/CD pipelines" can apply for elevated access at managed.open-vsx.org/contact (*source*: same page).
- **How it's keyed:** limits apply "per customer identity (token, CIDR, session, or IP)". There are "no plans on limiting downloads per extension" (*source*: [EclipseFdn/open-vsx.org#6457](https://github.com/EclipseFdn/open-vsx.org/issues/6457), Eclipse staff). Production config enables `ovsx.rate-limit` with tokens prefixed `ovsx_rl_` and the client IP taken from Fastly's `X-Fastly-Real-IP` (*source*: [`application-production.yml`](https://github.com/EclipseFdn/open-vsx.org/blob/main/configuration/application-production.yml)).
- **Shared egress:** "multiple users may share a single egress IP address. Collective traffic from one network may trigger the community limit" (*source*: Rate-limiting wiki § Troubleshooting). This matters on a campus NAT. **Inferred:** students installing their own extensions from one cluster egress IP count together.
- **Measured:**
  - Uncached API responses carry `x-ratelimit-limit: 10800` and `x-ratelimit-remaining`. Responses served from Fastly's cache didn't.
  - VSIX URLs answer `302` to `openvsx.eclipsecontent.org`, behind Fastly (`via: varnish`, `cache-control: max-age=604800`).
  - **Inferred:** the redirect counts as one API request, and the CDN download probably doesn't. Unconfirmed.
- **Background:** Eclipse announced the limits on 2026-02-11, aimed at "sustained, high-volume automated consumers" ([Eclipse blog](https://blogs.eclipse.org/node/8762)). The tracking issue [#5970](https://github.com/EclipseFdn/open-vsx.org/issues/5970) is closed.
- **The changes feed:** `GET /api/-/version-changes` is "a preview endpoint". It lists every version that becomes `ACTIVE`, `INACTIVE` or `REMOVED`, with a cursor, and is cacheable for 60 s. It has "no dedicated rate limit beyond the one-minute cache" (*source*: [wiki: Registry Changes Feed](https://github.com/eclipse/openvsx/wiki/Registry-Changes-Feed)). *Measured:* it works on open-vsx.org today and returned the rate-limit header. Most 1000-entry pages took about 1 s, but some took over 50 s, so paging the whole history was too slow to finish here.

## 3. Licensing

### What the sources say

- **Open VSX Terms of Use** ([open-vsx.org/terms-of-use](https://open-vsx.org/terms-of-use), dated 2021-02-11):
  - The site "makes available Content from entities other than the Eclipse Foundation ('Third Party Publishers'), under terms and licenses (**including proprietary licenses**) provided by such Third Party Publishers. **It is your responsibility** when accessing and using any Content to comply with terms and licenses associated with that Content."
  - "By making the Content available … neither the Eclipse Foundation nor the Members **grant any licenses** to any copyrights, patents or any other intellectual property rights in the Content."
  - Downloading means accepting the terms. The web UI's download button says "By clicking download, you accept this website's Terms of Use" (*measured*: the site's JS bundle).
  - The terms say nothing about mirroring, bulk download or automated access. Those are governed in practice by the rate limits above.
- **Publisher Agreement** ([v1.1, Sept 2025](https://eclipse.dev/legal/documents/eclipse-openvsx-publisher-agreement.pdf)):
  - §3(e): the publisher grants **Eclipse** the right to "host, install, use, reproduce, transmit … and make available to end-users (including through multiple tiers of distribution)" the offering, "for purposes of exercising Eclipse's rights and responsibilities under this Agreement". That grant is to Eclipse, not to us.
  - §4(a): "All Registry Offerings … must be licensed to end-users … If you fail to specify a license … the Offering … will be made available under the MIT license … Such licenses and grants will be between you and licensees and end users."
- **Eclipse FAQ** ([Open VSX Registry FAQ](https://www.eclipse.org/legal/open-vsx-registry-faq/), updated 2024-05-08):
  - "all extensions must be licensed";
  - the licence goes "in the package.json manifest";
  - a licence "not recognized as an open source license by the Open Source Initiative" is allowed;
  - extensions are "made available without fee, subject to the terms of the respective licenses".
  - It doesn't mention redistribution or mirroring.
- **Microsoft:**
  - The Marketplace's terms limit its offerings to Microsoft's products, so it can't be a source (*source*: [our earlier research, #115](https://github.com/pedagog-org/pedagog/issues/115)).
  - Pylance and cpptools are licensed only for Microsoft products. *Measured:* `ms-python/vscode-pylance`, `ms-vscode/cpptools` and `ms-vscode/cpptools-extension-pack` all return 404 on Open VSX.
  - `ms-python.python` (MIT on Open VSX) still lists `ms-python.vscode-pylance` among its `bundledExtensions`, so a pack resolver would go looking for it. #121 already rules out installing pack members automatically.
- **Per-version licence data:**
  - The API returns `license` per version, copied from the publisher's `package.json`. The server checks only its characters and length, not whether it's a valid SPDX expression (*source*: [`ExtensionProcessor.java`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/server/src/main/java/org/eclipse/openvsx/ExtensionProcessor.java) L347, [`ExtensionValidator.java`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/server/src/main/java/org/eclipse/openvsx/ExtensionValidator.java) L127–128).
  - It also returns `files.license`, the licence file inside the VSIX (*measured*: e.g. `…/rust-lang/rust-analyzer/0.4.3159/file/LICENSE.txt`, licence `MIT OR Apache-2.0`).
  - The field can be any string. In a random sample of 120 latest-version files (*measured*):
    - 82 (68%) carry a clean SPDX licence (MIT 66, Apache-2.0 9, AGPL-3.0-only 3, and others);
    - 17 (14%) carry none;
    - 14 (12%) say `SEE LICENSE IN <file>`, including `dotnetdev-kr-custom.csharp`'s `RuntimeLicenses/license.txt`. That's a third party's C# build, and its licence wasn't inspected here. It shows why proprietary-looking re-uploads need review;
    - 2 say `UNLICENSED`, npm's word for "no permission granted";
    - the rest aren't SPDX (`GPLv3`, `Vim`).
  - For an empty licence, Publisher Agreement §4(a) says MIT applies when the publisher specified none. *Inferred:* don't rely on that default without looking at the files.

### What that means for us (inferred, not legal advice)

- **Our right to use any extension comes from its publisher's licence, and from nothing else.** Eclipse grants nothing itself, and the Publisher Agreement's distribution grant covers Eclipse only.
- **A private copy of a reviewed set is the low-risk case.** We use each file under its own licence, as any user does. Our images run in our own cluster, and students reach code-server over the network without receiving the image.
- **A full mirror holds every licence at once, including proprietary ones no one has read.** Serving them to others (students, other courses) from our registry is closer to redistribution. That's a reason to avoid it, apart from the cost.
- **Open-source licences still have conditions on copies.** MIT, BSD and Apache require keeping the notice, which the VSIX's own LICENSE file satisfies. GPL-family terms bite only if we distribute images. AGPL's network clause covers modified copies, and we don't modify extensions. If images are ever published (e.g. a public registry), copyleft obligations and source offers apply.
- **Practical rules:**
  1. Only Open VSX (or another gallery whose terms allow use outside Microsoft's products). Never the VS Code Marketplace.
  2. Record the `license` string **per version** in the lock. A publisher can change it between versions.
  3. Accept automatically only SPDX expressions made entirely of identifiers on an allowlist (start with OSI-approved: MIT, Apache-2.0, BSD-2/3-Clause, ISC, MPL-2.0, EPL-2.0, GPL/LGPL/AGPL). Anything else (`SEE LICENSE IN …`, empty, `Proprietary`, unknown) needs a reviewed `license_note` in the lock before it can be used, and the update bot never adds such versions by itself.
  4. Keep the licence with the file. The VSIX already contains it, so vending the VSIX keeps it. Record `files.license`'s URL in the lock for reviewers.
  5. Deny by ID as well as by licence: `ms-python.vscode-pylance`, `ms-vscode.cpptools*`, `ms-dotnettools.*`, `ms-vscode-remote.*`, `ms-vsliveshare.*`, `GitHub.copilot*`. This catches a re-upload with a wrong `license` field.
  6. If we ever publish images outside the cluster, review copyleft entries first.
- **Verify** the licensing conclusions with UF's counsel or licensing office before anything is distributed outside the university. This document isn't legal advice.

## 4. Pull speed (measured)

Setup:
- **Client:** this Mac, curl with `-L`, on a home or office connection.
- **Remote:** open-vsx.org's API URL, which answers 302 to a Fastly-cached `openvsx.eclipsecontent.org`.
- **Local:** `python3 -m http.server` on 127.0.0.1, serving the same files.
- **Files:** each file's sha256 matched Open VSX's published `.sha256`.
- **Runs:** three of each.

| File | Size | open-vsx.org (runs 1 / 2 / 3) | Local (runs 1 / 2 / 3) |
| --- | --- | --- | --- |
| `ms-python.python-2026.14.0@linux-arm64.vsix` | 11.25 MB | 3.98 / 3.22 / 2.13 s | 0.008 / 0.012 / 0.007 s |
| `rust-lang.rust-analyzer-0.4.3159@linux-arm64.vsix` | 16.70 MB | **79.35** / 4.46 / 2.34 s | 0.012 / 0.008 / 0.008 s |
| `detachhead.basedpyright-1.40.2.vsix` (universal) | 6.43 MB | 2.43 / 2.07 / 1.68 s | 0.005 / 0.003 / 0.003 s |
| **All three** | **34.38 MB** | **85.8 / 9.7 / 6.1 s** | **0.025 / 0.023 / 0.018 s** |

- **Remote:**
  - Throughput was 2.1–7.1 MB/s, with 0.45–1.2 s to the first byte (redirect plus CDN).
  - Run 1's rust-analyzer download spent **75 s connecting**. The rest of the transfer was normal. GitHub connections from this machine also timed out intermittently today, so the stall may be local. Either way, network flakiness lands on the build that downloads.
- **Local:** about 1.4–2.2 GB/s, which is loopback and the page cache: an upper bound.
- **Inferred, for the cluster:**
  - Garage on the Pi nodes over 1 GbE would cap at about 110 MB/s, so 34 MB in about 0.3 s, limited by the node's disk.
  - Either way it's 20–300× faster than open-vsx.org, and it doesn't depend on open-vsx.org being up or under its rate limit.
  - The existing ingredient path (Garage, then a presigned URL, then `fetch-ingredients`) already gives this. No new server is needed for builds to pull locally.
- **Compatibility:** the measured rust-analyzer 0.4.3159 is a **pre-release** and needs `engines.vscode ^1.144.0`. pedagog's code-server is 4.127.0 with Code 1.127.0 ([`code-server-releases.md`](../notes/code-server-releases.md)), so this file wouldn't install. See § 5 on choosing versions.

## 5. Options and recommendation

### (a) Self-hosted Open VSX in mirror mode

- **For:**
  - the full catalogue and search;
  - an Open-VSX-compatible gallery, so code-server's `EXTENSIONS_GALLERY` could point at it;
  - students could browse it if `student_extensions` labs ever need that.
- **Against:**
  - It holds no bytes. It needs upstream's blob store, or a copy of it under the same keys, which we'd have to build ourselves (§ 1).
  - It needs a JVM server, Postgres, optionally Elasticsearch, and object storage, all on Raspberry Pis.
  - It copies every version, about 6 TB. There's no option to keep only the latest, which alone would be about 165 GB.
  - It runs against the free rate limit (§ 2).
  - It holds every licence unreviewed (§ 3).
  - It purges anything published locally.
  - It doesn't pin anything. Builds would still need a lock, so it adds a service without removing any work.

### (b) Curated lockfile in the recipes repo (recommended)

- **What it is:**
  - A generated, reviewed file in `recipes/`. The name suggested was `recipes/vscode/extensions.yaml`. *Inferred:* `…/extensions.lock.yaml` signals that tools write it.
  - It records, for each extension version: its source, licence (and the licence file's URL), `engines.vscode`, `extensionDependencies`, `extensionPack` members (for information), pre-release flag, and for each target platform (`linux-arm64`, `linux-x64`, or `universal`) the URL, sha256 and size.
- **How it fits what exists:**
  - Each locked file is an ordinary `Ingredient` (`output`, `sha256`, `url`). `hammer vend`, Garage's `ingredients/sha256/<hex>`, `jobs`' ten-minute sync and `fetch-ingredients` all work unchanged ([ARCHITECTURE § Ingredient Vendoring](../ARCHITECTURE.md#ingredient-vendoring)).
  - Garage *is* the local mirror, holding exactly what recipes pin.
  - The toolchain recipes' `vscode:` addon lines from #121 stay where they are. The lock holds the facts about each version they name.
- **Commands (sketch):**
  - `hammer extensions add <id>[@version]`: resolves the version and runs #121's online checks (exists, platform build or universal, not only a pack, dependencies listed, engine fits, licence). It writes the lock entry and prints the addon line to paste.
  - `hammer extensions update [<id>…]`: for each extension in the lock, finds the newest version that is not a pre-release, whose engine accepts our code-server's VS Code version, and whose licence passes. It adds that version and leaves older ones while recipes still name them.
  - `hammer extensions verify`: re-checks every locked file against the source (sha256 still published, version still active). It flags versions that were changed or removed upstream, which the changes feed can also reveal.
  - `hammer check` (#121 addendum) reads the lock instead of calling Open VSX, for anything already locked.
- **Automation:** a scheduled GitHub Action in `recipes` (it has no workflows yet):
  - weekly, it runs `hammer extensions update` and `verify`;
  - it opens a PR with `gh pr create` and the built-in `GITHUB_TOKEN`, with no third-party action needed;
  - the PR shows each bump, its licence, and its engine;
  - a human merges it, and pedagog's submodule bump follows. Per the merge-method rule, don't squash that recipes PR.
  - The PR can also add the new version to the toolchain's `addons:` list ("versions known to work"), or leave that to a person. That's a policy choice (see questions).
- **Request budget:**
  - Per extension, one `/api/-/query?…&includeAllVersions=true` call, plus about 3 requests per new target file (metadata, `.sha256`, VSIX redirect).
  - 30 extensions on 2 targets comes to about 200–250 requests, a few percent of one hour's free allowance.
- **For:**
  - It reuses the ingredient pipeline, with no new server.
  - It's reviewable in git, reproducible, and fully offline at build.
  - Licences are decided per version.
  - Local dev gets the same files through `hammer vend`.
  - Adding a source later is a code change in hammer, not new infrastructure.
- **Against:**
  - Someone merges PRs.
  - Extensions an instructor adds outside any toolchain (`environment.addons`) aren't in the lock unless added (see questions).
  - There's no browsable gallery for students.

### (c) Other approaches found

- **Coder `code-marketplace`** ([repo](https://github.com/coder/code-marketplace), AGPL-3.0, v2.4.2, active):
  - It's a single Go binary that implements the VS Code gallery API over a directory (or Artifactory) of VSIX files, with no database. `code-marketplace add <vsix|url>` reports dependencies and pack members.
  - code-server points at it with `EXTENSIONS_GALLERY` (`serviceUrl`, `itemUrl`, `resourceUrlTemplate`), behind TLS at the domain root.
  - Coder built it for air-gapped customers.
  - **Fits as an optional later layer on (b)**: if `student_extensions` labs need a gallery, it can serve the *locked* files (e.g. synced from Garage), so students choose from a reviewed list without egress to open-vsx.org.
  - *Inferred:* running it unmodified inside the cluster carries no AGPL obligations. Modifying it and offering it over the network would.
- **Caching proxy (Gitpod's `openvsx-proxy`):** it "stores frequently used requests to the OpenVSX registry and serves these requests in case the upstream OpenVSX registry is down" ([gitpod-io/gitpod `components/openvsx-proxy`](https://github.com/gitpod-io/gitpod/tree/main/components/openvsx-proxy)). It helps availability for live installs, but pins nothing, and Garage already covers builds.
- **Theia's pinned list:** Theia apps declare exact VSIX URLs in `package.json` (`theiaPlugins`, with a `${targetPlatform}` placeholder) and fetch them with `theia download:plugins` ([`@theia/cli` README](https://github.com/eclipse-theia/theia/blob/master/dev-packages/cli/README.md)). This is the same idea as (b), minus hashes and licences.
- **A plain (non-mirror) Open VSX registry filled with `ovsx publish`:** the mirror doc recommends this for isolated setups. It's the same infrastructure as (a), and republishing third-party packages under our registry is redistribution.
- **VSCodium's guidance:** VSCodium's docs on self-hosting name these same two, your own Open VSX or `code-marketplace` ([VSCodium docs/extensions.md](https://github.com/VSCodium/vscodium/blob/master/docs/extensions.md)).

### Recommendation

- **Adopt (b).**
  - It needs no new service, and a reviewed file in the repo is all there is to maintain.
  - Its files reach builds through the ingredient path that already works.
  - Its per-version licence gate covers the licensing risk.
  - The scheduled PR handles "kept up to date".
- **Defer `code-marketplace`** until lab students actually need a gallery.
- **Don't run a mirror.**
- **Tradeoffs to accept:**
  - Bumps wait for a merged PR, so they aren't instant.
  - The engine gate will hold some extensions back until code-server is upgraded. rust-analyzer's newest stable that fits Code 1.127 is **0.3.3113** (2026-11-09). From 0.3.3121 (2026-11-16) every stable needs `^1.144.0` (*measured*, Open VSX query API).

## 6. A model for more marketplaces

The goal: adding a gallery (or another kind of add-on source) means adding an implementation, while the lock format and the build path stay the same.

```rust
/// `vscode:ms-python.python`: the addon namespace (#121), then the source's own id.
pub struct AddonRef { pub namespace: String, pub id: String }

/// What a file is built for; `Universal` when the source has no platform build.
pub enum Target { Universal, Platform(String) } // "linux-arm64", …

pub struct VersionInfo {
    pub version: String,
    pub pre_release: bool,
    pub targets: Vec<Target>,
    pub engine: Option<String>,   // `engines.vscode`, e.g. "^1.95.0"
    pub license: Option<String>,  // as published, per version
    pub published: DateTime,
}

pub struct Resolved {
    pub target: Target,           // what was actually chosen
    pub url: Url,
    pub sha256: [u8; 32],         // from the source's published hash, checked on download
    pub size: u64,
    pub license: Option<String>,
    pub license_url: Option<Url>,
    pub depends: Vec<AddonRef>,   // hard dependencies (`extensionDependencies`)
    pub bundles: Vec<AddonRef>,   // pack members, informational
    pub engine: Option<String>,
}

/// One place add-ons come from. Open VSX today; another VS Code gallery, GitHub
/// releases, or a non-VS Code add-on registry later.
pub trait Source {
    /// Stable key written into the lock (`open-vsx`, `gallery:cs-dept`, `github`).
    fn key(&self) -> &str;
    /// Which addon namespaces it serves (`vscode`).
    fn namespaces(&self) -> &[&str];
    fn versions(&self, addon: &AddonRef) -> Result<Vec<VersionInfo>>;
    /// Prefers `want` (the image's platform) and falls back to `Universal`.
    fn resolve(&self, addon: &AddonRef, version: &str, want: &Target) -> Result<Resolved>;
}
```

- **Implementations:**
  - `OpenVsx { base: Url }` covers open-vsx.org and any Open VSX instance, using `/api/-/query?extensionId=…&includeAllVersions=true` and `/api/{ns}/{name}/{target}/{version}`.
  - A later `VsGallery { service_url }` would speak the VS Code gallery protocol (`extensionquery`), the API that code-server's `EXTENSIONS_GALLERY` and `code-marketplace` implement.
  - `GithubRelease` could reuse `crates/hammer/src/vend/github.rs`.
- **Policy stays outside sources:** the licence allowlist, the deny list, "stable only" and the engine check are one `Policy` applied to `VersionInfo` and `Resolved`, whatever the source.
- **The lock records its sources by key**, so a second gallery is a new `sources:` entry plus an implementation:
  ```yaml
  # recipes/vscode/extensions.lock.yaml (written by `hammer extensions`; reviewed in PRs)
  sources:
    open-vsx: { kind: openvsx, url: https://open-vsx.org }
  extensions:
    ms-python.python:
      "2026.14.0":
        source: open-vsx
        license: MIT
        license_url: https://open-vsx.org/api/ms-python/python/2026.14.0/file/LICENSE.txt
        engine: ^1.95.0
        pre_release: false
        depends: []
        bundles: [ms-python.vscode-pylance, ms-python.debugpy, ms-python.vscode-python-envs]
        files:
          linux-arm64:
            url: https://open-vsx.org/api/ms-python/python/linux-arm64/2026.14.0/file/ms-python.python-2026.14.0@linux-arm64.vsix
            sha256: f93bc60ed560702cbb68aa40ed8168179bf64018cdaaaeacae79ddd829eedcf3
            size: 11247980
    detachhead.basedpyright:
      "1.40.2":
        source: open-vsx
        license: MIT
        engine: ^1.101.0
        files:
          universal:
            url: https://open-vsx.org/api/detachhead/basedpyright/1.40.2/file/detachhead.basedpyright-1.40.2.vsix
            sha256: 9c87b0b992714ca2f9298cb7e98bda621612f0ee96121a8e77ee7fcccce2f351
            size: 6433623
  ```
- **Into builds:** each `files` entry becomes an `Ingredient { output: "<id>-<version>@<target>.vsix", sha256, source: Url(url) }` for the workspace platform layer. Nothing past the lock knows which source a file came from.
- **Other add-on kinds:** a new addon namespace (say `jupyter:` or `pip:`) gets its own lock file and sources. The `Source` trait and `Policy` stay; only `engine` changes meaning (or is `None`).

## Open questions

- **Instructor extras (`environment.addons`):** these are extensions no toolchain declares. #121 has `jobs` lock their sha256 on first fetch. Options:
  - keep that per-upload lock in `jobs` (no repo change, but those files are never reviewed);
  - require every extension to be in the recipes lock (reviewed, slower for instructors);
  - a per-course lock in the database (reviewed by course staff).
- **Bot policy:** may the weekly PR also add new versions to a toolchain's `addons:` list, or only to the lock? And must the kind e2e pass first?
- **Licence allowlist:** start OSI-only, or allow a reviewed exception list (`license_note`)? Should a UF licensing contact confirm the internal-use reading?
- **Targets:** lock both `linux-arm64` and `linux-x64`? The Pis need arm64. kind or CI on x86 may need x64.
- **Garage as an Open VSX `aws` backend** is untested. It matters only if (a) is ever reconsidered.
- **Does the CDN download count** against the 10,800/hour? The sources don't say. The request budget in (b) is small either way.
- **Should the update job read the changes feed** (`/api/-/version-changes`, still "preview") instead of querying each extension? Per-extension queries are simpler and cheap at this size.
- **Signatures:** Open VSX signs VSIXs (`.sigzip`, public key). The mirror verifies them, and so does `ovsx verify <vsix>` (*source*: [`cli/README.md`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/cli/README.md)). Options for (b):
  - run `npx ovsx verify` in the update workflow only, which needs Node in CI but not in hammer;
  - verify in Rust, which means extra code and likely a dependency, so ask first;
  - rely on sha256 alone, as other ingredients do.
- **`ovsx get`** (`--versionRange`, `--metadata`) can download single extensions too. It's a Node CLI, though, and hammer needs only three HTTP endpoints, so it isn't needed.

## Sources

- Open VSX server v1.5.0:
  - [`doc/mirror.md`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/doc/mirror.md)
  - [`doc/configuration.md`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/doc/configuration.md)
  - [`mirror/`](https://github.com/eclipse-openvsx/openvsx/tree/v1.5.0/server/src/main/java/org/eclipse/openvsx/mirror)
  - [`PublishExtensionVersionService.java`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/server/src/main/java/org/eclipse/openvsx/publish/PublishExtensionVersionService.java)
  - [`RegistryAPI.java`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/server/src/main/java/org/eclipse/openvsx/RegistryAPI.java)
  - [`cli/README.md`](https://github.com/eclipse-openvsx/openvsx/blob/v1.5.0/cli/README.md) (`ovsx get`, `--registryUrl`, `ovsx publish`)
- Open VSX wiki:
  - [Deploying Open VSX](https://github.com/eclipse/openvsx/wiki/Deploying-Open-VSX)
  - [Registry Changes Feed](https://github.com/eclipse/openvsx/wiki/Registry-Changes-Feed)
  - [Registry API (Swagger)](https://open-vsx.org/swagger-ui/index.html)
- open-vsx.org:
  - wiki: [Rate limiting](https://github.com/EclipseFdn/open-vsx.org/wiki/Rate-limiting), [Deployment Details](https://github.com/EclipseFdn/open-vsx.org/wiki/Deployment-Details)
  - [`application-production.yml`](https://github.com/EclipseFdn/open-vsx.org/blob/main/configuration/application-production.yml)
  - issues [#5970](https://github.com/EclipseFdn/open-vsx.org/issues/5970), [#6457](https://github.com/EclipseFdn/open-vsx.org/issues/6457)
- Legal:
  - [Open VSX Terms of Use](https://open-vsx.org/terms-of-use)
  - [Open VSX Publisher Agreement v1.1](https://eclipse.dev/legal/documents/eclipse-openvsx-publisher-agreement.pdf)
  - [Open VSX Registry FAQ](https://www.eclipse.org/legal/open-vsx-registry-faq/)
  - [Eclipse.org Terms of Use](https://www.eclipse.org/legal/terms-of-use/)
- Eclipse blog: [Scaling the Open VSX Registry responsibly with rate limiting](https://blogs.eclipse.org/node/8762) (2026-02-11).
- code-server: [FAQ § own marketplace](https://github.com/coder/code-server/blob/main/docs/FAQ.md#how-do-i-use-my-own-extensions-marketplace).
- Other projects:
  - [coder/code-marketplace](https://github.com/coder/code-marketplace)
  - [Gitpod openvsx-proxy](https://github.com/gitpod-io/gitpod/tree/main/components/openvsx-proxy)
  - [Theia CLI](https://github.com/eclipse-theia/theia/blob/master/dev-packages/cli/README.md)
  - [VSCodium extensions doc](https://github.com/VSCodium/vscodium/blob/master/docs/extensions.md)
- Earlier pedagog research: [#115](https://github.com/pedagog-org/pedagog/issues/115), [#121](https://github.com/pedagog-org/pedagog/issues/121), [#134](https://github.com/pedagog-org/pedagog/issues/134).
- Measurements made 2026-12-19 against the live open-vsx.org API: `/api/{ns}/{name}`, `/api/{ns}/{name}/{target}/{version}`, `/api/v2/-/query`, `/api/-/search`, `/api/-/version-changes`, and the per-file `.sha256`.
