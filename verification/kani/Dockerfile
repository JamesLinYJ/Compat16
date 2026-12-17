FROM rust:1.100.1-slim-trixie@sha256:391b75c3f92c9be38199a8c5b93a4e05394f1b33e288aac99f327706f918a578
RUN apt-get update && apt-get install -y --no-install-recommends \
    ca-certificates curl gcc libc6-dev libstdc++6 zlib1g git python3 \
    && rm -rf /var/lib/apt/lists/*
RUN cargo install --locked --version 0.68.0 kani-verifier
RUN cargo kani setup && kani --version
# Use CBMC's SMT backend for the full-width DIV and IDIV checks.
RUN apt-get update && apt-get install -y --no-install-recommends z3 \
    && rm -rf /var/lib/apt/lists/* && z3 --version
WORKDIR /work
