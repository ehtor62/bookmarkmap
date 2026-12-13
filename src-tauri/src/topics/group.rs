//! Grouping bookmarks into topics, and topics into broader themes.
//!
//! 1. Each bookmark's 15 nearest neighbours by meaning are found.
//! 2. UMAP squeezes the 384 numbers of each fingerprint down to 5 while
//!    keeping neighbours together. Density-based grouping does not work in
//!    384 dimensions, where everything is about equally far apart.
//! 3. HDBSCAN finds the dense groups. It decides how many there are, and
//!    leaves bookmarks that fit nowhere as "unsorted".
//! 4. An unsorted bookmark joins a topic if at least 3 of its 14 nearest
//!    neighbours are in it.
//! 5. Topics are merged into themes with Ward's method, which keeps themes
//!    of similar size instead of one giant theme.
//!
//! Where things sit on the map is worked out separately, in `layout.rs`.

use std::collections::HashMap;

use hdbscan::{Hdbscan, HdbscanHyperParams};
use ndarray::{s, Array2, ArrayView2, Axis};
use umap_rs::{Umap, UmapConfig};

/// Fewer understood bookmarks than this are not worth grouping.
pub const MIN_BOOKMARKS: usize = 30;
/// Nearest neighbours looked at per bookmark (including itself).
pub const NEIGHBOURS: usize = 15;
/// Neighbours that must share a topic for an unsorted bookmark to join it.
pub const VOTES_TO_JOIN: usize = 3;
const UMAP_DIMENSIONS: usize = 5;
/// No topic may hold more than this share of all bookmarks. Without a limit,
/// thousands of loosely related bookmarks can end up as one huge topic,
/// because that scores better than splitting it into weaker parts.
const MAX_TOPIC_SHARE: f64 = 0.05;
/// ... but small collections may have topics of at least this size.
const MAX_TOPIC_FLOOR: usize = 60;
/// At most this many themes: each gets its own colour on the map, and
/// more than eight colours can no longer be told apart reliably.
const MAX_THEMES: usize = 8;

pub struct Grouping {
    /// Topic of each bookmark, `None` for unsorted. Topic 0 is the largest.
    pub topic_of: Vec<Option<usize>>,
    /// Theme of each topic.
    pub theme_of: Vec<usize>,
    pub themes: usize,
}

impl Grouping {
    pub fn topics(&self) -> usize {
        self.theme_of.len()
    }
}

/// Groups fingerprints (unit length, all the same size) into topics and themes.
pub fn group(vectors: &[Vec<f32>]) -> Grouping {
    group_capped(vectors, Some(max_topic_size(vectors.len())))
}

/// Groups with a largest topic size of `cap` (`None`: no limit).
fn group_capped(vectors: &[Vec<f32>], cap: Option<usize>) -> Grouping {
    let n = vectors.len();
    if n < MIN_BOOKMARKS {
        return Grouping { topic_of: vec![None; n], theme_of: Vec::new(), themes: 0 };
    }
    let data = to_matrix(vectors);
    let k = NEIGHBOURS.min(n - 1);
    let (knn_ids, knn_dist) = nearest_neighbours(data.view(), k);
    let squeezed = squeeze(&data, &knn_ids, &knn_dist, UMAP_DIMENSIONS, 0.0);

    let points: Vec<Vec<f32>> = squeezed.outer_iter().map(|r| r.to_vec()).collect();
    let size = min_topic_size(n);
    let mut params = HdbscanHyperParams::builder().min_cluster_size(size).min_samples(size);
    if let Some(cap) = cap {
        params = params.max_cluster_size(cap);
    }
    let params = params.build();
    let labels = Hdbscan::new(&points, params).cluster_par().unwrap_or_else(|_| vec![-1; n]);
    let raw: Vec<Option<usize>> = labels.iter().map(|&l| usize::try_from(l).ok()).collect();

    let joined = join_by_neighbours(&raw, &knn_ids);
    let topic_of = by_size(&joined);
    let topics = topic_of.iter().flatten().max().map_or(0, |t| t + 1);
    let (theme_of, themes) = themes(vectors, &topic_of, topics);
    Grouping { topic_of, theme_of, themes }
}

