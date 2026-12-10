#!/bin/sh
# After the files are gone, for both packages. The sbc-nostr-relay user and
# /var/lib/sbc-nostr-relay stay: the database is the one thing a reinstall can't
# get back.
set -e

if [ -d /run/systemd/system ]; then
    systemctl daemon-reload
fi
