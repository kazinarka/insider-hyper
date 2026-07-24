mod arbitrum;
mod config;
mod hyperliquid;
mod state;
mod telegram;

use anyhow::Result;
use arbitrum::{ArbitrumClient, Deposit};
use chrono::{TimeZone, Utc};
use config::Config;
use hyperliquid::{HyperliquidClient, PerpState};
use state::{State, WatchEntry};
use std::collections::BTreeMap;
use std::time::Duration;
use telegram::Notifier;

/// Arbitrum produces ~4 blocks/second.
const BLOCKS_PER_MINUTE: u64 = 240;
/// Max block range per eth_getLogs call (public RPCs reject huge ranges).
const CHUNK_BLOCKS: u64 = 5_000;
const MAX_SEEN_EVENTS: usize = 50_000;

/// A watched fresh wallet whose open margin positions crossed the threshold.
struct Finding {
    wallet: String,
    entry: WatchEntry,
    perp: PerpState,
}

#[tokio::main]
async fn main() -> Result<()> {
    dotenvy::dotenv().ok();
    let cfg = Config::from_env();
    let arb = ArbitrumClient::new(&cfg.arbitrum_rpc_url);
    let hl = HyperliquidClient::new();
    let notifier = Notifier::from_credentials(
        cfg.telegram_bot_token.clone(),
        cfg.telegram_chat_id.clone(),
    );

    log(&format!(
        "starting insider-hyper | watch deposits >= ${:.0} from fresh wallets | alert on margin >= ${:.0} with open position | poll every {}s | telegram: {}",
        cfg.min_deposit_usdc,
        cfg.min_margin_usd,
        cfg.poll_interval_secs,
        if notifier.is_dry_run() { "DRY-RUN (stdout)" } else { "enabled" },
    ));

    let mut state = State::load(&cfg.state_file);
    if state.last_processed_block == 0 {
        let latest = arb.latest_block().await?;
        let backfill = cfg.backfill_minutes * BLOCKS_PER_MINUTE;
        state.last_processed_block = latest.saturating_sub(backfill);
        log(&format!(
            "no saved state; backfilling last {} minutes (from block {})",
            cfg.backfill_minutes, state.last_processed_block
        ));
    }

    loop {
        match scan_cycle(&cfg, &arb, &hl, &notifier, &mut state).await {
            Ok(()) => {
                state.compact(MAX_SEEN_EVENTS);
                if let Err(e) = state.save(&cfg.state_file) {
                    log(&format!("WARN: failed to save state: {e:#}"));
                }
            }
            Err(e) => log(&format!("WARN: scan cycle failed, will retry: {e:#}")),
        }
        if cfg.run_once {
            log("--once flag set, exiting after single cycle");
            return Ok(());
        }
        tokio::time::sleep(Duration::from_secs(cfg.poll_interval_secs)).await;
    }
}

