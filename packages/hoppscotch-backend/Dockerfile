FROM rust:1.91-bookworm AS dev
WORKDIR /src
COPY packages/hoppscotch-backend/prisma/migrations ./prisma/migrations
COPY packages/hoppscotch-backend/rust ./rust
CMD ["cargo", "run", "--locked", "--manifest-path", "rust/Cargo.toml"]

FROM dev AS builder
RUN cargo build --locked --release --manifest-path rust/Cargo.toml

FROM debian:bookworm-slim AS prod
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates libssl3 && rm -rf /var/lib/apt/lists/*
COPY --from=builder /src/rust/target/release/hoppscotch-backend /usr/local/bin/
ENV PRODUCTION=true
CMD ["hoppscotch-backend", "serve"]
EXPOSE 3170
