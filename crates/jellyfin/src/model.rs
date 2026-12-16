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
    pub date_created: Option<String>,
    pub official_rating: Option<String>,
    pub critic_rating: Option<f32>,
    pub taglines: Option<Vec<String>>,
    pub provider_ids: Option<std::collections::HashMap<String, String>>,
    /// Episodes: the season and episode numbers and the series they belong to.
    pub parent_index_number: Option<u32>,
    pub index_number: Option<u32>,
    pub series_id: Option<String>,
    pub premiere_date: Option<String>,
    pub chapters: Option<Vec<ApiChapter>>,
    /// Cast and crew; only the single-item endpoint sends them.
    pub people: Option<Vec<ApiPerson>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ApiPerson {
    pub id: Option<String>,
    pub name: Option<String>,
    pub role: Option<String>,
    #[serde(rename = "Type")]
    pub kind: Option<String>,
    pub primary_image_tag: Option<String>,
}

/// One of the cast or the crew of a title: an actor with the character they play, a director or a producer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub id: String,
    pub name: String,
    /// The character of an actor, or the job of a producer (`Executive Producer`); empty when Jellyfin has none.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub role: String,
    /// `actor`, `gueststar`, `director` or `producer`.
    pub kind: String,
    /// Jellyfin has a picture of the person.
    #[serde(default)]
    pub image: bool,
}

/// The longest cast list a details page shows.
pub const MAX_PEOPLE: usize = 40;

