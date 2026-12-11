# syntax=docker/dockerfile:1
# Imagen del servidor de la microcuenca.
#   docker build -t microcuenca-servidor .                 (imagen final)
#   docker build --target pruebas -t mc-pruebas .           (ejecuta las pruebas)

# ---------- Dependencias (capa en caché mientras no cambie Cargo.lock) ----------
FROM rust:1-slim-bookworm AS base
WORKDIR /app
COPY Cargo.toml Cargo.lock ./
RUN mkdir src && echo "fn main() {}" > src/main.rs \
 && cargo build --release --locked \
 && rm -rf src target/release/deps/microcuenca_servidor* target/release/microcuenca-servidor*
COPY src ./src
RUN touch src/main.rs

# ---------- Pruebas ----------
FROM base AS pruebas
RUN cargo test --release --locked

# ---------- Compilación ----------
FROM base AS compilacion
RUN cargo build --release --locked

# ---------- Imagen final (~90 MB, sin compilador) ----------
FROM debian:bookworm-slim
RUN useradd --system --uid 10001 --no-create-home mc \
 && mkdir -p /datos /config && chown mc /datos
COPY --from=compilacion /app/target/release/microcuenca-servidor /usr/local/bin/microcuenca-servidor
USER mc
WORKDIR /datos
EXPOSE 8080
HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD ["microcuenca-servidor", "--salud"]
ENTRYPOINT ["microcuenca-servidor"]
CMD ["/config/config.toml"]
