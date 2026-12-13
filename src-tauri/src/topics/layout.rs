//! Where topics and bookmarks sit on the map.
//!
//! 1. Topics become bubbles, sized by how many bookmarks they hold. They are
//!    placed so that topics with similar content sit close together (stress
//!    majorisation, the method behind many network maps), then pushed apart
//!    just enough not to overlap.
//! 2. Each bookmark sits in its topic's bubble, the most typical ones near
//!    the middle. A bookmark that is also close to other topics is pulled
//!    toward them: a restaurant page lands between "food" and "travel".
//!
//! Everything here is worked out the same way every time (no randomness),
//! and new bookmarks are placed with the same rules, so the map stays put.

use ndarray::Array2;

/// Map coordinates run from 0 to this, on the longer side.
pub const MAP_SIZE: f32 = 1000.0;
/// Bubble radius per √bookmarks, before the map is scaled to fit.
const RADIUS_PER_ROOT: f32 = 6.0;
/// Share of the map's area the bubbles cover: the rest is space between them.
const FILL: f32 = 0.3;
/// Space kept between neighbouring bubbles, before scaling.
const GAP: f32 = 6.0;
/// How strongly a bookmark is pulled toward other topics it is close to is
/// set from the data: the typical bookmark's closest other topic pulls with
/// weight e^-PULL_TYPICAL (under 1%), a bookmark as close to another topic
/// as to its own is pulled halfway.
const PULL_TYPICAL: f32 = 5.0;
/// Used before any grouping, and as bounds.
pub const DEFAULT_SHARPNESS: f32 = 0.02;
/// Other topics that may pull a bookmark.
const PULL_TOPICS: usize = 3;
/// Bookmarks fill this share of their bubble's radius.
const FILL_RADIUS: f32 = 0.85;
const GOLDEN_ANGLE: f32 = 2.399_963;

/// A bubble on the map.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spot {
    pub x: f32,
    pub y: f32,
    pub r: f32,
}

pub struct Layout {
    pub topics: Vec<Spot>,
    /// How far apart in similarity two topics are for a bookmark to be
    /// pulled with weight 1/e; needed again to place new bookmarks.
    pub sharpness: f32,
    /// Where each bookmark sits.
    pub points: Vec<[f32; 2]>,
}

/// Lays out topics (given by their average fingerprint) and bookmarks.
pub fn lay_out(vectors: &[Vec<f32>], topic_of: &[Option<usize>], centres: &[Vec<f32>]) -> Layout {
    let mut count = vec![0usize; centres.len()];
    for t in topic_of.iter().flatten() {
        count[*t] += 1;
    }
    let topics = topic_spots(centres, &count);
    let sims = similarities(vectors, centres);
    let sharpness = sharpness(&sims, topic_of);

    // Within each topic, the most typical bookmarks go nearest the middle.
    let mut rank = vec![0usize; vectors.len()];
    for t in 0..centres.len() {
        let mut members: Vec<usize> = (0..vectors.len()).filter(|&i| topic_of[i] == Some(t)).collect();
        members.sort_by(|&a, &b| sims[(b, t)].total_cmp(&sims[(a, t)]).then(a.cmp(&b)));
        for (r, i) in members.into_iter().enumerate() {
            rank[i] = r;
        }
    }
    let points = (0..vectors.len())
        .map(|i| {
            let row = sims.row(i).to_vec();
            match topic_of[i] {
                Some(t) => {
                    let frac = FILL_RADIUS * ((rank[i] as f32 + 0.5) / count[t] as f32).sqrt();
                    point_spot(&row, Some(t), frac, rank[i] as f32 * GOLDEN_ANGLE, &topics, sharpness)
                }
                None => point_spot(&row, None, 0.0, i as f32 * GOLDEN_ANGLE, &topics, sharpness),
            }
        })
        .collect();
    Layout { topics, points, sharpness }
}

/// Sets the pull from how much closer bookmarks typically are to their own
/// topic than to the next one.
fn sharpness(sims: &Array2<f32>, topic_of: &[Option<usize>]) -> f32 {
    let mut gaps: Vec<f32> = topic_of
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            let t = (*t)?;
            let next = (0..sims.ncols()).filter(|&o| o != t).map(|o| sims[(i, o)]).fold(f32::MIN, f32::max);
            (next > f32::MIN).then(|| (sims[(i, t)] - next).max(0.0))
        })
        .collect();
    if gaps.is_empty() {
        return DEFAULT_SHARPNESS;
    }
    gaps.sort_by(f32::total_cmp);
    (gaps[gaps.len() / 2] / PULL_TYPICAL).clamp(0.002, 0.05)
}

