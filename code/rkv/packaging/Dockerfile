# Build from code/:  docker build -f rkv/packaging/Dockerfile -t rkv .
# ANCHOR: dockerfile
# Stage 1: compile. Alpine's Rust targets musl, which links fully statically.
FROM rust:1.100-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
RUN cargo build --locked --profile release-lto -p rkv \
 && mkdir /empty-data

# Stage 2: nothing but the binary. No shell, no libc, no package manager.
FROM scratch
COPY --from=build /src/target/release-lto/rkv /rkv
COPY --from=build --chown=65534:65534 /empty-data /data
USER 65534:65534
VOLUME /data
EXPOSE 7878 9090
# rkv handles SIGTERM (docker stop) and drains within --shutdown-grace (5 s),
# inside docker's default 10 s stop timeout.
ENTRYPOINT ["/rkv", "serve", "--dir", "/data", "--addr", "0.0.0.0:7878", "--metrics-addr", "0.0.0.0:9090"]
# ANCHOR_END: dockerfile
