//! Pure-Rust sparse simplicial LDL^T direct solver for symmetric positive-definite
//! (SPD) linear systems.
//!
//! Features:
//! - Upper-triangular Compressed Sparse Column (`CscMatrix`) built from triplets
//!   with duplicate summation.
//! - Fill-reducing orderings: Reverse Cuthill-McKee (RCM) and BFS Nested Dissection.
//! - Symbolic analysis (elimination tree + column non-zero counts) decoupled from
//!   numeric factorization so iterative local-global solvers (such as SLIM) can
//!   reuse the symbolic factorization via [`LdltFactor::refactorize_values`] with
//!   zero heap allocations.
//! - Automatic diagonal regularization safeguard if a pivot becomes near-zero or
//!   non-positive.

use std::collections::VecDeque;

const NONE: usize = usize::MAX;

/// Fill-reducing permutation strategy for sparse symmetric factorization.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ordering {
    /// Identity permutation (no reordering).
    Natural,
    /// Reverse Cuthill-McKee bandwidth-reducing ordering.
    Rcm,
    /// Recursive BFS-based Nested Dissection (with RCM on small subgraphs).
    NestedDissection,
}

/// Triplet accumulator for building a symmetric upper-triangular [`CscMatrix`].
#[derive(Clone, Debug)]
pub struct CscBuilder {
    n: usize,
    entries: Vec<(usize, usize, f64)>,
}

impl CscBuilder {
    /// Create an empty builder for an `n x n` symmetric matrix.
    pub fn new(n: usize) -> Self {
        Self {
            n,
            entries: Vec::new(),
        }
    }

    /// Create a builder with preallocated triplet capacity.
    pub fn with_capacity(n: usize, cap: usize) -> Self {
        Self {
            n,
            entries: Vec::with_capacity(cap),
        }
    }

    /// Add `val` to the symmetric entry `(min(i, j), max(i, j))`.
    /// Call once per unordered pair `(i, j)`.
    #[inline]
    pub fn add_sym(&mut self, i: usize, j: usize, val: f64) {
        debug_assert!(i < self.n && j < self.n);
        if i <= j {
            self.entries.push((i, j, val));
        } else {
            self.entries.push((j, i, val));
        }
    }

    /// Add `val` from a full symmetric assembly, keeping only upper-triangular
    /// entries (`row <= col`).
    #[inline]
    pub fn add_upper(&mut self, row: usize, col: usize, val: f64) {
        debug_assert!(row < self.n && col < self.n);
        if row <= col {
            self.entries.push((row, col, val));
        }
    }

    /// Compress triplets into upper-triangular CSC form, summing duplicates.
    pub fn build(mut self) -> CscMatrix {
        let n = self.n;
        if n == 0 {
            return CscMatrix {
                n: 0,
                col_ptr: vec![0],
                row_idx: Vec::new(),
                values: Vec::new(),
            };
        }

        // Sort by (col, row) so columns are contiguous and rows sorted ascending.
        self.entries.sort_unstable_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));

        let mut col_ptr = vec![0usize; n + 1];
        let mut row_idx = Vec::with_capacity(self.entries.len());
        let mut values = Vec::with_capacity(self.entries.len());

        let mut prev_col = NONE;
        let mut prev_row = NONE;
        for (r, c, v) in self.entries {
            if c == prev_col && r == prev_row {
                if let Some(last) = values.last_mut() {
                    *last += v;
                }
            } else {
                row_idx.push(r);
                values.push(v);
                col_ptr[c + 1] += 1;
                prev_col = c;
                prev_row = r;
            }
        }

        for c in 0..n {
            col_ptr[c + 1] += col_ptr[c];
        }

        CscMatrix {
            n,
            col_ptr,
            row_idx,
            values,
        }
    }
}

/// Symmetric `n x n` sparse matrix stored in upper-triangular CSC format
/// (column `c` contains entries `(r, val)` with `r <= c`, sorted by `r`).
#[derive(Clone, Debug)]
pub struct CscMatrix {
    pub n: usize,
    pub col_ptr: Vec<usize>,
    pub row_idx: Vec<usize>,
    pub values: Vec<f64>,
}

impl CscMatrix {
    /// Number of stored upper-triangular non-zeros.
    #[inline]
    pub fn nnz(&self) -> usize {
        self.values.len()
    }