/// Similarity of every bookmark (row) to every topic (column).
pub fn similarities(vectors: &[Vec<f32>], centres: &[Vec<f32>]) -> Array2<f32> {
    let dims = vectors.first().or(centres.first()).map_or(0, Vec::len);
    let matrix = |rows: &[Vec<f32>]| {
        let flat: Vec<f32> = rows.iter().flat_map(|v| v.iter().copied()).collect();
        Array2::from_shape_vec((rows.len(), dims), flat).expect("all fingerprints have the same size")
    };
    matrix(vectors).dot(&matrix(centres).t())
}

/// Where one bookmark goes. `sims`: its similarity to each topic; `own`:
/// its topic; `frac` (0..1) and `angle`: its place inside the bubble.
pub fn point_spot(sims: &[f32], own: Option<usize>, frac: f32, angle: f32, spots: &[Spot], sharpness: f32) -> [f32; 2] {
    if spots.is_empty() {
        return [MAP_SIZE / 2.0, MAP_SIZE / 2.0];
    }
    let mut order: Vec<usize> = (0..spots.len()).collect();
    order.sort_by(|&a, &b| sims[b].total_cmp(&sims[a]).then(a.cmp(&b)));
    match own {
        Some(t) => {
            let home = spots[t];
            let mut x = home.x + frac * home.r * angle.cos();
            let mut y = home.y + frac * home.r * angle.sin();
            // Pulled toward other topics about as close in meaning.
            let others: Vec<(usize, f32)> = order
                .iter()
                .filter(|&&o| o != t)
                .take(PULL_TOPICS)
                .map(|&o| (o, ((sims[o] - sims[t]) / sharpness).exp().min(1.0)))
                .collect();
            let total: f32 = 1.0 + others.iter().map(|(_, w)| w).sum::<f32>();
            for (o, w) in others {
                x += w * (spots[o].x - home.x) / total;
                y += w * (spots[o].y - home.y) / total;
            }
            [x, y]
        }
        None => {
            // In no topic: between the closest few, plus a small fixed nudge.
            let best = sims[order[0]];
            let close: Vec<(usize, f32)> = order
                .iter()
                .take(PULL_TOPICS)
                .map(|&o| (o, ((sims[o] - best) / sharpness).exp()))
                .collect();
            let total: f32 = close.iter().map(|(_, w)| w).sum();
            let x = close.iter().map(|(o, w)| w * spots[*o].x).sum::<f32>() / total;
            let y = close.iter().map(|(o, w)| w * spots[*o].y).sum::<f32>() / total;
            let nudge = spots[order[0]].r * 0.15;
            [x + nudge * angle.cos(), y + nudge * angle.sin()]
        }
    }
}

/// Places topic bubbles: similar topics close together, none overlapping,
/// all within 0..MAP_SIZE.
pub fn topic_spots(centres: &[Vec<f32>], count: &[usize]) -> Vec<Spot> {
    let n = centres.len();
    let radius: Vec<f32> = count.iter().map(|&c| RADIUS_PER_ROOT * (c.max(1) as f32).sqrt()).collect();
    if n == 0 {
        return Vec::new();
    }
    // How different each pair of topics is (distance between unit vectors).
    let mut dist = vec![vec![0f32; n]; n];
    for a in 0..n {
        for b in a + 1..n {
            let cos: f32 = centres[a].iter().zip(&centres[b]).map(|(x, y)| x * y).sum();
            let d = (2.0 - 2.0 * cos).max(0.0).sqrt().max(1e-4);
            dist[a][b] = d;
            dist[b][a] = d;
        }
    }
    let mut pos = classical_mds(&dist);
    stress_majorise(&mut pos, &dist, 300);

    // Scale so the bubbles cover about FILL of the area.
    let (min, max) = bounds(&pos);
    let area = ((max[0] - min[0]) * (max[1] - min[1])).max(1e-6);
    let bubbles: f32 = radius.iter().map(|r| std::f32::consts::PI * r * r).sum();
    let scale = (bubbles / (FILL * area)).sqrt();
    for p in &mut pos {
        p[0] *= scale;
        p[1] *= scale;
    }
    remove_overlaps(&mut pos, &radius);
    fit(&pos, &radius)
}

