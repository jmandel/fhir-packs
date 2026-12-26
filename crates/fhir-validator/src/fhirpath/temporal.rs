//! Dates and times with precision and time zone, as Java's `BaseDateTimeType` and `TimeType`.

use super::decimal::{java_double, BigDecimal};
use super::eval::utf16_len;
use super::text::{digit, is_decimal, is_integer, ParseNumber};
use crate::timezone::TimeZone;
use std::cmp::Ordering;

type Result<T> = std::result::Result<T, String>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Precision {
    Year,
    Month,
    Day,
    // JAVA-BUG(times-of-another-precision): there is no hour, so @T10 is @T10:00. Right would be a precision of its own.
    Minute,
    Second,
    Milli,
}

impl Precision {
    fn name(self) -> &'static str {
        match self {
            Precision::Year => "YEAR",
            Precision::Month => "MONTH",
            Precision::Day => "DAY",
            Precision::Minute => "MINUTE",
            Precision::Second => "SECOND",
            Precision::Milli => "MILLI",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Date,
    DateTime,
    Instant,
}

impl Kind {
    pub fn type_name(self) -> &'static str {
        match self {
            Kind::Date => "date",
            Kind::DateTime => "dateTime",
            Kind::Instant => "instant",
        }
    }

    fn allows(self, precision: Precision) -> bool {
        match self {
            Kind::Date => precision <= Precision::Day,
            Kind::DateTime => precision != Precision::Minute,
            Kind::Instant => precision >= Precision::Second,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Utc,
    /// Minutes east of UTC.
    Offset(i32),
    /// That for values without one, once Java has written it into them.
    Assumed(TimeZone),
}

impl Zone {
    fn rules(self) -> TimeZone {
        match self {
            Zone::Utc => TimeZone::Fixed(0),
            Zone::Offset(m) => TimeZone::Fixed(m),
            Zone::Assumed(zone) => zone,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unit {
    Year,
    Month,
    Day,
    Hour,
    Minute,
    Second,
    Milli,
}

const DAY: i64 = 86_400_000;
const HOUR: i64 = 3_600_000;
/// The first day of the Gregorian calendar, 15 October 1582, in days from 1970. Java uses the Julian
/// calendar before it.
const CUTOVER: i64 = -141_427;

fn gregorian_day(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468
}

// JAVA-BUG(february-29-in-1500): right would be the Gregorian calendar for all years.
fn julian_day(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let doy = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    y * 365 + y.div_euclid(4) + doy - 719_470
}

/// Days from 1970 to a date.
fn day_number(year: i64, month: i64, day: i64) -> i64 {
    let gregorian = gregorian_day(year, month, day);
    if gregorian >= CUTOVER { gregorian } else { julian_day(year, month, day) }
}

/// Year, month and day of a day number.
fn date_of(days: i64) -> (i64, i64, i64) {
    let number = if days >= CUTOVER { gregorian_day } else { julian_day };
    // Not after it: the years before 1970 are counted as short, and those after it as long.
    let mut year = days.div_euclid(if days < 0 { 365 } else { 366 }) + 1969;
    while number(year + 1, 1, 1) <= days {
        year += 1;
    }
    let mut month = 1;
    while month < 12 && number(year, month + 1, 1) <= days {
        month += 1;
    }
    (year, month, days - number(year, month, 1) + 1)
}

fn days_in_month(year: i64, month: i64) -> i64 {
    // For Java it has as many as before the days that were left out.
    if (year, month) == (1582, 10) {
        return 31;
    }
    let (next_year, next_month) = if month == 12 { (year + 1, 1) } else { (year, month + 1) };
    day_number(next_year, next_month, 1) - day_number(year, month, 1)
}

struct Fields {
    /// Counted within the era, so the year before 1 is 1.
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    milli: i64,
}

fn fields(local: i64) -> Fields {
    let (year, month, day) = date_of(local.div_euclid(DAY));
    let time = local.rem_euclid(DAY);
    Fields {
        year: if year < 1 { 1 - year } else { year },
        month,
        day,
        hour: time / HOUR,
        minute: time / 60_000 % 60,
        second: time / 1000 % 60,
        milli: time % 1000,
    }
}

#[derive(Debug, Clone)]
pub struct DateTime {
    pub kind: Kind,
    /// Milliseconds from 1970.
    millis: i64,
    precision: Precision,
    zone: Option<Zone>,
    fraction: String,
    text: String,
    /// For values that have none: Java takes the zone it runs in.
    default_zone: TimeZone,
}

fn bad_format<T>(value: &str) -> Result<T> {
    Err(format!("Invalid date/time format: \"{value}\""))
}

fn part(value: &str, digits: &[char], low: i64, high: i64) -> Result<i64> {
    // Java takes the digits of any script.
    let plain = |c: &char| digit(*c).and_then(|d| char::from_digit(d, 10)).unwrap_or(*c);
    let text: String = digits.iter().map(plain).collect();
    match text.parse::<i64>() {
        Ok(n) if (low..=high).contains(&n) => Ok(n),
        _ => bad_format(value),
    }
}

fn expect(value: &str, chars: &[char], index: usize, wanted: char) -> Result<()> {
    if chars[index] == wanted {
        return Ok(());
    }
    let found = chars[index];
    Err(format!(
        // Java's text: BaseDateTimeType, in two parts.
        "Invalid date/time format: \"{value}\": Expected character '{wanted}' at index {index} but found {found}"
    ))
}

/// Whether Java reads the text as a date without a value.
pub fn is_blank(text: &str) -> bool {
    text.is_empty() || ((text.starts_with(' ') || text.ends_with(' ')) && text.chars().all(|c| c <= ' '))
}

fn at_least(value: &str, chars: &[char], length: usize) -> Result<()> {
    if chars.len() < length { bad_format(value) } else { Ok(()) }
}

fn offset_index(value: &str, chars: &[char]) -> Result<Option<usize>> {
    let found = ['+', '-', 'Z'].map(|c| (16..chars.len()).find(|i| chars[*i] == c));
    match found.iter().flatten().count() {
        0 | 1 => Ok(found.into_iter().flatten().next()),
        _ => bad_format(value),
    }
}

fn parse_zone(value: &str, offset: &[char]) -> Result<Zone> {
    if offset[0] == 'Z' {
        return Ok(Zone::Utc);
    }
    if offset.len() != 6 || offset[3] != ':' {
        return Err(format!(
            // Java's text: BaseDateTimeType, in two parts.
            "Invalid date/time format: \"{value}\": Timezone offset must be in the form \"Z\", \"-HH:mm\", or \"+HH:mm\""
        ));
    }
    let hours = part(value, &offset[1..3], 0, 23)?;
    let minutes = part(value, &offset[4..6], 0, 59)?;
    let total = (hours * 60 + minutes) as i32;
    Ok(Zone::Offset(if offset[0] == '-' { -total } else { total }))
}

impl DateTime {
    /// Parses the text of a date, dateTime or instant.
    pub fn parse(kind: Kind, text: &str, default_zone: TimeZone) -> Result<DateTime> {
        let result = DateTime::parse_any(kind, text, default_zone)?;
        if kind.allows(result.precision) {
            return Ok(result);
        }
        let name = match kind {
            Kind::Date => "DateType",
            Kind::DateTime => "DateTimeType",
            Kind::Instant => "InstantType",
        };
        let precision = result.precision.name();
        Err(format!("Invalid date/time string (datatype {name} does not support {precision} precision): {text}"))
    }

    /// Like `parse`, with a precision that the type does not have, such as minutes. Java checks that when it makes a
    /// value from a text, but not when it changes one.
    pub fn parse_any(kind: Kind, text: &str, default_zone: TimeZone) -> Result<DateTime> {
        let value = text.trim_matches(' ');
        // Java reads the digits of any script.
        let plain = |c| digit(c).and_then(|d| char::from_digit(d, 10)).unwrap_or(c);
        let chars: Vec<char> = value.chars().map(plain).collect();
        at_least(value, &chars, 4)?;
        let mut result = DateTime {
            kind,
            millis: 0,
            precision: Precision::Year,
            zone: None,
            fraction: String::new(),
            text: text.to_string(),
            default_zone,
        };
        let year = part(value, &chars[..4], 0, 9999)?;
        let (mut month, mut day, mut time) = (1, 1, 0);
        if chars.len() > 4 {
            expect(value, &chars, 4, '-')?;
            at_least(value, &chars, 7)?;
            month = part(value, &chars[5..7], 1, 12)?;
            result.precision = Precision::Month;
        }
        if chars.len() > 7 {
            expect(value, &chars, 7, '-')?;
            at_least(value, &chars, 10)?;
            day = part(value, &chars[8..10], 1, days_in_month(year, month))?;
            result.precision = Precision::Day;
        }
        if chars.len() > 10 {
            time = result.parse_time(value, &chars)?;
        }
        result.millis = result.rules().moment_of(day_number(year, month, day) * DAY + time);
        Ok(result)
    }

    /// Reads the part from the `T` on, and gives the milliseconds since midnight.
    fn parse_time(&mut self, value: &str, chars: &[char]) -> Result<i64> {
        at_least(value, chars, 17)?;
        expect(value, chars, 10, 'T')?;
        let offset = offset_index(value, chars)?;
        let end = offset.unwrap_or(chars.len());
        if let Some(offset) = offset {
            self.zone = Some(parse_zone(value, &chars[offset..])?);
        }
        expect(value, chars, 13, ':')?;
        let hour = part(value, &chars[11..13], 0, 23)?;
        let minute = part(value, &chars[14..16], 0, 59)?;
        self.precision = Precision::Minute;
        let mut time = hour * HOUR + minute * 60_000;
        if end - 11 > 5 {
            at_least(value, chars, 19)?;
            expect(value, chars, 16, ':')?;
            time += part(value, &chars[17..19], 0, 60)? * 1000;
            self.precision = Precision::Second;
        }
        if end - 11 > 8 {
            expect(value, chars, 19, '.')?;
            at_least(value, chars, 20)?;
            self.fraction = chars[20..end].iter().collect();
            let kept = &chars[20..end.min(23)];
            time += part(value, kept, 0, 999)? * [1000, 100, 10, 1][kept.len()];
            self.precision = Precision::Milli;
        }
        Ok(time)
    }

    /// The current time, to the second.
    pub fn now(default_zone: TimeZone) -> DateTime {
        let millis = crate::clock::now().as_millis() as i64;
        let mut now = DateTime {
            kind: Kind::DateTime,
            millis,
            precision: Precision::Second,
            zone: Some(Zone::Assumed(default_zone)),
            fraction: String::new(),
            text: String::new(),
            default_zone,
        };
        now.encode();
        now
    }

    pub fn today(default_zone: TimeZone) -> DateTime {
        let mut today = DateTime { kind: Kind::Date, ..DateTime::now(default_zone) };
        // JAVA-BUG(hours-added-to-a-day): the time of the moment stays, and hours are added to it. Right would be the
        // start of the day.
        today.set_precision(Precision::Day);
        today
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn has_zone(&self) -> bool {
        self.zone.is_some()
    }

    pub fn precision(&self) -> Precision {
        self.precision
    }

    pub fn set_precision(&mut self, precision: Precision) {
        self.precision = precision;
        self.encode();
    }

    fn rules(&self) -> TimeZone {
        self.zone.map_or(self.default_zone, Zone::rules)
    }

    fn local(&self) -> i64 {
        self.millis + self.rules().offset_at(self.millis)
    }

    fn fields(&self) -> Fields {
        fields(self.local())
    }

    pub fn year(&self) -> i64 {
        self.fields().year
    }

    fn encode(&mut self) {
        let f = self.fields();
        let mut out = format!("{:04}", f.year);
        if self.precision >= Precision::Month {
            out += &format!("-{:02}", f.month);
        }
        if self.precision >= Precision::Day {
            out += &format!("-{:02}", f.day);
        }
        if self.precision >= Precision::Minute {
            out += &format!("T{:02}:{:02}", f.hour, f.minute);
            if self.precision >= Precision::Second {
                out += &format!(":{:02}", f.second);
            }
            if self.precision == Precision::Milli {
                out += &format!(".{:0<3}", self.fraction);
            }
            match self.zone {
                None => {}
                Some(Zone::Utc) => out.push('Z'),
                Some(zone) => {
                    let m = zone.rules().offset_at(self.millis) / 60_000;
                    let sign = if m < 0 { '-' } else { '+' };
                    out += &format!("{sign}{:02}:{:02}", m.abs() / 60, m.abs() % 60);
                }
            }
        }
        self.text = out;
    }

    fn set_millis(&mut self, millis: i64) {
        // Java gives a value without a zone the zone it is running in once it has been changed.
        // JAVA-BUG(date-arithmetic-loses-precision): right would be a value like the one that was changed, without a zone.
        self.zone.get_or_insert(Zone::Assumed(self.default_zone));
        self.millis = millis;
        self.fraction = format!("{:03}", millis.rem_euclid(1000));
        self.encode();
    }

    /// Moves the value, keeping the day of the month within the month it ends up in, and the time that clocks
    /// show if it is moved by days or more.
    pub fn add(&mut self, unit: Unit, amount: i64) {
        let moved = match unit {
            Unit::Year | Unit::Month => {
                let local = self.local();
                let (year, month, day) = date_of(local.div_euclid(DAY));
                let months = if unit == Unit::Year { amount * 12 } else { amount };
                let total = year * 12 + month - 1 + months;
                let (year, month) = (total.div_euclid(12), total.rem_euclid(12) + 1);
                let day = day.min(days_in_month(year, month));
                self.rules().moment_of(day_number(year, month, day) * DAY + local.rem_euclid(DAY))
            }
            Unit::Day => self.rules().days_later(self.millis, amount),
            Unit::Hour => self.millis + amount * HOUR,
            Unit::Minute => self.millis + amount * 60_000,
            Unit::Second => self.millis + amount * 1000,
            Unit::Milli => self.millis + amount,
        };
        self.set_millis(moved);
    }

    /// The moment, to the second, as clocks in a zone show it.
    pub fn text_in(&self, zone: TimeZone) -> String {
        let mut result = DateTime { zone: Some(Zone::Assumed(zone)), ..self.clone() };
        result.set_precision(Precision::Second);
        result.text
    }

    /// The same moment in UTC.
    pub fn to_utc(&self) -> DateTime {
        let mut result = DateTime { zone: Some(Zone::Utc), ..self.clone() };
        result.encode();
        result
    }

    /// Whether the values are equal, by the rules of FHIRPath; `None` if that cannot be known.
    pub fn equals(&self, other: &DateTime) -> Option<bool> {
        if self.zone.is_some() != other.zone.is_some() {
            return if self.could_equal(other) { None } else { Some(false) };
        }
        let normal = |d: &DateTime| match d.zone {
            Some(_) if d.precision > Precision::Day => d.to_utc(),
            _ => d.clone(),
        };
        normal(self).compare(&normal(other)).map(Ordering::is_eq)
    }

    /// Whether both start at the same moment, whatever their precision.
    pub fn same_moment(&self, other: &DateTime) -> bool {
        self.millis == other.millis
    }

    /// Whether this starts before the other, whatever their precision.
    pub fn starts_before(&self, other: &DateTime) -> bool {
        self.millis < other.millis
    }

    /// The earliest and latest moments the value could stand for.
    fn span(&self) -> (i64, i64) {
        let mut end = self.clone();
        match self.precision {
            Precision::Year => end.add(Unit::Year, 1),
            Precision::Month => end.add(Unit::Month, 1),
            // This day may have 23 or 25 hours.
            Precision::Day => end.set_millis(end.rules().days_later(end.millis, 1)),
            Precision::Minute => end.add(Unit::Minute, 1),
            Precision::Second => end.add(Unit::Second, 1),
            Precision::Milli => {}
        }
        let slack = if self.zone.is_none() { 14 * HOUR } else { 0 };
        (self.millis - slack, end.millis + slack)
    }

    fn could_equal(&self, other: &DateTime) -> bool {
        let (a, b) = (self.span(), other.span());
        b.1 >= a.0 && a.1 >= b.0
    }

    /// Compares field by field; `None` if one value stops before a difference is found.
    pub fn compare(&self, other: &DateTime) -> Option<Ordering> {
        let (a, b) = (self.fields(), other.fields());
        let steps = [
            (a.year.cmp(&b.year), Some(Precision::Year)),
            (a.month.cmp(&b.month), Some(Precision::Month)),
            (a.day.cmp(&b.day), Some(Precision::Day)),
            (a.hour.cmp(&b.hour), None),
            (a.minute.cmp(&b.minute), Some(Precision::Minute)),
        ];
        for (order, precision) in steps {
            if order != Ordering::Equal {
                return Some(order);
            }
            let Some(precision) = precision else { continue };
            match (self.precision == precision, other.precision == precision) {
                (true, true) => return Some(Ordering::Equal),
                (false, false) => {}
                _ => return None,
            }
        }
        let order = a.second.cmp(&b.second);
        if order != Ordering::Equal
            || self.precision == Precision::Second && other.precision == Precision::Second
        {
            return Some(order);
        }
        Some(a.milli.cmp(&b.milli))
    }
}

/// A time of day, kept as text as Java does.
#[derive(Debug, Clone, PartialEq)]
pub struct Time(pub String);

impl Time {
    fn number(&self, from: usize) -> i64 {
        // The digits can be those of any script.
        let digits: String = self.0.chars().skip(from).take(2).collect();
        if is_integer(&digits) { digits.parse_number().unwrap_or(0) } else { 0 }
    }

    fn hour(&self) -> i64 {
        self.number(0)
    }

    fn minute(&self) -> i64 {
        self.number(3)
    }

    fn second(&self) -> f32 {
        let digits: String = if utf16_len(&self.0) < 8 { String::new() } else { self.0.chars().skip(6).collect() };
        if is_decimal(&digits, false, true) { digits.parse().unwrap_or(0.0) } else { 0.0 }
    }

    pub fn precision(&self) -> Option<Precision> {
        match utf16_len(&self.0) {
            5 => Some(Precision::Minute),
            8 => Some(Precision::Second),
            10.. => Some(Precision::Milli),
            _ => None,
        }
    }

    pub fn compare(&self, other: &Time) -> Option<Ordering> {
        let order = self.hour().cmp(&other.hour()).then(self.minute().cmp(&other.minute()));
        if order != Ordering::Equal {
            return Some(order);
        }
        let to_minute = |t: &Time| t.precision() == Some(Precision::Minute);
        match (to_minute(self), to_minute(other)) {
            (true, true) => Some(Ordering::Equal),
            (false, false) => self.second().partial_cmp(&other.second()),
            _ => None,
        }
    }

    /// Moves the time, wrapping at midnight. The arithmetic is Java's, with its float seconds.
    pub fn add(&self, unit: Unit, amount: i64) -> Time {
        let (mut hours, mut minutes, mut seconds) = (self.hour(), self.minute(), self.second());
        let mut millis = self.precision() == Some(Precision::Milli);
        match unit {
            Unit::Hour => hours += amount,
            Unit::Minute => minutes += amount,
            Unit::Second => seconds += amount as f32,
            _ => {
                seconds += amount as f32 / 1000.0;
                millis = true;
            }
        }
        if seconds >= 60.0 {
            minutes += seconds as i64 / 60;
            seconds %= 60.0;
        } else if seconds < 0.0 {
            minutes += seconds as i64 / 60 - 1;
            seconds = 60.0 + seconds % 60.0;
        }
        if minutes >= 60 {
            hours += minutes / 60;
            minutes %= 60;
        } else if minutes < 0 {
            hours += minutes / 60 - 1;
            minutes = 60 + minutes % 60;
        }
        if hours >= 24 {
            hours %= 24;
        } else if hours < 0 {
            hours = 24 + hours % 24;
        }
        if !millis {
            return Time(format!("{hours:02}:{minutes:02}:{:02}", seconds as i64));
        }
        let exact = BigDecimal::parse(&java_double(f64::from(seconds)));
        let seconds = exact.unwrap_or(BigDecimal::zero()).round_to(3).to_plain_string();
        Time(format!("{hours:02}:{minutes:02}:{seconds:0>6}"))
    }
}

/// Splits off a time zone, as the boundary functions do.
fn split_zone(value: &str) -> (&str, &str) {
    let at = value.find('+').or_else(|| {
        let dash = value.rfind('-').filter(|d| value.find('T').is_some_and(|t| *d > t));
        dash.or_else(|| value.find('Z'))
    });
    value.split_at(at.unwrap_or(value.len()))
}

/// The earliest or latest moment a date or dateTime can stand for, to a number of digits.
pub fn date_boundary(value: &str, precision: i64, high: bool) -> Result<String> {
    let (date, zone) = split_zone(value);
    let mut out = date.to_string();
    // Digits of other scripts are one character each.
    let length = |s: &str| s.chars().count();
    if length(&out) == 4 {
        out += if high { "-12" } else { "-01" };
    }
    if length(&out) == 7 {
        if high {
            // Java cuts the text where a date has its year and month, whatever it holds.
            let number = |from: usize, to: usize| {
                let part: String = out.chars().skip(from).take(to - from).collect();
                part.parse_number::<i32>().map(i64::from).map_err(|_| super::ops::bad_number(&part).message)
            };
            let last = match (number(0, 4)?, number(5, 7)?) {
                (year, month @ 1..=12) => super::text::days_in_month(year, month),
                _ => 30,
            };
            out += &format!("-{last}");
        } else {
            out += "-01";
        }
    }
    if length(&out) == 10 {
        out += if high { "T23:59" } else { "T00:00" };
    }
    if length(&out) == 16 {
        out += if high { ":59" } else { ":00" };
    }
    if length(&out) == 19 {
        out += if high { ".999" } else { ".000" };
    }
    let zone = match zone {
        _ if precision <= 10 => "",
        "" if high => "-12:00",
        "" => "+14:00",
        zone => zone,
    };
    let kept = match precision {
        4 => 4,
        6 | 7 => 7,
        8 | 10 => 10,
        14 => 17,
        17 => length(&out),
        _ => {
            return Err(format!("Unsupported Date precision for boundary operation: {precision}"))
        }
    };
    Ok(format!("{}{zone}", out.chars().take(kept).collect::<String>()))
}

/// The earliest or latest moment a time can stand for, to a number of digits.
pub fn time_boundary(value: &str, precision: i64, high: bool) -> Result<String> {
    let (time, zone) = split_zone(value);
    let mut out = time.to_string();
    for length in [2, 5] {
        if out.len() == length {
            out += if high { ":59" } else { ":00" };
        }
    }
    if out.len() == 8 {
        out += if high { ".999" } else { ".000" };
    }
    let length = match precision {
        2 => 3,
        4 => 6,
        6 => 9,
        9 => out.len(),
        _ => {
            return Err(format!("Unsupported Time precision for boundary operation: {precision}"))
        }
    };
    Ok(format!("{}{zone}", out.get(..length).unwrap_or(&out)))
}

/// Number of digits before any time zone.
pub fn digit_count(value: &str) -> usize {
    split_zone(value).0.chars().filter(|c| !"-T:.".contains(*c)).count()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dt(s: &str) -> DateTime {
        DateTime::parse(Kind::DateTime, s, TimeZone::default()).unwrap()
    }

    #[test]
    fn blank_dates_and_digits_of_other_scripts() {
        assert_eq!([is_blank(""), is_blank(" \t"), is_blank("\t"), is_blank("x")], [true, true, false, false]);
        assert_eq!(DateTime::parse(Kind::Date, "\u{ff12}\u{ff10}\u{ff12}\u{ff10}", TimeZone::default()).unwrap().year(), 2020);
    }

    #[test]
    fn converts_dates() {
        for days in [-1_000_000, -141_428, -141_427, -719_528, -1, 0, 59, 11_016, 2_932_896] {
            let (y, m, d) = date_of(days);
            assert_eq!(day_number(y, m, d), days, "{y}-{m}-{d}");
        }
        assert_eq!(date_of(CUTOVER), (1582, 10, 15));
        assert_eq!(date_of(CUTOVER - 1), (1582, 10, 4));
        assert_eq!((days_in_month(1900, 2), days_in_month(2000, 2)), (28, 29));
    }

    #[test]
    fn rejects_bad_text() {
        for bad in ["2015-13", "2015-02-30", "2015-1", "201", "2015-02-04T10:00", "2015-02-04T1"] {
            assert!(DateTime::parse(Kind::DateTime, bad, TimeZone::default()).is_err(), "{bad}");
        }
        assert!(DateTime::parse(Kind::Date, "2015-02-04T10:00:00Z", TimeZone::default()).is_err());
        assert!(DateTime::parse(Kind::Instant, "2015", TimeZone::default()).is_err());
    }

    #[test]
    fn moves_dates() {
        let moved = |s: &str, unit, n| {
            let mut d = dt(s);
            d.add(unit, n);
            d.text().to_string()
        };
        assert_eq!(moved("2020-02-29", Unit::Year, 1), "2021-02-28");
        assert_eq!(moved("2020-01-31", Unit::Month, 1), "2020-02-29");
        assert_eq!(moved("2020-01-31T10:00:00Z", Unit::Hour, 24), "2020-02-01T10:00:00Z");
        assert_eq!(moved("2020-01-31T10:00:00.5-05:00", Unit::Day, 1), "2020-02-01T10:00:00.500-05:00");
        assert_eq!(moved("2020-01-31T10:00:00", Unit::Day, 1), "2020-02-01T10:00:00+00:00");
    }

    #[test]
    fn finds_the_date_of_any_day() {
        for year in 0..=9999 {
            for (month, day) in [(1, 1), (2, 28), (3, 1), (12, 31)] {
                assert_eq!(date_of(day_number(year, month, day)), (year, month, day));
            }
        }
        // Java's years have no 0: this is in the year before 1, which has the same number.
        let (start, end) = (dt("0001-01-01"), dt("0001-01-01T12:00:00+14:00").to_utc());
        assert_eq!(start.compare(&end), Some(Ordering::Less));
    }

    #[test]
    fn compares_with_precision() {
        assert_eq!(dt("2012-04-15").equals(&dt("2012-04-15T10:00:00Z")), None);
        assert_eq!(dt("2012-04-15T15:00:00+02:00").equals(&dt("2012-04-15T13:00:00Z")), Some(true));
        assert_eq!(dt("2012-04-15T15:00:00").equals(&dt("2012-04-15T10:00:00Z")), None);
        assert_eq!(dt("2012-04-15T15:00:00").equals(&dt("2013-04-15T10:00:00Z")), Some(false));
        assert_eq!(dt("2012").compare(&dt("2012-04")), None);
        assert_eq!(dt("2012-05").compare(&dt("2012-04-01")), Some(Ordering::Greater));
    }

    #[test]
    fn times() {
        let t = |s: &str| Time(s.into());
        assert_eq!(t("10:30").compare(&t("10:30:00")), None);
        assert_eq!(t("10:30:00").compare(&t("10:30:00.0")), Some(Ordering::Equal));
        assert_eq!(t("23:59:00").add(Unit::Minute, 2).0, "00:01:00");
        assert_eq!(t("01:00:00").add(Unit::Hour, -2).0, "23:00:00");
        assert_eq!(t("01:00:00.000").add(Unit::Milli, 250).0, "01:00:00.250");
    }

    #[test]
    fn boundaries() {
        assert_eq!(date_boundary("2014", 6, false).unwrap(), "2014-01");
        assert_eq!(date_boundary("2014-02", 17, true).unwrap(), "2014-02-28T23:59:59.999-12:00");
        assert_eq!(time_boundary("10:30", 9, true).unwrap(), "10:30:59.999");
        assert_eq!(digit_count("2014-01-01T10:00:00Z"), 14);
    }
}
