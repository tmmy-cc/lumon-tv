use crate::catalog::View;
use jellyfin::{Item, Library};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Row {
    pub id: &'static str,
    pub title: String,
    pub style: &'static str,
    pub items: Vec<View>,
}

#[derive(Debug, Serialize)]
pub struct Rows {
    pub rows: Vec<Row>,
}

/// The home screen rows. `resume` holds the items with a resume point ("Continue Watching").
pub fn home_rows(library: &Library, resume: Vec<Item>, ratings: &ratings::Cache) -> Rows {
    let view = |items: Vec<Item>| -> Vec<View> { items.into_iter().map(|item| View::of(item, ratings)).collect() };
    let mut rows = Vec::new();
    if !resume.is_empty() {
        // an episode's card names its show
        let items = view(resume).into_iter().map(|v| v.with_series(library)).collect();
        rows.push(Row { id: "continue", title: "Continue Watching".to_string(), style: "landscape", items });
    }
    rows.push(Row { id: "movies", title: "Recently Added Movies".to_string(), style: "landscape", items: view(library.recent("movie", 12)) });
    rows.push(Row { id: "shows", title: "TV Shows".to_string(), style: "poster", items: view(library.recent("series", 12)) });
    rows.retain(|row| !row.items.is_empty());
    Rows { rows }
}

/// The rows of a tab: recent titles first, then one row per genre (a title is listed under its first genre).
fn genre_rows(library: &Library, kind: &str, ratings: &ratings::Cache, what: &str) -> Vec<Row> {
    let view = |items: Vec<Item>| -> Vec<View> { items.into_iter().map(|item| View::of(item, ratings)).collect() };
    let mut rows = vec![Row { id: if kind == "movie" { "recent-movies" } else { "recent-shows" }, title: format!("Recently Added {what}"), style: "landscape", items: view(library.recent(kind, 12)) }];
    let mut by_genre: std::collections::BTreeMap<String, Vec<Item>> = std::collections::BTreeMap::new();
    for item in library.iter().filter(|i| i.kind == kind) {
        by_genre.entry(item.genres.first().cloned().unwrap_or_else(|| "Other".to_string())).or_default().push(item.clone());
    }
    for (genre, mut items) in by_genre {
        items.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
        rows.push(Row { id: "genre", title: genre, style: "poster", items: view(items) });
    }
    rows.retain(|row| !row.items.is_empty());
    rows
}

pub fn movies_rows(library: &Library, ratings: &ratings::Cache) -> Rows {
    Rows { rows: genre_rows(library, "movie", ratings, "Movies") }
}

pub fn shows_rows(library: &Library, ratings: &ratings::Cache) -> Rows {
    Rows { rows: genre_rows(library, "series", ratings, "TV Shows") }
}

/// The favourites of the user: movies first, then series.
pub fn favourite_rows(favourites: Vec<Item>, ratings: &ratings::Cache) -> Rows {
    let view = |items: Vec<Item>| -> Vec<View> { items.into_iter().map(|item| View::of(item, ratings)).collect() };
    let (movies, shows): (Vec<Item>, Vec<Item>) = favourites.into_iter().partition(|i| i.kind == "movie");
    let mut rows = vec![
        Row { id: "favourite-movies", title: "Favourite Movies".to_string(), style: "poster", items: view(movies) },
        Row { id: "favourite-shows", title: "Favourite TV Shows".to_string(), style: "poster", items: view(shows) },
    ];
    rows.retain(|row| !row.items.is_empty());
    Rows { rows }
}

/// The titles of the library that contain every word of the query, movies and series in a row each.
pub fn search_rows(library: &Library, query: &str, ratings: &ratings::Cache) -> Rows {
    let words: Vec<String> = query.split_whitespace().map(|w| w.to_lowercase()).collect();
    if words.is_empty() {
        return Rows { rows: Vec::new() };
    }
    let found = |kind: &str| -> Vec<View> {
        let mut items: Vec<Item> = library.iter().filter(|i| i.kind == kind && words.iter().all(|w| i.title.to_lowercase().contains(w.as_str()))).cloned().collect();
        items.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
        items.truncate(30);
        items.into_iter().map(|item| View::of(item, ratings)).collect()
    };
    let mut rows = vec![
        Row { id: "found-movies", title: "Movies".to_string(), style: "poster", items: found("movie") },
        Row { id: "found-shows", title: "TV Shows".to_string(), style: "poster", items: found("series") },
    ];
    rows.retain(|row| !row.items.is_empty());
    Rows { rows }
}

