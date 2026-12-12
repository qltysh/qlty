FROM lukemathwalker/cargo-chef:0.1.72-rust-latest AS chef
WORKDIR /app

FROM chef AS planner
COPY . .
# More on how cargo-chef works:
# https://github.com/LukeMathWalker/cargo-chef?tab=readme-ov-file#benefits-vs-limitations
RUN cargo chef prepare

FROM chef AS builder
COPY --from=planner /app/recipe.json .
COPY rust-toolchain.toml .
# The line compiles dependencies. Since it's before the COPY line
# it will be cached and not re-run unless the dependencies change.
RUN cargo chef cook --release
COPY . .
ARG QLTY_BUILD_VERSION
# The build context leaves out .git, so the version has to come in as a build argument
RUN test -n "$QLTY_BUILD_VERSION" || { echo "Pass --build-arg QLTY_BUILD_VERSION=<version>, as the usage below shows" >&2; exit 1; }
# The line compiles the application, and will re-run every code change
RUN cargo build --release --bin qlty
RUN mv ./target/release/qlty ./qlty

FROM debian:bookworm-slim AS runtime
RUN apt-get update -yqq && apt-get install -yqq ca-certificates
WORKDIR /app
COPY --from=builder /app/qlty /usr/local/bin/
ENTRYPOINT ["/usr/local/bin/qlty"]

# Example usage:
#
# docker build --build-arg QLTY_BUILD_VERSION="$(git describe --tags --match 'v[0-9]*.[0-9]*.[0-9]*')" -t qltysh/qlty .
# docker run --rm -it -v "$(pwd):/app" qltysh/qlty metrics --all
