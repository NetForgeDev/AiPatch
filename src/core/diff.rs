#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DiffLine {
    Context(String),
    Added(String),
    Removed(String),
}

const MAX_MYERS_EDIT_DIST: usize = 500;
const FALLBACK_WINDOW: usize = 40;
const CONTEXT_RADIUS: usize = 2;

/// Computes a compact multi-hunk unified diff using pure-Rust Myers diff on the changed middle span,
/// falling back to a bounded window matcher only for massive rewrites.
pub fn compute_diff(old: &str, new: &str) -> Vec<DiffLine> {
    let old_lines: Vec<&str> = if old.is_empty() {
        vec![]
    } else {
        old.lines().collect()
    };
    let new_lines: Vec<&str> = if new.is_empty() {
        vec![]
    } else {
        new.lines().collect()
    };

    // Strip common prefix/suffix first so Myers only runs over the genuinely modified region.
    let mut prefix = 0usize;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }

    let mut suffix = 0usize;
    while suffix < old_lines.len() - prefix
        && suffix < new_lines.len() - prefix
        && old_lines[old_lines.len() - 1 - suffix] == new_lines[new_lines.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let old_mid = &old_lines[prefix..(old_lines.len() - suffix)];
    let new_mid = &new_lines[prefix..(new_lines.len() - suffix)];

    let mid_diff = myers_diff_middle(old_mid, new_mid)
        .unwrap_or_else(|| windowed_diff_middle(old_mid, new_mid));

    let mut raw = Vec::with_capacity(prefix + mid_diff.len() + suffix);
    for l in &old_lines[..prefix] {
        raw.push(DiffLine::Context((*l).to_string()));
    }
    raw.extend(mid_diff);
    for l in &old_lines[(old_lines.len() - suffix)..] {
        raw.push(DiffLine::Context((*l).to_string()));
    }

    collapse_to_hunks(raw)
}

fn myers_diff_middle(old: &[&str], new: &[&str]) -> Option<Vec<DiffLine>> {
    let n = old.len();
    let m = new.len();
    if n == 0 {
        return Some(
            new.iter()
                .map(|l| DiffLine::Added((*l).to_string()))
                .collect(),
        );
    }
    if m == 0 {
        return Some(
            old.iter()
                .map(|l| DiffLine::Removed((*l).to_string()))
                .collect(),
        );
    }

    let max_d = (n + m).min(MAX_MYERS_EDIT_DIST);
    let offset = (max_d + 1) as isize;
    let v_len = 2 * max_d + 3;
    let mut v = vec![0isize; v_len];
    let mut trace: Vec<Vec<isize>> = Vec::new();
    let mut found = false;

    for d in 0..=max_d {
        trace.push(v.clone());
        let d_i = d as isize;
        let mut k = -d_i;
        while k <= d_i {
            let idx = (k + offset) as usize;
            let mut x = if k == -d_i || (k != d_i && v[idx - 1] < v[idx + 1]) {
                v[idx + 1]
            } else {
                v[idx - 1] + 1
            };
            let mut y = x - k;
            while x >= 0
                && y >= 0
                && (x as usize) < n
                && (y as usize) < m
                && old[x as usize] == new[y as usize]
            {
                x += 1;
                y += 1;
            }
            v[idx] = x;
            if (x as usize) >= n && (y as usize) >= m {
                found = true;
                break;
            }
            k += 2;
        }
        if found {
            break;
        }
    }

    if !found {
        return None;
    }

    let mut rev = Vec::with_capacity(n + m);
    let mut x = n as isize;
    let mut y = m as isize;
    for d in (0..trace.len()).rev() {
        let prev_v = &trace[d];
        let d_i = d as isize;
        let k = x - y;
        let prev_k = if d == 0 {
            0
        } else if k == -d_i
            || (k != d_i && prev_v[(k - 1 + offset) as usize] < prev_v[(k + 1 + offset) as usize])
        {
            k + 1
        } else {
            k - 1
        };
        let prev_x = if d == 0 {
            0
        } else {
            prev_v[(prev_k + offset) as usize]
        };
        let prev_y = if d == 0 { 0 } else { prev_x - prev_k };

        while x > prev_x && y > prev_y {
            rev.push(DiffLine::Context(old[(x - 1) as usize].to_string()));
            x -= 1;
            y -= 1;
        }
        if d > 0 {
            if x == prev_x {
                rev.push(DiffLine::Added(new[(y - 1) as usize].to_string()));
                y -= 1;
            } else {
                rev.push(DiffLine::Removed(old[(x - 1) as usize].to_string()));
                x -= 1;
            }
        }
    }

    rev.reverse();
    Some(rev)
}

