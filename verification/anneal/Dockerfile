FROM rust:1.100.1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578
RUN apt-get update && apt-get install -y --no-install-recommends \
    bubblewrap ca-certificates curl gcc libc6-dev libstdc++6 zlib1g \
    && rm -rf /var/lib/apt/lists/*
ENV CARGO_BUILD_JOBS=4
RUN cargo install --locked --version 0.2.0-alpha.18 cargo-anneal
RUN useradd --create-home --uid 10001 verifier
USER verifier
ENV HOME=/home/verifier
RUN cargo-anneal setup
WORKDIR /work
ENTRYPOINT ["cargo-anneal", "verify", "--request", "request.json", "--receipt-out", "/out/receipt.json"]
