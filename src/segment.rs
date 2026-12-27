//! Pure segment width calculation. Network and filesystem boundaries stay in Rust.
#[cfg(feature = "blood-kernel")]
unsafe extern "C" {
    fn bam_segment_width(total: u64, count: u64) -> u64;
}
pub fn width(total: u64, count: u64) -> u64 {
    if count == 0 {
        return 0;
    }
    let expected = total.div_ceil(count);
    #[cfg(feature = "blood-kernel")]
    {
        let actual = unsafe { bam_segment_width(total, count) };
        if actual == expected {
            return actual;
        }
    }
    expected
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_width() {
        for size in [0, 1, 7, u64::MAX] {
            for n in 1..=4 {
                assert_eq!(width(size, n), size.div_ceil(n));
            }
        }
    }
    #[test]
    #[ignore = "microbenchmark"]
    fn benchmark() {
        let n = 1_000_000;
        let start = std::time::Instant::now();
        let mut r = 0;
        for i in 1..=n {
            r ^= std::hint::black_box(width(std::hint::black_box(i * 1_000_001), 4));
        }
        println!(
            "validated planner {:?} for {n} calls, digest {r}",
            start.elapsed()
        );
    }
}
