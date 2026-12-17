FROM compat16-anneal:0.2.0-alpha.18 AS solver
USER root
RUN apt-get update && apt-get install -y --no-install-recommends g++ make \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /build
# Match Lean 4.35's LRAT producer. Debian trixie's 1.7.4 cannot supply it.
RUN curl -fsSL --retry 3 -o src.tar.gz https://codeload.github.com/arminbiere/cadical/tar.gz/refs/tags/rel-2.1.2 \
    && echo '292c2bb8d712d6d05fce3d3df63b922b8fa45e03974a79f7bae5bf68c284f131  src.tar.gz' | sha256sum -c - \
    && tar -xzf src.tar.gz --strip-components=1 \
    && ./configure && make -j4 cadical

FROM compat16-anneal:0.2.0-alpha.18
COPY --from=solver /build/build/cadical /usr/local/bin/cadical
ENTRYPOINT ["/bin/sh", "-ec", "exec ~/.cache/anneal/toolchain/*/lean/bin/lean -DwarningAsError=true \"$@\"", "lean"]