    /// Look up the slot index in `self.values` for symmetric entry `(i, j)`.
    #[inline]
    pub fn find_slot(&self, i: usize, j: usize) -> Option<usize> {
        let (r, c) = if i <= j { (i, j) } else { (j, i) };
        if c >= self.n {
            return None;
        }
        let start = self.col_ptr[c];
        let end = self.col_ptr[c + 1];
        self.row_idx[start..end]
            .binary_search(&r)
            .ok()
            .map(|off| start + off)
    }

    /// Symmetric matrix-vector product `y = A * x`.
    pub fn mul_vec(&self, x: &[f64]) -> Vec<f64> {
        assert_eq!(x.len(), self.n);
        let mut y = vec![0.0; self.n];
        for c in 0..self.n {
            let xc = x[c];
            for p in self.col_ptr[c]..self.col_ptr[c + 1] {
                let r = self.row_idx[p];
                let v = self.values[p];
                y[r] += v * xc;
                if r != c {
                    y[c] += v * x[r];
                }
            }
        }
        y
    }

    /// Build full symmetric adjacency list (excluding self-loops) for ordering.
    fn adjacency(&self) -> (Vec<usize>, Vec<usize>) {
        let n = self.n;
        let mut deg = vec![0usize; n];
        for c in 0..n {
            for &r in &self.row_idx[self.col_ptr[c]..self.col_ptr[c + 1]] {
                if r != c {
                    deg[r] += 1;
                    deg[c] += 1;
                }
            }
        }
        let mut ptr = vec![0usize; n + 1];
        for i in 0..n {
            ptr[i + 1] = ptr[i] + deg[i];
        }
        let mut adj = vec![0usize; ptr[n]];
        let mut cur = ptr[..n].to_vec();
        for c in 0..n {
            for &r in &self.row_idx[self.col_ptr[c]..self.col_ptr[c + 1]] {
                if r != c {
                    adj[cur[r]] = c;
                    cur[r] += 1;
                    adj[cur[c]] = r;
                    cur[c] += 1;
                }
            }
        }
        (ptr, adj)
    }
}

/// Compute a fill-reducing permutation `perm` (`old_idx = perm[new_idx]`).
pub fn compute_ordering(a: &CscMatrix, ordering: Ordering) -> Vec<usize> {
    let n = a.n;
    if n <= 2 || ordering == Ordering::Natural {
        return (0..n).collect();
    }
    let (adj_ptr, adj) = a.adjacency();
    match ordering {
        Ordering::Natural => (0..n).collect(),
        Ordering::Rcm => rcm_ordering(n, &adj_ptr, &adj),
        Ordering::NestedDissection => nested_dissection_ordering(n, &adj_ptr, &adj),
    }
}

/// Reverse Cuthill-McKee ordering over all connected components.
fn rcm_ordering(n: usize, adj_ptr: &[usize], adj: &[usize]) -> Vec<usize> {
    let mut visited = vec![false; n];
    let mut perm = Vec::with_capacity(n);
    let mut queue = VecDeque::new();
    let mut scratch_dist = vec![usize::MAX; n];

    // Sort candidate starting vertices by ascending degree.
    let mut nodes: Vec<usize> = (0..n).collect();
    nodes.sort_unstable_by_key(|&v| adj_ptr[v + 1] - adj_ptr[v]);

    for start_seed in nodes {
        if visited[start_seed] {
            continue;
        }
        // Two-pass pseudo-peripheral heuristic within this component.
        let start = pseudo_peripheral(start_seed, adj_ptr, adj, &mut scratch_dist, &mut queue);

        let comp_start = perm.len();
        visited[start] = true;
        queue.clear();
        queue.push_back(start);

        let mut nbrs = Vec::new();
        while let Some(u) = queue.pop_front() {
            perm.push(u);
            nbrs.clear();
            for &v in &adj[adj_ptr[u]..adj_ptr[u + 1]] {
                if !visited[v] {
                    visited[v] = true;
                    nbrs.push(v);
                }
            }
            nbrs.sort_unstable_by_key(|&v| adj_ptr[v + 1] - adj_ptr[v]);
            for &v in &nbrs {
                queue.push_back(v);
            }
        }
        // Reverse the Cuthill-McKee order of this component.
        perm[comp_start..].reverse();
    }
    perm
}

