# code-server releases

Pedagog runs its fork of code-server, **pedagog-org/code-server** (`v<upstream>-pedagog.N`),
pinned by sha256 in recipes' `platforms/ubuntu-22/workspace.yaml`.

How to merge upstream, cut a release, audit it (pedagog-checks, CodeQL, Trivy), publish it,
update recipes and roll back lives in the fork, next to the workflows it describes:
[`PEDAGOG-RELEASING.md`](https://github.com/pedagog-org/code-server/blob/main/PEDAGOG-RELEASING.md).
This note used to hold those steps; they moved there so the two can't drift apart.
