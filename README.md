# insider-hyper

Telegram bot that watches for **freshly created wallets that fund Hyperliquid with ≥ $500k margin and open a position** and posts an alert to a Telegram chat: margin size, leverage, side (long/short), token, and total position value.

## How it works

Every USDC that funds a Hyperliquid perps account flows through the Hyperliquid bridge contract on Arbitrum (`0x2Df1c51E09aECF9cacB7bc98cb1742757f163dF7`). The bot runs two stages:

**Stage 1 — discovery.** Polls Arbitrum for USDC `Transfer` events into the bridge. Each depositor with ≥ `MIN_DEPOSIT_USDC` is checked for freshness:
   - **Arbitrum nonce** — a freshly created wallet has sent only a handful of txs.
   - **Hyperliquid ledger history** — first-ever deposit, or account younger than `NEW_ACCOUNT_MAX_AGE_HOURS`.

Fresh wallets go on a persistent **watchlist**.

**Stage 2 — margin watch.** Every poll cycle the bot re-reads each watched wallet's perps clearinghouse state. As soon as the wallet's **margin (perp account value) reaches `MIN_MARGIN_USD`** and it **has an open position**, it sends the alert — margin, leverage, side, token, entry price, total position value, unrealized PnL — and stops watching that wallet. Watches expire after `WATCH_HOURS`.

## Run

```bash
cp .env.example .env   # fill in TELEGRAM_BOT_TOKEN and TELEGRAM_CHAT_ID
cargo run --release
```

Without Telegram credentials the bot runs in **dry-run mode** and prints the notifications to the console — useful for testing.

Useful flags/env:

- `cargo run -- --once` — single scan cycle, then exit (testing).
- `NOTIFY_ONLY_NEW=false MIN_MARGIN_USD=100000 BACKFILL_MINUTES=180 cargo run -- --once` — watch *all* depositors and lower the margin bar, to see real alerts immediately.
- State (last scanned block, watchlist, already-notified wallets) persists in `state.json`; delete it to re-scan.

## Deploy

**Docker (recommended):**

```bash
cp .env.example .env   # fill in token + chat id
docker compose up -d --build
docker compose logs -f
```

`state.json` persists in `./data` via the volume mount.

**systemd (bare VPS):** see the install steps commented at the top of `insider-hyper.service`.

## Notes

- "Fresh wallet" = Arbitrum nonce ≤ `MAX_WALLET_NONCE` **or** first-ever Hyperliquid deposit **or** first Hyperliquid activity younger than `NEW_ACCOUNT_MAX_AGE_HOURS`. Set `NOTIFY_ONLY_NEW=false` to watch every big depositor, fresh or not.
- Deposits made from other chains via third-party bridges/routers that settle through Arbitrum are still caught, since they all end as USDC transfers into the bridge.
