# homelab-rust

A lightweight, self-hosted homelab dashboard and live service status monitor built with **Rust** (Axum, Tokio, Rusqlite, Reqwest, Rust-Embed) and a **Vue.js** single-page frontend embedded directly into the compiled binary.

Designed to run cleanly on Linux servers and **Android (Termux)**, with real-time WebSocket updates, DNS/hosts resolution, explicit port tracking, and optional dynamic polling intervals to balance responsiveness with battery life.

![App Screenshot](Screenshot.png)

## Features

- **Single-Binary Deployment:** Embeds the built Vue (`frontend/dist`) assets into the Rust executable via `rust-embed`, with SPA fallback routing.
- **SQLite Persistence (WAL Mode):** Stores service bookmarks (`name`, `url`, `icon`, `sort_order`) locally using `rusqlite` in WAL mode.
- **TCP & HTTP Liveness Probing:**
  - Measures response latency (`ms`) and reports clear status details (`TCP OK`, `HTTP 200`, `HTTP 404`, `TCP Connection Failed`, `DNS Resolution Failed`, etc.).
  - Supports explicit ports (such as `192.168.8.100:8080`) and IPv4/IPv6 formatting.
  - Treats `HTTP 404` as online when configured so API/backend services without a root `/` page still report accurately.
  - Reads local `hosts` files (including Termux `PREFIX/etc/hosts` and `/etc/hosts`) and caches DNS lookups with invalidation on failure.
- **Live WebSocket Updates:** Broadcasts status, latency, detail, and resolved IP changes over `/ws` so connected browser clients update automatically, with automatic reconnects and tab visibility sync on the frontend.
- **Reverse Proxy Friendly:** Works directly on its listen port or behind reverse proxies such as Caddy or Cloudflare.

## Tech Stack

- **Backend:** Rust, Axum, Tokio, Reqwest, Rusqlite, Rust-Embed
- **Frontend:** Vue.js, Vite

## Project Structure

```text
.
├── src/
│   ├── main.rs       # App setup, state initialization, Axum server
│   ├── routes.rs     # REST API (/api/apps, CRUD/reordering), /ws, embedded static handler
│   ├── monitor.rs    # Background async liveness probe loops & state change logging
│   ├── network.rs    # TCP/HTTP probes, latency measurement, DNS & hosts resolution
│   └── state.rs      # Shared state, SQLite handle, status map, DNS cache, broadcast channel
├── frontend/
│   ├── src/          # Vue components (App.vue, AppCard.vue, etc.)
│   └── dist/         # Production build output embedded by Rust
└── Cargo.toml
```



## Building & Running

### 1. Build the Frontend

Bash

```shell
cd frontend
npm install
npm run build
```

### 2. Build & Run the Rust Backend

Bash

```shell
cd ..
cargo build --release
./target/release/homelab-rust
```

> **Note on Termux (Android):** Ensure you have a `release` build (`cargo build --release`) and keep a wake lock (`termux-wake-lock`) if you need background monitoring to stay active while the screen is off.

## Configuration & Polling Behavior

- **Active vs. Idle Polling:** You can run a fixed fast interval (e.g., every `5s`) for maximum live responsiveness, or adjust the probe loop in `src/monitor.rs` based on active WebSocket watchers (`ws_tx.receiver_count() > 0`) to reduce CPU/network wakeups when no browser tab is open.
- **Reverse Proxies (Caddy / Cloudflare):** Ensure `/ws` is forwarded with WebSocket upgrade support and that your proxy does not buffer or drop long-lived WebSocket connections prematurely.

## License

MIT GPL-3.0