/// UMAP: fewer numbers per bookmark, keeping neighbours together.
fn squeeze(data: &Array2<f32>, knn_ids: &Array2<u32>, knn_dist: &Array2<f32>, dims: usize, min_dist: f32) -> Array2<f32> {
    let mut config = UmapConfig::default();
    config.n_components = dims;
    config.graph.n_neighbors = knn_ids.ncols();
    config.manifold.min_dist = min_dist;
    let init = pca(data.view(), dims);
    Umap::new(config).fit(data.view(), knn_ids.view(), knn_dist.view(), init.view()).into_embedding()
}

/// Largest topic HDBSCAN reports; bigger groups are split into their parts.
pub fn max_topic_size(n: usize) -> usize {
    ((n as f64 * MAX_TOPIC_SHARE) as usize).max(MAX_TOPIC_FLOOR)
}

/// Smallest group HDBSCAN reports: grows slowly with the number of bookmarks.
pub fn min_topic_size(n: usize) -> usize {
    (n / 700).clamp(5, 15)
}

fn to_matrix(vectors: &[Vec<f32>]) -> Array2<f32> {
    let dims = vectors.first().map_or(0, Vec::len);
    let flat: Vec<f32> = vectors.iter().flat_map(|v| v.iter().copied()).collect();
    Array2::from_shape_vec((vectors.len(), dims), flat).expect("all fingerprints have the same size")
}

/// The `k` nearest neighbours of every row (the row itself first), with
/// Euclidean distances. Computed in blocks of rows on all cores.
pub fn nearest_neighbours(data: ArrayView2<f32>, k: usize) -> (Array2<u32>, Array2<f32>) {
    const BLOCK: usize = 256;
    let n = data.nrows();
    let starts: Vec<usize> = (0..n).step_by(BLOCK).collect();
    let threads = std::thread::available_parallelism().map_or(4, |p| p.get()).max(1);
    let per_thread = starts.len().div_ceil(threads);
    let rows: Vec<Vec<(u32, f32)>> = std::thread::scope(|scope| {
        let handles: Vec<_> = starts
            .chunks(per_thread.max(1))
            .map(|mine| {
                scope.spawn(move || {
                    let mut out = Vec::new();
                    for &start in mine {
                        let end = (start + BLOCK).min(n);
                        let sims = data.slice(s![start..end, ..]).dot(&data.t());
                        for (offset, row) in sims.outer_iter().enumerate() {
                            out.push(top_k(start + offset, row.as_slice().expect("rows are contiguous"), k));
                        }
                    }
                    out
                })
            })
            .collect();
        handles.into_iter().flat_map(|h| h.join().expect("neighbour search failed")).collect()
    });
    let mut ids = Array2::<u32>::zeros((n, k));
    let mut dist = Array2::<f32>::zeros((n, k));
    for (i, row) in rows.into_iter().enumerate() {
        for (j, (id, d)) in row.into_iter().enumerate() {
            ids[(i, j)] = id;
            dist[(i, j)] = d;
        }
    }
    (ids, dist)
}

/// The `k` most similar entries of one row of similarities, the row itself first.
fn top_k(own: usize, sims: &[f32], k: usize) -> Vec<(u32, f32)> {
    let mut order: Vec<u32> = (0..sims.len() as u32).collect();
    let key = |j: &u32| if *j as usize == own { f32::INFINITY } else { sims[*j as usize] };
    let k = k.min(order.len());
    if k < order.len() {
        order.select_nth_unstable_by(k, |a, b| key(b).total_cmp(&key(a)));
        order.truncate(k);
    }
    order.sort_by(|a, b| key(b).total_cmp(&key(a)).then(a.cmp(b)));
    // For unit vectors, |a - b|² = 2 - 2·(a·b).
    order
        .into_iter()
        .map(|j| (j, if j as usize == own { 0.0 } else { (2.0 - 2.0 * sims[j as usize]).max(0.0).sqrt() }))
        .collect()
}