/// Find a pseudo-peripheral vertex in the connected component of `seed`.
fn pseudo_peripheral(
    seed: usize,
    adj_ptr: &[usize],
    adj: &[usize],
    dist: &mut [usize],
    queue: &mut VecDeque<usize>,
) -> usize {
    let mut cur = seed;
    let mut touched = Vec::new();
    for _ in 0..3 {
        for &v in &touched {
            dist[v] = usize::MAX;
        }
        touched.clear();
        queue.clear();

        dist[cur] = 0;
        touched.push(cur);
        queue.push_back(cur);

        let mut max_d = 0usize;
        while let Some(u) = queue.pop_front() {
            let du = dist[u];
            if du > max_d {
                max_d = du;
            }
            for &v in &adj[adj_ptr[u]..adj_ptr[u + 1]] {
                if dist[v] == usize::MAX {
                    dist[v] = du + 1;
                    touched.push(v);
                    queue.push_back(v);
                }
            }
        }

        let mut best = cur;
        let mut best_deg = usize::MAX;
        for &v in &touched {
            if dist[v] == max_d {
                let deg = adj_ptr[v + 1] - adj_ptr[v];
                if deg < best_deg {
                    best_deg = deg;
                    best = v;
                }
            }
        }
        if best == cur {
            break;
        }
        cur = best;
    }
    for &v in &touched {
        dist[v] = usize::MAX;
    }
    cur
}

/// Recursive BFS-based Nested Dissection ordering with RCM on small subgraphs.
fn nested_dissection_ordering(n: usize, adj_ptr: &[usize], adj: &[usize]) -> Vec<usize> {
    if n <= 32 {
        return rcm_ordering(n, adj_ptr, adj);
    }

    let mut perm = Vec::with_capacity(n);
    // Membership tag per vertex: tag[v] == cur_tag means v belongs to active subgraph.
    let mut tag = vec![0u32; n];
    let mut next_tag = 1u32;
    // Reusable side classification: 0 = unvisited/outside, 1 = left, 2 = right, 3 = separator.
    let mut side = vec![0u8; n];
    let mut visited_stamp = vec![0u32; n];
    let mut stamp = 0u32;
    let mut queue = VecDeque::new();

    let all: Vec<usize> = (0..n).collect();
    let mut stack: Vec<Vec<usize>> = vec![all];

    while let Some(sub) = stack.pop() {
        let m = sub.len();
        if m == 0 {
            continue;
        }
        if m <= 32 {
            // Order small leaf subgraph with local RCM.
            let t = next_tag;
            next_tag = next_tag.wrapping_add(1).max(1);
            for &v in &sub {
                tag[v] = t;
            }
            local_rcm_append(&sub, t, &tag, adj_ptr, adj, &mut visited_stamp, &mut stamp, &mut queue, &mut perm);
            continue;
        }

        let t = next_tag;
        next_tag = next_tag.wrapping_add(1).max(1);
        for &v in &sub {
            tag[v] = t;
        }

        // First split into connected components within this subgraph.
        let mut comps: Vec<Vec<usize>> = Vec::new();
        stamp = stamp.wrapping_add(1).max(1);
        for &root_v in &sub {
            if visited_stamp[root_v] == stamp {
                continue;
            }
            let mut comp = Vec::new();
            visited_stamp[root_v] = stamp;
            queue.clear();
            queue.push_back(root_v);
            while let Some(u) = queue.pop_front() {
                comp.push(u);
                for &v in &adj[adj_ptr[u]..adj_ptr[u + 1]] {
                    if tag[v] == t && visited_stamp[v] != stamp {
                        visited_stamp[v] = stamp;
                        queue.push_back(v);
                    }
                }
            }
            comps.push(comp);
        }

        if comps.len() > 1 {
            for comp in comps.into_iter().rev() {
                stack.push(comp);
            }
            continue;
        }

        // Single connected component of size m > 32: find pseudo-peripheral vertex
        // and bisect by BFS discovery order.
        let seed = *sub
            .iter()
            .min_by_key(|&&v| {
                adj[adj_ptr[v]..adj_ptr[v + 1]]
                    .iter()
                    .filter(|&&w| tag[w] == t)
                    .count()
            })
            .unwrap();

        let mut start = seed;
        let mut order = Vec::with_capacity(m);
        for pass in 0..2 {
            stamp = stamp.wrapping_add(1).max(1);
            order.clear();
            visited_stamp[start] = stamp;
            queue.clear();
            queue.push_back(start);
            while let Some(u) = queue.pop_front() {
                order.push(u);
                for &v in &adj[adj_ptr[u]..adj_ptr[u + 1]] {
                    if tag[v] == t && visited_stamp[v] != stamp {
                        visited_stamp[v] = stamp;
                        queue.push_back(v);
                    }
                }
            }
            if pass == 0 {
                if let Some(&far) = order.last() {
                    start = far;
                }
            }
        }

        let mid = order.len() / 2;
        for &v in &order[..mid] {
            side[v] = 1;
        }
        for &v in &order[mid..] {
            side[v] = 2;
        }

        let mut part_a = Vec::with_capacity(mid);
        let mut part_b = Vec::with_capacity(order.len() - mid);
        let mut sep = Vec::new();

        for &u in &order[..mid] {
            let touches_right = adj[adj_ptr[u]..adj_ptr[u + 1]]
                .iter()
                .any(|&v| tag[v] == t && side[v] == 2);
            if touches_right {
                side[u] = 3;
                sep.push(u);
            } else {
                part_a.push(u);
            }
        }
        for &u in &order[mid..] {
            part_b.push(u);
        }

        // Clear side markers.
        for &v in &order {
            side[v] = 0;
        }

        // If separator swallowed nearly everything (e.g., dense clique), fall back to RCM.
        if part_a.is_empty() || part_b.is_empty() || sep.len() * 2 >= order.len() {
            local_rcm_append(
                &order,
                t,
                &tag,
                adj_ptr,
                adj,
                &mut visited_stamp,
                &mut stamp,
                &mut queue,
                &mut perm,
            );
            continue;
        }

        // LIFO stack: push separator first so it is emitted LAST (after both parts).
        stack.push(sep);
        stack.push(part_b);
        stack.push(part_a);
    }

    debug_assert_eq!(perm.len(), n);
    perm
}

