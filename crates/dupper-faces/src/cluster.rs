//! Groups faces of the same person with DBSCAN over cosine similarity: a face with
//! enough close neighbours is a "core" face, connected core faces form a person, and
//! faces near a core face join it.
//!
//! DBSCAN can still chain different people through ambiguous faces (blurry, in
//! profile). On the real library one group swallowed 5,000 faces, a quarter of whose
//! pairs looked nothing alike, while genuine groups stayed tight. So every group is
//! checked: if its faces aren't close to its centre it is clustered again, on its
//! own, with a stricter threshold, until each part is tight.

use rayon::prelude::*;

use crate::similarity;

#[derive(Debug, Clone, Copy)]
pub struct ClusterParams {
    /// Two faces are neighbours at this cosine similarity or more.
    pub min_similarity: f32,
    /// Faces (counting itself) a face needs within reach to be a core face; also the
    /// smallest group proposed as a person.
    pub min_faces: usize,
    /// Two faces less similar than this can't be the same person.
    pub unrelated: f32,
    /// Ceiling for the threshold when splitting loose groups.
    pub max_similarity: f32,
}

impl ClusterParams {
    /// ArcFace embeddings of real faces.
    pub const HUMAN: Self = Self {
        min_similarity: 0.5,
        min_faces: 3,
        unrelated: 0.3,
        max_similarity: 0.8,
    };
    /// CCIP embeddings of anime characters. CCIP's own "difference" is
    /// `(1 − cosine) / 2`; its recommended DBSCAN radius (0.129) is cosine 0.742 and
    /// its same/different character threshold (0.178) is cosine 0.644.
    pub const ANIME: Self = Self {
        min_similarity: 0.742,
        min_faces: 3,
        unrelated: 0.644,
        max_similarity: 0.95,
    };
}

impl Default for ClusterParams {
    fn default() -> Self {
        Self::HUMAN
    }
}

/// A group is tight when at most this share of its pairs is unrelated. Measured on
/// the NAS: genuine groups 0–3 %, the chained one 24 %.
const MAX_UNRELATED: f32 = 0.05;
const PAIR_SAMPLES: usize = 4000;
/// Threshold increase per re-clustering of a loose group.
const STEP: f32 = 0.05;

/// Labels each embedding (consecutive `dim`-float rows, L2-normalised) with its
/// cluster, or -1 for faces that fit no group. Clusters are numbered by size,
/// largest first.
pub fn cluster(embeddings: &[f32], dim: usize, params: &ClusterParams) -> Vec<i32> {
    let n = embeddings.len() / dim.max(1);
    let row = |i: usize| &embeddings[i * dim..(i + 1) * dim];
    let all: Vec<usize> = (0..n).collect();
    let mut groups = Vec::new();
    for g in dbscan(&row, &all, params.min_similarity, params.min_faces) {
        refine(&row, g, params.min_similarity, params.min_faces, params, &mut groups);
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.len()));
    let mut label = vec![-1i32; n];
    for (c, g) in groups.iter().enumerate() {
        for &i in g {
            label[i] = c as i32;
        }
    }
    label
}

/// Keeps `group` if it's tight, otherwise splits it (faces that fit none of the
/// parts are left out). Chains run through sparse, ambiguous faces while each
/// person is a dense crowd of faces, so splitting first asks for more neighbours per
/// core face; only when that doesn't separate anything does it ask for closer ones.
fn refine<'a>(
    row: &(impl Fn(usize) -> &'a [f32] + Sync),
    group: Vec<usize>,
    threshold: f32,
    min_faces: usize,
    params: &ClusterParams,
    out: &mut Vec<Vec<usize>>,
) {
    if is_tight(row, &group, params.unrelated) {
        out.push(group);
        return;
    }
    let denser = min_faces * 2;
    if denser <= group.len() / 2 {
        let parts = dbscan(row, &group, threshold, denser);
        if parts.len() >= 2 {
            for part in parts {
                refine(row, part, threshold, denser, params, out);
            }
            return;
        }
    }
    let stricter = threshold + STEP;
    if stricter <= params.max_similarity + 1e-6 {
        let parts = dbscan(row, &group, stricter, min_faces);
        // A threshold above what the faces share leaves nothing: keep the group.
        if !parts.is_empty() {
            for part in parts {
                refine(row, part, stricter, min_faces, params, out);
            }
            return;
        }
    }
    out.push(group);
}

