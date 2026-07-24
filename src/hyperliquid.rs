use anyhow::{Context, Result};
use serde_json::{json, Value};

const INFO_URL: &str = "https://api.hyperliquid.xyz/info";

/// One open perp position.
#[derive(Debug, Clone)]
pub struct Position {
    pub coin: String,
    /// Signed size: negative = short.
    pub size: f64,
    pub entry_px: f64,
    /// USD notional of the position.
    pub position_value: f64,
    pub unrealized_pnl: f64,
    /// e.g. "20x cross" / "5x isolated".
    pub leverage: String,
}

/// Perps clearinghouse snapshot for a wallet.
#[derive(Debug, Clone, Default)]
pub struct PerpState {
    /// Perps account equity in USD.
    pub account_value: f64,
    pub positions: Vec<Position>,
}

impl PerpState {
    pub fn total_position_value(&self) -> f64 {
        self.positions.iter().map(|p| p.position_value).sum()
    }
}

/// One-time "who is this wallet" investigation done on discovery.
#[derive(Debug, Clone, Default)]
pub struct HlAccount {
    /// Spot USDC balance.
    pub spot_usdc: f64,
    /// Total number of deposit ledger entries ever recorded for this user.
    pub deposit_count: usize,
    /// Millisecond timestamp of the very first ledger entry (account "birth").
    pub first_activity_ms: Option<i64>,
}

impl HlAccount {
    pub fn is_first_deposit(&self) -> bool {
        self.deposit_count <= 1
    }
}

pub struct HyperliquidClient {
    http: reqwest::Client,
}

impl HyperliquidClient {
    pub fn new() -> Self {
        Self {
            http: reqwest::Client::new(),
        }
    }

    async fn info(&self, body: Value) -> Result<Value> {
        self.http
            .post(INFO_URL)
            .json(&body)
            .send()
            .await
            .context("hyperliquid info request failed")?
            .json()
            .await
            .context("hyperliquid info response is not json")
    }

    /// Light call used on every watchlist re-check.
    pub async fn perp_state(&self, user: &str) -> Result<PerpState> {
        let perp = self
            .info(json!({"type": "clearinghouseState", "user": user}))
            .await?;
        Ok(parse_perp_state(&perp))
    }

    /// Full investigation (spot balance + ledger history), used once per wallet.
    pub async fn account(&self, user: &str) -> Result<HlAccount> {
        let mut acc = HlAccount::default();

        let spot = self
            .info(json!({"type": "spotClearinghouseState", "user": user}))
            .await?;
        if let Some(balances) = spot.get("balances").and_then(Value::as_array) {
            acc.spot_usdc = balances
                .iter()
                .filter(|b| b.get("coin").and_then(Value::as_str) == Some("USDC"))
                .filter_map(|b| b.get("total")?.as_str()?.parse::<f64>().ok())
                .sum();
        }

        // Full deposit/withdraw/transfer history; for a genuinely new wallet
        // this is a single deposit entry.
        let ledger = self
            .info(json!({
                "type": "userNonFundingLedgerUpdates",
                "user": user,
                "startTime": 0i64
            }))
            .await?;
        if let Some(entries) = ledger.as_array() {
            acc.first_activity_ms = entries
                .iter()
                .filter_map(|e| e.get("time")?.as_i64())
                .min();
            acc.deposit_count = entries
                .iter()
                .filter(|e| {
                    e.pointer("/delta/type").and_then(Value::as_str) == Some("deposit")
                })
                .count();
        }

        Ok(acc)
    }
}

fn parse_perp_state(perp: &Value) -> PerpState {
    let str_num = |v: &Value, key: &str| -> f64 {
        v.get(key)
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0)
    };
    let mut state = PerpState {
        account_value: perp
            .pointer("/marginSummary/accountValue")
            .and_then(Value::as_str)
            .and_then(|s| s.parse().ok())
            .unwrap_or(0.0),
        positions: Vec::new(),
    };
    let asset_positions = perp
        .get("assetPositions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for ap in &asset_positions {
        let Some(p) = ap.get("position") else { continue };
        let size = str_num(p, "szi");
        if size == 0.0 {
            continue;
        }
        let leverage = match (
            p.pointer("/leverage/value").and_then(Value::as_u64),
            p.pointer("/leverage/type").and_then(Value::as_str),
        ) {
            (Some(v), Some(t)) => format!("{v}x {t}"),
            _ => "?".to_string(),
        };
        state.positions.push(Position {
            coin: p
                .get("coin")
                .and_then(Value::as_str)
                .unwrap_or("?")
                .to_string(),
            size,
            entry_px: str_num(p, "entryPx"),
            position_value: str_num(p, "positionValue"),
            unrealized_pnl: str_num(p, "unrealizedPnl"),
            leverage,
        });
    }
    state
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_clearinghouse_positions() {
        let raw = serde_json::json!({
            "marginSummary": {"accountValue": "36250.5"},
            "assetPositions": [
                {"type": "oneWay", "position": {
                    "coin": "ETH",
                    "szi": "-150.0",
                    "entryPx": "3500.0",
                    "positionValue": "525000.0",
                    "unrealizedPnl": "-1200.5",
                    "leverage": {"type": "cross", "value": 20}
                }},
                {"type": "oneWay", "position": {
                    "coin": "BTC",
                    "szi": "0.0",
                    "entryPx": "0.0",
                    "positionValue": "0.0",
                    "unrealizedPnl": "0.0",
                    "leverage": {"type": "cross", "value": 1}
                }}
            ]
        });
        let state = parse_perp_state(&raw);
        assert_eq!(state.account_value, 36250.5);
        // zero-size positions are skipped
        assert_eq!(state.positions.len(), 1);
        let p = &state.positions[0];
        assert_eq!(p.coin, "ETH");
        assert!(p.size < 0.0, "negative szi means short");
        assert_eq!(p.position_value, 525_000.0);
        assert_eq!(p.leverage, "20x cross");
        assert_eq!(state.total_position_value(), 525_000.0);
    }
}
