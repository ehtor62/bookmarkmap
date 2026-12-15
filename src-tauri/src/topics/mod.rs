//! Topics: groups of bookmarks about the same thing, found from the AI
//! model's fingerprints, named by their most telling words, and gathered
//! into a few broad themes.
//!
//! The grouping stays put: new bookmarks join the topic most of their
//! nearest neighbours are in, and everything is only regrouped when the
//! user asks for it (or the first time). So topics don't jump around.

pub mod group;
pub mod layout;
pub mod names;
pub mod store;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

use ndarray::Array2;
use rusqlite::Connection;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

use crate::db::Db;
use crate::understand::model::MODEL_ID;
use crate::{now_ms, with_db};
use group::{Grouping, MIN_BOOKMARKS, NEIGHBOURS};
use store::{Named, ThemeInfo};

pub const UPDATED_EVENT: &str = "topics-updated";

#[derive(Default)]
pub struct TopicsState {
    pub running: AtomicBool,
    /// More bookmarks were understood during a run: look again after it.
    again: AtomicBool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub themes: Vec<ThemeInfo>,
    /// When everything was last grouped; `None` if never.
    pub grouped_at: Option<i64>,
    /// Bookmarks placed into the existing topics since then.
    pub added_since: i64,
    /// Bookmarks the AI has understood (only those can be grouped).
    pub understood: i64,
    pub min_bookmarks: usize,
    pub running: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Updated {
    /// "grouped", "placed" or "nothing".
    pub what: &'static str,
    pub error: Option<String>,
}

pub fn overview(conn: &Connection, running: bool) -> rusqlite::Result<Overview> {
    Ok(Overview {
        themes: store::themes(conn)?,
        grouped_at: store::grouped_at(conn)?,
        added_since: store::added_since_grouping(conn)?,
        understood: conn.query_row(
            "SELECT COUNT(*) FROM embeddings e JOIN bookmarks b ON b.id = e.bookmark_id
             WHERE e.model = ?1 AND b.removed_at IS NULL",
            [MODEL_ID],
            |r| r.get(0),
        )?,
        min_bookmarks: MIN_BOOKMARKS,
        running,
    })
}

/// Groups or places bookmarks in the background, then tells the window.
/// `regroup`: group everything afresh; otherwise only group if never done,
/// and place new bookmarks into the existing topics.
pub fn start(app: &AppHandle, regroup: bool) -> Result<(), String> {
    let state = app.state::<TopicsState>();
    // Noted before looking whether a run is on, so that run can't miss it.
    if !regroup {
        state.again.store(true, Ordering::SeqCst);
    }
    if state.running.swap(true, Ordering::SeqCst) {
        return if regroup { Err("Topics are already being worked out.".into()) } else { Ok(()) };
    }
    state.again.store(false, Ordering::SeqCst);
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let db = app.state::<Db>();
        let result = refresh(&db, regroup);
        app.state::<TopicsState>().running.store(false, Ordering::SeqCst);
        if let Ok("grouped") = result {
            // New topics: the writing AI (if downloaded) names them next.
            let _ = crate::writer::start(&app, false);
        }
        let updated = match result {
            Ok(what) => Updated { what, error: None },
            Err(e) => Updated { what: "nothing", error: Some(e) },
        };
        let _ = app.emit(UPDATED_EVENT, updated);
        if app.state::<TopicsState>().again.swap(false, Ordering::SeqCst) {
            let _ = start(&app, false);
        }
    });
    Ok(())
}

/// When more than this share of the understood bookmarks is new or changed,
/// placing them one by one into the old topics makes little sense: everything
/// is grouped afresh instead.
const REGROUP_SHARE: f64 = 0.25;

fn refresh(db: &Db, regroup: bool) -> Result<&'static str, String> {
    let (never, understood, changed) = with_db(db, |conn| {
        let o = overview(conn, true)?;
        let changed = store::to_place(conn, MODEL_ID)?.len();
        Ok::<_, rusqlite::Error>((o.grouped_at.is_none(), o.understood, changed))
    })?;
    let mostly_new = changed as f64 > understood as f64 * REGROUP_SHARE;
    if regroup || never || mostly_new {
        if (understood as usize) < MIN_BOOKMARKS {
            return if regroup {
                Err(format!("Topics need at least {MIN_BOOKMARKS} bookmarks the AI has understood."))
            } else {
                Ok("nothing")
            };
        }
        group_all(db)?;
        Ok("grouped")
    } else if place_new(db)? > 0 {
        Ok("placed")
    } else {
        Ok("nothing")
    }
}

