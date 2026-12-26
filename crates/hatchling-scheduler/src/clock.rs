//! When a run started, said as the owner's machine says it: the weekday,
//! the date, the time and the timezone, computed, so an agent never guesses
//! the day of the week.

use jiff::Timestamp;
use jiff::tz::TimeZone;

/// `at` in `zone`, for a run's agent, such as `Thursday 26 November 2026,
/// 06:31 (America/New_York, UTC-05:00)`. A zone with no name is said to be
/// unknown.
#[must_use]
pub fn stamp(at: Timestamp, zone: &TimeZone) -> String {
    let local = at.to_zoned(zone.clone());
    let name = zone.iana_name().unwrap_or("timezone unknown");
    format!(
        "{} ({name}, UTC{})",
        local.strftime("%A %-d %B %Y, %H:%M"),
        local.strftime("%:z")
    )
}

/// `at` in this machine's own timezone; in UTC, said to be unknown, when the
/// machine's can't be read.
#[must_use]
pub fn machine_stamp(at: Timestamp) -> String {
    TimeZone::try_system().map_or_else(
        |_| {
            let utc = at.to_zoned(TimeZone::UTC);
            format!(
                "{} (timezone unknown, UTC{})",
                utc.strftime("%A %-d %B %Y, %H:%M"),
                utc.strftime("%:z")
            )
        },
        |zone| stamp(at, &zone),
    )
}

/// The day of `at`, in Unix seconds, on this machine's calendar, as someone
/// says it: `18 December`. The year too, of another than `now`'s.
#[must_use]
pub fn day(at: i64, now: Timestamp) -> String {
    let zone = TimeZone::try_system().unwrap_or(TimeZone::UTC);
    Timestamp::from_second(at).map_or_else(
        |_| String::from("a day that isn't known"),
        |at| day_of(&at.to_zoned(zone.clone()), &now.to_zoned(zone)),
    )
}

/// `day`, as it's said on `today`.
fn day_of(day: &jiff::Zoned, today: &jiff::Zoned) -> String {
    let format = if day.year() == today.year() {
        "%-d %B"
    } else {
        "%-d %B %Y"
    };
    day.strftime(format).to_string()
}

/// The day of `at`, in Unix seconds, on this machine's calendar, and how
/// long before `now` it was, as someone says it: `18 December, 6 days ago`.
/// The year too, of another than `now`'s.
#[must_use]
pub fn day_and_age(at: i64, now: Timestamp) -> String {
    let zone = TimeZone::try_system().unwrap_or(TimeZone::UTC);
    day_and_age_in(at, now, &zone)
}

/// [`day_and_age`], in `zone`.
fn day_and_age_in(at: i64, now: Timestamp, zone: &TimeZone) -> String {
    let Ok(at) = Timestamp::from_second(at) else {
        return String::from("a day that isn't known");
    };
    let (day, today) = (at.to_zoned(zone.clone()), now.to_zoned(zone.clone()));
    let said = day_of(&day, &today);
    let ago = today
        .date()
        .since(day.date())
        .map_or(0, |span| span.get_days());
    match ago {
        ..=0 => format!("{said}, today"),
        1 => format!("{said}, yesterday"),
        days => format!("{said}, {days} days ago"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn named(name: &str) -> TimeZone {
        jiff::tz::db().get(name).unwrap()
    }

    #[test]
    fn a_stamp_says_the_weekday_date_time_and_zone_as_computed() {
        // 2026-11-26T11:31:00Z.
        let at = Timestamp::from_second(1_795_692_660).unwrap();
        assert_eq!(
            stamp(at, &named("America/New_York")),
            "Thursday 26 November 2026, 06:31 (America/New_York, UTC-05:00)"
        );
        assert_eq!(
            stamp(at, &named("Asia/Tokyo")),
            "Thursday 26 November 2026, 20:31 (Asia/Tokyo, UTC+09:00)"
        );
        // Across midnight, the day is the zone's.
        assert_eq!(
            stamp(at, &named("Pacific/Kiritimati")),
            "Friday 27 November 2026, 01:31 (Pacific/Kiritimati, UTC+14:00)"
        );
        assert_eq!(
            stamp(at, &TimeZone::UTC),
            "Thursday 26 November 2026, 11:31 (UTC, UTC+00:00)"
        );
        let unnamed = TimeZone::fixed(jiff::tz::offset(2));
        assert_eq!(
            stamp(at, &unnamed),
            "Thursday 26 November 2026, 13:31 (timezone unknown, UTC+02:00)"
        );
    }

    #[test]
    fn a_day_is_said_with_how_long_ago_it_was_on_the_zones_calendar() {
        // 2026-12-24T03:00:00Z.
        let now = Timestamp::from_second(1_798_081_200).unwrap();
        let day = 24 * 60 * 60;
        let said = |ago: i64, zone: &TimeZone| day_and_age_in(now.as_second() - ago, now, zone);
        assert_eq!(said(0, &TimeZone::UTC), "24 December, today");
        assert_eq!(said(-day, &TimeZone::UTC), "25 December, today");
        // An hour before is the day before only where it's past midnight.
        assert_eq!(said(4 * 60 * 60, &TimeZone::UTC), "23 December, yesterday");
        assert_eq!(
            said(4 * 60 * 60, &named("America/New_York")),
            "23 December, today"
        );
        assert_eq!(said(6 * day, &TimeZone::UTC), "18 December, 6 days ago");
        assert_eq!(
            said(400 * day, &TimeZone::UTC),
            "19 November 2025, 400 days ago"
        );
    }

    /// On the machine's own calendar, whichever that is here.
    #[test]
    fn a_day_is_said_on_the_machines_calendar() {
        let now = Timestamp::from_second(1_798_081_200).unwrap();
        let zone = TimeZone::try_system().unwrap_or(TimeZone::UTC);
        for ago in [0, 4 * 60 * 60, 6 * 24 * 60 * 60] {
            let at = now.as_second() - ago;
            assert_eq!(day_and_age(at, now), day_and_age_in(at, now, &zone));
        }
        let today = day(now.as_second(), now);
        assert!(today.ends_with(" December"));
        assert_eq!(day_and_age(now.as_second(), now), format!("{today}, today"));
    }

    #[test]
    fn the_machines_stamp_is_in_its_own_zone() {
        let at = Timestamp::from_second(1_795_692_660).unwrap();
        let said = machine_stamp(at);
        match TimeZone::try_system() {
            Ok(zone) => assert_eq!(said, stamp(at, &zone)),
            Err(_) => assert!(said.contains("(timezone unknown, UTC+00:00)"), "{said}"),
        }
    }
}