/// Start positions for UMAP: the main directions of variation (PCA),
/// scaled to ±10. Steadier results than a random start.
fn pca(data: ArrayView2<f32>, dims: usize) -> Array2<f32> {
    let n = data.nrows();
    let mean = data.mean_axis(Axis(0)).expect("at least one row");
    let centred = &data - &mean;
    let cov = centred.t().dot(&centred) / n as f32;
    let width = cov.nrows();
    let mut components: Vec<ndarray::Array1<f32>> = Vec::new();
    for c in 0..dims.min(width) {
        // A fixed, uneven start vector, so the result is the same every time.
        let mut w = ndarray::Array1::from_iter((0..width).map(|d| ((d * 7919 + c * 104_729) % 1000) as f32 / 1000.0 - 0.5));
        for _ in 0..100 {
            let mut next = cov.dot(&w);
            for done in &components {
                let along = next.dot(done);
                next.scaled_add(-along, done);
            }
            let norm = next.dot(&next).sqrt();
            if norm <= f32::EPSILON {
                break;
            }
            w = next / norm;
        }
        components.push(w);
    }
    let mut out = Array2::<f32>::zeros((n, dims));
    for (c, w) in components.iter().enumerate() {
        out.column_mut(c).assign(&centred.dot(w));
    }
    let max = out.iter().fold(0f32, |m, v| m.max(v.abs()));
    if max > 0.0 {
        out.mapv_inplace(|v| v / max * 10.0);
    }
    out
}

/// Lets unsorted bookmarks join the topic most of their neighbours are in.
pub fn join_by_neighbours(topic_of: &[Option<usize>], knn_ids: &Array2<u32>) -> Vec<Option<usize>> {
    topic_of
        .iter()
        .enumerate()
        .map(|(i, own)| {
            own.or_else(|| {
                let neighbours = knn_ids.row(i).iter().map(|&j| j as usize).filter(|&j| j != i).collect::<Vec<_>>();
                vote(neighbours.iter().map(|&j| topic_of[j]))
            })
        })
        .collect()
}

/// The topic at least [`VOTES_TO_JOIN`] neighbours share (the most common one).
pub fn vote(neighbour_topics: impl Iterator<Item = Option<usize>>) -> Option<usize> {
    let mut votes: HashMap<usize, usize> = HashMap::new();
    for t in neighbour_topics.flatten() {
        *votes.entry(t).or_default() += 1;
    }
    votes
        .into_iter()
        .filter(|&(_, c)| c >= VOTES_TO_JOIN)
        .max_by(|a, b| a.1.cmp(&b.1).then(b.0.cmp(&a.0)))
        .map(|(t, _)| t)
}

/// Renumbers topics so topic 0 is the largest.
fn by_size(topic_of: &[Option<usize>]) -> Vec<Option<usize>> {
    let mut sizes: HashMap<usize, usize> = HashMap::new();
    for t in topic_of.iter().flatten() {
        *sizes.entry(*t).or_default() += 1;
    }
    let mut order: Vec<(usize, usize)> = sizes.into_iter().collect();
    order.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    let new_id: HashMap<usize, usize> = order.iter().enumerate().map(|(new, (old, _))| (*old, new)).collect();
    topic_of.iter().map(|t| t.map(|t| new_id[&t])).collect()
}

/// The average meaning of each topic, scaled to unit length.
pub fn centres(vectors: &[Vec<f32>], topic_of: &[Option<usize>], topics: usize) -> Vec<Vec<f32>> {
    let dims = vectors.first().map_or(0, Vec::len);
    let mut sums = vec![vec![0f32; dims]; topics];
    for (v, t) in vectors.iter().zip(topic_of) {
        if let Some(t) = t {
            for (s, x) in sums[*t].iter_mut().zip(v) {
                *s += x;
            }
        }
    }
    for s in &mut sums {
        let norm = s.iter().map(|x| x * x).sum::<f32>().sqrt();
        if norm > 0.0 {
            s.iter_mut().for_each(|x| *x /= norm);
        }
    }
    sums
}

/// How many themes suit this many topics.
pub fn theme_count(topics: usize) -> usize {
    if topics <= 4 {
        return topics;
    }
    ((topics as f64).sqrt() * 1.3).round().clamp(3.0, MAX_THEMES as f64) as usize
}

/// Merges topics into themes with Ward's method, returning the theme of
/// each topic (theme 0 is the largest) and the number of themes.
fn themes(vectors: &[Vec<f32>], topic_of: &[Option<usize>], topics: usize) -> (Vec<usize>, usize) {
    let centre = centres(vectors, topic_of, topics);
    let mut size = vec![0f64; topics];
    for t in topic_of.iter().flatten() {
        size[*t] += 1.0;
    }
    let theme_of = merge(&centre, &size, theme_count(topics));
    let themes = theme_of.iter().max().map_or(0, |t| t + 1);
    (theme_of, themes)
}

