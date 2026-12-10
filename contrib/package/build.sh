#!/bin/sh
# Package a release binary as a .deb and an .rpm, with nfpm
# (https://nfpm.goreleaser.com). Run from the repository root:
#
#   contrib/package/build.sh VERSION ARCH BINARY OUTDIR
#
# ARCH is x86_64 or aarch64. Writes nostr-buzz-relay-VERSION-linux-ARCH.deb and .rpm
# to OUTDIR.
set -eu

if [ $# -ne 4 ]; then
    echo "Usage: $0 VERSION ARCH BINARY OUTDIR" >&2
    exit 2
fi
version="$1"
arch="$2"
binary="$3"
outdir="$4"

# nfpm's architectures are Go's; it names them the rpm way itself.
case "$arch" in
    x86_64) nfpm_arch=amd64 ;;
    aarch64) nfpm_arch=arm64 ;;
    *)
        echo "Unknown architecture $arch: use x86_64 or aarch64." >&2
        exit 2
        ;;
esac

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT

# contrib/nostr-buzz-relay.service and nostr-buzz-relay.example.toml are written for an
# install by hand; the package puts the binary in /usr/bin and the data in
# /var/lib/nostr-buzz-relay, which the nostr-buzz-relay user's default wouldn't be. url
# is commented out, so the service refuses to start until it is set.
sed 's|/usr/local/bin/nostr-buzz-relay|/usr/bin/nostr-buzz-relay|g' contrib/nostr-buzz-relay.service > "$stage/nostr-buzz-relay.service"
sed -e 's|^url = \(.*\)$|#url = \1|' \
    -e 's|^#data_dir = "/var/lib/nostr-buzz-relay"$|data_dir = "/var/lib/nostr-buzz-relay"|' \
    nostr-buzz-relay.example.toml > "$stage/nostr-buzz-relay.toml"
if ! grep -qx 'ExecStart=/usr/bin/nostr-buzz-relay --config /etc/nostr-buzz-relay/nostr-buzz-relay.toml' "$stage/nostr-buzz-relay.service" \
    || grep -q '^url' "$stage/nostr-buzz-relay.toml" \
    || ! grep -qx 'data_dir = "/var/lib/nostr-buzz-relay"' "$stage/nostr-buzz-relay.toml"; then
    echo "contrib/nostr-buzz-relay.service or nostr-buzz-relay.example.toml changed shape; update $0 to match." >&2
    exit 1
fi

cp "$binary" "$stage/nostr-buzz-relay"
cp LICENSE contrib/package/nfpm.yaml contrib/package/*.conf contrib/package/post*.sh contrib/package/pre*.sh "$stage/"
cp assets/fonts/*-OFL.txt "$stage/"

mkdir -p "$outdir"
outdir="$(cd "$outdir" && pwd)"
export NOSTR_BUZZ_RELAY_VERSION="$version" NOSTR_BUZZ_RELAY_ARCH="$nfpm_arch"
for packager in deb rpm; do
    (cd "$stage" && nfpm package --packager "$packager" --target "$outdir/nostr-buzz-relay-$version-linux-$arch.$packager")
done
