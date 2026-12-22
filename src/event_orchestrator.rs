use std::process;

use reqwest::Url;

use crate::{
    Config, HttpClient, WembleyEvents,
    event_merger::{
        fetch_existing_events, filter_future_events, load_existing_events_from_file,
        merge_and_deduplicate,
    },
};

/// The only host the SerpAPI key may be sent to
const SERPAPI_HOST: &str = "serpapi.com";

/// Builds the SerpAPI request URL, refusing to attach the key to any other site.
///
/// An `api_key` already in `calendar_url` (e.g. a trailing `&api_key=`) is replaced.
fn build_api_url(calendar_url: &str, api_key: &str) -> Result<String, String> {
    let mut url =
        Url::parse(calendar_url).map_err(|e| format!("CALENDAR_URL is not a valid URL: {}.", e))?;

    if url.scheme() != "https" || url.host_str() != Some(SERPAPI_HOST) {
        return Err(format!(
            "CALENDAR_URL must start with https://{}/ but its site is {}://{}. The API key was not sent.",
            SERPAPI_HOST,
            url.scheme(),
            url.host_str().unwrap_or_default()
        ));
    }

    if api_key.trim().is_empty() {
        return Err("SERPAPI_API_KEY is missing or empty.".into());
    }

    let other_params: Vec<(String, String)> = url
        .query_pairs()
        .filter(|(name, _)| name != "api_key")
        .map(|(name, value)| (name.into_owned(), value.into_owned()))
        .collect();

    url.query_pairs_mut()
        .clear()
        .extend_pairs(other_params)
        .append_pair("api_key", api_key.trim());

    Ok(url.into())
}

/// Orchestrates fetching, merging, and building the final event list
pub struct EventOrchestrator {
    config: Config,
}

impl EventOrchestrator {
    pub fn new(config: Config) -> Self {
        Self { config }
    }

    /// Fetches and processes all events, returning the final merged result
    pub async fn fetch_and_merge_events(&self) -> WembleyEvents {
        let existing_events = self.fetch_existing_events_if_configured().await;
        let new_events = self.fetch_new_events_from_api().await;
        self.merge_events(existing_events, new_events)
    }

    /// Fetches existing events from gh-pages if configured
    /// Prefers local file path over URL if both are configured
    async fn fetch_existing_events_if_configured(&self) -> Option<WembleyEvents> {
        // Try local file path first
        if let Some(file_path) = &self.config.gh_pages_json_file_path {
            println!("Loading existing events from local file: {}", file_path);
            if let Some(events) = load_existing_events_from_file(file_path) {
                println!("Found {} existing events.", events.events.len());
                let filtered = filter_future_events(events);
                println!(
                    "Kept {} future events after filtering.",
                    filtered.events.len()
                );
                return Some(filtered);
            } else {
                println!("Failed to load from local file. Will try URL if configured.");
            }
        }

        // Fall back to URL if local file not available or failed
        if let Some(gh_pages_url) = &self.config.gh_pages_json_url {
            println!("Fetching existing events from URL: {}", gh_pages_url);
            match fetch_existing_events(gh_pages_url).await {
                Some(events) => {
                    println!("Found {} existing events.", events.events.len());
                    let filtered = filter_future_events(events);
                    println!(
                        "Kept {} future events after filtering.",
                        filtered.events.len()
                    );
                    Some(filtered)
                }
                None => {
                    println!("No existing events found or failed to fetch. Starting fresh.");
                    None
                }
            }
        } else {
            None
        }
    }

    /// Fetches new events from the API
    async fn fetch_new_events_from_api(&self) -> WembleyEvents {
        let full_url = match build_api_url(&self.config.calendar_url, &self.config.serpapi_api_key)
        {
            Ok(url) => url,
            Err(e) => {
                eprintln!("{}", e);
                process::exit(1);
            }
        };

        let res = match HttpClient::new(&full_url).get_text_from_url().await {
            Ok(res) => res,
            Err(_) => {
                eprintln!("Failed to fetch calendar data from API.");
                process::exit(1);
            }
        };

        let new_events = WembleyEvents::new().build_events_from_html(res.body);
        println!("Fetched {} new events from API.", new_events.events.len());
        new_events
    }

