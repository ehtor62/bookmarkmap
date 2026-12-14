//! Saving and reading topics and themes.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension};
use serde::Serialize;

use super::group::Grouping;
use super::layout::{Layout, Spot, MAP_SIZE};

const GROUPED_AT: &str = "topics_grouped_at";
const SHARPNESS: &str = "map_pull_sharpness";

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TopicInfo {
    pub id: i64,
    pub name: String,
    pub keywords: Vec<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ThemeInfo {
    pub id: i64,
    pub name: String,
    pub keywords: Vec<String>,
    pub topics: Vec<TopicInfo>,
}

/// Names of a new grouping, worked out before saving.
pub struct Named<'a> {
    pub grouping: &'a Grouping,
    pub topic_keywords: &'a [Vec<String>],
    pub theme_keywords: &'a [Vec<String>],
    pub centres: &'a [Vec<f32>],
    pub layout: &'a Layout,
}

/// Replaces all topics with a new grouping of the bookmarks `ids`.
pub fn save_grouping(conn: &mut Connection, ids: &[i64], named: &Named, now: i64) -> rusqlite::Result<()> {
    let g = named.grouping;
    let tx = conn.transaction()?;
    tx.execute_batch("DELETE FROM topic_members; DELETE FROM topics; DELETE FROM themes;")?;
    for theme in 0..g.themes {
        let keywords = &named.theme_keywords[theme];
        tx.execute(
            "INSERT INTO themes (id, name, keywords) VALUES (?1, ?2, ?3)",
            params![theme as i64 + 1, fallback_name(keywords, "Theme", theme), to_json(keywords)],
        )?;
    }
    for topic in 0..g.topics() {
        let keywords = &named.topic_keywords[topic];
        let centre: Vec<u8> = named.centres[topic].iter().flat_map(|v| v.to_le_bytes()).collect();
        let spot = named.layout.topics[topic];
        tx.execute(
            "INSERT INTO topics (id, theme_id, name, keywords, centre, x, y, r) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                topic as i64 + 1,
                g.theme_of[topic] as i64 + 1,
                fallback_name(keywords, "Topic", topic),
                to_json(keywords),
                centre,
                f64::from(spot.x),
                f64::from(spot.y),
                f64::from(spot.r)
            ],
        )?;
    }
    {
        // The bookmark may have been deleted meanwhile.
        let mut stmt = tx.prepare(
            "INSERT INTO topic_members (bookmark_id, topic_id, grouped, placed_at, x, y)
             SELECT ?1, ?2, 1, ?3, ?4, ?5 WHERE EXISTS (SELECT 1 FROM bookmarks WHERE id = ?1)",
        )?;
        for ((id, topic), pos) in ids.iter().zip(&g.topic_of).zip(&named.layout.points) {
            stmt.execute(params![id, topic.map(|t| t as i64 + 1), now, f64::from(pos[0]), f64::from(pos[1])])?;
        }
    }
    tx.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![GROUPED_AT, now.to_string()],
    )?;
    tx.execute(
        "INSERT INTO settings (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![SHARPNESS, named.layout.sharpness.to_string()],
    )?;
    tx.commit()
}

fn fallback_name(keywords: &[String], kind: &str, index: usize) -> String {
    let name = super::names::name(keywords);
    if name.is_empty() { format!("{kind} {}", index + 1) } else { name }
}

fn to_json(words: &[String]) -> String {
    serde_json::to_string(words).unwrap_or_else(|_| "[]".into())
}

/// How strongly new bookmarks are pulled toward nearby topics on the map.
pub fn sharpness(conn: &Connection) -> rusqlite::Result<f32> {
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [SHARPNESS], |r| r.get::<_, String>(0))
        .optional()?
        .and_then(|v| v.parse().ok())
        .unwrap_or(super::layout::DEFAULT_SHARPNESS))
}

/// When the bookmarks were last grouped, if ever.
pub fn grouped_at(conn: &Connection) -> rusqlite::Result<Option<i64>> {
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [GROUPED_AT], |r| r.get::<_, String>(0))
        .optional()?
        .and_then(|v| v.parse().ok()))
}

/// Understood bookmarks that are not in a topic yet, or whose fingerprint
/// changed since they were placed.
pub fn to_place(conn: &Connection, model: &str) -> rusqlite::Result<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT e.bookmark_id FROM embeddings e
         JOIN bookmarks b ON b.id = e.bookmark_id
         LEFT JOIN topic_members m ON m.bookmark_id = e.bookmark_id
         WHERE e.model = ?1 AND b.removed_at IS NULL AND (m.bookmark_id IS NULL OR e.made_at > m.placed_at)
         ORDER BY e.bookmark_id",
    )?;
    let rows = stmt.query_map([model], |r| r.get(0))?;
    rows.collect()
}