/// Groups all understood bookmarks afresh. Takes a few seconds; the
/// database is only locked to read and to save.
pub fn group_all(db: &Db) -> Result<Grouping, String> {
    let (vectors, materials) = with_db(db, |conn| {
        let vectors = crate::understand::store::vectors(conn, MODEL_ID)?;
        let materials = crate::understand::store::materials(conn)?;
        Ok::<_, rusqlite::Error>((vectors, materials))
    })?;
    let (ids, vecs): (Vec<i64>, Vec<Vec<f32>>) = vectors.into_iter().unzip();
    let grouping = group::group(&vecs);

    let by_id: HashMap<i64, &crate::understand::text::Material> = materials.iter().map(|m| (m.id, m)).collect();
    let mut words: Vec<names::Words> = ids.iter().map(|id| by_id.get(id).map(|m| names::words(m)).unwrap_or_default()).collect();
    let hosts: Vec<String> = ids.iter().map(|id| by_id.get(id).map(|m| crate::normalize::display_host(&m.url)).unwrap_or_default()).collect();
    names::drop_site_branding(&mut words, &hosts);
    let mut topic_members = vec![Vec::new(); grouping.topics()];
    let mut theme_members = vec![Vec::new(); grouping.themes];
    for (i, topic) in grouping.topic_of.iter().enumerate() {
        if let Some(t) = topic {
            topic_members[*t].push(i);
            theme_members[grouping.theme_of[*t]].push(i);
        }
    }
    let topic_keywords = names::keywords(&words, &topic_members);
    let theme_keywords = names::keywords(&words, &theme_members);
    let centres = group::centres(&vecs, &grouping.topic_of, grouping.topics());
    let layout = layout::lay_out(&vecs, &grouping.topic_of, &centres);

    let named = Named {
        grouping: &grouping,
        topic_keywords: &topic_keywords,
        theme_keywords: &theme_keywords,
        centres: &centres,
        layout: &layout,
    };
    with_db(db, |conn| store::save_grouping(conn, &ids, &named, now_ms()))?;
    Ok(grouping)
}

/// Places new or changed bookmarks into the existing topics: each joins
/// the topic most of its nearest placed neighbours are in (or stays
/// unsorted), and goes on the map by the same rules as a full grouping.
pub fn place_new(db: &Db) -> Result<usize, String> {
    let (todo, vectors, members, spots, centres, sharpness) = with_db(db, |conn| {
        let todo = store::to_place(conn, MODEL_ID)?;
        let vectors = if todo.is_empty() { Vec::new() } else { crate::understand::store::vectors(conn, MODEL_ID)? };
        let known = (store::members(conn)?, store::spots(conn)?, store::centres(conn)?, store::sharpness(conn)?);
        Ok::<_, rusqlite::Error>((todo, vectors, known.0, known.1, known.2, known.3))
    })?;
    if todo.is_empty() {
        return Ok(0);
    }
    let placing: std::collections::HashSet<i64> = todo.iter().copied().collect();
    let (known, new): (Vec<_>, Vec<_>) =
        vectors.into_iter().partition(|(id, _)| !placing.contains(id) && members.contains_key(id));
    let known_topics: Vec<Option<i64>> = known.iter().map(|(id, _)| members[id].topic).collect();

    // Topics in a fixed order, with their bubbles and average meaning.
    let mut topic_ids: Vec<i64> = spots.keys().copied().filter(|id| centres.contains_key(id)).collect();
    topic_ids.sort_unstable();
    let index: HashMap<i64, usize> = topic_ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let topic_spots: Vec<layout::Spot> = topic_ids.iter().map(|id| spots[id]).collect();
    let topic_centres: Vec<Vec<f32>> = topic_ids.iter().map(|id| centres[id].clone()).collect();
    let new_vectors: Vec<Vec<f32>> = new.iter().map(|(_, v)| v.clone()).collect();
    let to_topics = layout::similarities(&new_vectors, &topic_centres);

    let neighbour_sims = (!known.is_empty())
        .then(|| matrix(new.iter().map(|(_, v)| v)).dot(&matrix(known.iter().map(|(_, v)| v)).t()));
    let placed: Vec<(i64, store::Member)> = new
        .iter()
        .enumerate()
        .map(|(i, (id, _))| {
            let topic = neighbour_sims.as_ref().and_then(|sims| {
                let row = sims.row(i);
                let mut order: Vec<usize> = (0..row.len()).collect();
                let k = (NEIGHBOURS - 1).min(order.len());
                order.select_nth_unstable_by(k - 1, |a, b| row[*b].total_cmp(&row[*a]));
                group::vote(order[..k].iter().map(|&j| known_topics[j].map(|t| t as usize))).map(|t| t as i64)
            });
            // New bookmarks go near the edge of their bubble, at an angle set by their id.
            let angle = *id as f32 * 2.399_963;
            let own = topic.and_then(|t| index.get(&t).copied());
            let sims: Vec<f32> = if topic_ids.is_empty() { Vec::new() } else { to_topics.row(i).to_vec() };
            let [x, y] = layout::point_spot(&sims, own, 0.8, angle, &topic_spots, sharpness);
            (*id, store::Member { topic, x, y })
        })
        .collect();
    with_db(db, |conn| store::place(conn, &placed, now_ms()))?;
    Ok(placed.len())
}

