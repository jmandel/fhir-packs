//! Time zones, for dates that have none. Java takes the zone of the machine it runs on for them; here it is UTC unless
//! something else is asked for.
//!
//! The rules come from the time zone database in the crate `jiff-tzdb`, and are applied as `java.util.TimeZone` and
//! `GregorianCalendar` do: `examples/check_zones.rs` finds the same for all names and years, except in Namibia before 1900
//! and after 2100. The files of the system are not used: they differ between machines, and may not be there.
//!
//! Own texts: Java has no option for this.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};

/// Milliseconds.
const SECOND: i64 = 1000;
const DAY: i64 = 86_400 * SECOND;
/// 1900, before which Java has no rules.
const START: i64 = -2_208_988_800 * SECOND;

/// A zone by its name or its fixed distance from UTC.
#[derive(Clone, Copy)]
pub enum TimeZone {
    /// Minutes east of UTC.
    Fixed(i32),
    Region(&'static Region),
}

impl Default for TimeZone {
    fn default() -> TimeZone {
        TimeZone::Fixed(0)
    }
}

impl std::fmt::Debug for TimeZone {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            TimeZone::Fixed(m) => write!(f, "{m} min"),
            TimeZone::Region(r) => f.write_str(r.name),
        }
    }
}

impl PartialEq for TimeZone {
    fn eq(&self, other: &TimeZone) -> bool {
        match (self, other) {
            (TimeZone::Fixed(a), TimeZone::Fixed(b)) => a == b,
            (TimeZone::Region(a), TimeZone::Region(b)) => a.name == b.name,
            _ => false,
        }
    }
}

impl Eq for TimeZone {}

impl TimeZone {
    /// Finds `UTC`, a name such as `America/Chicago`, or an offset such as `-06:00`.
    pub fn named(name: &str) -> Result<TimeZone, String> {
        if name == "UTC" || name == "Z" {
            return Ok(TimeZone::Fixed(0));
        }
        // Java's oldest names, which it keeps apart from the places that they stand for in the database.
        if let Some((_, hours)) = [("EST", -5), ("MST", -7), ("HST", -10)].iter().find(|(old, _)| *old == name) {
            return Ok(TimeZone::Fixed(hours * 60));
        }
        if name.starts_with(['+', '-']) {
            return offset(name).map(TimeZone::Fixed).ok_or_else(|| format!("'{name}' is not an offset such as -06:00"));
        }
        // What was read stays: there are fewer than six hundred names.
        static READ: OnceLock<Mutex<HashMap<&'static str, &'static Region>>> = OnceLock::new();
        let (canonical, data) = jiff_tzdb::get(name)
            .filter(|(known, _)| *known == name)
            .ok_or_else(|| format!("Unknown time zone '{name}'. Use a name such as America/Chicago, an offset such as -06:00, or UTC"))?;
        let mut read = READ.get_or_init(Mutex::default).lock().expect("nothing fails while it is held");
        if let Some(known) = read.get(canonical) {
            return Ok(TimeZone::Region(known));
        }
        let region = Region::read(canonical, data).ok_or_else(|| format!("The rules for {name} cannot be read"))?;
        let region: &'static Region = Box::leak(Box::new(region));
        read.insert(canonical, region);
        Ok(TimeZone::Region(region))
    }

    /// How far clocks are ahead of UTC at a moment. All times are milliseconds from 1970.
    pub fn offset_at(self, utc: i64) -> i64 {
        match self {
            TimeZone::Fixed(minutes) => i64::from(minutes) * 60 * SECOND,
            TimeZone::Region(r) => r.offset(utc, false),
        }
    }

    /// The moment at which clocks show a time. If they show it twice, that is the later one, and if they skip it, the
    /// one that they would have shown without the change.
    pub fn moment_of(self, local: i64) -> i64 {
        match self {
            TimeZone::Fixed(_) => local - self.offset_at(local),
            TimeZone::Region(r) => local - r.offset(local, true),
        }
    }

    /// The same time of day some days later, as `Calendar.add` finds it.
    pub fn days_later(self, utc: i64, days: i64) -> i64 {
        let later = utc + days * DAY;
        let moved = later + self.offset_at(utc) - self.offset_at(later);
        let day = |t: i64| (t + self.offset_at(t)).div_euclid(DAY);
        if day(moved) == day(utc) + days { moved } else { later }
    }
}

/// `+HH:mm` or `-HH:mm` in minutes.
fn offset(text: &str) -> Option<i32> {
    let (hours, minutes) = text[1..].split_once(':')?;
    let number = |s: &str, most: i32| {
        let n = s.parse().ok().filter(|n| (0..=most).contains(n) && s.len() == 2);
        n.filter(|_: &i32| s.bytes().all(|b| b.is_ascii_digit()))
    };
    let total = number(hours, 23)? * 60 + number(minutes, 59)?;
    Some(if text.starts_with('-') { -total } else { total })
}

