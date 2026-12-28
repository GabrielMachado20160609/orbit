# Optional orbit-server image (Linux ARM64 / x86_64).
# Note: the container needs each project's tools (git, node, rust, claude, codex, agy) mounted
# or installed; on the Oracle Always Free machine with Coolify, prefer the systemd unit in
# `packaging/orbit-server.service`, running as the dedicated `orbit` user.

FROM rust:1.86-bookworm AS builder
WORKDIR /src
COPY . .
RUN cargo build --release --package orbit-server

FROM debian:bookworm-slim
# DL3008 is ignored on purpose: pinning the exact version of each apt package
# would break the build once the bookworm repository dropped that version;
# the image is optional and should pick up the current base fixes.
# hadolint ignore=DL3008
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates git curl bash openssh-client \
    && rm -rf /var/lib/apt/lists/* \
    && useradd -m -u 10001 -s /bin/bash orbit \
    && mkdir -p /home/orbit/.config/orbit-server /home/orbit/.local/state/orbit-server /home/orbit/projects \
    && chown -R orbit:orbit /home/orbit

COPY --from=builder /src/target/release/orbit-server /usr/local/bin/orbit-server

# Numeric UID of the orbit user created above (same user, no name).
USER 10001
WORKDIR /home/orbit
ENV ORBIT_SERVER_CONFIG=/home/orbit/.config/orbit-server/config.toml
ENV ORBIT_SERVER_STATE_DIR=/home/orbit/.local/state/orbit-server
ENV ORBIT_SERVER_SOCKET=/home/orbit/.local/state/orbit-server/orbit-server.sock

ENTRYPOINT ["/usr/local/bin/orbit-server", "run"]