fn matrix<'a>(rows: impl Iterator<Item = &'a Vec<f32>>) -> Array2<f32> {
    let rows: Vec<&Vec<f32>> = rows.collect();
    let dims = rows.first().map_or(0, |v| v.len());
    let flat: Vec<f32> = rows.iter().flat_map(|v| v.iter().copied()).collect();
    Array2::from_shape_vec((rows.len(), dims), flat).expect("all fingerprints have the same size")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::Instant;

    /// Groups the fingerprints in the database at BOOKMARKMAP_EVAL_DB (made
    /// by `build_eval_database`) and prints counts and timings only.
    #[test]
    #[ignore]
    fn group_this_computers_bookmarks() {
        let path = std::env::var("BOOKMARKMAP_EVAL_DB").expect("set BOOKMARKMAP_EVAL_DB");
        let db = Db(Mutex::new(crate::db::open(std::path::Path::new(&path)).unwrap()));
        let started = Instant::now();
        let grouping = group_all(&db).unwrap();
        let unsorted = grouping.topic_of.iter().filter(|t| t.is_none()).count();
        println!(
            "{} bookmarks: {} topics in {} themes, {:.1}% unsorted, {:?}",
            grouping.topic_of.len(),
            grouping.topics(),
            grouping.themes,
            100.0 * unsorted as f64 / grouping.topic_of.len() as f64,
            started.elapsed()
        );
        let mut sizes: HashMap<usize, usize> = HashMap::new();
        for t in grouping.topic_of.iter().flatten() {
            *sizes.entry(*t).or_default() += 1;
        }
        let mut sizes: Vec<usize> = sizes.into_values().collect();
        sizes.sort_unstable_by(|a, b| b.cmp(a));
        let n = grouping.topic_of.len() as f64;
        println!(
            "largest topics: {:?} (the largest holds {:.1}% of all bookmarks)",
            &sizes[..sizes.len().min(8)],
            100.0 * sizes.first().copied().unwrap_or(0) as f64 / n
        );
        // Words that name many topics are too general: print those only.
        let themes = with_db(&db, |conn| store::themes(conn)).unwrap();
        let mut uses: HashMap<String, usize> = HashMap::new();
        for topic in themes.iter().flat_map(|t| &t.topics) {
            for w in topic.keywords.iter().take(names::NAME_WORDS) {
                *uses.entry(w.to_lowercase()).or_default() += 1;
            }
        }
        let mut general: Vec<(String, usize)> = uses.into_iter().filter(|(_, n)| *n >= 5).collect();
        general.sort_by(|a, b| b.1.cmp(&a.1));
        println!("words in 5 or more topic names: {general:?}");
        let unnamed = themes.iter().flat_map(|t| &t.topics).filter(|t| t.keywords.is_empty()).count();
        println!("topics without a name: {unnamed}");

        // The map: how many bookmarks were pulled out of their own bubble.
        let mut map = with_db(&db, |conn| store::map(conn)).unwrap();
        let bubble: HashMap<i64, &store::MapTopic> = map.topics.iter().map(|t| (t.id, t)).collect();
        let outside = map
            .points
            .iter()
            .filter(|p| {
                p.topic_id.and_then(|t| bubble.get(&t)).is_some_and(|b| ((p.x - b.x).powi(2) + (p.y - b.y).powi(2)).sqrt() > b.r)
            })
            .count();
        println!(
            "map: {} bubbles, {} links, {:.1}% of sorted bookmarks pulled outside their bubble",
            map.topics.len(),
            map.links.len(),
            100.0 * outside as f64 / map.points.iter().filter(|p| p.topic_id.is_some()).count().max(1) as f64
        );
        // The map's shape without any names, to look at with sample data.
        if let Ok(out) = std::env::var("BOOKMARKMAP_MAP_SHAPE") {
            for theme in &mut map.themes {
                theme.name = format!("Theme {}", theme.id);
                theme.keywords.clear();
                for topic in &mut theme.topics {
                    topic.name = format!("Topic {}", topic.id);
                    topic.keywords.clear();
                }
            }
            for topic in &mut map.topics {
                topic.name = format!("Topic {}", topic.id);
                topic.keywords.clear();
            }
            std::fs::write(out, serde_json::to_string(&map).unwrap()).unwrap();
        }
    }
}
