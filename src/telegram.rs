use anyhow::{anyhow, Context, Result};
use serde_json::json;

pub enum Notifier {
    Telegram {
        http: reqwest::Client,
        token: String,
        chat_id: String,
    },
    /// No credentials configured: print the message to stdout instead.
    DryRun,
}

impl Notifier {
    pub fn from_credentials(token: Option<String>, chat_id: Option<String>) -> Self {
        match (token, chat_id) {
            (Some(token), Some(chat_id)) => Notifier::Telegram {
                http: reqwest::Client::new(),
                token,
                chat_id,
            },
            _ => Notifier::DryRun,
        }
    }

    pub fn is_dry_run(&self) -> bool {
        matches!(self, Notifier::DryRun)
    }

    pub async fn send(&self, html: &str) -> Result<()> {
        match self {
            Notifier::DryRun => {
                println!("\n===== DRY-RUN NOTIFICATION (set TELEGRAM_BOT_TOKEN / TELEGRAM_CHAT_ID to send) =====");
                println!("{html}");
                println!("===== END NOTIFICATION =====\n");
                Ok(())
            }
            Notifier::Telegram {
                http,
                token,
                chat_id,
            } => {
                let url = format!("https://api.telegram.org/bot{token}/sendMessage");
                let resp = http
                    .post(&url)
                    .json(&json!({
                        "chat_id": chat_id,
                        "text": html,
                        "parse_mode": "HTML",
                        "disable_web_page_preview": true,
                    }))
                    .send()
                    .await
                    .context("telegram sendMessage request failed")?;
                let status = resp.status();
                if !status.is_success() {
                    let body = resp.text().await.unwrap_or_default();
                    return Err(anyhow!("telegram sendMessage failed ({status}): {body}"));
                }
                Ok(())
            }
        }
    }
}