#[allow(clippy::too_many_arguments)]
fn local_rcm_append(
    sub: &[usize],
    t: u32,
    tag: &[u32],
    adj_ptr: &[usize],
    adj: &[usize],
    visited_stamp: &mut [u32],
    stamp: &mut u32,
    queue: &mut VecDeque<usize>,
    perm: &mut Vec<usize>,
) {
    *stamp = stamp.wrapping_add(1).max(1);
    let s = *stamp;
    let mut nbrs = Vec::new();
    for &seed in sub {
        if visited_stamp[seed] == s {
            continue;
        }
        let start_len = perm.len();
        visited_stamp[seed] = s;
        queue.clear();
        queue.push_back(seed);
        while let Some(u) = queue.pop_front() {
            perm.push(u);
            nbrs.clear();
            for &v in &adj[adj_ptr[u]..adj_ptr[u + 1]] {
                if tag[v] == t && visited_stamp[v] != s {
                    visited_stamp[v] = s;
                    nbrs.push(v);
                }
            }
            nbrs.sort_unstable_by_key(|&v| adj_ptr[v + 1] - adj_ptr[v]);
            for &v in &nbrs {
                queue.push_back(v);
            }
        }
        perm[start_len..].reverse();
    }
}

/// Reusable symbolic analysis for simplicial `LDL^T` factorization.
///
/// Stores the fill-reducing permutation, the permuted upper-triangular CSC
/// structure, the value scatter map from `A.values` into `B = P A P^T`,
/// the elimination tree, and the column pointer offsets of `L`.
#[derive(Clone, Debug)]
pub struct SymbolicLdlt {
    pub n: usize,
    pub perm: Vec<usize>,
    pub inv_perm: Vec<usize>,
    b_col_ptr: Vec<usize>,
    b_row_idx: Vec<usize>,
    a_to_b: Vec<usize>,
    parent: Vec<usize>,
    l_col_ptr: Vec<usize>,
}