/// Resume points for fixture mode: the first movies, with a progress each.
pub fn fixture_resume(library: &Library) -> Vec<Item> {
    let progress = [0.06, 0.62, 0.04, 0.58, 0.71];
    library
        .recent("movie", progress.len())
        .into_iter()
        .zip(progress)
        .map(|(mut item, p)| {
            item.progress = Some(p);
            item
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(id: &str, kind: &str) -> Item {
        serde_json::from_value(serde_json::json!({
            "id": id, "kind": kind, "title": id, "year": 2026, "rating": null, "runtimeMin": null,
            "genres": [], "plot": "", "badges": []
        }))
        .unwrap()
    }

    #[test]
    fn empty_rows_are_left_out() {
        let library = Library::from_items(vec![item("m1", "movie")]);
        let rows = home_rows(&library, vec![], &ratings::Cache::default());
        let ids: Vec<&str> = rows.rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, ["movies"]);
    }

    fn titled(id: &str, kind: &str, title: &str, genre: &str) -> Item {
        serde_json::from_value(serde_json::json!({ "id": id, "kind": kind, "title": title, "year": 2020, "rating": null, "runtimeMin": null, "genres": [genre], "plot": "", "badges": [] })).unwrap()
    }

    fn library() -> Library {
        Library::from_items(vec![
            titled("1", "movie", "Dune", "Science Fiction"),
            titled("2", "movie", "Alien", "Science Fiction"),
            titled("3", "movie", "Heat", "Crime"),
            titled("4", "series", "Andor", "Science Fiction"),
            titled("5", "series", "Fargo", "Crime"),
        ])
    }

    #[test]
    fn the_movies_tab_lists_recent_titles_then_one_row_per_genre_in_alphabetical_order() {
        let rows = movies_rows(&library(), &ratings::Cache::default()).rows;
        let names: Vec<&str> = rows.iter().map(|r| r.title.as_str()).collect();
        assert_eq!(names, ["Recently Added Movies", "Crime", "Science Fiction"]);
        let sf: Vec<&str> = rows[2].items.iter().map(|v| v.item.title.as_str()).collect();
        assert_eq!(sf, ["Alien", "Dune"]);
        assert_eq!(rows[2].style, "poster");
    }

    #[test]
    fn the_shows_tab_holds_series_only() {
        let rows = shows_rows(&library(), &ratings::Cache::default()).rows;
        assert!(rows.iter().flat_map(|r| &r.items).all(|v| v.item.kind == "series"));
        assert_eq!(rows[0].title, "Recently Added TV Shows");
    }

    #[test]
    fn search_finds_titles_with_every_word_and_ignores_case() {
        let r = ratings::Cache::default();
        let rows = search_rows(&library(), "  DU  ", &r).rows;
        assert_eq!(rows.len(), 1);
        assert_eq!((rows[0].title.as_str(), rows[0].items[0].item.title.as_str()), ("Movies", "Dune"));
        assert!(search_rows(&library(), "", &r).rows.is_empty());
        assert!(search_rows(&library(), "zzz", &r).rows.is_empty());
        let both = search_rows(&library(), "a", &r).rows;
        assert_eq!(both.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), ["Movies", "TV Shows"]);
    }

    #[test]
    fn favourites_split_into_movies_and_shows_and_empty_rows_are_left_out() {
        let fav = favourite_rows(vec![titled("1", "movie", "Dune", "x"), titled("2", "series", "Andor", "x")], &ratings::Cache::default()).rows;
        assert_eq!(fav.iter().map(|r| r.title.as_str()).collect::<Vec<_>>(), ["Favourite Movies", "Favourite TV Shows"]);
        assert!(favourite_rows(vec![], &ratings::Cache::default()).rows.is_empty());
    }

    #[test]
    fn continue_watching_comes_first_and_shows_use_posters() {
        let library = Library::from_items(vec![item("m1", "movie"), item("s1", "series")]);
        let resume = fixture_resume(&library);
        assert_eq!(resume[0].progress, Some(0.06));
        let rows = home_rows(&library, resume, &ratings::Cache::default());
        let ids: Vec<&str> = rows.rows.iter().map(|r| r.id).collect();
        assert_eq!(ids, ["continue", "movies", "shows"]);
        assert_eq!(rows.rows[2].style, "poster");
    }

    #[test]
    fn a_continue_watching_episode_names_its_show() {
        let library = Library::from_items(vec![titled("s1", "series", "Futurama", "x")]);
        let mut episode = item("e1", "episode");
        episode.series_id = Some("s1".to_string());
        let rows = home_rows(&library, vec![episode], &ratings::Cache::default());
        let json = serde_json::to_value(&rows.rows[0].items[0]).unwrap();
        assert_eq!(json["seriesTitle"], "Futurama");
        let movie = serde_json::to_value(View::of(item("m1", "movie"), &ratings::Cache::default())).unwrap();
        assert!(movie.get("seriesTitle").is_none());
    }
}