/// Actors and guest stars in Jellyfin's order (the billing), then the directors, then the producers.
pub fn people(api: Vec<ApiPerson>) -> Vec<Person> {
    let rank = |kind: &str| match kind {
        "actor" | "gueststar" => Some(0),
        "director" => Some(1),
        "producer" => Some(2),
        _ => None,
    };
    let mut out: Vec<(usize, Person)> = api
        .into_iter()
        .filter_map(|p| {
            let kind = p.kind?.to_lowercase();
            let rank = rank(&kind)?;
            let id = p.id.filter(|id| !id.is_empty() && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'))?.to_lowercase();
            let name = p.name.filter(|n| !n.trim().is_empty())?.trim().to_string();
            let role = p.role.unwrap_or_default().trim().to_string();
            Some((rank, Person { id, name, role, kind, image: p.primary_image_tag.is_some_and(|t| !t.is_empty()) }))
        })
        .collect();
    // a person listed twice in one group (a director credited twice) shows once
    let mut seen = std::collections::HashSet::new();
    out.retain(|(rank, p)| seen.insert((*rank, p.id.clone())));
    out.sort_by_key(|(rank, _)| *rank);
    out.into_iter().map(|(_, p)| p).take(MAX_PEOPLE).collect()
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ApiChapter {
    pub name: Option<String>,
    pub start_position_ticks: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct UserData {
    pub played_percentage: Option<f64>,
    pub unplayed_item_count: Option<u32>,
    pub played: Option<bool>,
    pub playback_position_ticks: Option<i64>,
    pub last_played_date: Option<String>,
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
    pub codec: Option<String>,
    pub language: Option<String>,
    pub title: Option<String>,
    pub profile: Option<String>,
    pub height: Option<u32>,
    pub dv_profile: Option<u32>,
    pub audio_spatial_format: Option<String>,
    pub is_default: Option<bool>,
    pub is_forced: Option<bool>,
    pub index: Option<u32>,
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
    /// Resolution, video range and the audio and subtitle tracks of the file.
    #[serde(default)]
    pub media: MediaInfo,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub official_rating: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tagline: Option<String>,
    /// The identifiers that other rating services are asked with.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub imdb_id: Option<String>,
    /// Rotten Tomatoes score (0 to 100) as far as the Jellyfin server knows it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub critic_rating: Option<u32>,
    /// Episodes: the series, season and episode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub series_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub season: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub episode: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub premiere: Option<String>,
    /// The chapters of the file: start in milliseconds and name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub chapters: Vec<Chapter>,
    /// Timed segments reported by Jellyfin's MediaSegments API (e.g. `intro`, `outro`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub segments: Vec<MediaSegment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub progress: Option<f64>,
    /// The user has watched the item (a series: all of its episodes).
    #[serde(default)]
    pub played: bool,
    /// Where playback stopped last, in milliseconds; playing the item again starts there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resume_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unwatched: Option<u32>,
    /// ISO timestamp of the last change on the server; drives the incremental sync and the artwork cache.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub saved: Option<String>,
    /// ISO timestamp of when the title was added to the library: the order of "Recently Added".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<String>,
    /// ISO timestamp of when the user last played this item.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_played: Option<String>,
    /// Cast and crew, read with the details of the title (the library sync does not ask for them).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub people: Vec<Person>,
}

impl Item {
    /// Sets the save time, which only the server's answer fills in; for tests of other crates.
    #[doc(hidden)]
    pub fn saved_for_tests(&mut self, saved: &str) {
        self.saved = Some(saved.to_string());
    }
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
            media: MediaInfo::from_streams(api.media_streams.as_deref().unwrap_or_default()),
            official_rating: api.official_rating.filter(|r| !r.is_empty()),
            tagline: api.taglines.and_then(|t| t.into_iter().find(|t| !t.is_empty())),
            imdb_id: api.provider_ids.as_ref().and_then(|ids| ids.iter().find(|(k, _)| k.eq_ignore_ascii_case("imdb")).map(|(_, v)| v.clone())).filter(|v| !v.is_empty()),
            critic_rating: api.critic_rating.filter(|r| *r > 0.0).map(|r| r.round() as u32),
            series_id: api.series_id.map(|id| id.to_lowercase()),
            season: api.parent_index_number,
            episode: api.index_number,
            premiere: api.premiere_date.map(|d| d.chars().take(10).collect()),
            chapters: api
                .chapters
                .unwrap_or_default()
                .into_iter()
                .enumerate()
                .map(|(i, c)| Chapter { start_ms: c.start_position_ticks.unwrap_or(0).max(0) / 10_000, name: c.name.filter(|n| !n.is_empty()).unwrap_or_else(|| format!("Chapter {}", i + 1)) })
                .collect(),
            segments: Vec::new(),
            progress,
            played: user.played.unwrap_or(false),
            resume_ms: user.playback_position_ticks.filter(|t| *t > 0).map(|t| t as u64 / 10_000),
            unwatched: user.unplayed_item_count.filter(|n| *n > 0),
            saved: api.date_last_saved,
            added: api.date_created,
            last_played: user.last_played_date,
            people: people(api.people.unwrap_or_default()),
        }
    }
}

/// A chapter mark of the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chapter {
    pub start_ms: i64,
    pub name: String,
}

/// A timed segment of an item (`intro`, `outro`, `recap`, etc.) from Jellyfin's MediaSegments API.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaSegment {
    pub kind: String,
    pub start_ms: i64,
    pub end_ms: i64,
}