/// Where a bookmark was placed: its topic (`None`: unsorted) and map position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Member {
    pub topic: Option<i64>,
    pub x: f32,
    pub y: f32,
}

/// Every placed bookmark.
pub fn members(conn: &Connection) -> rusqlite::Result<HashMap<i64, Member>> {
    let mut stmt = conn.prepare("SELECT bookmark_id, topic_id, x, y FROM topic_members")?;
    let rows = stmt.query_map([], |r| {
        Ok((r.get(0)?, Member { topic: r.get(1)?, x: r.get::<_, f64>(2)? as f32, y: r.get::<_, f64>(3)? as f32 }))
    })?;
    rows.collect()
}

/// Records where new bookmarks were placed, without regrouping the rest.
pub fn place(conn: &mut Connection, placed: &[(i64, Member)], now: i64) -> rusqlite::Result<()> {
    let tx = conn.transaction()?;
    {
        let mut stmt = tx.prepare(
            "INSERT INTO topic_members (bookmark_id, topic_id, grouped, placed_at, x, y)
             SELECT ?1, ?2, 0, ?3, ?4, ?5 WHERE EXISTS (SELECT 1 FROM bookmarks WHERE id = ?1)
             ON CONFLICT(bookmark_id) DO UPDATE SET
                 topic_id = excluded.topic_id, grouped = 0, placed_at = excluded.placed_at,
                 x = excluded.x, y = excluded.y",
        )?;
        for (id, m) in placed {
            stmt.execute(params![id, m.topic, now, f64::from(m.x), f64::from(m.y)])?;
        }
    }
    tx.commit()
}

/// One topic on the map.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapTopic {
    pub id: i64,
    pub theme_id: i64,
    pub name: String,
    pub keywords: Vec<String>,
    /// Its bubble on the map: middle and radius.
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub count: usize,
}

/// A line between two topics with similar content.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MapLink {
    pub a: i64,
    pub b: i64,
    /// 0 (loosely related) to 1 (the most similar pair).
    pub strength: f32,
}

/// One bookmark on the map; `topic_id` is `None` if it fits no topic.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapPoint {
    pub id: i64,
    pub topic_id: Option<i64>,
    pub x: f32,
    pub y: f32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MapData {
    pub size: f32,
    pub themes: Vec<ThemeInfo>,
    pub topics: Vec<MapTopic>,
    pub links: Vec<MapLink>,
    pub points: Vec<MapPoint>,
}

/// Each topic links to this many of its most similar topics (if similar enough).
pub const LINKS_PER_TOPIC: usize = 3;

/// Everything the map shows.
pub fn map(conn: &Connection) -> rusqlite::Result<MapData> {
    let themes = themes(conn)?;
    let mut points = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT m.bookmark_id, m.topic_id, m.x, m.y FROM topic_members m
             JOIN bookmarks b ON b.id = m.bookmark_id WHERE b.removed_at IS NULL ORDER BY m.bookmark_id",
        )?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            points.push(MapPoint {
                id: r.get(0)?,
                topic_id: r.get(1)?,
                x: r.get::<_, f64>(2)? as f32,
                y: r.get::<_, f64>(3)? as f32,
            });
        }
    }
    // Each topic's bubble, as laid out when grouping.
    let spots = spots(conn)?;
    let mut count: HashMap<i64, usize> = HashMap::new();
    for p in &points {
        if let Some(t) = p.topic_id {
            *count.entry(t).or_default() += 1;
        }
    }
    let mut topics = Vec::new();
    for theme in &themes {
        for t in &theme.topics {
            let (Some(&n), Some(spot)) = (count.get(&t.id), spots.get(&t.id)) else { continue };
            topics.push(MapTopic {
                id: t.id,
                theme_id: theme.id,
                name: t.name.clone(),
                keywords: t.keywords.clone(),
                count: n,
                x: spot.x,
                y: spot.y,
                r: spot.r,
            });
        }
    }
    let centres = centres(conn)?;
    let shown: Vec<(i64, &Vec<f32>)> =
        topics.iter().filter_map(|t| centres.get(&t.id).map(|c| (t.id, c))).collect();
    Ok(MapData { size: MAP_SIZE, links: links(&shown), themes, topics, points })
}

