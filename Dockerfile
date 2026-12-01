# Cut Search as a container: a static Rust binary on a small Alpine image.
FROM rust:1-alpine AS build
RUN apk add --no-cache musl-dev build-base cmake perl
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p cut-search

FROM alpine:3
# Root certificates for HTTPS to the search engines.
RUN apk add --no-cache ca-certificates && adduser -D -H cut && mkdir -p /app/data && chown cut:cut /app/data
COPY --from=build /src/target/release/cut-search /usr/local/bin/cut-search
WORKDIR /app
# Connection settings saved from the settings page live in data/; mount a volume there to keep them.
ENV HOST=0.0.0.0 PORT=8080
EXPOSE 8080
USER cut
CMD ["cut-search"]
