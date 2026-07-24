use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

/// A fresh wallet that funded Hyperliquid; we keep re-checking its perp
/// positions until it opens a big one or the watch window expires.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchEntry {
    pub added_ms: i64,
    pub deposited_usdc: f64,
    pub deposit_tx: String,
    pub arb_nonce: u64,
    pub deposit_count: usize,
    pub first_activity_ms: Option<i64>,
}

/// Persisted between runs so restarts don't re-notify the same wallets.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct State {
    pub last_processed_block: u64,
    #[serde(default)]
    pub seen_events: HashSet<String>,
    /// wallet address -> discovery info
    #[serde(default)]
    pub watchlist: BTreeMap<String, WatchEntry>,
    /// wallets already reported; never notify twice
    #[serde(default)]
    pub notified_wallets: HashSet<String>,
}

impl State {
    pub fn load(path: &str) -> State {
        match std::fs::read_to_string(path) {
            Ok(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            Err(_) => State::default(),
        }
    }

    pub fn save(&self, path: &str) -> Result<()> {
        let raw = serde_json::to_string_pretty(self)?;
        let tmp = format!("{path}.tmp");
        std::fs::write(&tmp, raw).with_context(|| format!("writing {tmp}"))?;
        std::fs::rename(&tmp, Path::new(path)).with_context(|| format!("renaming to {path}"))?;
        Ok(())
    }

    /// Returns true if this event has not been seen before (and records it).
    pub fn mark_seen(&mut self, tx_hash: &str, log_index: &str) -> bool {
        self.seen_events.insert(format!("{tx_hash}:{log_index}"))
    }

    /// Keep the seen-set from growing forever.
    pub fn compact(&mut self, max: usize) {
        if self.seen_events.len() > max {
            self.seen_events.clear();
        }
    }
}