/// A first 2-D layout that keeps the overall distances (classical MDS).
fn classical_mds(dist: &[Vec<f32>]) -> Vec<[f32; 2]> {
    let n = dist.len();
    if n == 1 {
        return vec![[0.0, 0.0]];
    }
    // Double-centred squared distances.
    let sq: Vec<Vec<f32>> = dist.iter().map(|row| row.iter().map(|d| d * d).collect()).collect();
    let row_mean: Vec<f32> = sq.iter().map(|r| r.iter().sum::<f32>() / n as f32).collect();
    let all_mean = row_mean.iter().sum::<f32>() / n as f32;
    let b: Vec<Vec<f32>> = (0..n)
        .map(|i| (0..n).map(|j| -0.5 * (sq[i][j] - row_mean[i] - row_mean[j] + all_mean)).collect())
        .collect();
    let mut axes: Vec<(Vec<f32>, f32)> = Vec::new();
    for axis in 0..2 {
        let mut v: Vec<f32> = (0..n).map(|i| ((i * 7919 + axis * 104_729) % 1000) as f32 / 1000.0 - 0.5).collect();
        let mut value = 0.0;
        for _ in 0..200 {
            let mut next: Vec<f32> = (0..n).map(|i| (0..n).map(|j| b[i][j] * v[j]).sum()).collect();
            for (done, _) in &axes {
                let along: f32 = next.iter().zip(done).map(|(x, y)| x * y).sum();
                next.iter_mut().zip(done).for_each(|(x, y)| *x -= along * y);
            }
            let norm = next.iter().map(|x| x * x).sum::<f32>().sqrt();
            if norm <= f32::EPSILON {
                break;
            }
            value = norm;
            v = next.into_iter().map(|x| x / norm).collect();
        }
        axes.push((v, value));
    }
    (0..n).map(|i| [axes[0].0[i] * axes[0].1.sqrt(), axes[1].0[i] * axes[1].1.sqrt()]).collect()
}

/// Moves each topic so its distances to the others match how different
/// they are, close pairs counting most (stress majorisation).
fn stress_majorise(pos: &mut [[f32; 2]], dist: &[Vec<f32>], rounds: usize) {
    let n = pos.len();
    for _ in 0..rounds {
        for i in 0..n {
            let (mut sx, mut sy, mut sw) = (0f32, 0f32, 0f32);
            for j in (0..n).filter(|&j| j != i) {
                let w = 1.0 / (dist[i][j] * dist[i][j]);
                let dx = pos[i][0] - pos[j][0];
                let dy = pos[i][1] - pos[j][1];
                let now = (dx * dx + dy * dy).sqrt().max(1e-6);
                sx += w * (pos[j][0] + dist[i][j] * dx / now);
                sy += w * (pos[j][1] + dist[i][j] * dy / now);
                sw += w;
            }
            if sw > 0.0 {
                pos[i] = [sx / sw, sy / sw];
            }
        }
    }
}