/// Each topic's bubble on the map.
pub fn spots(conn: &Connection) -> rusqlite::Result<HashMap<i64, Spot>> {
    let mut stmt = conn.prepare("SELECT id, x, y, r FROM topics")?;
    let rows = stmt.query_map([], |r| {
        let f = |i: usize| r.get::<_, f64>(i).map(|v| v as f32);
        Ok((r.get(0)?, Spot { x: f(1)?, y: f(2)?, r: f(3)? }))
    })?;
    rows.collect()
}

pub fn centres(conn: &Connection) -> rusqlite::Result<HashMap<i64, Vec<f32>>> {
    let mut stmt = conn.prepare("SELECT id, centre FROM topics")?;
    let rows = stmt.query_map([], |r| {
        let bytes: Vec<u8> = r.get(1)?;
        Ok((r.get(0)?, bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()))
    })?;
    rows.collect()
}

/// Links each topic to its few most similar topics. Only pairs more similar
/// than most are kept, so unrelated topics stay unconnected.
pub fn links(centres: &[(i64, &Vec<f32>)]) -> Vec<MapLink> {
    let n = centres.len();
    let sim = |a: usize, b: usize| centres[a].1.iter().zip(centres[b].1).map(|(x, y)| x * y).sum::<f32>();
    let mut all: Vec<f32> = Vec::new();
    for a in 0..n {
        for b in a + 1..n {
            all.push(sim(a, b));
        }
    }
    if all.is_empty() {
        return Vec::new();
    }
    all.sort_by(f32::total_cmp);
    // Similar enough: in the top 10% of all pairs.
    let floor = all[all.len() * 9 / 10];
    let top = all[all.len() - 1];
    let mut chosen: HashMap<(usize, usize), f32> = HashMap::new();
    for a in 0..n {
        let mut others: Vec<(usize, f32)> = (0..n).filter(|&b| b != a).map(|b| (b, sim(a, b))).collect();
        others.sort_by(|x, y| y.1.total_cmp(&x.1));
        for &(b, s) in others.iter().take(LINKS_PER_TOPIC).filter(|(_, s)| *s >= floor) {
            chosen.insert((a.min(b), a.max(b)), s);
        }
    }
    let mut out: Vec<MapLink> = chosen
        .into_iter()
        .map(|((a, b), s)| MapLink {
            a: centres[a].0,
            b: centres[b].0,
            strength: if top > floor { (s - floor) / (top - floor) } else { 1.0 },
        })
        .collect();
    out.sort_by(|x, y| (x.a, x.b).cmp(&(y.a, y.b)));
    out
}

/// All themes with their topics, in the order they were found (largest first).
pub fn themes(conn: &Connection) -> rusqlite::Result<Vec<ThemeInfo>> {
    let parse = |json: String| serde_json::from_str::<Vec<String>>(&json).unwrap_or_default();
    let mut topics: HashMap<i64, Vec<TopicInfo>> = HashMap::new();
    {
        // A name written by the writing AI wins over the keyword name.
        let mut stmt = conn.prepare("SELECT id, theme_id, COALESCE(ai_name, name), keywords FROM topics ORDER BY id")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            topics.entry(r.get(1)?).or_default().push(TopicInfo {
                id: r.get(0)?,
                name: r.get(2)?,
                keywords: parse(r.get(3)?),
            });
        }
    }
    let mut stmt = conn.prepare("SELECT id, COALESCE(ai_name, name), keywords FROM themes ORDER BY id")?;
    let rows = stmt.query_map([], |r| {
        Ok(ThemeInfo { id: r.get(0)?, name: r.get(1)?, keywords: parse(r.get(2)?), topics: Vec::new() })
    })?;
    let mut themes = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    for theme in &mut themes {
        theme.topics = topics.remove(&theme.id).unwrap_or_default();
    }
    Ok(themes)
}

