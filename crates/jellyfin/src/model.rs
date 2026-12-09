use serde::{Deserialize, Serialize};

/// What the Jellyfin API returns for one item, reduced to the fields the UI needs.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ApiItem {
    pub id: String,
    #[serde(rename = "Type")]
    pub kind: String,
    pub name: String,
    pub production_year: Option<i32>,
    pub community_rating: Option<f32>,
    pub run_time_ticks: Option<i64>,
    pub genres: Option<Vec<String>>,
    pub overview: Option<String>,
    pub media_streams: Option<Vec<MediaStream>>,
    pub user_data: Option<UserData>,
    pub date_last_saved: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UserData {
    pub played_percentage: Option<f64>,
    pub unplayed_item_count: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct MediaStream {
    #[serde(rename = "Type")]
    pub kind: String,
    pub width: Option<u32>,
    pub video_range_type: Option<String>,
    pub channels: Option<u32>,
    pub display_title: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Movie,
    Series,
    Episode,
}

/// An item in the shape the UI consumes (`ui/src/data.ts`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub kind: String,
    pub title: String,
    pub year: Option<i32>,
    pub rating: Option<f32>,
    pub runtime_min: Option<i64>,
    pub genres: Vec<String>,
    pub plot: String,
    pub badges: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unwatched: Option<u32>,
    /// ISO timestamp of the last change on the server; drives the incremental sync.
    #[serde(skip)]
    pub saved: Option<String>,
}

impl From<ApiItem> for Item {
    fn from(api: ApiItem) -> Item {
        let user = api.user_data.unwrap_or_default();
        let progress = user.played_percentage.filter(|p| *p > 0.0 && *p < 100.0).map(|p| p / 100.0);
        Item {
            id: api.id.to_lowercase(),
            kind: api.kind.to_lowercase(),
            title: api.name,
            year: api.production_year,
            rating: api.community_rating.map(|r| (r * 10.0).round() / 10.0),
            runtime_min: api.run_time_ticks.map(|ticks| ticks / 600_000_000).filter(|m| *m > 0),
            genres: api.genres.unwrap_or_default(),
            plot: api.overview.unwrap_or_default().replace('\r', "").trim().to_string(),
            badges: badges(api.media_streams.as_deref().unwrap_or_default()),
            progress,
            unwatched: user.unplayed_item_count.filter(|n| *n > 0),
            saved: api.date_last_saved,
        }
    }
}

/// Resolution, HDR and audio badges from the first video stream and the best audio stream.
pub fn badges(streams: &[MediaStream]) -> Vec<String> {
    let mut out = Vec::new();
    if let Some(video) = streams.iter().find(|s| s.kind == "Video") {
        match video.width.unwrap_or(0) {
            w if w >= 3800 => out.push("4K".to_string()),
            w if w >= 1900 => out.push("HD".to_string()),
            _ => {}
        }
        let range = video.video_range_type.as_deref().unwrap_or("");
        if range.starts_with("DOVI") {
            out.push("DOLBY VISION".to_string());
        } else if range.starts_with("HDR") || range == "HLG" {
            out.push("HDR".to_string());
        }
        if range.ends_with("HDR10Plus") || range == "HDR10Plus" {
            out.push("HDR10+".to_string());
        }
    }
    let best_audio = streams
        .iter()
        .filter(|s| s.kind == "Audio")
        .max_by_key(|s| s.channels.unwrap_or(0));
    if let Some(audio) = best_audio {
        let title = audio.display_title.as_deref().unwrap_or("").to_lowercase();
        if title.contains("atmos") {
            out.push("ATMOS".to_string());
        } else {
            match audio.channels.unwrap_or(0) {
                8 => out.push("7.1".to_string()),
                6 => out.push("5.1".to_string()),
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn video(width: u32, range: &str) -> MediaStream {
        MediaStream { kind: "Video".into(), width: Some(width), video_range_type: Some(range.into()), ..Default::default() }
    }

    fn audio(channels: u32, title: &str) -> MediaStream {
        MediaStream { kind: "Audio".into(), channels: Some(channels), display_title: Some(title.into()), ..Default::default() }
    }

    #[test]
    fn dolby_vision_4k_with_atmos() {
        let streams = [video(3840, "DOVIWithHDR10"), audio(6, "English - Dolby Digital+ Atmos - 5.1"), audio(2, "German - AAC - Stereo")];
        assert_eq!(badges(&streams), ["4K", "DOLBY VISION", "ATMOS"]);
    }

    #[test]
    fn hdr10_plus_and_surround_channels() {
        let streams = [video(3840, "HDR10Plus"), audio(8, "TrueHD 7.1")];
        assert_eq!(badges(&streams), ["4K", "HDR", "HDR10+", "7.1"]);
    }

    #[test]
    fn plain_hd_stereo_has_only_the_resolution_badge() {
        assert_eq!(badges(&[video(1920, "SDR"), audio(2, "AAC")]), ["HD"]);
    }

    #[test]
    fn api_item_maps_to_the_ui_shape() {
        let json = r#"{"Id":"ABC-123","Type":"Movie","Name":"Dune","ProductionYear":2021,"CommunityRating":8.0999,
            "RunTimeTicks":93600000000,"Genres":["Science Fiction"],"Overview":" Spice.\r\n ",
            "UserData":{"PlayedPercentage":42.5,"UnplayedItemCount":0},"DateLastSaved":"2026-12-01T10:00:00.0000000Z"}"#;
        let item: Item = serde_json::from_str::<ApiItem>(json).unwrap().into();
        assert_eq!(item.id, "abc-123");
        assert_eq!(item.kind, "movie");
        assert_eq!(item.rating, Some(8.1));
        assert_eq!(item.runtime_min, Some(156));
        assert_eq!(item.plot, "Spice.");
        assert_eq!(item.progress, Some(0.425));
        assert_eq!(item.unwatched, None);
        assert_eq!(item.saved.as_deref(), Some("2026-12-01T10:00:00.0000000Z"));
    }
}