/// The rules of a place.
pub struct Region {
    name: &'static str,
    /// The offset without summer time as it is now. Java takes it for the time before 1900.
    standard: i64,
    /// When clocks were changed, and how far they are ahead of UTC from then on.
    changes: Vec<(i64, i64)>,
    /// What is repeated every year after the last change.
    yearly: Option<[Change; 2]>,
}

/// A change on a weekday of a month, every year.
#[derive(Clone, Copy)]
struct Change {
    month: i64,
    /// 5 is the last.
    week: i64,
    /// 0 is Sunday.
    weekday: i64,
    /// On the clocks as they are before.
    time: i64,
    before: i64,
    after: i64,
}

impl Change {
    fn in_year(&self, year: i64) -> (i64, i64) {
        let start = first_of(year, self.month);
        // 1 January 1970 was a Thursday.
        let first = start + (self.weekday - (start + 4)).rem_euclid(7);
        let next = if self.month == 12 { first_of(year + 1, 1) } else { first_of(year, self.month + 1) };
        let mut day = first + (self.week - 1) * 7;
        while day >= next {
            day -= 7;
        }
        (day * DAY + self.time - self.before, self.after)
    }
}

/// Days from 1970 to the first of a month.
fn first_of(year: i64, month: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let of_year = (153 * ((month + 9) % 12) + 2) / 5;
    y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400) + of_year - 719_468
}

impl Region {
    /// Reads the format TZif, of which the second part and the text at its end are used.
    fn read(name: &'static str, data: &[u8]) -> Option<Region> {
        let number = |at: usize, size: usize| -> Option<i64> {
            let bytes = data.get(at..at + size)?;
            let start = if bytes[0] & 0x80 != 0 { -1 } else { 0 };
            Some(bytes.iter().fold(start, |n: i64, b| n << 8 | i64::from(*b)))
        };
        let counts = |at: usize| -> Option<[usize; 6]> {
            data.get(at..)?.starts_with(b"TZif").then_some(())?;
            let mut all = [0; 6];
            for (i, n) in all.iter_mut().enumerate() {
                *n = number(at + 20 + i * 4, 4)? as usize;
            }
            Some(all)
        };
        let size = |[utc, std, leap, times, types, chars]: [usize; 6], width: usize| {
            times * (width + 1) + types * 6 + chars + leap * (width + 4) + std + utc
        };
        let second = 44 + size(counts(0)?, 4);
        let all = counts(second)?;
        let times = second + 44;
        let kinds = times + all[3] * 8;
        let types = kinds + all[3];
        let offset = |kind: usize| number(types + kind * 6, 4).map(|s| s * SECOND);
        let mut changes = vec![(START, offset(0)?)];
        let mut is_summer = vec![false];
        for i in 0..all[3] {
            let kind = *data.get(kinds + i)? as usize;
            let at = number(times + i * 8, 8)? * SECOND;
            if at <= START {
                changes.clear();
                is_summer.clear();
            }
            changes.push((at.max(START), offset(kind)?));
            is_summer.push(*data.get(types + kind * 6 + 4)? != 0);
        }
        let rest = std::str::from_utf8(data.get(times + size(all, 8)..)?).ok()?;
        let yearly = yearly(rest.trim_matches('\n'))?;
        // Where the time in winter counts as summer time, back to front, Java takes the other one for the standard.
        let mut last = changes.iter().zip(&is_summer).rev();
        let standard = match (yearly, last.next()?, last.next()) {
            (Some([a, b]), ..) => a.after.min(b.after),
            (None, (last, _), Some((before, true))) => last.1.min(before.1),
            (None, (last, _), _) => last.1,
        };
        Some(Region { name, standard, changes, yearly })
    }

    /// The offset at a moment in UTC, or at a time that clocks show. The latter are compared with what they show right
    /// after each change.
    fn offset(&self, time: i64, on_clocks: bool) -> i64 {
        let has_come = |&(at, after): &(i64, i64)| time >= if on_clocks { at + after } else { at };
        let last = self.changes.last();
        if let (Some(yearly), true) = (&self.yearly, last.is_none_or(has_come)) {
            // The year, or one beside it.
            let year = 1970 + (time.div_euclid(DAY) * 10_000).div_euclid(3_652_425);
            let mut all: Vec<(i64, i64)> = (year - 2..=year + 1).flat_map(|y| yearly.map(|c| c.in_year(y))).collect();
            all.sort_unstable();
            let from = last.map_or(i64::MIN, |l| l.0);
            if let Some((_, after)) = all.iter().rev().find(|c| c.0 > from && has_come(c)) {
                return *after;
            }
        }
        let past = self.changes.partition_point(has_come);
        if past == 0 { self.standard } else { self.changes[past - 1].1 }
    }
}

