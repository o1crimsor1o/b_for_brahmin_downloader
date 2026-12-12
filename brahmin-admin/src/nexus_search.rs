//! Nexus Mods search for the mod editor.
//!
//! Searches the public GraphQL API, which works without a key. `NEXUS_MODS_API_KEY` is sent when it
//! is set. The browser search is a fallback for when the API is unavailable.

use std::{collections::HashSet, time::Duration};

use anyhow::{Context, Result, ensure};
use reqwest::{Url, header::HeaderValue};
use serde::Deserialize;
use serde_json::json;

/// One search result.
pub struct Hit {
    /// Mod name.
    pub title: String,
    /// URL of the mod's page.
    pub url: String,
    /// Version listed on Nexus Mods, if any.
    pub version: Option<String>,
}

/// GraphQL response.
#[derive(Deserialize)]
struct Response {
    /// Missing when the query failed.
    data: Option<Data>,
}

/// GraphQL `data` field.
#[derive(Deserialize)]
struct Data {
    /// Page of matching mods.
    mods: ModPage,
}

/// One page of results.
#[derive(Deserialize)]
struct ModPage {
    /// The mods on it.
    nodes: Vec<Mod>,
}

/// A mod as the API returns it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Mod {
    /// Number in the mod's URL.
    mod_id: u64,
    /// Mod name.
    name: String,
    /// Version label.
    version: Option<String>,
}

/// What a search did.
pub enum Outcome {
    /// Results from Nexus Mods, possibly none.
    Results(Vec<Hit>),
    /// A browser was opened, so there are no results to show.
    BrowserOpened,
}

/// Searches for a Fallout 76 mod by name, on Nexus Mods or in the browser.
///
/// # Errors
///
/// Fails when the name is empty, the API request fails or returns no data, or the browser cannot be
/// opened.
pub async fn search(name: &str, in_browser: bool) -> Result<Outcome> {
    let name = name.trim();
    ensure!(!name.is_empty(), "Enter a mod name before searching.");
    if in_browser {
        open_browser(name).await?;
        return Ok(Outcome::BrowserOpened);
    }

    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        // A redirect could send the API key to another host.
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(concat!("B-for-Brahmin/", env!("CARGO_PKG_VERSION")))
        .build()
        .context("Create the Nexus Mods search client.")?;
    let mut request = client
        .post("https://api.nexusmods.com/v2/graphql")
        .json(&json!({
            "query": "query Fallout76ModSearch($name: String!) {
          mods(count: 6, filter: {
            gameDomainName: [{value: \"fallout76\", op: EQUALS}],
            nameStemmed: [{value: $name, op: MATCHES}]
          }) { nodes { modId name version } }
        }",
            "variables": { "name": name }
        }));
    if let Ok(key) = std::env::var("NEXUS_MODS_API_KEY")
        && !key.trim().is_empty()
    {
        let mut token = HeaderValue::from_str(key.trim()).context("Invalid Nexus Mods API key.")?;
        token.set_sensitive(true);
        request = request.header("apikey", token);
    }
    let response = request.send().await.context("Contact Nexus Mods search.")?;
    ensure!(
        response.status().is_success(),
        "Nexus Mods returned {}. Try again or use Search in browser.",
        response.status()
    );
    let payload: Response = response
        .json()
        .await
        .context("Read the Nexus Mods search results.")?;
    let data = payload
        .data
        .context("Nexus Mods did not return search results. Try Search in browser.")?;
    Ok(Outcome::Results(nexus_hits(data.mods.nodes)))
}

/// Opens a DuckDuckGo search limited to Fallout 76 mods.
///
/// # Errors
///
/// Fails when `xdg-open` fails or takes more than ten seconds.
async fn open_browser(name: &str) -> Result<()> {
    let mut url = Url::parse("https://duckduckgo.com/")?;
    url.query_pairs_mut().append_pair(
        "q",
        &format!("{name} Fallout 76 site:nexusmods.com/fallout76/mods"),
    );
    let status = tokio::process::Command::new("xdg-open")
        .arg(url.as_str())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        // The browser inherits this environment, so leave the secrets out.
        .env_remove("BRAHMIN_SHARE_URL")
        .env_remove("BRAHMIN_SHARE_PASSWORD")
        .env_remove("NEXUS_MODS_API_KEY")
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
    Ok(())
}

/// Converts API results to at most six distinct hits.
fn nexus_hits(mods: Vec<Mod>) -> Vec<Hit> {
    let mut seen = HashSet::new();
    mods.into_iter()
        .filter(|entry| entry.mod_id != 0 && seen.insert(entry.mod_id))
        .take(6)
        .map(|entry| Hit {
            title: entry.name,
            version: entry
                .version
                .map(|version| version.trim().to_owned())
                .filter(|version| !version.is_empty()),
            url: format!("https://www.nexusmods.com/fallout76/mods/{}", entry.mod_id),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Invalid and repeated mods are dropped, and blank versions become `None`.
    #[test]
    fn keeps_six_distinct_mods_in_api_order() -> Result<()> {
        let payload: Response = serde_json::from_value(json!({
            "data": { "mods": { "nodes": [
                {"modId": 0, "name": "Invalid"},
                {"modId": 2, "name": "First", "version": " 2.1-beta "},
                {"modId": 2, "name": "Duplicate"},
                {"modId": 15, "name": "Second", "version": null},
                {"modId": 4, "name": "Third"},
                {"modId": 6, "name": "Fourth"},
                {"modId": 8, "name": "Fifth"},
                {"modId": 10, "name": "Sixth"},
                {"modId": 12, "name": "Seventh"}
            ] } }
        }))?;
        let hits = nexus_hits(payload.data.context("missing data")?.mods.nodes);
        assert_eq!(hits.len(), 6);
        assert_eq!(hits[0].url, "https://www.nexusmods.com/fallout76/mods/2");
        assert_eq!(hits[0].version.as_deref(), Some("2.1-beta"));
        assert_eq!(hits[1].title, "Second");
        assert_eq!(hits[1].version, None);
        assert_eq!(hits[5].title, "Sixth");
        Ok(())
    }
}
