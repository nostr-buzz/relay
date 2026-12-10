FROM rust:1.99.0-bookworm@sha256:114c7a4425406451c2866b6aafe69fe29b1b298832db1277d411ac73c82d04d6 AS build
WORKDIR /src
RUN apt-get update && apt-get install -y --no-install-recommends clang cmake pkg-config libssl-dev \
    && rm -rf /var/lib/apt/lists/*
COPY Cargo.toml Cargo.lock ./
COPY vendor/ vendor/
COPY contrib/container/fetch-dependencies /tmp/fetch-dependencies
RUN mkdir src && touch src/main.rs && bash /tmp/fetch-dependencies
COPY src/ src/
COPY assets/ assets/
COPY nostr-buzz-relay.example.toml ./

FROM build AS test
RUN cargo test --jobs 4 --locked --offline

FROM test AS security-test
RUN cargo test --jobs 4 --locked --offline --lib admin \
    && cargo test --jobs 4 --locked --offline --lib auth

FROM build AS binary
# Full LTO can exhaust memory when the shared CI runner host has other jobs.
RUN CARGO_PROFILE_RELEASE_LTO=false cargo build --jobs 4 --release --locked --offline --bin nostr-buzz-relay

FROM debian:bookworm-slim@sha256:e67eeead736ff7bbe258ef088bff683635c561b1fcfefad0806c1df4ab49ce0e
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl jq libssl3 \
    && rm -rf /var/lib/apt/lists/* \
    && groupadd --gid 10001 relay && useradd --uid 10001 --gid 10001 --no-create-home relay \
    && install -d -o relay -g relay -m 0700 /var/lib/nostr-buzz-relay
COPY --from=binary /src/target/release/nostr-buzz-relay /usr/local/bin/nostr-buzz-relay
COPY --chmod=0555 contrib/container/read-only /usr/local/bin/nostr-buzz-relay-read-only
COPY contrib/container/relay.toml /etc/nostr-buzz-relay/nostr-buzz-relay.toml
USER 10001:10001
EXPOSE 13131
ENTRYPOINT ["/usr/local/bin/nostr-buzz-relay"]