/// Whether few pairs of faces in the group look unrelated (every pair for small
/// groups, a fixed spread of pairs for large ones).
fn is_tight<'a>(row: &impl Fn(usize) -> &'a [f32], group: &[usize], unrelated: f32) -> bool {
    let n = group.len();
    if n < 2 {
        return true;
    }
    let pairs: Vec<(usize, usize)> = if n * (n - 1) / 2 <= PAIR_SAMPLES {
        (0..n).flat_map(|i| (i + 1..n).map(move |j| (i, j))).collect()
    } else {
        // Deterministic pseudo-random pairs.
        let mut s: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            s ^= s << 13;
            s ^= s >> 7;
            s ^= s << 17;
            (s % n as u64) as usize
        };
        (0..PAIR_SAMPLES)
            .map(|_| (next(), next()))
            .filter(|(i, j)| i != j)
            .collect()
    };
    let unrelated = pairs
        .iter()
        .filter(|&&(i, j)| similarity(row(group[i]), row(group[j])) < unrelated)
        .count();
    (unrelated as f32) <= MAX_UNRELATED * pairs.len() as f32
}

/// DBSCAN over the faces `items` (indices into the embeddings); returns the groups.
fn dbscan<'a>(
    row: &(impl Fn(usize) -> &'a [f32] + Sync),
    items: &[usize],
    threshold: f32,
    min_faces: usize,
) -> Vec<Vec<usize>> {
    let n = items.len();
    // Each pair once (b > a), then mirrored. Positions are into `items`.
    let upper: Vec<Vec<(u32, f32)>> = (0..n)
        .into_par_iter()
        .map(|a| {
            let ea = row(items[a]);
            (a + 1..n)
                .filter_map(|b| {
                    let s = similarity(ea, row(items[b]));
                    (s >= threshold).then_some((b as u32, s))
                })
                .collect()
        })
        .collect();
    let mut neighbors: Vec<Vec<(u32, f32)>> = vec![Vec::new(); n];
    for (a, list) in upper.into_iter().enumerate() {
        for &(b, s) in &list {
            neighbors[b as usize].push((a as u32, s));
        }
        neighbors[a].extend(list);
    }
    let core: Vec<bool> = neighbors
        .iter()
        .map(|nb| nb.len() + 1 >= min_faces.max(1))
        .collect();

    let mut label = vec![usize::MAX; n];
    let mut count = 0;
    let mut stack = Vec::new();
    for start in 0..n {
        if !core[start] || label[start] != usize::MAX {
            continue;
        }
        label[start] = count;
        stack.push(start);
        while let Some(p) = stack.pop() {
            for &(q, _) in &neighbors[p] {
                let q = q as usize;
                if core[q] && label[q] == usize::MAX {
                    label[q] = count;
                    stack.push(q);
                }
            }
        }
        count += 1;
    }
    // Border faces join the group of their most similar core neighbour.
    for a in 0..n {
        if core[a] {
            continue;
        }
        if let Some(&(q, _)) = neighbors[a]
            .iter()
            .filter(|(q, _)| core[*q as usize])
            .max_by(|x, y| x.1.total_cmp(&y.1))
        {
            label[a] = label[q as usize];
        }
    }
    let mut groups = vec![Vec::new(); count];
    for (a, &l) in label.iter().enumerate() {
        if l != usize::MAX {
            groups[l].push(items[a]);
        }
    }
    groups
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::EMBEDDING_DIM;

    /// Deterministic pseudo-random unit vectors.
    pub struct Rng(u64);

    impl Rng {
        pub fn new(seed: u64) -> Self {
            Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
        }

        fn next_f32(&mut self) -> f32 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            (self.0 >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0
        }

        pub fn unit(&mut self) -> Vec<f32> {
            let v: Vec<f32> = (0..EMBEDDING_DIM).map(|_| self.next_f32()).collect();
            normalize(v)
        }

        /// `base` nudged by noise: cosine similarity to it stays around 0.7â€“0.8.
        pub fn near(&mut self, base: &[f32]) -> Vec<f32> {
            let noise = self.unit();
            normalize(base.iter().zip(&noise).map(|(b, n)| b + 0.8 * n).collect())
        }
    }

    pub fn normalize(v: Vec<f32>) -> Vec<f32> {
        let norm = v.iter().map(|x| x * x).sum::<f32>().sqrt();
        v.into_iter().map(|x| x / norm).collect()
    }

    #[test]
    fn groups_people_and_leaves_strangers_out() {
        let mut rng = Rng::new(7);
        let (alice, bob) = (rng.unit(), rng.unit());
        let mut rows = Vec::new();
        let mut who = Vec::new();
        for i in 0..20 {
            // Interleaved so cluster numbering can't rely on input order.
            if i % 3 == 0 {
                rows.push(rng.near(&bob));
                who.push('b');
            } else {
                rows.push(rng.near(&alice));
                who.push('a');
            }
        }
        for _ in 0..4 {
            rows.push(rng.unit());
            who.push('x');
        }
        let flat: Vec<f32> = rows.concat();
        let labels = cluster(&flat, EMBEDDING_DIM, &ClusterParams::default());

        let label_of = |c: char| {
            let ls: Vec<i32> = who
                .iter()
                .zip(&labels)
                .filter(|(w, _)| **w == c)
                .map(|(_, l)| *l)
                .collect();
            ls
        };
        let a = label_of('a');
        let b = label_of('b');
        assert!(a.iter().all(|&l| l == 0), "{a:?}");
        assert!(b.iter().all(|&l| l == 1), "{b:?}");
        assert!(label_of('x').iter().all(|&l| l == -1));
    }

    #[test]
    fn splits_people_chained_through_in_between_faces() {
        let mut rng = Rng::new(21);
        let (a, b) = (rng.unit(), rng.unit());
        let mut rows = Vec::new();
        for _ in 0..30 {
            rows.push(rng.near(&a));
            rows.push(rng.near(&b));
        }
        // Ambiguous faces in between, as noisy as real ones, linking both people.
        for k in 1..10 {
            let t = k as f32 / 10.0;
            let mid = normalize(a.iter().zip(&b).map(|(x, y)| x * (1.0 - t) + y * t).collect());
            for _ in 0..3 {
                rows.push(rng.near(&mid));
            }
        }
        let flat = rows.concat();
        let loose = ClusterParams {
            min_similarity: 0.45,
            min_faces: 3,
            ..ClusterParams::HUMAN
        };
        let row = |i: usize| &flat[i * EMBEDDING_DIM..(i + 1) * EMBEDDING_DIM];
        let all: Vec<usize> = (0..rows.len()).collect();
        // Plain DBSCAN merges both people…
        assert_eq!(dbscan(&row, &all, 0.45, 3).len(), 1);
        // …the refined clustering doesn't.
        let labels = cluster(&flat, EMBEDDING_DIM, &loose);
        let (la, lb) = (labels[0], labels[1]);
        assert!(la >= 0 && lb >= 0 && la != lb, "{la} {lb}");
        assert!((0..30).all(|i| labels[2 * i] == la && labels[2 * i + 1] == lb));
    }

    #[test]
    fn two_faces_are_not_a_person() {
        let mut rng = Rng::new(3);
        let base = rng.unit();
        let flat = [rng.near(&base), rng.near(&base)].concat();
        assert_eq!(cluster(&flat, EMBEDDING_DIM, &ClusterParams::default()), vec![-1, -1]);
        assert!(cluster(&[], EMBEDDING_DIM, &ClusterParams::default()).is_empty());
    }
}
