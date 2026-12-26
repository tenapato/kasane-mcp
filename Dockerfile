FROM golang:1.27.1-alpine AS build
WORKDIR /src
COPY go.mod go.sum ./
RUN go mod download
COPY . .
RUN CGO_ENABLED=0 go build -trimpath -ldflags='-s -w' -o /out/kasane ./cmd/kasane

FROM alpine:3.22 AS runtime
RUN addgroup -S kasane && adduser -S -G kasane kasane
COPY --from=build /out/kasane /usr/local/bin/kasane
USER kasane
EXPOSE 9090
ENTRYPOINT ["/usr/local/bin/kasane"]
CMD ["serve"]

# Only built by request. The default image keeps its Go-only dependency set.
FROM rust:1-alpine AS reader-build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY hosted/ hosted/
COPY internal/store/task.sql internal/store/task.sql
COPY reader/ reader/
RUN cargo build --release --locked --manifest-path reader/Cargo.toml

FROM runtime AS with-reader
COPY --from=reader-build /src/reader/target/release/kasane-reader /usr/local/bin/kasane-reader

FROM runtime AS default
