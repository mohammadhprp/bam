//! Pure FIFO/priority ranking. Rust determines eligibility and validates the
//! optional native kernel output before allowing a worker to start.
#[cfg(feature = "blood-kernel")]
unsafe extern "C" {
    fn bam_pick_queue(scores: *const u32, scores_len: usize) -> u64;
}
fn reference(scores: &[u32]) -> Option<usize> {
    scores
        .iter()
        .enumerate()
        .filter(|(_, score)| **score > 0)
        .max_by_key(|(i, score)| (**score, *i))
        .map(|(i, _)| i)
}
pub fn pick(scores: &[u32]) -> Option<usize> {
    let expected = reference(scores);
    #[cfg(feature = "blood-kernel")]
    {
        let actual = unsafe { bam_pick_queue(scores.as_ptr(), scores.len()) };
        let result = actual
            .checked_sub(1)
            .and_then(|i| usize::try_from(i).ok())
            .filter(|&i| i < scores.len());
        if result == expected {
            return result;
        }
    }
    expected
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn correct_priority_fifo_and_no_candidates() {
        assert_eq!(pick(&[]), None);
        assert_eq!(pick(&[0, 0, 0]), None);
        assert_eq!(pick(&[1, 3, 0, 3, 2]), Some(3));
        for len in [1, 4, 100, 10000] {
            let scores = (0..len)
                .map(|i| ((i * 17 + 3) % 4) as u32)
                .collect::<Vec<_>>();
            assert_eq!(pick(&scores), reference(&scores));
        }
    }
    #[test]
    #[ignore = "microbenchmark"]
    fn ranking_benchmark() {
        let scores = (0..100_000)
            .map(|i| ((i * 17 + 3) % 4) as u32)
            .collect::<Vec<_>>();
        let start = std::time::Instant::now();
        let mut digest = 0usize;
        for _ in 0..300 {
            digest ^= std::hint::black_box(pick(std::hint::black_box(&scores)).unwrap());
        }
        println!(
            "validated queue ranking 300 x 100k priorities: {:?}, digest {digest}",
            start.elapsed()
        );
    }
}