/// What a file holds, for the details page.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MediaInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub video: Option<VideoTrack>,
    pub audio: Vec<AudioTrack>,
    pub subtitles: Vec<SubtitleTrack>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoTrack {
    pub codec: String,
    pub width: u32,
    pub height: u32,
    /// `SDR`, `HDR10`, `HDR10+`, `HLG` or `Dolby Vision`.
    pub range: String,
    /// The Dolby Vision profile, when there is one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dv_profile: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioTrack {
    pub language: String,
    /// `Dolby Digital`, `Dolby Digital+`, `Dolby TrueHD`, `DTS`, `DTS-HD MA` and so on.
    pub format: String,
    pub channels: u32,
    pub atmos: bool,
    pub dtsx: bool,
    /// The track carries an Auro-3D mix (the title says so; the codec underneath is PCM, DTS-HD MA or TrueHD).
    #[serde(default)]
    pub auro3d: bool,
    pub default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubtitleTrack {
    pub language: String,
    pub forced: bool,
    pub default: bool,
    pub sdh: bool,
}

/// English names of the ISO 639 codes Jellyfin reports; the code itself for the rest.
fn language_name(code: &str) -> String {
    let name = match code.to_lowercase().as_str() {
        "eng" | "en" => "English",
        "ger" | "deu" | "de" => "German",
        "fre" | "fra" | "fr" => "French",
        "spa" | "es" => "Spanish",
        "ita" | "it" => "Italian",
        "jpn" | "ja" => "Japanese",
        "kor" | "ko" => "Korean",
        "chi" | "zho" | "zh" => "Chinese",
        "por" | "pt" => "Portuguese",
        "rus" | "ru" => "Russian",
        "dut" | "nld" | "nl" => "Dutch",
        "swe" | "sv" => "Swedish",
        "dan" | "da" => "Danish",
        "nor" | "no" => "Norwegian",
        "fin" | "fi" => "Finnish",
        "pol" | "pl" => "Polish",
        "tur" | "tr" => "Turkish",
        "" | "und" => "Unknown",
        _ => return code.to_uppercase(),
    };
    name.to_string()
}

fn audio_format(stream: &MediaStream) -> String {
    let codec = stream.codec.as_deref().unwrap_or("").to_lowercase();
    let profile = stream.profile.as_deref().unwrap_or("").to_lowercase();
    match codec.as_str() {
        "ac3" => "Dolby Digital".to_string(),
        "eac3" => "Dolby Digital+".to_string(),
        "truehd" => "Dolby TrueHD".to_string(),
        "dts" if profile.contains("ma") => "DTS-HD MA".to_string(),
        "dts" if profile.contains("hra") || profile.contains("high resolution") => "DTS-HD HRA".to_string(),
        "dts" if profile.contains("dts:x") || profile.contains("dts-x") => "DTS:X".to_string(),
        "dts" => "DTS".to_string(),
        "aac" => "AAC".to_string(),
        "flac" => "FLAC".to_string(),
        "opus" => "Opus".to_string(),
        "mp3" => "MP3".to_string(),
        "pcm_s16le" | "pcm_s24le" | "pcm_s32le" => "PCM".to_string(),
        other => other.to_uppercase(),
    }
}

impl MediaInfo {
    pub fn from_streams(streams: &[MediaStream]) -> MediaInfo {
        let video = streams.iter().find(|s| s.kind == "Video").map(|v| {
            let range = v.video_range_type.as_deref().unwrap_or("SDR");
            let range = if range.starts_with("DOVI") {
                "Dolby Vision"
            } else if range.ends_with("HDR10Plus") {
                "HDR10+"
            } else if range == "HLG" {
                "HLG"
            } else if range.starts_with("HDR") {
                "HDR10"
            } else {
                "SDR"
            };
            VideoTrack {
                codec: v.codec.clone().unwrap_or_default().to_uppercase(),
                width: v.width.unwrap_or(0),
                height: v.height.unwrap_or(0),
                range: range.to_string(),
                dv_profile: v.dv_profile,
            }
        });
        let audio = streams
            .iter()
            .filter(|s| s.kind == "Audio")
            .map(|s| {
                let text = format!("{} {} {}", s.display_title.as_deref().unwrap_or(""), s.profile.as_deref().unwrap_or(""), s.title.as_deref().unwrap_or("")).to_lowercase();
                let spatial = s.audio_spatial_format.as_deref().unwrap_or("").to_lowercase();
                AudioTrack {
                    language: language_name(s.language.as_deref().unwrap_or("")),
                    format: audio_format(s),
                    channels: s.channels.unwrap_or(0),
                    atmos: spatial == "dolbyatmos" || text.contains("atmos"),
                    dtsx: spatial == "dtsx" || text.contains("dts:x"),
                    auro3d: text.contains("auro"),
                    default: s.is_default.unwrap_or(false),
                }
            })
            .collect();
        let subtitles = streams
            .iter()
            .filter(|s| s.kind == "Subtitle")
            .map(|s| SubtitleTrack {
                language: language_name(s.language.as_deref().unwrap_or("")),
                forced: s.is_forced.unwrap_or(false),
                default: s.is_default.unwrap_or(false),
                sdh: format!("{} {}", s.display_title.as_deref().unwrap_or(""), s.title.as_deref().unwrap_or("")).to_lowercase().contains("sdh"),
            })
            .collect();
        MediaInfo { video, audio, subtitles }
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
    let audio: Vec<&MediaStream> = streams.iter().filter(|s| s.kind == "Audio").collect();
    let atmos = |s: &&MediaStream| {
        s.audio_spatial_format.as_deref().is_some_and(|f| f.eq_ignore_ascii_case("DolbyAtmos")) || s.display_title.as_deref().unwrap_or("").to_lowercase().contains("atmos")
    };
    if audio.iter().any(|s| atmos(&s)) {
        out.push("ATMOS".to_string());
    } else if let Some(best) = audio.iter().max_by_key(|s| s.channels.unwrap_or(0)) {
        match best.channels.unwrap_or(0) {
            8 => out.push("7.1".to_string()),
            6 => out.push("5.1".to_string()),
            _ => {}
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
    fn atmos_is_found_by_the_spatial_format_of_a_track_even_when_the_title_does_not_say_so() {
        let mut track = audio(6, "English - Dolby Digital+ - 5.1");
        track.audio_spatial_format = Some("DolbyAtmos".into());
        assert_eq!(badges(&[video(1920, "SDR"), audio(8, "TrueHD 7.1"), track]), ["HD", "ATMOS"]);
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
    fn people_are_actors_then_directors_then_producers_and_others_are_left_out() {
        let json = r#"{"Id":"A","Type":"Movie","Name":"Heat","People":[
            {"Id":"d1","Name":"Michael Mann","Type":"Director","PrimaryImageTag":"x"},
            {"Id":"a1","Name":"Al Pacino","Role":"Vincent Hanna","Type":"Actor","PrimaryImageTag":"y"},
            {"Id":"w1","Name":"A Writer","Type":"Writer"},
            {"Id":"p1","Name":"Art Linson","Role":"Producer","Type":"Producer"},
            {"Id":"a2","Name":"Robert De Niro","Role":" Neil McCauley ","Type":"Actor"},
            {"Id":"d1","Name":"Michael Mann","Type":"Director"},
            {"Id":"","Name":"No Id","Type":"Actor"},
            {"Id":"g1","Name":"Guest","Role":"Cop","Type":"GuestStar"}]}"#;
        let item: Item = serde_json::from_str::<ApiItem>(json).unwrap().into();
        let names: Vec<&str> = item.people.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["Al Pacino", "Robert De Niro", "Guest", "Michael Mann", "Art Linson"]);
        assert_eq!(item.people[1].role, "Neil McCauley");
        assert!(item.people[0].image && !item.people[1].image);
        assert_eq!(item.people[2].kind, "gueststar");
        let json = serde_json::to_value(&item).unwrap();
        assert_eq!(json["people"][0]["role"], "Vincent Hanna");
        assert!(json["people"][3].get("role").is_none(), "an empty role is left out");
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

    #[test]
    fn an_auro_3d_track_is_marked_by_its_title() {
        let json = r#"{"Id":"X","Type":"Movie","Name":"N","MediaStreams":[
            {"Type":"Audio","Codec":"dts","Profile":"DTS-HD MA","Language":"eng","Channels":6,"DisplayTitle":"English - DTS-HD MA - 5.1","Title":"Auro-3D 11.1"},
            {"Type":"Audio","Codec":"ac3","Language":"eng","Channels":6,"DisplayTitle":"English - Dolby Digital - 5.1"}]}"#;
        let item: Item = serde_json::from_str::<ApiItem>(json).unwrap().into();
        assert_eq!((item.media.audio[0].auro3d, item.media.audio[1].auro3d), (true, false));
    }

    #[test]
    fn the_details_list_the_tracks_with_language_format_and_spatial_audio() {
        let json = r#"{"Id":"X","Type":"Movie","Name":"N","ProviderIds":{"Imdb":"tt1160419","Tmdb":"438631"},"CriticRating":83.0,
          "OfficialRating":"PG-13","Taglines":["Beyond fear"],
          "MediaStreams":[
            {"Type":"Video","Codec":"hevc","Width":3840,"Height":2160,"VideoRangeType":"DOVIWithHDR10","DvProfile":8},
            {"Type":"Audio","Codec":"eac3","Language":"eng","Channels":6,"IsDefault":true,"DisplayTitle":"English - Dolby Digital+ - 5.1","AudioSpatialFormat":"DolbyAtmos"},
            {"Type":"Audio","Codec":"dts","Profile":"DTS-HD MA","Language":"ger","Channels":8,"DisplayTitle":"German - DTS-HD MA - 7.1"},
            {"Type":"Subtitle","Codec":"subrip","Language":"eng","IsForced":false,"Title":"English SDH"},
            {"Type":"Subtitle","Codec":"subrip","Language":"ger","IsForced":true}]}"#;
        let item: Item = serde_json::from_str::<ApiItem>(json).unwrap().into();
        assert_eq!(item.imdb_id.as_deref(), Some("tt1160419"));
        assert_eq!(item.critic_rating, Some(83));
        assert_eq!(item.official_rating.as_deref(), Some("PG-13"));
        assert_eq!(item.tagline.as_deref(), Some("Beyond fear"));
        let video = item.media.video.as_ref().unwrap();
        assert_eq!((video.codec.as_str(), video.height, video.range.as_str(), video.dv_profile), ("HEVC", 2160, "Dolby Vision", Some(8)));
        assert_eq!(item.media.audio[0], AudioTrack { language: "English".into(), format: "Dolby Digital+".into(), channels: 6, atmos: true, dtsx: false, auro3d: false, default: true });
        assert_eq!((item.media.audio[1].format.as_str(), item.media.audio[1].atmos), ("DTS-HD MA", false));
        assert_eq!(item.media.subtitles[0], SubtitleTrack { language: "English".into(), forced: false, default: false, sdh: true });
        assert!(item.media.subtitles[1].forced);
    }

    #[test]
    fn chapters_come_with_their_start_in_milliseconds_and_a_name() {
        let json = r#"{"Id":"X","Type":"Movie","Name":"N","Chapters":[{"Name":"Opening","StartPositionTicks":0},{"Name":"","StartPositionTicks":6000000000},{"StartPositionTicks":18000000000}]}"#;
        let item: Item = serde_json::from_str::<ApiItem>(json).unwrap().into();
        assert_eq!(item.chapters, vec![
            Chapter { start_ms: 0, name: "Opening".into() },
            Chapter { start_ms: 600_000, name: "Chapter 2".into() },
            Chapter { start_ms: 1_800_000, name: "Chapter 3".into() },
        ]);
    }

    #[test]
    fn an_episode_knows_its_series_season_and_number() {
        let json = r#"{"Id":"E1","Type":"Episode","Name":"Hades","SeriesId":"S1","ParentIndexNumber":2,"IndexNumber":5,"PremiereDate":"2026-11-24T00:00:00.0000000Z"}"#;
        let item: Item = serde_json::from_str::<ApiItem>(json).unwrap().into();
        assert_eq!((item.series_id.as_deref(), item.season, item.episode, item.premiere.as_deref()), (Some("s1"), Some(2), Some(5), Some("2026-11-24")));
    }
}