    /// Merges existing and new events if existing events are available
    fn merge_events(
        &self,
        existing_events: Option<WembleyEvents>,
        new_events: WembleyEvents,
    ) -> WembleyEvents {
        match existing_events {
            Some(existing) => {
                println!("Merging existing and new events...");
                let merged = merge_and_deduplicate(existing, new_events);
                println!("Total events after merge: {}", merged.events.len());
                merged
            }
            None => {
                println!("No existing events to merge. Using new events only.");
                new_events
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "SECRET123";

    #[test]
    fn test_api_url_replaces_trailing_api_key_param() {
        let url = build_api_url(
            "https://serpapi.com/search.json?q=Events+in+wembley&location=Wembley%2C+England&api_key=",
            KEY,
        );
        assert_eq!(
            url.unwrap(),
            "https://serpapi.com/search.json?q=Events+in+wembley&location=Wembley%2C+England&api_key=SECRET123"
        );
    }

    #[test]
    fn test_api_url_adds_missing_api_key_param() {
        let url = build_api_url("https://serpapi.com/search.json?q=wembley", KEY);
        assert_eq!(
            url.unwrap(),
            "https://serpapi.com/search.json?q=wembley&api_key=SECRET123"
        );
    }

    #[test]
    fn test_default_calendar_url_is_accepted() {
        assert!(build_api_url(&Config::default().calendar_url, KEY).is_ok());
    }

    #[test]
    fn test_api_url_rejects_sites_that_are_not_serpapi() {
        for calendar_url in [
            "https://app.ticketmaster.com/discovery/v2/events.json",
            "https://www.brent.gov.uk/events-and-whats-on-calendar/?count=50",
            "http://serpapi.com/search.json",
            "https://serpapi.com.example.com/search.json",
            "https://serpapi.com@example.com/search.json",
            "not a url",
        ] {
            let error = build_api_url(calendar_url, KEY).unwrap_err();
            assert!(!error.contains(KEY), "{}", error);
        }
    }

    #[test]
    fn test_api_url_rejects_empty_key() {
        assert!(build_api_url("https://serpapi.com/search.json", " ").is_err());
    }

    #[test]
    fn test_orchestrator_creation() {
        let config = Config::new();
        let orchestrator = EventOrchestrator::new(config);
        assert!(orchestrator.config.gh_pages_json_url.is_none());
    }

    #[test]
    fn test_merge_events_no_existing() {
        let config = Config::new();
        let orchestrator = EventOrchestrator::new(config);
        let new_events = WembleyEvents::new();

        let result = orchestrator.merge_events(None, new_events.clone());
        assert_eq!(result.events.len(), new_events.events.len());
    }

    #[test]
    fn test_merge_events_with_existing() {
        let config = Config::new();
        let orchestrator = EventOrchestrator::new(config);

        let mut existing = WembleyEvents::new();
        existing.events.insert(
            0,
            crate::WembleyEvent::new(
                "1 Jan 2030".to_string(),
                "Test".to_string(),
                "Place".to_string(),
                "Event 1".to_string(),
                "Desc".to_string(),
                "https://example.com".to_string(),
            ),
        );

        let mut new = WembleyEvents::new();
        new.events.insert(
            0,
            crate::WembleyEvent::new(
                "2 Jan 2030".to_string(),
                "Test".to_string(),
                "Place".to_string(),
                "Event 2".to_string(),
                "Desc".to_string(),
                "https://example.com".to_string(),
            ),
        );

        let result = orchestrator.merge_events(Some(existing), new);
        assert_eq!(result.events.len(), 2);
    }
}