impl SymbolicLdlt {
    /// Analyze sparsity pattern of `a` using the requested fill-reducing ordering.
    pub fn analyze(a: &CscMatrix, ordering: Ordering) -> Self {
        let n = a.n;
        let perm = compute_ordering(a, ordering);
        let mut inv_perm = vec![0usize; n];
        for (new_i, &old_i) in perm.iter().enumerate() {
            inv_perm[old_i] = new_i;
        }

        // Permute upper-triangular A into upper-triangular B = P * A * P^T,
        // recording the 1-to-1 slot map a_to_b[p_a] = p_b.
        let nnz_a = a.nnz();
        let mut triplets: Vec<(usize, usize, usize)> = Vec::with_capacity(nnz_a);
        for c in 0..n {
            let pc = inv_perm[c];
            let col_start = a.col_ptr[c];
            for (off, &r) in a.row_idx[col_start..a.col_ptr[c + 1]].iter().enumerate() {
                let p = col_start + off;
                let pr = inv_perm[r];
                let (br, bc) = if pr <= pc { (pr, pc) } else { (pc, pr) };
                triplets.push((br, bc, p));
            }
        }
        triplets.sort_unstable_by(|x, y| x.1.cmp(&y.1).then(x.0.cmp(&y.0)));

        let mut b_col_ptr = vec![0usize; n + 1];
        let mut b_row_idx = Vec::with_capacity(nnz_a);
        let mut a_to_b = vec![0usize; nnz_a];
        for (p_b, (br, bc, p_a)) in triplets.into_iter().enumerate() {
            b_row_idx.push(br);
            b_col_ptr[bc + 1] += 1;
            a_to_b[p_a] = p_b;
        }
        for c in 0..n {
            b_col_ptr[c + 1] += b_col_ptr[c];
        }

        // Tim Davis's simplicial LDL symbolic analysis (elimination tree + column counts).
        let mut parent = vec![NONE; n];
        let mut l_nnz = vec![0usize; n];
        let mut flag = vec![NONE; n];

        for k in 0..n {
            flag[k] = k;
            parent[k] = NONE;
            l_nnz[k] = 0;
            for &row in &b_row_idx[b_col_ptr[k]..b_col_ptr[k + 1]] {
                let mut i = row;
                if i < k {
                    while flag[i] != k {
                        if parent[i] == NONE {
                            parent[i] = k;
                        }
                        l_nnz[i] += 1;
                        flag[i] = k;
                        i = parent[i];
                    }
                }
            }
        }

        let mut l_col_ptr = vec![0usize; n + 1];
        for k in 0..n {
            l_col_ptr[k + 1] = l_col_ptr[k] + l_nnz[k];
        }

        Self {
            n,
            perm,
            inv_perm,
            b_col_ptr,
            b_row_idx,
            a_to_b,
            parent,
            l_col_ptr,
        }
    }

    /// Number of strictly lower-triangular non-zeros in the factor `L`.
    #[inline]
    pub fn l_nnz(&self) -> usize {
        *self.l_col_ptr.last().unwrap_or(&0)
    }
}

/// Numeric simplicial `LDL^T` factorization with reusable workspace for fast
/// repeated [`LdltFactor::refactorize_values`] calls.
#[derive(Clone, Debug)]
pub struct LdltFactor {
    symbolic: SymbolicLdlt,
    l_row_idx: Vec<usize>,
    l_vals: Vec<f64>,
    d: Vec<f64>,
    /// Number of pivots regularized during the latest numeric factorization.
    pub regularized_pivots: usize,
    // Reusable workspace buffers (zero allocation during refactorize_values).
    b_vals: Vec<f64>,
    y: Vec<f64>,
    pattern: Vec<usize>,
    flag: Vec<usize>,
    l_next: Vec<usize>,
}

impl LdltFactor {
    /// Analyze (with Nested Dissection ordering) and factorize `a`.
    pub fn factorize(a: &CscMatrix) -> Self {
        Self::factorize_with_ordering(a, Ordering::NestedDissection)
    }

    /// Analyze with a specific ordering and factorize `a`.
    pub fn factorize_with_ordering(a: &CscMatrix, ordering: Ordering) -> Self {
        let symbolic = SymbolicLdlt::analyze(a, ordering);
        Self::factorize_symbolic(symbolic, a)
    }

    /// Factorize `a` using a previously computed [`SymbolicLdlt`].
    pub fn factorize_symbolic(symbolic: SymbolicLdlt, a: &CscMatrix) -> Self {
        assert_eq!(symbolic.n, a.n);
        assert_eq!(symbolic.a_to_b.len(), a.values.len());
        let n = symbolic.n;
        let nnz_l = symbolic.l_nnz();
        let mut factor = Self {
            b_vals: vec![0.0; a.values.len()],
            symbolic,
            l_row_idx: vec![0; nnz_l],
            l_vals: vec![0.0; nnz_l],
            d: vec![0.0; n],
            regularized_pivots: 0,
            y: vec![0.0; n],
            pattern: vec![0; n],
            flag: vec![NONE; n],
            l_next: vec![0; n],
        };
        factor.refactorize_values(&a.values);
        factor
    }