/// Reads rules such as `CST6CDT,M3.2.0,M11.1.0/2`. There are none if clocks stay as they are, and it fails if the text
/// has a form that is not known.
fn yearly(text: &str) -> Option<Option<[Change; 2]>> {
    let mut parts = text.split(',');
    let zone = parts.next()?;
    let (Some(start), Some(end)) = (parts.next(), parts.next()) else { return Some(None) };
    let rest = after_name(zone)?;
    let split = rest.find(|c: char| !matches!(c, '0'..='9' | '+' | '-' | ':'))?;
    // These count to the west.
    let standard = -clock(&rest[..split])?;
    let summer = match after_name(&rest[split..])? {
        "" => standard + 3600 * SECOND,
        own => -clock(own)?,
    };
    let read = |rule: &str, before: i64, after: i64| {
        let (date, time) = rule.split_once('/').unwrap_or((rule, "2"));
        let mut numbers = date.strip_prefix('M')?.split('.').map(|n| n.parse::<i64>().ok());
        let mut next = || numbers.next().flatten();
        Some(Change { month: next()?, week: next()?, weekday: next()?, time: clock(time)?, before, after })
    };
    Some(Some([read(start, standard, summer)?, read(end, summer, standard)?]))
}

/// What follows the abbreviation of a zone, which is in letters or in angle brackets.
fn after_name(text: &str) -> Option<&str> {
    match text.strip_prefix('<') {
        Some(rest) => rest.split_once('>').map(|(_, rest)| rest),
        None => Some(text.trim_start_matches(|c: char| c.is_ascii_alphabetic())),
    }
}

/// `[+-]hh[:mm[:ss]]`
fn clock(text: &str) -> Option<i64> {
    let digits = text.trim_start_matches(['+', '-']);
    let mut total = 0;
    let mut unit = 3600;
    for part in digits.split(':') {
        total += part.parse::<i64>().ok()? * unit;
        unit /= 60;
    }
    Some(if text.starts_with('-') { -total } else { total } * SECOND)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOUR: i64 = 3600 * SECOND;

    /// The start of a day, and an hour of it.
    fn at(year: i64, month: i64, day: i64, hour: i64) -> i64 {
        (first_of(year, month) + day - 1) * DAY + hour * HOUR
    }

    #[test]
    fn finds_zones_by_name_and_offset() {
        assert_eq!(TimeZone::named("UTC"), Ok(TimeZone::Fixed(0)));
        assert_eq!(TimeZone::named("-06:00"), Ok(TimeZone::Fixed(-360)));
        assert_eq!(TimeZone::named("+05:30"), Ok(TimeZone::Fixed(330)));
        for wrong in ["America/Nowhere", "america/chicago", "", "+5", "+25:00", "+05:3x", "CST6CDT,M3.2.0,M11.1.0"] {
            assert!(TimeZone::named(wrong).is_err(), "{wrong}");
        }
    }

    #[test]
    fn follows_the_clocks_north_and_south_of_the_equator() {
        let hours = |name: &str, t: i64| TimeZone::named(name).unwrap().offset_at(t) as f64 / HOUR as f64;
        assert_eq!((hours("America/Chicago", at(2010, 1, 1, 0)), hours("America/Chicago", at(2010, 7, 1, 0))), (-6.0, -5.0));
        assert_eq!((hours("Australia/Sydney", at(2010, 1, 1, 0)), hours("Australia/Sydney", at(2010, 7, 1, 0))), (11.0, 10.0));
        assert_eq!(hours("Asia/Kolkata", at(2010, 7, 1, 0)), 5.5);
        // Long after the last change in the table.
        assert_eq!((hours("America/Chicago", at(2300, 1, 1, 0)), hours("America/Chicago", at(2300, 7, 1, 0))), (-6.0, -5.0));
    }

    #[test]
    fn reads_times_that_clocks_skip_or_show_twice() {
        let chicago = TimeZone::named("America/Chicago").unwrap();
        let shown = |t: i64| t + chicago.offset_at(t);
        // On 14 March 2010 clocks went from 2:00 to 3:00.
        assert_eq!(shown(chicago.moment_of(at(2010, 3, 14, 2))), at(2010, 3, 14, 3));
        // On 7 November 2010 they showed 1:00 twice: this is the second time.
        assert_eq!(chicago.moment_of(at(2010, 11, 7, 1)), at(2010, 11, 7, 7));
        // A day later is not always 24 hours later.
        let noon = chicago.moment_of(at(2010, 3, 13, 12));
        assert_eq!(chicago.days_later(noon, 1) - noon, 23 * HOUR);
    }

    #[test]
    fn all_zones_can_be_read() {
        for name in jiff_tzdb::available() {
            assert!(TimeZone::named(name).is_ok(), "{name}");
        }
    }
}
