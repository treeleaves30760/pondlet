//! *(step 5)* Local time for what a person reads. JSON keeps UTC
//! milliseconds since the epoch; text (`run log`, `run status`, `--watch`
//! stamps) shows the wall clock of the machine it is printed on, with the
//! offset said once where it matters.
//!
//! The offset is asked of the operating system for each instant (so a
//! daylight-saving change in the middle of a log is right on both sides):
//! `SystemTimeToTzSpecificLocalTime` on Windows, `localtime_r` elsewhere.
//! When the OS cannot say, UTC is shown and marked `Z`.

/// A local wall-clock time: the civil date and time, and the offset from
/// UTC in seconds that produced it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Local {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub offset_s: i64,
}

impl Local {
    /// `HH:MM:SS`.
    pub fn clock(&self) -> String {
        format!("{:02}:{:02}:{:02}", self.hour, self.minute, self.second)
    }

    /// `YYYY-MM-DD HH:MM:SS`.
    pub fn date_time(&self) -> String {
        format!(
            "{:04}-{:02}-{:02} {}",
            self.year,
            self.month,
            self.day,
            self.clock()
        )
    }

    /// `UTC+08:00`, `UTC-05:30`, or `UTC` (as `Z` would be).
    pub fn zone(&self) -> String {
        if self.offset_s == 0 {
            return "UTC".to_owned();
        }
        let sign = if self.offset_s < 0 { '-' } else { '+' };
        let minutes = self.offset_s.unsigned_abs() / 60;
        format!("UTC{sign}{:02}:{:02}", minutes / 60, minutes % 60)
    }
}

/// `ms` since the epoch as local time.
pub fn local(ms: u64) -> Local {
    let offset_s = offset_at(ms).unwrap_or(0);
    let shifted = i64::try_from(ms / 1000).unwrap_or(i64::MAX / 2) + offset_s;
    let (days, rest) = (shifted.div_euclid(86_400), shifted.rem_euclid(86_400));
    let (year, month, day) = civil(days);
    Local {
        year,
        month,
        day,
        hour: u32::try_from(rest / 3600).unwrap_or(0),
        minute: u32::try_from(rest % 3600 / 60).unwrap_or(0),
        second: u32::try_from(rest % 60).unwrap_or(0),
        offset_s,
    }
}

/// Days since 1970-01-01 to a civil date (Howard Hinnant's algorithm).
fn civil(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = u32::try_from(doy - (153 * mp + 2) / 5 + 1).unwrap_or(1);
    let month = u32::try_from(if mp < 10 { mp + 3 } else { mp - 9 }).unwrap_or(1);
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// A civil date to days since 1970-01-01 (the inverse of [`civil`]).
#[cfg(windows)]
fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let yoe = year.rem_euclid(400);
    let month = i64::from(month);
    let doy = (153 * (if month > 2 { month - 3 } else { month + 9 }) + 2) / 5 + i64::from(day) - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The local offset from UTC at `ms`, in seconds.
#[cfg(windows)]
fn offset_at(ms: u64) -> Option<i64> {
    use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
    use windows_sys::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
    // FILETIME counts 100 ns since 1601-01-01.
    let ticks = (ms + 11_644_473_600_000).checked_mul(10_000)?;
    let file = FILETIME {
        dwLowDateTime: (ticks & 0xffff_ffff) as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let zero = SYSTEMTIME {
        wYear: 0,
        wMonth: 0,
        wDayOfWeek: 0,
        wDay: 0,
        wHour: 0,
        wMinute: 0,
        wSecond: 0,
        wMilliseconds: 0,
    };
    let (mut utc, mut local) = (zero, zero);
    // SAFETY: valid in and out pointers; a null zone means the current one.
    unsafe {
        if FileTimeToSystemTime(&file, &mut utc) == 0
            || SystemTimeToTzSpecificLocalTime(std::ptr::null(), &utc, &mut local) == 0
        {
            return None;
        }
    }
    let seconds = |time: &SYSTEMTIME| {
        days_from_civil(
            i64::from(time.wYear),
            u32::from(time.wMonth),
            u32::from(time.wDay),
        ) * 86_400
            + i64::from(time.wHour) * 3600
            + i64::from(time.wMinute) * 60
            + i64::from(time.wSecond)
    };
    Some(seconds(&local) - seconds(&utc))
}

/// The local offset from UTC at `ms`, in seconds.
#[cfg(unix)]
fn offset_at(ms: u64) -> Option<i64> {
    let time = libc::time_t::try_from(ms / 1000).ok()?;
    // SAFETY: an all-zero `tm` is a valid out-buffer for localtime_r.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: valid pointers to a time_t and a tm owned here.
    let done = unsafe { libc::localtime_r(&time, &mut tm) };
    if done.is_null() {
        return None;
    }
    Some(widen(tm.tm_gmtoff))
}

/// `tm_gmtoff` is a C `long`: 64 bits on 64-bit Linux and macOS, 32 on
/// 32-bit Linux. Widening through `Into` is lossless on each, and is not a
/// same-type conversion where `long` is already `i64`.
#[cfg(unix)]
fn widen(seconds: impl Into<i64>) -> i64 {
    seconds.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_and_zones() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_426), (2025, 12, 4));
        #[cfg(windows)]
        for days in [0, 11_016, 20_426, -1, 59, 60] {
            let (year, month, day) = civil(days);
            assert_eq!(days_from_civil(year, month, day), days);
        }
        let mut at = local(0);
        at.offset_s = 8 * 3600;
        assert_eq!(at.zone(), "UTC+08:00");
        at.offset_s = -(5 * 3600 + 1800);
        assert_eq!(at.zone(), "UTC-05:30");
        at.offset_s = 0;
        assert_eq!(at.zone(), "UTC");
    }

    #[test]
    fn local_time_is_utc_shifted_by_the_offset() {
        // 2026-12-04T10:00:00Z.
        let ms = 1_796_378_400_000;
        let at = local(ms);
        let utc_seconds = i64::try_from(ms / 1000).unwrap();
        let (year, month, day) = civil((utc_seconds + at.offset_s).div_euclid(86_400));
        assert_eq!((at.year, at.month, at.day), (year, month, day));
        let rest = (utc_seconds + at.offset_s).rem_euclid(86_400);
        assert_eq!(i64::from(at.hour), rest / 3600);
        assert!(at.offset_s.abs() <= 14 * 3600, "{at:?}");
        assert_eq!(at.clock().len(), 8);
        assert_eq!(at.date_time().len(), 19);
    }
}
