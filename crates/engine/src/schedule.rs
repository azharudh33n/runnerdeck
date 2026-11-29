//! Time rules that pick a profile (for example "full" overnight).

use chrono::{Datelike, NaiveDateTime, NaiveTime, Weekday};

use crate::config::ScheduleRule;

fn parse_time(s: &str) -> Option<NaiveTime> {
    NaiveTime::parse_from_str(s.trim(), "%H:%M").ok()
}

fn parse_day(s: &str) -> Option<Weekday> {
    match s.trim().to_ascii_lowercase().get(..3)? {
        "mon" => Some(Weekday::Mon),
        "tue" => Some(Weekday::Tue),
        "wed" => Some(Weekday::Wed),
        "thu" => Some(Weekday::Thu),
        "fri" => Some(Weekday::Fri),
        "sat" => Some(Weekday::Sat),
        "sun" => Some(Weekday::Sun),
        _ => None,
    }
}

/// Problems in the rules (bad times or day names).
pub fn validate(rules: &[ScheduleRule]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, r) in rules.iter().enumerate() {
        if parse_time(&r.start).is_none() || parse_time(&r.end).is_none() {
            out.push(format!("schedule rule {}: times must be HH:MM", i + 1));
        }
        for d in &r.days {
            if parse_day(d).is_none() {
                out.push(format!("schedule rule {}: unknown day '{d}'", i + 1));
            }
        }
    }
    out
}

/// The profile of the first rule that matches `now` (local time).
/// A rule with `start` after `end` runs past midnight; its days are the
/// days the period starts.
pub fn active_profile(rules: &[ScheduleRule], now: NaiveDateTime) -> Option<&str> {
    let time = now.time();
    let today = now.weekday();
    for r in rules {
        let (Some(start), Some(end)) = (parse_time(&r.start), parse_time(&r.end)) else {
            continue;
        };
        let start_day = if start <= end {
            if time >= start && time < end {
                Some(today)
            } else {
                None
            }
        } else if time >= start {
            Some(today)
        } else if time < end {
            Some(today.pred())
        } else {
            None
        };
        let Some(day) = start_day else { continue };
        let days: Vec<Weekday> = r.days.iter().filter_map(|d| parse_day(d)).collect();
        if days.is_empty() || days.contains(&day) {
            return Some(&r.profile);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveDate;

    fn rule(start: &str, end: &str, profile: &str, days: &[&str]) -> ScheduleRule {
        ScheduleRule {
            start: start.into(),
            end: end.into(),
            profile: profile.into(),
            days: days.iter().map(|d| d.to_string()).collect(),
        }
    }

    // 2026-11-30 is a Monday.
    fn at(day: u32, h: u32, m: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 11, day)
            .unwrap()
            .and_hms_opt(h, m, 0)
            .unwrap()
    }

    #[test]
    fn same_day_range() {
        let rules = [rule("09:00", "17:00", "light", &[])];
        assert_eq!(active_profile(&rules, at(30, 9, 0)), Some("light"));
        assert_eq!(active_profile(&rules, at(30, 16, 59)), Some("light"));
        assert_eq!(active_profile(&rules, at(30, 17, 0)), None);
    }

    #[test]
    fn overnight_range_uses_start_day() {
        let rules = [rule("23:00", "07:00", "full", &["sun"])];
        // Sunday 23:30 and Monday 06:00 belong to the Sunday period.
        assert_eq!(active_profile(&rules, at(29, 23, 30)), Some("full"));
        assert_eq!(active_profile(&rules, at(30, 6, 0)), Some("full"));
        // Monday 23:30 starts a Monday period: no match.
        assert_eq!(active_profile(&rules, at(30, 23, 30)), None);
    }

    #[test]
    fn first_match_wins_and_bad_rules_skipped() {
        let rules = [
            rule("xx", "07:00", "broken", &[]),
            rule("00:00", "23:59", "a", &["mon"]),
            rule("00:00", "23:59", "b", &[]),
        ];
        assert_eq!(active_profile(&rules, at(30, 12, 0)), Some("a"));
        assert_eq!(active_profile(&rules, at(29, 12, 0)), Some("b"));
        assert_eq!(validate(&rules).len(), 1);
        assert_eq!(
            validate(&[rule("01:00", "02:00", "x", &["funday"])]).len(),
            1
        );
    }
}