/// Bookmarks placed into the topics since the last full grouping.
pub fn added_since_grouping(conn: &Connection) -> rusqlite::Result<i64> {
    conn.query_row(
        "SELECT COUNT(*) FROM topic_members m JOIN bookmarks b ON b.id = m.bookmark_id
         WHERE m.grouped = 0 AND b.removed_at IS NULL",
        [],
        |r| r.get(0),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn setup() -> (tempfile::TempDir, Connection) {
        let dir = tempfile::tempdir().unwrap();
        let conn = crate::db::open(&dir.path().join("t.db")).unwrap();
        for id in 1..=4 {
            conn.execute(
                "INSERT INTO bookmarks (id, url, url_normalized, first_seen_at) VALUES (?1, ?2, ?2, 0)",
                params![id, format!("https://example.com/{id}")],
            )
            .unwrap();
            conn.execute(
                "INSERT INTO embeddings (bookmark_id, model, input_hash, vector, made_at) VALUES (?1, 'm', 'h', x'', 100)",
                [id],
            )
            .unwrap();
        }
        (dir, conn)
    }

    #[test]
    fn grouping_is_saved_and_new_bookmarks_placed() {
        let (_dir, mut conn) = setup();
        assert_eq!(grouped_at(&conn).unwrap(), None);
        assert_eq!(to_place(&conn, "m").unwrap(), vec![1, 2, 3, 4]);

        let grouping = Grouping { topic_of: vec![Some(0), Some(1), None], theme_of: vec![0, 0], themes: 1 };
        let layout = Layout {
            topics: vec![Spot { x: 15.0, y: 25.0, r: 10.0 }, Spot { x: 500.0, y: 500.0, r: 8.0 }],
            points: vec![[10.0, 20.0], [500.0, 500.0], [900.0, 100.0]],
            sharpness: 0.01,
        };
        let words = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let named = Named {
            grouping: &grouping,
            topic_keywords: &[words(&["pasta", "recipe", "Food", "dinner"]), vec![]],
            theme_keywords: &[words(&["cooking"])],
            centres: &[vec![1.0, 0.0], vec![0.0, 1.0]],
            layout: &layout,
        };
        save_grouping(&mut conn, &[1, 2, 3], &named, 200).unwrap();
        assert_eq!(grouped_at(&conn).unwrap(), Some(200));
        assert_eq!(sharpness(&conn).unwrap(), 0.01);

        let themes = themes(&conn).unwrap();
        assert_eq!(themes.len(), 1);
        assert_eq!(themes[0].name, "cooking");
        assert_eq!(themes[0].topics[0].name, "pasta · recipe · Food");
        assert_eq!(themes[0].topics[0].keywords.len(), 4);
        assert_eq!(themes[0].topics[1].name, "Topic 2", "no keywords, so a plain name");

        assert_eq!(to_place(&conn, "m").unwrap(), vec![4], "only the bookmark left out");
        let placed = Member { topic: Some(1), x: 12.0, y: 22.0 };
        place(&mut conn, &[(4, placed)], 300).unwrap();
        assert!(to_place(&conn, "m").unwrap().is_empty());
        assert_eq!(added_since_grouping(&conn).unwrap(), 1);
        assert_eq!(members(&conn).unwrap()[&3], Member { topic: None, x: 900.0, y: 100.0 });
        assert_eq!(members(&conn).unwrap()[&4], placed);

        // The map: each topic with its bubble and its bookmarks.
        let map = map(&conn).unwrap();
        assert_eq!(map.points.len(), 4);
        let pasta = map.topics.iter().find(|t| t.id == 1).unwrap();
        assert_eq!(pasta.count, 2);
        assert_eq!((pasta.x, pasta.y, pasta.r), (15.0, 25.0, 10.0));
        assert_eq!(pasta.theme_id, 1);

        // A new fingerprint (the page was read) means placing it again.
        conn.execute("UPDATE embeddings SET made_at = 400 WHERE bookmark_id = 2", []).unwrap();
        assert_eq!(to_place(&conn, "m").unwrap(), vec![2]);

        // Regrouping starts afresh.
        save_grouping(&mut conn, &[1, 2, 3], &named, 500).unwrap();
        assert_eq!(added_since_grouping(&conn).unwrap(), 0);
    }

    #[test]
    fn similar_topics_are_linked() {
        let unit = |v: [f32; 3]| {
            let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            v.iter().map(|x| x / n).collect::<Vec<f32>>()
        };
        // Food (1) and nutrition (2) are close; travel (3) and bikes (4) too; restaurants (5) sit between.
        let c = [
            unit([1.0, 0.1, 0.0]),
            unit([1.0, 0.2, 0.0]),
            unit([0.0, 1.0, 0.1]),
            unit([0.0, 1.0, 0.3]),
            unit([0.7, 0.7, 0.0]),
            unit([0.0, 0.0, 1.0]),
        ];
        let centres: Vec<(i64, &Vec<f32>)> = c.iter().enumerate().map(|(i, v)| (i as i64 + 1, v)).collect();
        let links = links(&centres);
        let linked = |a: i64, b: i64| links.iter().any(|l| (l.a, l.b) == (a.min(b), a.max(b)));
        assert!(linked(1, 2));
        assert!(!linked(1, 3), "food and travel are not directly linked");
        assert!(links.iter().all(|l| (0.0..=1.0).contains(&l.strength)));
        assert!(links.iter().any(|l| l.strength == 1.0));
        assert!(!links.iter().any(|l| l.a == 6 || l.b == 6), "an unrelated topic stays unconnected");
    }
}
