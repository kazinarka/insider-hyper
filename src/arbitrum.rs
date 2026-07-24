use anyhow::{anyhow, Context, Result};
use serde::Deserialize;
use serde_json::{json, Value};

/// Hyperliquid Bridge2 contract on Arbitrum — every perps deposit is a USDC
/// transfer into this address.
pub const HL_BRIDGE: &str = "0x2df1c51e09aecf9cacb7bc98cb1742757f163df7";
/// Native USDC on Arbitrum.
pub const USDC: &str = "0xaf88d065e77c8cc2239327c5edb3a432268e5831";
/// keccak256("Transfer(address,address,uint256)")
pub const TRANSFER_TOPIC: &str =
    "0xddf252ad1be2c89b69c2b068fc378daa952ba7f163c4a11628f55a4df523b3ef";

const USDC_DECIMALS: f64 = 1_000_000.0;

#[derive(Debug, Clone)]
pub struct Deposit {
    pub from: String,
    pub amount_usdc: f64,
    pub tx_hash: String,
    pub log_index: String,
}

pub struct ArbitrumClient {
    http: reqwest::Client,
    url: String,
}

#[derive(Deserialize)]
struct RpcResponse {
    result: Option<Value>,
    error: Option<Value>,
}

impl ArbitrumClient {
    pub fn new(url: &str) -> Self {
        Self {
            http: reqwest::Client::new(),
            url: url.to_string(),
        }
    }

    async fn call(&self, method: &str, params: Value) -> Result<Value> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let resp: RpcResponse = self
            .http
            .post(&self.url)
            .json(&body)
            .send()
            .await
            .with_context(|| format!("rpc request {method} failed"))?
            .json()
            .await
            .with_context(|| format!("rpc response for {method} is not json"))?;
        if let Some(err) = resp.error {
            return Err(anyhow!("rpc error from {method}: {err}"));
        }
        resp.result.ok_or_else(|| anyhow!("rpc {method}: empty result"))
    }

    pub async fn latest_block(&self) -> Result<u64> {
        let v = self.call("eth_blockNumber", json!([])).await?;
        parse_hex_u64(v.as_str().unwrap_or_default())
    }

    pub async fn tx_count(&self, address: &str) -> Result<u64> {
        let v = self
            .call("eth_getTransactionCount", json!([address, "latest"]))
            .await?;
        parse_hex_u64(v.as_str().unwrap_or_default())
    }

    /// All USDC transfers into the Hyperliquid bridge within [from, to].
    pub async fn bridge_deposits(&self, from_block: u64, to_block: u64) -> Result<Vec<Deposit>> {
        let filter = json!([{
            "fromBlock": format!("{:#x}", from_block),
            "toBlock": format!("{:#x}", to_block),
            "address": USDC,
            "topics": [TRANSFER_TOPIC, null, pad_address(HL_BRIDGE)],
        }]);
        let logs = self.call("eth_getLogs", filter).await?;
        let logs = logs.as_array().cloned().unwrap_or_default();
        let mut deposits = Vec::new();
        for log in logs {
            if let Some(d) = parse_deposit_log(&log) {
                deposits.push(d);
            }
        }
        Ok(deposits)
    }
}

fn parse_deposit_log(log: &Value) -> Option<Deposit> {
    let topics = log.get("topics")?.as_array()?;
    let from = topic_to_address(topics.get(1)?.as_str()?)?;
    let amount_raw = parse_hex_u128(log.get("data")?.as_str()?).ok()?;
    Some(Deposit {
        from,
        amount_usdc: amount_raw as f64 / USDC_DECIMALS,
        tx_hash: log.get("transactionHash")?.as_str()?.to_string(),
        log_index: log.get("logIndex")?.as_str()?.to_string(),
    })
}

pub fn parse_hex_u64(s: &str) -> Result<u64> {
    let trimmed = s.trim_start_matches("0x");
    if trimmed.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(trimmed, 16).with_context(|| format!("bad hex u64: {s}"))
}

pub fn parse_hex_u128(s: &str) -> Result<u128> {
    let trimmed = s.trim_start_matches("0x").trim_start_matches('0');
    if trimmed.is_empty() {
        return Ok(0);
    }
    if trimmed.len() > 32 {
        return Err(anyhow!("value too large for u128: {s}"));
    }
    u128::from_str_radix(trimmed, 16).with_context(|| format!("bad hex u128: {s}"))
}

/// 32-byte log topic -> 20-byte 0x address.
fn topic_to_address(topic: &str) -> Option<String> {
    let hex = topic.strip_prefix("0x")?;
    if hex.len() != 64 {
        return None;
    }
    Some(format!("0x{}", &hex[24..]))
}

/// 20-byte address -> 32-byte topic filter value.
fn pad_address(address: &str) -> String {
    let hex = address.trim_start_matches("0x");
    format!("0x{:0>64}", hex)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_values() {
        assert_eq!(parse_hex_u64("0x0").unwrap(), 0);
        assert_eq!(parse_hex_u64("0x1a").unwrap(), 26);
        // 250,000 USDC with 6 decimals
        assert_eq!(parse_hex_u128("0x3a35294400").unwrap(), 250_000_000_000);
        assert_eq!(
            parse_hex_u128(
                "0x0000000000000000000000000000000000000000000000000000003a35294400"
            )
            .unwrap(),
            250_000_000_000
        );
        assert_eq!(
            parse_hex_u128(
                "0x0000000000000000000000000000000000000000000000000000000000000000"
            )
            .unwrap(),
            0
        );
    }

    #[test]
    fn converts_topics_and_addresses() {
        assert_eq!(
            topic_to_address(
                "0x0000000000000000000000002df1c51e09aecf9cacb7bc98cb1742757f163df7"
            )
            .unwrap(),
            HL_BRIDGE
        );
        assert_eq!(
            pad_address(HL_BRIDGE),
            "0x0000000000000000000000002df1c51e09aecf9cacb7bc98cb1742757f163df7"
        );
    }

    #[test]
    fn parses_deposit_log() {
        let log = serde_json::json!({
            "topics": [
                TRANSFER_TOPIC,
                "0x000000000000000000000000abcdefabcdefabcdefabcdefabcdefabcdefabcd",
                "0x0000000000000000000000002df1c51e09aecf9cacb7bc98cb1742757f163df7"
            ],
            "data": "0x000000000000000000000000000000000000000000000000000000174876e800",
            "transactionHash": "0xdeadbeef",
            "logIndex": "0x5"
        });
        let d = parse_deposit_log(&log).unwrap();
        assert_eq!(d.from, "0xabcdefabcdefabcdefabcdefabcdefabcdefabcd");
        assert_eq!(d.amount_usdc, 100_000.0);
    }
}
