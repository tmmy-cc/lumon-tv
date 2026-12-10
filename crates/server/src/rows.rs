use crate::catalog::View;
use jellyfin::{Item, Library};
use serde::Serialize;

#[derive(Debug, Serialize)]
pub struct Row {
    pub id: &'static str,
    pub title: &'static str,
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
        rows.push(Row { id: "continue", title: "Continue Watching", style: "landscape", items: view(resume) });
    }
    rows.push(Row { id: "movies", title: "Recently Added Movies", style: "landscape", items: view(library.recent("movie", 12)) });
    rows.push(Row { id: "shows", title: "TV Shows", style: "poster", items: view(library.recent("series", 12)) });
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
}
