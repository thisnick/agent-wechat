//! Times the requests a client makes against a large synthetic account
//! (`wechat_simulator::large_account`), through the daemon's HTTP routes.
//!
//! ```sh
//! cargo run --release --locked -p wechat-simulator --example large_account -- --people 50000
//! ```
use anyhow::Result;
use clap::Parser;
use serde_json::Value;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use wechat_simulator::large_account::LargeAccount;

const PASSWORD: [u8; 32] = [42; 32];
const TOKEN: &str = "synthetic-hub-token-01234567890123456789";

#[derive(Parser)]
struct Options {
    /// Saved people, friends included
    #[arg(long, default_value_t = 150_000)]
    people: u32,
    #[arg(long, default_value_t = 3_300)]
    friends: u32,
    /// Leave out the official client's username index
    #[arg(long)]
    no_name_index: bool,
    /// Stop a walk after this many pages and estimate the rest
    #[arg(long, default_value_t = 5_000)]
    max_pages: u32,
}

struct Hub {
    client: reqwest::Client,
    account: String,
}

impl Hub {
    async fn get(&self, path: &str) -> Result<(Value, Duration)> {
        let start = Instant::now();
        let response = self
            .client
            .get(format!("{}/{path}", self.account))
            .bearer_auth(TOKEN)
            .send()
            .await?;
        let body = response.json().await?;
        Ok((body, start.elapsed()))
    }

    async fn time(&self, path: &str) -> Result<()> {
        let (body, took) = self.get(path).await?;
        let outcome = match (&body["error"]["code"], body["items"].as_array()) {
            (Value::String(code), _) => code.clone(),
            (_, Some(items)) => format!("{} items", items.len()),
            _ => "ok".into(),
        };
        println!("{:>10.1} ms  {path}  ({outcome})", millis(took));
        Ok(())
    }

    async fn walk(&self, relation: &str, max_pages: u32) -> Result<()> {
        let path = format!("contacts?relation={relation}&limit=200");
        let (mut page, first) = self.get(&path).await?;
        let (mut pages, mut items, mut rest) = (1, 0, Duration::ZERO);
        loop {
            if let Some(code) = page["error"]["code"].as_str() {
                println!(
                    "{relation}: page {pages} failed with {code} after {:.1} ms",
                    millis(first)
                );
                return Ok(());
            }
            items += page["items"].as_array().map_or(0, Vec::len);
            let Some(cursor) = page["nextCursor"].as_str() else {
                break;
            };
            if pages == max_pages {
                println!("{relation}: stopped early");
                break;
            }
            let took;
            (page, took) = self.get(&format!("{path}&cursor={cursor}")).await?;
            rest += took;
            pages += 1;
        }
        println!(
            "{relation}: {items} people in {pages} pages, first {:.1} ms, then {:.1} ms each, {:.2} s in all",
            millis(first),
            millis(rest) / f64::from((pages - 1).max(1)),
            (first + rest).as_secs_f64(),
        );
        Ok(())
    }
}

fn millis(time: Duration) -> f64 {
    time.as_secs_f64() * 1000.0
}

#[tokio::main]
async fn main() -> Result<()> {
    let options = Options::parse();
    let account = LargeAccount {
        people: options.people,
        friends: options.friends,
        name_index: !options.no_name_index,
        ..LargeAccount::default()
    };
    let temp = wechat_platform::private_tempdir("large-account")?;
    let profile = temp.path().join("account");
    let keys = account.create(&profile, &PASSWORD)?;
    let store = Arc::new(wechat_store::Store::open(&temp.path().join("data"))?);
    store.attach("large", &profile, true)?;
    let key_path = temp.path().join("keys.json");
    keys.write_new(&key_path)?;
    store.set_keys_file("large", &key_path)?;
    let core = wechat_core::Core::new(store, None)?;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let hub = Hub {
        client: reqwest::Client::builder().no_proxy().build()?,
        account: format!("http://{}/v1/accounts/large", listener.local_addr()?),
    };
    tokio::spawn(async move { axum::serve(listener, wechat_api::router(core, TOKEN)).await });

    println!("{account:?}");
    println!(
        "contact.db: {:.1} MiB",
        std::fs::metadata(profile.join("db_storage/contact/contact.db"))?.len() as f64 / 1048576.0
    );
    let group = LargeAccount::group(1);
    hub.get("threads?limit=1").await?;
    for path in [
        "threads?limit=200".to_owned(),
        "groups?limit=200".to_owned(),
        format!("groups/{group}/members?limit=200"),
        format!("threads/{group}/messages?limit=50"),
        format!("contacts/{}", account.person(1)),
        format!("contacts/{}", account.person(options.people)),
        "contacts?relation=friend&search=zhang&limit=50".to_owned(),
        "contacts?relation=all&search=zhang&limit=50".to_owned(),
    ] {
        hub.time(&path).await?;
    }
    println!("after a contact changed:");
    for number in 1..=3 {
        account.edit_person(&profile, &PASSWORD, number)?;
        hub.time(&format!("contacts/{}", account.person(1))).await?;
    }
    hub.walk("friend", options.max_pages).await?;
    hub.walk("all", options.max_pages).await?;
    drop(temp);
    Ok(())
}
