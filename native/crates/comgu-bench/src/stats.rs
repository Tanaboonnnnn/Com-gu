//! Sample summaries: median, nearest-rank p95, min, mean and max.

pub struct Summary {
    pub runs: usize,
    pub median_ms: f64,
    pub p95_ms: f64,
    pub min_ms: f64,
    pub mean_ms: f64,
    pub max_ms: f64,
}

pub fn summarize(samples: &[f64]) -> Summary {
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let n = sorted.len();
    if n == 0 {
        return Summary {
            runs: 0,
            median_ms: 0.0,
            p95_ms: 0.0,
            min_ms: 0.0,
            mean_ms: 0.0,
            max_ms: 0.0,
        };
    }
    let median = if n % 2 == 1 {
        sorted[n / 2]
    } else {
        (sorted[n / 2 - 1] + sorted[n / 2]) / 2.0
    };
    let rank = ((n as f64 * 0.95).ceil() as usize).clamp(1, n) - 1;
    let p95 = sorted[rank];
    let min = sorted[0];
    let max = sorted[n - 1];
    let mean = sorted.iter().sum::<f64>() / n as f64;
    Summary {
        runs: n,
        median_ms: median,
        p95_ms: p95,
        min_ms: min,
        mean_ms: mean,
        max_ms: max,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_rank_p95_and_median() {
        let samples: Vec<f64> = (1..=50).map(f64::from).collect();
        let summary = summarize(&samples);
        assert_eq!(summary.runs, 50);
        assert_eq!(summary.median_ms, 25.5);
        assert_eq!(summary.p95_ms, 48.0);
        assert_eq!(summary.min_ms, 1.0);
        assert_eq!(summary.max_ms, 50.0);
    }

    #[test]
    fn odd_count_median_is_the_middle_sample() {
        let summary = summarize(&[5.0, 1.0, 3.0]);
        assert_eq!(summary.median_ms, 3.0);
        assert_eq!(summary.p95_ms, 5.0);
    }
}