/// Pushes overlapping bubbles apart, a little at a time, until none overlap.
fn remove_overlaps(pos: &mut [[f32; 2]], radius: &[f32]) {
    let n = pos.len();
    for _ in 0..500 {
        let mut moved = false;
        for a in 0..n {
            for b in a + 1..n {
                let need = radius[a] + radius[b] + GAP;
                let dx = pos[b][0] - pos[a][0];
                let dy = pos[b][1] - pos[a][1];
                let d = (dx * dx + dy * dy).sqrt();
                if d >= need {
                    continue;
                }
                // Same spot: split them in a fixed direction.
                let (ux, uy) = if d < 1e-3 {
                    let angle = (a * 31 + b * 17) as f32;
                    (angle.cos(), angle.sin())
                } else {
                    (dx / d, dy / d)
                };
                // The smaller bubble moves more.
                let share_a = radius[b] / (radius[a] + radius[b]);
                let push = need - d;
                pos[a][0] -= ux * push * share_a;
                pos[a][1] -= uy * push * share_a;
                pos[b][0] += ux * push * (1.0 - share_a);
                pos[b][1] += uy * push * (1.0 - share_a);
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
}

fn bounds(pos: &[[f32; 2]]) -> ([f32; 2], [f32; 2]) {
    pos.iter().fold(([f32::MAX; 2], [f32::MIN; 2]), |(lo, hi), p| {
        ([lo[0].min(p[0]), lo[1].min(p[1])], [hi[0].max(p[0]), hi[1].max(p[1])])
    })
}

/// Scales and moves everything into 0..MAP_SIZE, bubbles included.
fn fit(pos: &[[f32; 2]], radius: &[f32]) -> Vec<Spot> {
    let lo = [0, 1].map(|k| pos.iter().zip(radius).map(|(p, r)| p[k] - r).fold(f32::MAX, f32::min));
    let hi = [0, 1].map(|k| pos.iter().zip(radius).map(|(p, r)| p[k] + r).fold(f32::MIN, f32::max));
    let scale = MAP_SIZE / (hi[0] - lo[0]).max(hi[1] - lo[1]).max(1e-6);
    pos.iter()
        .zip(radius)
        .map(|(p, r)| Spot { x: (p[0] - lo[0]) * scale, y: (p[1] - lo[1]) * scale, r: r * scale })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unit(v: &[f32]) -> Vec<f32> {
        let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.iter().map(|x| x / n).collect()
    }

    fn gap(a: &Spot, b: &Spot) -> f32 {
        ((a.x - b.x).powi(2) + (a.y - b.y).powi(2)).sqrt() - a.r - b.r
    }

    #[test]
    fn similar_topics_sit_close_and_bubbles_dont_overlap() {
        // Food and nutrition are alike, travel and bikes are alike, the pairs differ.
        let centres = vec![
            unit(&[1.0, 0.15, 0.0, 0.0]),
            unit(&[1.0, 0.0, 0.15, 0.0]),
            unit(&[0.0, 0.0, 1.0, 0.15]),
            unit(&[0.0, 0.15, 0.0, 1.0]),
        ];
        let spots = topic_spots(&centres, &[100, 40, 60, 20]);
        assert_eq!(spots.len(), 4);
        for a in 0..4 {
            for b in a + 1..4 {
                assert!(gap(&spots[a], &spots[b]) > 0.0, "bubbles {a} and {b} overlap");
            }
        }
        assert!(gap(&spots[0], &spots[1]) < gap(&spots[0], &spots[2]));
        assert!(gap(&spots[2], &spots[3]) < gap(&spots[1], &spots[3]));
        assert!(spots[0].r > spots[1].r, "more bookmarks, bigger bubble");
        for s in &spots {
            assert!(s.x - s.r >= -0.01 && s.x + s.r <= MAP_SIZE + 0.01);
            assert!(s.y - s.r >= -0.01 && s.y + s.r <= MAP_SIZE + 0.01);
        }
        assert_eq!(spots, topic_spots(&centres, &[100, 40, 60, 20]), "the same every time");
    }

    #[test]
    fn bookmarks_sit_in_their_bubble_and_bridges_sit_between() {
        let spots = vec![Spot { x: 200.0, y: 500.0, r: 100.0 }, Spot { x: 800.0, y: 500.0, r: 100.0 }];
        let inside = |p: [f32; 2], s: &Spot| ((p[0] - s.x).powi(2) + (p[1] - s.y).powi(2)).sqrt() <= s.r;

        // Clearly about topic 0: stays in its bubble.
        let food = point_spot(&[0.95, 0.80], Some(0), 0.5, 1.0, &spots, 0.02);
        assert!(inside(food, &spots[0]));
        // About both (a restaurant): pulled about halfway across.
        let restaurant = point_spot(&[0.90, 0.90], Some(0), 0.0, 0.0, &spots, 0.02);
        assert!((restaurant[0] - 500.0).abs() < 1.0, "{restaurant:?}");
        // In no topic: between the closest topics, nearer the closer one.
        let loose = point_spot(&[0.88, 0.87], None, 0.0, 0.0, &spots, 0.02);
        assert!(loose[0] > 300.0 && loose[0] < 500.0, "{loose:?}");
    }

    #[test]
    fn lay_out_places_every_bookmark() {
        let (vectors, truth) = crate::topics::group::tests::blobs(3, 20, 16, 0.1);
        let topic_of: Vec<Option<usize>> = truth.iter().map(|&t| Some(t)).collect();
        let centres = crate::topics::group::centres(&vectors, &topic_of, 3);
        let layout = lay_out(&vectors, &topic_of, &centres);
        assert_eq!(layout.points.len(), 60);
        let inside = layout
            .points
            .iter()
            .zip(&truth)
            .filter(|(p, t)| {
                let s = layout.topics[**t];
                ((p[0] - s.x).powi(2) + (p[1] - s.y).powi(2)).sqrt() <= s.r
            })
            .count();
        assert!(inside >= 55, "most bookmarks sit in their own bubble ({inside} of 60)");
    }
}
