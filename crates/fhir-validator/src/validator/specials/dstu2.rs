//! How the model for DSTU2 reads dates and times.

/// Java looks at the length and the punctuation, and then goes by a pattern, which takes any number for any part and does not mind
/// what comes after its end.
pub fn check_moment(text: &str, kind: &str) -> Result<(), String> {
    let has_form = |form: &str| form.len() == text.len() && form.bytes().zip(text.bytes()).all(|(f, t)| if f == b'0' { t.is_ascii_digit() } else { f == t });
    let has_precision = |precision: &str| {
        let (class, taken): (_, &[&str]) = match kind {
            "date" => ("DateType", &["YEAR", "MONTH", "DAY"]),
            "dateTime" => ("DateTimeType", &["YEAR", "MONTH", "DAY", "SECOND", "MILLI"]),
            _ => ("InstantType", &["SECOND", "MILLI"]),
        };
        match taken.contains(&precision) {
            true => Ok(()),
            false => Err(format!("Invalid date/time string (datatype {class} does not support {precision} precision): {text}")),
        }
    };
    let forms = [("0000", "YEAR"), ("000000", "MONTH"), ("0000-00", "MONTH"), ("00000000", "DAY"), ("0000-00-00", "DAY")];
    if let Some((_, precision)) = forms.iter().find(|(f, _)| has_form(f)) {
        return has_precision(precision);
    }
    // Java counts UTF-16 units.
    let units: Vec<u16> = text.encode_utf16().collect();
    if units.len() < 16 {
        return Err(format!("Invalid date/time string (invalid length): {text}"));
    }
    let is = |i: usize, c: char| units.get(i) == Some(&(c as u16));
    let Some(colon) = units.iter().position(|u| *u == ':' as u16) else { return Err(format!("Invalid date/time string: {text}")) };
    let has_millis = units.len() >= 18 && units[18..].contains(&('.' as u16));
    let has_seconds = has_millis || is(colon + 3, ':');
    let in_time = text.split_once('T').is_some_and(|(_, time)| time.contains(['+', '-']));
    let zone = if in_time { Zone::Offset } else if text.ends_with('Z') { Zone::Zulu } else { Zone::None };
    match fits(text, has_seconds, has_millis, zone)? {
        true => has_precision(if has_millis { "MILLI" } else if has_seconds { "SECOND" } else { "MINUTE" }),
        // Java's text: DateTimeType of DSTU2, with that of SimpleDateFormat inside.
        false => Err(format!("Invalid data/time string (Unparseable date: {text}): {text}")),
    }
}

enum Zone {
    None,
    Zulu,
    Offset,
}

fn fits(text: &str, has_seconds: bool, has_millis: bool, zone: Zone) -> Result<bool, String> {
    let mut rest = text;
    let mut parts = vec!["", "-", "-", "T", ":"];
    parts.extend(has_seconds.then_some(":"));
    parts.extend(has_millis.then_some("."));
    for before in parts {
        let Some(number) = rest.strip_prefix(before).map(str::trim_start) else { return Ok(false) };
        rest = number.trim_start_matches(|c: char| c.is_ascii_digit());
        if rest.len() == number.len() {
            return Ok(false);
        }
    }
    match zone {
        Zone::None => Ok(true),
        Zone::Zulu => Ok(rest.starts_with('Z')),
        Zone::Offset if rest.starts_with('Z') => Ok(true),
        Zone::Offset => {
            let shape: Vec<u8> = rest.bytes().take(6).map(|b| if b.is_ascii_digit() { b'0' } else { b }).collect();
            if !matches!(&*shape, b"+00:00" | b"-00:00") {
                return Ok(false);
            }
            match (&rest[1..3], &rest[4..6]) {
                (hours, _) if hours > "23" => Err(format!("{hours} hours out of range")),
                (_, minutes) if minutes > "59" => Err(format!("{minutes} minutes out of range")),
                _ => Ok(true),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::check_moment;

    #[test]
    fn a_moment_of_dstu2() {
        for good in ["2020", "202001", "2020-13-45", "2020-02-29T23:59:60+05:30", "2020-02-29T23:59:00.1234Z", "2020-02-29T25:99:00 and more"] {
            assert_eq!(check_moment(good, "dateTime"), Ok(()), "{good}");
        }
        let fails = |text: &str, kind| check_moment(text, kind).unwrap_err();
        assert_eq!(fails("", "instant"), "Invalid date/time string (invalid length): ");
        assert_eq!(fails("2020-02-29 23:59:00", "date"), "Invalid data/time string (Unparseable date: 2020-02-29 23:59:00): 2020-02-29 23:59:00");
        assert_eq!(fails("a long text without any", "date"), "Invalid date/time string: a long text without any");
        assert_eq!(fails("2020-02-29T23:59:00+99:99", "instant"), "99 hours out of range");
        let precision = "Invalid date/time string (datatype DateTimeType does not support MINUTE precision): 2020-02-29T23:59";
        assert_eq!(fails("2020-02-29T23:59", "dateTime"), precision);
    }
}