/// Ward's method: repeatedly merges the two groups whose merge adds the
/// least spread, until `target` groups are left. Returns each item's group,
/// numbered by size (group 0 is the largest).
fn merge(centre: &[Vec<f32>], size: &[f64], target: usize) -> Vec<usize> {
    let count = centre.len();
    let mut size = size.to_vec();
    let mut cost = vec![vec![f64::INFINITY; count]; count];
    for a in 0..count {
        for b in a + 1..count {
            let d2: f64 = centre[a].iter().zip(&centre[b]).map(|(x, y)| f64::from(x - y).powi(2)).sum();
            let c = size[a] * size[b] / (size[a] + size[b]).max(1.0) * d2;
            cost[a][b] = c;
            cost[b][a] = c;
        }
    }
    let original = size.clone();
    let mut alive = vec![true; count];
    let mut owner: Vec<usize> = (0..count).collect();
    let mut groups = count;
    while groups > target.max(1) {
        let mut best = (f64::INFINITY, 0, 0);
        for a in (0..count).filter(|&a| alive[a]) {
            for b in (a + 1..count).filter(|&b| alive[b]) {
                if cost[a][b] < best.0 {
                    best = (cost[a][b], a, b);
                }
            }
        }
        let (ab, a, b) = best;
        // Lance–Williams update for Ward's method.
        for c in (0..count).filter(|&c| alive[c] && c != a && c != b) {
            let total = size[a] + size[b] + size[c];
            let merged = ((size[c] + size[a]) * cost[c][a] + (size[c] + size[b]) * cost[c][b] - size[c] * ab) / total;
            cost[a][c] = merged;
            cost[c][a] = merged;
        }
        size[a] += size[b];
        alive[b] = false;
        for o in owner.iter_mut().filter(|o| **o == b) {
            *o = a;
        }
        groups -= 1;
    }
    let mut total: HashMap<usize, f64> = HashMap::new();
    for (item, o) in owner.iter().enumerate() {
        *total.entry(*o).or_default() += original[item];
    }
    let mut order: Vec<(usize, f64)> = total.into_iter().collect();
    order.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let rank: HashMap<usize, usize> = order.iter().enumerate().map(|(r, (o, _))| (*o, r)).collect();
    owner.iter().map(|o| rank[o]).collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Unit vectors scattered around a few random directions.
    pub(crate) fn blobs(groups: usize, each: usize, dims: usize, spread: f32) -> (Vec<Vec<f32>>, Vec<usize>) {
        let mut seed = 42u64;
        let mut rand = move || {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
            ((seed >> 33) as f32 / (1u64 << 31) as f32) - 0.5
        };
        let centres: Vec<Vec<f32>> = (0..groups).map(|_| (0..dims).map(|_| rand()).collect()).collect();
        let mut vectors = Vec::new();
        let mut truth = Vec::new();
        for (g, c) in centres.iter().enumerate() {
            for _ in 0..each {
                let mut v: Vec<f32> = c.iter().map(|x| x + spread * rand()).collect();
                let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
                v.iter_mut().for_each(|x| *x /= norm);
                vectors.push(v);
                truth.push(g);
            }
        }
        (vectors, truth)
    }

    /// Groups the fingerprints in the database at BOOKMARKMAP_EVAL_DB several
    /// times with and without the topic size limit (it has some randomness). Prints sizes only.
    #[test]
    #[ignore]
    fn size_limit_on_this_computers_bookmarks() {
        let path = std::env::var("BOOKMARKMAP_EVAL_DB").expect("set BOOKMARKMAP_EVAL_DB");
        let conn = crate::db::open(std::path::Path::new(&path)).unwrap();
        let vectors: Vec<Vec<f32>> =
            crate::understand::store::vectors(&conn, crate::understand::model::MODEL_ID).unwrap().into_iter().map(|(_, v)| v).collect();
        let n = vectors.len();
        for cap in [None, Some(max_topic_size(n))] {
            for _ in 0..if cap.is_some() { 10 } else { 3 } {
                let g = group_capped(&vectors, cap);
                let mut sizes: HashMap<usize, usize> = HashMap::new();
                for t in g.topic_of.iter().flatten() {
                    *sizes.entry(*t).or_default() += 1;
                }
                let largest = sizes.values().max().copied().unwrap_or(0);
                let unsorted = g.topic_of.iter().filter(|t| t.is_none()).count();
                println!(
                    "limit {cap:?}: {} topics, largest {largest} ({:.1}%), unsorted {:.1}%",
                    g.topics(),
                    100.0 * largest as f64 / n as f64,
                    100.0 * unsorted as f64 / n as f64
                );
            }
        }
    }

    #[test]
    fn finds_the_groups_that_are_there() {
        let (vectors, truth) = blobs(4, 40, 32, 0.15);
        let grouping = group(&vectors);
        assert_eq!(grouping.topics(), 4);
        assert!(grouping.topic_of.iter().all(Option::is_some));
        // Every true group gets a topic of its own. UMAP has some randomness,
        // so now and then a single bookmark lands with a neighbouring group.
        let mut counts: HashMap<(usize, Option<usize>), usize> = HashMap::new();
        for (g, t) in truth.iter().zip(&grouping.topic_of) {
            *counts.entry((*g, *t)).or_default() += 1;
        }
        let mut main_topics = std::collections::HashSet::new();
        for g in 0..4 {
            let (topic, n) = counts.iter().filter(|((group, _), _)| *group == g).map(|((_, t), n)| (*t, *n)).max_by_key(|(_, n)| *n).unwrap();
            assert!(n >= 38, "group {g} is spread over topics: {counts:?}");
            assert!(main_topics.insert(topic), "two groups share a topic: {counts:?}");
        }
    }

    #[test]
    fn too_few_bookmarks_are_not_grouped() {
        let (vectors, _) = blobs(2, 10, 16, 0.1);
        let grouping = group(&vectors);
        assert_eq!(grouping.topics(), 0);
        assert!(grouping.topic_of.iter().all(Option::is_none));
    }

    #[test]
    fn neighbours_find_themselves_first() {
        let (vectors, _) = blobs(2, 20, 16, 0.1);
        let (ids, dist) = nearest_neighbours(to_matrix(&vectors).view(), 5);
        for i in 0..vectors.len() {
            assert_eq!(ids[(i, 0)] as usize, i);
            assert_eq!(dist[(i, 0)], 0.0);
            assert!(dist.row(i).windows(2).into_iter().all(|w| w[0] <= w[1]));
            // Neighbours come from the same group of 20.
            assert!(ids.row(i).iter().all(|&j| j as usize / 20 == i / 20));
        }
    }

    #[test]
    fn voting_needs_three_neighbours() {
        assert_eq!(vote([Some(1), Some(1), Some(2), None].into_iter()), None);
        assert_eq!(vote([Some(1), Some(1), Some(1), Some(2)].into_iter()), Some(1));
        assert_eq!(vote([Some(2), Some(2), Some(2), Some(1), Some(1), Some(1)].into_iter()), Some(1));
    }

    #[test]
    fn themes_keep_close_topics_together() {
        let unit = |v: Vec<f32>| {
            let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
            v.into_iter().map(|x| x / norm).collect::<Vec<f32>>()
        };
        // Topics 0 and 2 are close, and so are 1 and 3; the pairs are far apart.
        let centres = vec![
            unit(vec![1.0, 0.1, 0.0, 0.0]),
            unit(vec![0.0, 0.0, 1.0, 0.1]),
            unit(vec![1.0, 0.0, 0.1, 0.0]),
            unit(vec![0.0, 0.1, 1.0, 0.0]),
        ];
        let theme_of = merge(&centres, &[10.0, 30.0, 10.0, 5.0], 2);
        assert_eq!(theme_of, vec![1, 0, 1, 0], "the bigger pair (30 + 5) is theme 0");
        assert_eq!(merge(&centres, &[1.0; 4], 4).len(), 4);
        assert_eq!(theme_count(4), 4);
        assert_eq!(theme_count(30), 7);
        assert_eq!(theme_count(135), MAX_THEMES);
        assert_eq!(theme_count(1000), MAX_THEMES);
    }
}
