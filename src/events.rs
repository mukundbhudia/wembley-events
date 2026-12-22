use std::fmt::Display;

use chrono::NaiveDate;
use reqwest::Url;
use serde::{Deserialize, Deserializer, Serialize};

use crate::SerpapiEvent;

#[derive(Debug, PartialEq, Eq)]
pub struct Ymd {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WembleyEvent {
    pub date: String,
    pub time: String,
    pub place: String,
    pub title: String,
    pub description: String,
    #[serde(deserialize_with = "deserialize_link")]
    pub link: String,
}

/// Returns the link if it is a normal web link, otherwise an empty string.
///
/// Links are published in the calendar and JSON files, so `javascript:` and similar
/// must not get through.
fn safe_link(link: String) -> String {
    let is_web_link = Url::parse(&link).is_ok_and(|url| matches!(url.scheme(), "http" | "https"));

    if is_web_link && !link.contains(char::is_control) {
        link
    } else {
        if !link.is_empty() {
            eprintln!("Removed an unsafe event link: {:?}", link);
        }
        String::new()
    }
}

/// Applies the same check to events loaded from a previously published JSON file
fn deserialize_link<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    String::deserialize(deserializer).map(safe_link)
}

impl From<SerpapiEvent> for WembleyEvent {
    fn from(serp_event: SerpapiEvent) -> Self {
        Self {
            date: serp_event.date.start_date,
            time: serp_event.date.when,
            place: serp_event.venue.name,
            title: serp_event.title,
            description: serp_event.description,
            link: safe_link(serp_event.link),
        }
    }
}

impl Display for WembleyEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Date:{}.\nTime: {}.\nPlace: {}.\nTitle: {}.\nDescription: {}.\nLink: {}.\n",
            self.date, self.time, self.place, self.title, self.description, self.link
        )
    }
}

impl WembleyEvent {
    pub fn new(
        date: String,
        time: String,
        place: String,
        title: String,
        description: String,
        link: String,
    ) -> WembleyEvent {
        WembleyEvent {
            date,
            time,
            place,
            title,
            description,
            link,
        }
    }

    pub fn date_to_ymd(&self) -> Option<Ymd> {
        let date_str = self.date.split_whitespace().collect::<Vec<&str>>();
        if date_str.len() == 3 {
            let month_str = date_str[1];
            let month = match month_str {
                "Jan" => 1,
                "Feb" => 2,
                "Mar" => 3,
                "Apr" => 4,
                "May" => 5,
                "Jun" => 6,
                "Jul" => 7,
                "Aug" => 8,
                "Sep" => 9,
                "Oct" => 10,
                "Nov" => 11,
                "Dec" => 12,
                _ => 0,
            };

            let year = date_str[2].parse::<i32>().ok()?;
            let day = date_str[0].parse::<u32>().ok()?;

            // Rejects days that don't exist, e.g. 31 Feb
            NaiveDate::from_ymd_opt(year, month, day)?;

            if year > 1900 && year < 3000 {
                Some(Ymd { year, month, day })
            } else {
                None
            }
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_make_event() {
        let wembley_event = WembleyEvent::new(
            "5 Jun 2021".to_string(),
            "Wed, 4:30 – 8:30 PM".to_string(),
            "Somewhere".to_string(),
            "Title".to_string(),
            "description".to_string(),
            "https://www.example.com/".to_string(),
        );
        assert_eq!(
            wembley_event.date_to_ymd(),
            Some(Ymd {
                year: 2021,
                month: 6,
                day: 5
            })
        );
    }

    #[test]
    fn test_make_event_impossible_dates() {
        for (date, is_valid) in [
            ("28 Feb 2026", true),
            ("29 Feb 2028", true),
            ("29 Feb 2026", false),
            ("31 Feb 2026", false),
            ("0 Dec 2026", false),
            ("TBC Dec 2026", false),
            ("24 Dec TBC", false),
            ("99999999999 Dec 2026", false),
        ] {
            let event = WembleyEvent::new(
                date.to_string(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
                String::new(),
            );
            assert_eq!(event.date_to_ymd().is_some(), is_valid, "{}", date);
        }
    }

    #[test]
    fn test_safe_link() {
        for good in ["https://example.com/a%20b?c=d", "http://example.com"] {
            assert_eq!(safe_link(good.to_string()), good);
        }
        for bad in [
            "javascript:alert(1)",
            " JavaScript:alert(1)",
            "java\nscript:alert(1)",
            "data:text/html,hi",
            "/relative",
            "https://example.com/\r\nX",
            "",
        ] {
            assert_eq!(safe_link(bad.to_string()), "", "{:?}", bad);
        }
    }

    #[test]
    fn test_unsafe_link_removed_when_loading_json() {
        let json = r#"{"date":"","time":"","place":"","title":"T","description":"","link":"javascript:alert(1)"}"#;
        let event: WembleyEvent = serde_json::from_str(json).unwrap();
        assert_eq!(event.link, "");
        assert_eq!(event.title, "T");
    }

    #[test]
    fn test_make_event_bad_month() {
        let wembley_event = WembleyEvent::new(
            "5 Test 2021".to_string(),
            "Wed, 4:30 – 8:30 PM".to_string(),
            "Somewhere".to_string(),
            "Title".to_string(),
            "description".to_string(),
            "https://www.example.com/".to_string(),
        );
        assert_eq!(wembley_event.date_to_ymd(), None);
    }

    #[test]
    fn test_make_event_bad_date_string() {
        let wembley_event = WembleyEvent::new(
            "sdfsdfgf".to_string(),
            "Wed, 4:30 – 8:30 PM".to_string(),
            "Somewhere".to_string(),
            "Title".to_string(),
            "description".to_string(),
            "https://www.example.com/".to_string(),
        );
        assert_eq!(wembley_event.date_to_ymd(), None);
    }

    #[test]
    fn test_make_event_bad_date_extra_item() {
        let wembley_event = WembleyEvent::new(
            "5 June 2021 5 June 2021".to_string(),
            "Wed, 4:30 – 8:30 PM".to_string(),
            "Somewhere".to_string(),
            "Title".to_string(),
            "description".to_string(),
            "https://www.example.com/".to_string(),
        );
        assert_eq!(wembley_event.date_to_ymd(), None);
    }

    #[test]
    fn test_make_event_bad_date_reversed() {
        let wembley_event = WembleyEvent::new(
            "2021 June 5".to_string(),
            "Wed, 4:30 – 8:30 PM".to_string(),
            "Somewhere".to_string(),
            "Title".to_string(),
            "description".to_string(),
            "https://www.example.com/".to_string(),
        );
        assert_eq!(wembley_event.date_to_ymd(), None);
    }
}
