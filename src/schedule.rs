//! Daily local-time admission windows. Existing transfers are unaffected.
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DailyWindow {
    pub start: u16,
    pub end: u16,
}
impl DailyWindow {
    pub fn parse(start: &str, end: &str) -> Option<Self> {
        fn minute(raw: &str) -> Option<u16> {
            let raw = raw.trim();
            let (h, m) = raw.split_once(':')?;
            if h.len() != 2
                || m.len() != 2
                || !h.bytes().all(|b| b.is_ascii_digit())
                || !m.bytes().all(|b| b.is_ascii_digit())
            {
                return None;
            }
            let h = h.parse::<u16>().ok()?;
            let m = m.parse::<u16>().ok()?;
            (h < 24 && m < 60).then_some(h * 60 + m)
        }
        let w = Self {
            start: minute(start)?,
            end: minute(end)?,
        };
        w.valid().then_some(w)
    }
    pub fn valid(self) -> bool {
        self.start < 1440 && self.end < 1440 && self.start != self.end
    }
    pub fn includes(self, minute: u16) -> bool {
        if !self.valid() || minute >= 1440 {
            false
        } else if self.start < self.end {
            minute >= self.start && minute < self.end
        } else {
            minute >= self.start || minute < self.end
        }
    }
    pub fn format_time(min: u16) -> String {
        format!("{:02}:{:02}", min / 60, min % 60)
    }
}
pub fn local_minute() -> Option<u16> {
    let mut stamp: libc::time_t = 0;
    let mut local = std::mem::MaybeUninit::<libc::tm>::uninit();
    // SAFETY: libc localtime_r receives initialized time_t and writable tm, and
    // returns the pointer to that storage or null. No shared C buffer.
    unsafe {
        if libc::time(&mut stamp) == -1 || libc::localtime_r(&stamp, local.as_mut_ptr()).is_null() {
            return None;
        }
        let t = local.assume_init();
        if !(0..24).contains(&t.tm_hour) || !(0..60).contains(&t.tm_min) {
            return None;
        }
        Some((t.tm_hour * 60 + t.tm_min) as u16)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_and_overnight_boundaries() {
        let a = DailyWindow::parse("09:00", "17:00").unwrap();
        assert!(!a.includes(539));
        assert!(a.includes(540));
        assert!(a.includes(1019));
        assert!(!a.includes(1020));
        let b = DailyWindow::parse("22:00", "06:30").unwrap();
        assert!(b.includes(0));
        assert!(b.includes(389));
        assert!(!b.includes(390));
        assert!(b.includes(1320));
        assert!(b.includes(1439));
        assert!(DailyWindow::parse("00:00", "00:00").is_none());
        assert!(DailyWindow::parse("24:00", "12:00").is_none());
        assert!(DailyWindow::parse("09:60", "12:00").is_none());
        assert!(local_minute().is_some_and(|m| m < 1440));
    }
}
