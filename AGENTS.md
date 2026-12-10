# Agent instructions

- **Always commit after making changes.**

## Releasing

Before tagging a release:

1. Bump `version` in `Cargo.toml` and update `Cargo.lock`. The version appears
   in NIP-11 and on the landing page.
2. Add a `## [X.Y.Z]` section to `CHANGELOG.md` for the release notes.
3. Commit, tag with `git tag -a vX.Y.Z`, and push both.
4. Attach the binaries and packages to the GitHub release and use the matching
   changelog section as its notes.

To build a release on Linux, `contrib/release/tools.sh` installs zig,
cargo-zigbuild and nfpm, pinned with their checksums:

```sh
export PATH="$(contrib/release/tools.sh ~/.cache/nostr-buzz-relay-release-tools):$PATH"
contrib/release/build.sh dist                  # both architectures, or name one
version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml)"
for arch in x86_64 aarch64; do
    contrib/package/build.sh "$version" "$arch" "dist/nostr-buzz-relay-$version-linux-$arch" dist
done
```

The packages' install scripts are `contrib/package/*.sh`, each run by both
dpkg and rpm, which pass them different arguments.