async fn scan_cycle(
    cfg: &Config,
    arb: &ArbitrumClient,
    hl: &HyperliquidClient,
    notifier: &Notifier,
    state: &mut State,
) -> Result<()> {
    discover_fresh_wallets(cfg, arb, hl, state).await?;

    // Stage 2: re-check every watched wallet's open margin positions.
    let mut findings: Vec<Finding> = Vec::new();
    let now_ms = Utc::now().timestamp_millis();
    let watched: Vec<String> = state.watchlist.keys().cloned().collect();
    for wallet in watched {
        let entry = state.watchlist[&wallet].clone();
        let age_hours = (now_ms - entry.added_ms).max(0) as u64 / 3_600_000;
        if age_hours >= cfg.watch_hours {
            log(&format!("watch expired for {wallet} after {age_hours}h, no big position opened"));
            state.watchlist.remove(&wallet);
            continue;
        }
        let perp = match hl.perp_state(&wallet).await {
            Ok(p) => p,
            Err(e) => {
                log(&format!("WARN: position check failed for {wallet}: {e:#}"));
                continue;
            }
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        // Trigger: margin (perp equity) reached the bar AND a position is open.
        if perp.account_value >= cfg.min_margin_usd && !perp.positions.is_empty() {
            log(&format!(
                "🚨 {wallet}: margin ${:.0}, {} open position(s) worth ${:.0}",
                perp.account_value,
                perp.positions.len(),
                perp.total_position_value()
            ));
            state.watchlist.remove(&wallet);
            state.notified_wallets.insert(wallet.clone());
            findings.push(Finding { wallet, entry, perp });
        }
    }

    if !findings.is_empty() {
        findings.sort_by(|a, b| {
            b.perp
                .total_position_value()
                .total_cmp(&a.perp.total_position_value())
        });
        let message = format_message(&findings, cfg);
        notifier.send(&message).await?;
        log(&format!("notified about {} wallet(s)", findings.len()));
    }
    Ok(())
}

/// Stage 1: find fresh wallets funding Hyperliquid and put them on the watchlist.
async fn discover_fresh_wallets(
    cfg: &Config,
    arb: &ArbitrumClient,
    hl: &HyperliquidClient,
    state: &mut State,
) -> Result<()> {
    let latest = arb.latest_block().await?;
    let target = latest.saturating_sub(cfg.confirmations);
    if target <= state.last_processed_block {
        return Ok(());
    }

    let mut deposits: Vec<Deposit> = Vec::new();
    let mut from = state.last_processed_block + 1;
    while from <= target {
        let to = (from + CHUNK_BLOCKS - 1).min(target);
        let batch = arb.bridge_deposits(from, to).await?;
        for d in batch {
            if state.mark_seen(&d.tx_hash, &d.log_index) {
                deposits.push(d);
            }
        }
        from = to + 1;
    }

    // Group by wallet: several smaller deposits in one window still count as
    // one funding event.
    let mut by_wallet: BTreeMap<String, Vec<Deposit>> = BTreeMap::new();
    for d in deposits {
        by_wallet.entry(d.from.clone()).or_default().push(d);
    }

    for (wallet, deps) in by_wallet {
        let total: f64 = deps.iter().map(|d| d.amount_usdc).sum();
        if state.notified_wallets.contains(&wallet) {
            continue;
        }
        if let Some(entry) = state.watchlist.get_mut(&wallet) {
            entry.deposited_usdc += total;
            continue;
        }
        if total < cfg.min_deposit_usdc {
            continue;
        }
        log(&format!(
            "deposit: {wallet} +${total:.0} across {} tx — checking freshness",
            deps.len()
        ));

        let arb_nonce = arb.tx_count(&wallet).await.unwrap_or(u64::MAX);
        let account = match hl.account(&wallet).await {
            Ok(a) => a,
            Err(e) => {
                log(&format!("WARN: hyperliquid lookup failed for {wallet}: {e:#}"));
                continue;
            }
        };
        // Be gentle with the Hyperliquid public API.
        tokio::time::sleep(Duration::from_millis(300)).await;

        let now_ms = Utc::now().timestamp_millis();
        let account_age_hours = account
            .first_activity_ms
            .map(|ms| (now_ms - ms).max(0) as u64 / 3_600_000);
        let is_new = arb_nonce <= cfg.max_wallet_nonce
            || account.is_first_deposit()
            || account_age_hours.is_some_and(|h| h <= cfg.new_account_max_age_hours);
        if cfg.notify_only_new && !is_new {
            log(&format!(
                "  skipping {wallet}: not fresh (nonce {arb_nonce}, {} prior HL deposits, account age {}h)",
                account.deposit_count,
                account_age_hours.map(|h| h.to_string()).unwrap_or_else(|| "?".into())
            ));
            continue;
        }
        log(&format!(
            "  fresh wallet, watching for {}h (nonce {arb_nonce}, {} HL deposit(s))",
            cfg.watch_hours, account.deposit_count
        ));
        state.watchlist.insert(
            wallet,
            WatchEntry {
                added_ms: now_ms,
                deposited_usdc: total,
                deposit_tx: deps[0].tx_hash.clone(),
                arb_nonce,
                deposit_count: account.deposit_count,
                first_activity_ms: account.first_activity_ms,
            },
        );
    }

    state.last_processed_block = target;
    log(&format!(
        "scanned up to block {target} | watching {} wallet(s)",
        state.watchlist.len()
    ));
    Ok(())
}

fn format_message(findings: &[Finding], cfg: &Config) -> String {
    let mut msg = format!(
        "🚨 <b>Hyperliquid: новый кошелек с маржой ≥ ${}</b>\n",
        format_usd(cfg.min_margin_usd)
    );
    for f in findings {
        let short = format!("{}…{}", &f.wallet[..8], &f.wallet[f.wallet.len() - 6..]);
        msg.push_str(&format!(
            "\n🆕 Новый кошелек <a href=\"https://hypurrscan.io/address/{addr}\">{short}</a> пополнен маржой <b>${margin}</b>\n",
            addr = f.wallet,
            margin = format_usd(f.perp.account_value),
        ));
        // Telegram messages cap at 4096 chars; show the biggest positions only.
        const MAX_LISTED_POSITIONS: usize = 8;
        let mut positions: Vec<_> = f.perp.positions.iter().collect();
        positions.sort_by(|a, b| b.position_value.total_cmp(&a.position_value));
        for p in positions.iter().take(MAX_LISTED_POSITIONS) {
            let side = if p.size < 0.0 { "ШОРТ" } else { "ЛОНГ" };
            let pnl_sign = if p.unrealized_pnl >= 0.0 { "+" } else { "-" };
            msg.push_str(&format!(
                "📈 С плечом <b>{lev}</b> открыл <b>{side}</b> на токен <b>{coin}</b> — позиция <b>${value}</b> @ {entry} | PnL {pnl_sign}${pnl}\n",
                lev = p.leverage,
                coin = p.coin,
                value = format_usd(p.position_value),
                entry = p.entry_px,
                pnl = format_usd(p.unrealized_pnl.abs()),
            ));
        }
        if positions.len() > MAX_LISTED_POSITIONS {
            msg.push_str(&format!(
                "… еще {} позиций\n",
                positions.len() - MAX_LISTED_POSITIONS
            ));
        }
        msg.push_str(&format!(
            "Σ Общая позиция: <b>${}</b>\n",
            format_usd(f.perp.total_position_value())
        ));
        let first_hl = if f.entry.deposit_count <= 1 {
            "первый депозит на HL".to_string()
        } else {
            format!("{} депозитов на HL", f.entry.deposit_count)
        };
        let nonce = if f.entry.arb_nonce == u64::MAX {
            "?".to_string()
        } else {
            f.entry.arb_nonce.to_string()
        };
        msg.push_str(&format!(
            "💰 Депозиты: ${} USDC | nonce {nonce} | {first_hl}\n",
            format_usd(f.entry.deposited_usdc)
        ));
        if let Some(ms) = f.entry.first_activity_ms {
            if let Some(dt) = Utc.timestamp_millis_opt(ms).single() {
                msg.push_str(&format!(
                    "⏱ Кошелек активен с: {}\n",
                    dt.format("%Y-%m-%d %H:%M UTC")
                ));
            }
        }
        msg.push_str(&format!(
            "🔗 <a href=\"https://arbiscan.io/tx/{}\">депозит tx</a> | <a href=\"https://app.hyperliquid.xyz/explorer/address/{}\">HL explorer</a>\n",
            f.entry.deposit_tx, f.wallet
        ));
    }
    msg
}

fn format_usd(v: f64) -> String {
    let n = v.round() as i64;
    let s = n.abs().to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    if n < 0 {
        format!("-{out}")
    } else {
        out
    }
}

fn log(msg: &str) {
    println!("[{}] {}", Utc::now().format("%H:%M:%S"), msg);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_usd_with_separators() {
        assert_eq!(format_usd(0.0), "0");
        assert_eq!(format_usd(999.0), "999");
        assert_eq!(format_usd(100_000.0), "100,000");
        assert_eq!(format_usd(2_500_000.4), "2,500,000");
    }
}
