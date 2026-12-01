use std::{collections::HashSet, time::Duration};

use anyhow::{Context, Result, ensure};
use reqwest::{Url, header::HeaderValue};
use serde::Deserialize;

const SITE: &str = "site:nexusmods.com/fallout76/mods";

#[derive(Deserialize)]
pub struct Hit {
    pub title: String,
    pub url: String,
}

#[derive(Deserialize)]
struct Response {
    web: Option<Web>,
}

#[derive(Deserialize)]
struct Web {
    results: Vec<Hit>,
}

pub enum Outcome {
    Results(Vec<Hit>),
    BrowserOpened,
}

pub async fn search(name: &str) -> Result<Outcome> {
    let name = name.trim();
    ensure!(!name.is_empty(), "Enter a mod name before searching.");
    let query = format!("{name} Fallout 76 {SITE}");
    let key = std::env::var("BRAVE_SEARCH_API_KEY").unwrap_or_default();
    if key.trim().is_empty() {
        let mut url = Url::parse("https://duckduckgo.com/")?;
        url.query_pairs_mut().append_pair("q", &query);
        let status = tokio::process::Command::new("xdg-open")
            .arg(url.as_str())
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .env_remove("BRAHMIN_SHARE_URL")
            .env_remove("BRAHMIN_SHARE_PASSWORD")
            .env_remove("BRAVE_SEARCH_API_KEY")
            .kill_on_drop(true)
            .status();
        let status = tokio::time::timeout(Duration::from_secs(10), status)
            .await
            .context("Timed out opening the browser.")?
            .context("Open DuckDuckGo with xdg-open.")?;
        ensure!(
            status.success(),
            "Could not open DuckDuckGo in the default browser."
        );
        return Ok(Outcome::BrowserOpened);
    }

    let mut token = HeaderValue::from_str(key.trim()).context("Invalid Brave Search API key.")?;
    token.set_sensitive(true);
    let mut url = Url::parse("https://api.search.brave.com/res/v1/web/search")?;
    url.query_pairs_mut()
        .append_pair("q", &query)
        .append_pair("count", "20")
        .append_pair("result_filter", "web");
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .redirect(reqwest::redirect::Policy::none())
        .build()
        .context("Create the search client.")?;
    let response = client
        .get(url)
        .header("X-Subscription-Token", token)
        .send()
        .await
        .map_err(|error| error.without_url())
        .context("Contact Brave Search.")?;
    ensure!(
        response.status().is_success(),
        "Brave Search returned {}. Check your API key and quota.",
        response.status()
    );
    let payload: Response = response
        .json()
        .await
        .map_err(|error| error.without_url())
        .context("Read the Brave Search results.")?;
    Ok(Outcome::Results(nexus_hits(
        payload.web.into_iter().flat_map(|web| web.results),
    )))
}

fn nexus_hits(hits: impl IntoIterator<Item = Hit>) -> Vec<Hit> {
    let mut seen = HashSet::new();
    hits.into_iter()
        .filter_map(|hit| {
            let url = Url::parse(&hit.url).ok()?;
            if url.scheme() != "https"
                || !matches!(url.host_str(), Some("nexusmods.com" | "www.nexusmods.com"))
                || !url.username().is_empty()
                || url.password().is_some()
                || url.port().is_some()
            {
                return None;
            }
            let (game, route, id) = {
                let mut path = url.path_segments()?;
                (path.next()?, path.next()?, path.next()?)
            };
            if !game.eq_ignore_ascii_case("fallout76")
                || route != "mods"
                || !id.bytes().all(|byte| byte.is_ascii_digit())
                || id.is_empty()
                || !seen.insert(id.to_owned())
            {
                return None;
            }
            let title = hit.title.trim();
            Some(Hit {
                title: if title.is_empty() {
                    format!("Fallout 76 mod {id}")
                } else {
                    title.to_owned()
                },
                url: format!("https://www.nexusmods.com/fallout76/mods/{id}"),
            })
        })
        .take(6)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_six_unique_fallout_76_mod_pages_in_rank_order() {
        let urls = [
            "https://www.nexusmods.com/skyrimspecialedition/mods/90",
            "https://www.nexusmods.com.example.org/fallout76/mods/91",
            "https://nexusmods.com/fallout76/mods/2?tab=files",
            "https://www.nexusmods.com/fallout76/mods/2",
            "https://www.nexusmods.com/fallout76/mods/15",
            "https://www.nexusmods.com/fallout76/mods/4",
            "https://www.nexusmods.com/fallout76/mods/6",
            "https://www.nexusmods.com/fallout76/mods/8",
            "https://www.nexusmods.com/fallout76/mods/10",
            "https://www.nexusmods.com/fallout76/mods/12",
        ];
        let hits = nexus_hits(urls.into_iter().map(|url| Hit {
            title: String::new(),
            url: url.into(),
        }));
        assert_eq!(hits.len(), 6);
        assert_eq!(hits[0].url, "https://www.nexusmods.com/fallout76/mods/2");
        assert_eq!(hits[1].url, "https://www.nexusmods.com/fallout76/mods/15");
        assert_eq!(hits[5].url, "https://www.nexusmods.com/fallout76/mods/10");
    }
}