fn windowed_diff_middle(old_lines: &[&str], new_lines: &[&str]) -> Vec<DiffLine> {
    let mut raw = Vec::new();
    let mut i = 0;
    let mut j = 0;

    while i < old_lines.len() && j < new_lines.len() {
        if old_lines[i] == new_lines[j] {
            raw.push(DiffLine::Context(old_lines[i].to_string()));
            i += 1;
            j += 1;
        } else {
            let mut best: Option<(usize, usize)> = None;
            let max_di = FALLBACK_WINDOW.min(old_lines.len() - i);
            let max_dj = FALLBACK_WINDOW.min(new_lines.len() - j);

            'search: for dist in 1..=(max_di + max_dj) {
                for di in 0..=dist.min(max_di) {
                    let dj = dist - di;
                    if dj > max_dj {
                        continue;
                    }
                    if i + di < old_lines.len()
                        && j + dj < new_lines.len()
                        && old_lines[i + di] == new_lines[j + dj]
                    {
                        best = Some((di, dj));
                        break 'search;
                    }
                }
            }

            if let Some((di, dj)) = best {
                for l in &old_lines[i..i + di] {
                    raw.push(DiffLine::Removed((*l).to_string()));
                }
                for l in &new_lines[j..j + dj] {
                    raw.push(DiffLine::Added((*l).to_string()));
                }
                i += di;
                j += dj;
            } else {
                raw.push(DiffLine::Removed(old_lines[i].to_string()));
                raw.push(DiffLine::Added(new_lines[j].to_string()));
                i += 1;
                j += 1;
            }
        }
    }

    for l in &old_lines[i..] {
        raw.push(DiffLine::Removed((*l).to_string()));
    }
    for l in &new_lines[j..] {
        raw.push(DiffLine::Added((*l).to_string()));
    }
    raw
}

fn collapse_to_hunks(raw: Vec<DiffLine>) -> Vec<DiffLine> {
    let mut keep = vec![false; raw.len()];
    for (idx, line) in raw.iter().enumerate() {
        if !matches!(line, DiffLine::Context(_)) {
            let from = idx.saturating_sub(CONTEXT_RADIUS);
            let to = (idx + CONTEXT_RADIUS).min(raw.len() - 1);
            for slot in &mut keep[from..=to] {
                *slot = true;
            }
        }
    }

    let mut out = Vec::new();
    let mut skipped = false;
    for (idx, line) in raw.into_iter().enumerate() {
        if keep[idx] {
            if skipped && !out.is_empty() {
                out.push(DiffLine::Context("···".into()));
            }
            skipped = false;
            out.push(line);
        } else {
            skipped = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn myers_diff_stays_exact_across_large_insertion() {
        let mut new_lines = vec!["header".to_string()];
        for i in 0..80 {
            new_lines.push(format!("inserted_{i}"));
        }
        new_lines.push("tail".to_string());

        let old = "header\ntail\n";
        let new = new_lines.join("\n") + "\n";
        let diff = compute_diff(old, &new);

        let added = diff
            .iter()
            .filter(|l| matches!(l, DiffLine::Added(_)))
            .count();
        let removed = diff
            .iter()
            .filter(|l| matches!(l, DiffLine::Removed(_)))
            .count();
        assert_eq!(added, 80);
        assert_eq!(removed, 0);
        assert!(diff.contains(&DiffLine::Context("header".into())));
        assert!(diff.contains(&DiffLine::Context("tail".into())));
    }

    #[test]
    fn identical_inputs_produce_empty_hunk_diff() {
        assert!(compute_diff("a\nb\nc\n", "a\nb\nc\n").is_empty());
    }
}