    /// Recompute the numeric `L` and `D` factors for new matrix values sharing
    /// the exact same CSC sparsity pattern as the original matrix.
    /// Performs zero heap allocations.
    pub fn refactorize_values(&mut self, a_values: &[f64]) {
        assert_eq!(a_values.len(), self.symbolic.a_to_b.len());
        let n = self.symbolic.n;
        if n == 0 {
            self.regularized_pivots = 0;
            return;
        }

        for (p_a, &val) in a_values.iter().enumerate() {
            self.b_vals[self.symbolic.a_to_b[p_a]] = val;
        }

        let b_col_ptr = &self.symbolic.b_col_ptr;
        let b_row_idx = &self.symbolic.b_row_idx;
        let parent = &self.symbolic.parent;
        let l_col_ptr = &self.symbolic.l_col_ptr;

        self.y.fill(0.0);
        self.flag.fill(NONE);
        let mut reg_count = 0usize;

        for k in 0..n {
            let mut top = n;
            self.y[k] = 0.0;
            self.flag[k] = k;
            self.l_next[k] = l_col_ptr[k];

            for p in b_col_ptr[k]..b_col_ptr[k + 1] {
                let mut i = b_row_idx[p];
                if i <= k {
                    self.y[i] += self.b_vals[p];
                    let mut len = 0usize;
                    while self.flag[i] != k {
                        self.pattern[len] = i;
                        len += 1;
                        self.flag[i] = k;
                        i = parent[i];
                    }
                    while len > 0 {
                        len -= 1;
                        top -= 1;
                        self.pattern[top] = self.pattern[len];
                    }
                }
            }

            let mut dk = self.y[k];
            self.y[k] = 0.0;

            for idx in top..n {
                let i = self.pattern[idx];
                let yi = self.y[i];
                self.y[i] = 0.0;
                let p_start = l_col_ptr[i];
                let p_end = self.l_next[i];
                for p in p_start..p_end {
                    self.y[self.l_row_idx[p]] -= self.l_vals[p] * yi;
                }
                let l_ki = yi / self.d[i];
                dk -= l_ki * yi;
                let pos = self.l_next[i];
                self.l_row_idx[pos] = k;
                self.l_vals[pos] = l_ki;
                self.l_next[i] = pos + 1;
            }

            if !dk.is_finite() || dk <= 1e-12 {
                reg_count += 1;
                dk = if dk.is_finite() && dk > 0.0 {
                    1e-12
                } else {
                    1e-10
                };
            }
            self.d[k] = dk;
        }

        self.regularized_pivots = reg_count;
    }

    /// Solve `A * x = rhs` and return `x`.
    pub fn solve(&self, rhs: &[f64]) -> Vec<f64> {
        let n = self.symbolic.n;
        let mut out = vec![0.0; n];
        let mut work = vec![0.0; n];
        self.solve_into(rhs, &mut out, &mut work);
        out
    }

    /// Solve `A * out = rhs` using caller-provided scratch buffer `work` (length `n`).
    pub fn solve_into(&self, rhs: &[f64], out: &mut [f64], work: &mut [f64]) {
        let n = self.symbolic.n;
        assert_eq!(rhs.len(), n);
        assert_eq!(out.len(), n);
        assert_eq!(work.len(), n);
        if n == 0 {
            return;
        }

        let perm = &self.symbolic.perm;
        let l_col_ptr = &self.symbolic.l_col_ptr;

        // 1. Permute RHS: work = P * rhs
        for j in 0..n {
            work[j] = rhs[perm[j]];
        }

        // 2. Forward substitution: L * y = work
        for j in 0..n {
            let xj = work[j];
            if xj != 0.0 {
                for p in l_col_ptr[j]..l_col_ptr[j + 1] {
                    work[self.l_row_idx[p]] -= self.l_vals[p] * xj;
                }
            }
        }

        // 3. Diagonal scaling: D * u = y
        for j in 0..n {
            work[j] /= self.d[j];
        }

        // 4. Backward substitution: L^T * z = u
        for j in (0..n).rev() {
            let mut xj = work[j];
            for p in l_col_ptr[j]..l_col_ptr[j + 1] {
                xj -= self.l_vals[p] * work[self.l_row_idx[p]];
            }
            work[j] = xj;
        }

        // 5. Unpermute: out = P^T * z
        for j in 0..n {
            out[perm[j]] = work[j];
        }
    }

