use std::env;

#[derive(Debug, Clone)]
pub struct Config {
    /// Arbitrum JSON-RPC endpoint used to read bridge deposit events.
    pub arbitrum_rpc_url: String,
    /// Minimum deposit size (in USDC) for a fresh wallet to enter the watchlist.
    pub min_deposit_usdc: f64,
    /// Notify when a watched wallet's margin (perp account value) reaches this
    /// (USD) and it has an open position.
    pub min_margin_usd: f64,
    /// How long to keep re-checking a watched wallet before giving up.
    pub watch_hours: u64,
    /// A wallet is considered "new" if its Arbitrum tx count is <= this.
    pub max_wallet_nonce: u64,
    /// ...or if its first-ever Hyperliquid activity is younger than this.
    pub new_account_max_age_hours: u64,
    /// How far back to scan on first start, in minutes.
    pub backfill_minutes: u64,
    /// Seconds between polling cycles.
    pub poll_interval_secs: u64,
    /// Blocks to wait before treating a block as final.
    pub confirmations: u64,
    /// If true, only wallets that pass the "new wallet" check are notified.
    pub notify_only_new: bool,
    /// Telegram credentials. When absent the bot runs in dry-run mode and
    /// prints notifications to stdout instead of sending them.
    pub telegram_bot_token: Option<String>,
    pub telegram_chat_id: Option<String>,
    pub state_file: String,
    /// Exit after the first scan cycle (useful for testing).
    pub run_once: bool,
}

fn env_or<T: std::str::FromStr>(key: &str, default: T) -> T {
    env::var(key)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

impl Config {
    pub fn from_env() -> Self {
        let non_empty = |key: &str| env::var(key).ok().filter(|v| !v.trim().is_empty());
        Self {
            arbitrum_rpc_url: env::var("ARBITRUM_RPC_URL")
                .unwrap_or_else(|_| "https://arb1.arbitrum.io/rpc".to_string()),
            min_deposit_usdc: env_or("MIN_DEPOSIT_USDC", 10_000.0),
            min_margin_usd: env_or("MIN_MARGIN_USD", 500_000.0),
            watch_hours: env_or("WATCH_HOURS", 48),
            max_wallet_nonce: env_or("MAX_WALLET_NONCE", 5),
            new_account_max_age_hours: env_or("NEW_ACCOUNT_MAX_AGE_HOURS", 24),
            backfill_minutes: env_or("BACKFILL_MINUTES", 60),
            poll_interval_secs: env_or("POLL_INTERVAL_SECS", 30),
            confirmations: env_or("CONFIRMATIONS", 20),
            notify_only_new: env_or("NOTIFY_ONLY_NEW", true),
            telegram_bot_token: non_empty("TELEGRAM_BOT_TOKEN"),
            telegram_chat_id: non_empty("TELEGRAM_CHAT_ID"),
            state_file: env::var("STATE_FILE").unwrap_or_else(|_| "state.json".to_string()),
            run_once: std::env::args().any(|a| a == "--once"),
        }
    }
}
