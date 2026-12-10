#!/bin/sh
# Package a release binary as a .deb and an .rpm, with nfpm
# (https://nfpm.goreleaser.com). Run from the repository root:
#
#   contrib/package/build.sh VERSION ARCH BINARY OUTDIR
#
# ARCH is x86_64 or aarch64. Writes sbc-nostr-relay-VERSION-linux-ARCH.deb and .rpm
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

# contrib/sbc-nostr-relay.service and sbc-nostr-relay.example.toml are written for an
# install by hand; the package puts the binary in /usr/bin and the data in
# /var/lib/sbc-nostr-relay, which the sbc-nostr-relay user's default wouldn't be. url
# is commented out, so the service refuses to start until it is set.
sed 's|/usr/local/bin/sbc-nostr-relay|/usr/bin/sbc-nostr-relay|g' contrib/sbc-nostr-relay.service > "$stage/sbc-nostr-relay.service"
sed -e 's|^url = \(.*\)$|#url = \1|' \
    -e 's|^#data_dir = "/var/lib/sbc-nostr-relay"$|data_dir = "/var/lib/sbc-nostr-relay"|' \
    sbc-nostr-relay.example.toml > "$stage/sbc-nostr-relay.toml"
if ! grep -qx 'ExecStart=/usr/bin/sbc-nostr-relay --config /etc/sbc-nostr-relay/sbc-nostr-relay.toml' "$stage/sbc-nostr-relay.service" \
    || grep -q '^url' "$stage/sbc-nostr-relay.toml" \
    || ! grep -qx 'data_dir = "/var/lib/sbc-nostr-relay"' "$stage/sbc-nostr-relay.toml"; then
    echo "contrib/sbc-nostr-relay.service or sbc-nostr-relay.example.toml changed shape; update $0 to match." >&2
    exit 1
fi

cp "$binary" "$stage/sbc-nostr-relay"
cp LICENSE contrib/package/nfpm.yaml contrib/package/*.conf contrib/package/post*.sh contrib/package/pre*.sh "$stage/"
cp assets/fonts/*-OFL.txt "$stage/"

mkdir -p "$outdir"
outdir="$(cd "$outdir" && pwd)"
export SBC_NOSTR_RELAY_VERSION="$version" SBC_NOSTR_RELAY_ARCH="$nfpm_arch"
for packager in deb rpm; do
    (cd "$stage" && nfpm package --packager "$packager" --target "$outdir/sbc-nostr-relay-$version-linux-$arch.$packager")
done