    /// Number of strictly lower-triangular non-zeros in `L`.
    #[inline]
    pub fn l_nnz(&self) -> usize {
        self.symbolic.l_nnz()
    }

    /// Matrix dimension `n`.
    #[inline]
    pub fn dim(&self) -> usize {
        self.symbolic.n
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relative_residual(a: &CscMatrix, x: &[f64], b: &[f64]) -> f64 {
        let ax = a.mul_vec(x);
        let num = ax
            .iter()
            .zip(b)
            .map(|(u, v)| (u - v).powi(2))
            .sum::<f64>()
            .sqrt();
        let den = b.iter().map(|v| v * v).sum::<f64>().sqrt().max(1e-15);
        num / den
    }

    #[test]
    fn solves_1d_poisson_tridiagonal_to_machine_precision() {
        let n = 200;
        let mut bld = CscBuilder::with_capacity(n, 2 * n);
        for i in 0..n {
            bld.add_sym(i, i, 2.0);
            if i + 1 < n {
                bld.add_sym(i, i + 1, -1.0);
            }
        }
        // Test duplicate summation as well (add 0.5 + 0.5 to diagonal 0).
        bld.add_sym(0, 0, 0.5);
        bld.add_sym(0, 0, 0.5);
        let a = bld.build();

        let rhs: Vec<f64> = (0..n).map(|i| ((i as f64 + 1.0) * 0.17).sin()).collect();

        for ord in [Ordering::Natural, Ordering::Rcm, Ordering::NestedDissection] {
            let factor = LdltFactor::factorize_with_ordering(&a, ord);
            assert_eq!(factor.regularized_pivots, 0);
            let x = factor.solve(&rhs);
            let res = relative_residual(&a, &x, &rhs);
            assert!(res < 1e-12, "ordering {ord:?} residual {res:e}");
        }
    }

    #[test]
    fn solves_2d_poisson_laplacian_and_reduces_fill() {
        let gx = 24usize;
        let gy = 24usize;
        let n = gx * gy;
        let mut bld = CscBuilder::with_capacity(n, n * 3);
        for y in 0..gy {
            for x in 0..gx {
                let i = y * gx + x;
                // Dirichlet-clamped 5-point stencil (strictly SPD).
                bld.add_sym(i, i, 4.0);
                if x + 1 < gx {
                    bld.add_sym(i, i + 1, -1.0);
                }
                if y + 1 < gy {
                    bld.add_sym(i, i + gx, -1.0);
                }
            }
        }
        let a = bld.build();
        let rhs: Vec<f64> = (0..n)
            .map(|i| {
                let x = (i % gx) as f64 / gx as f64;
                let y = (i / gx) as f64 / gy as f64;
                (std::f64::consts::PI * x).sin() * (std::f64::consts::PI * y).sin()
            })
            .collect();

        let f_nat = LdltFactor::factorize_with_ordering(&a, Ordering::Natural);
        let f_rcm = LdltFactor::factorize_with_ordering(&a, Ordering::Rcm);
        let f_nd = LdltFactor::factorize_with_ordering(&a, Ordering::NestedDissection);

        for (name, f) in [("Natural", &f_nat), ("RCM", &f_rcm), ("ND", &f_nd)] {
            assert_eq!(f.regularized_pivots, 0);
            let x = f.solve(&rhs);
            let res = relative_residual(&a, &x, &rhs);
            assert!(res < 1e-12, "{name} 2D Poisson residual {res:e}");
        }

        // Nested Dissection should have strictly less fill than Natural ordering on a 24x24 grid.
        assert!(
            f_nd.l_nnz() < f_nat.l_nnz(),
            "ND fill ({}) should beat Natural fill ({})",
            f_nd.l_nnz(),
            f_nat.l_nnz()
        );
    }

    #[test]
    fn handles_empty_scalar_and_add_upper_edge_cases() {
        let a0 = CscBuilder::new(0).build();
        let f0 = LdltFactor::factorize(&a0);
        assert_eq!(f0.dim(), 0);
        assert!(f0.solve(&[]).is_empty());

        let mut b1 = CscBuilder::new(1);
        b1.add_upper(0, 0, 4.0);
        let a1 = b1.build();
        let f1 = LdltFactor::factorize(&a1);
        let x1 = f1.solve(&[10.0]);
        assert!((x1[0] - 2.5).abs() < 1e-14);

        // Build full 3x3 symmetric SPD using add_upper (lower entries ignored)
        let dense = [[5.0, -1.0, 2.0], [-1.0, 6.0, -2.0], [2.0, -2.0, 7.0]];
        let mut b3 = CscBuilder::new(3);
        for (r, row) in dense.iter().enumerate() {
            for (c, &v) in row.iter().enumerate() {
                b3.add_upper(r, c, v);
            }
        }
        let a3 = b3.build();
        let f3 = LdltFactor::factorize(&a3);
        let rhs = [3.0, -4.0, 9.0];
        let x3 = f3.solve(&rhs);
        assert!(relative_residual(&a3, &x3, &rhs) < 1e-14);
    }

    #[test]
    fn symbolic_reuse_refactorize_values_matches_fresh_solve() {
        let gx = 12usize;
        let gy = 12usize;
        let n = gx * gy;
        let mut bld = CscBuilder::with_capacity(n, n * 3);
        for y in 0..gy {
            for x in 0..gx {
                let i = y * gx + x;
                bld.add_sym(i, i, 4.0);
                if x + 1 < gx {
                    bld.add_sym(i, i + 1, -1.0);
                }
                if y + 1 < gy {
                    bld.add_sym(i, i + gx, -1.0);
                }
            }
        }
        let mut a = bld.build();
        let mut factor = LdltFactor::factorize(&a);

        // Iteratively change edge weights on the identical sparsity pattern.
        for iter in 1..=5 {
            let mut new_vals = vec![0.0; a.nnz()];
            for y in 0..gy {
                for x in 0..gx {
                    let i = y * gx + x;
                    let mut diag = 0.25 * iter as f64;
                    if x + 1 < gx {
                        let w = 1.0 + 0.3 * ((i + iter) % 7) as f64;
                        let s = a.find_slot(i, i + 1).unwrap();
                        new_vals[s] = -w;
                        diag += w;
                    }
                    if x > 0 {
                        let w = 1.0 + 0.3 * ((i - 1 + iter) % 7) as f64;
                        diag += w;
                    }
                    if y + 1 < gy {
                        let w = 1.0 + 0.2 * ((i * 3 + iter) % 5) as f64;
                        let s = a.find_slot(i, i + gx).unwrap();
                        new_vals[s] = -w;
                        diag += w;
                    }
                    if y > 0 {
                        let w = 1.0 + 0.2 * (((i - gx) * 3 + iter) % 5) as f64;
                        diag += w;
                    }
                    let sd = a.find_slot(i, i).unwrap();
                    new_vals[sd] = diag;
                }
            }
            a.values = new_vals;
            factor.refactorize_values(&a.values);
            assert_eq!(factor.regularized_pivots, 0);

            let rhs: Vec<f64> = (0..n).map(|i| ((i * iter) as f64 * 0.13).cos()).collect();
            let x = factor.solve(&rhs);
            let res = relative_residual(&a, &x, &rhs);
            assert!(res < 1e-12, "iter {iter} residual {res:e}");
        }
    }

    #[test]
    fn handles_disconnected_components_and_regularizes_singular_pivot() {
        // Two disconnected 2x2 SPD blocks + one zero singular row.
        let mut bld = CscBuilder::new(5);
        bld.add_sym(0, 0, 3.0);
        bld.add_sym(0, 1, -1.0);
        bld.add_sym(1, 1, 3.0);
        bld.add_sym(2, 2, 5.0);
        bld.add_sym(2, 3, -2.0);
        bld.add_sym(3, 3, 5.0);
        bld.add_sym(4, 4, 0.0); // singular diagonal
        let a = bld.build();

        let factor = LdltFactor::factorize(&a);
        assert_eq!(factor.regularized_pivots, 1);
        let rhs = vec![1.0, 2.0, 3.0, 4.0, 0.0];
        let x = factor.solve(&rhs);
        assert!(x.iter().all(|v| v.is_finite()));
        // Non-singular blocks are still solved accurately.
        assert!((3.0 * x[0] - x[1] - 1.0).abs() < 1e-12);
        assert!((-x[0] + 3.0 * x[1] - 2.0).abs() < 1e-12);
        assert!((5.0 * x[2] - 2.0 * x[3] - 3.0).abs() < 1e-12);
        assert!((-2.0 * x[2] + 5.0 * x[3] - 4.0).abs() < 1e-12);
    }
}
