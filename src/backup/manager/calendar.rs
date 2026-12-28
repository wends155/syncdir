//! Recurring civil schedules, with an explicit timezone seam for tests.

use super::super::Schedule;
use chrono::{
    DateTime, Datelike, Duration, NaiveDate, NaiveDateTime, NaiveTime, Offset, TimeZone, Utc,
    Weekday,
};

#[derive(Clone, Copy)]
enum Frequency {
    Daily,
    Weekly(Weekday),
    Monthly(u32),
}

#[derive(Clone, Copy)]
pub(super) struct Calendar {
    frequency: Frequency,
    time: NaiveTime,
}

#[derive(Debug, Clone, Copy, Eq, PartialEq)]
pub(super) struct Slot {
    pub civil: NaiveDateTime,
    pub utc: DateTime<Utc>,
    pub offset_seconds: i32,
}

impl Calendar {
    pub(super) fn parse(schedule: &Schedule) -> Result<Self, String> {
        let time = NaiveTime::parse_from_str(&schedule.time, "%H:%M")
            .map_err(|_| "Invalid backup schedule time".to_owned())?;
        let frequency = match schedule.frequency.as_str() {
            "daily" => Frequency::Daily,
            "weekly" => Frequency::Weekly(
                schedule
                    .day_of_week
                    .as_deref()
                    .and_then(|day| day.parse().ok())
                    .ok_or_else(|| "Invalid backup schedule weekday".to_owned())?,
            ),
            "monthly" => Frequency::Monthly(
                schedule
                    .day_of_month
                    .filter(|day| (1..=31).contains(day))
                    .ok_or_else(|| "Invalid backup schedule month day".to_owned())?,
            ),
            _ => return Err("Invalid backup schedule frequency".into()),
        };
        Ok(Self { frequency, time })
    }

    pub(super) fn resolve<Tz: TimeZone>(
        &self,
        zone: &Tz,
        civil: NaiveDateTime,
    ) -> Result<Slot, String> {
        let mut instant = civil;
        // An offset change can skip a civil day. Probe only until the first valid minute.
        for _ in 0..=48 * 60 {
            if let Some(resolved) = zone.from_local_datetime(&instant).earliest() {
                return Ok(Slot {
                    civil,
                    utc: resolved.with_timezone(&Utc),
                    offset_seconds: resolved.offset().fix().local_minus_utc(),
                });
            }
            instant = instant
                .checked_add_signed(Duration::minutes(1))
                .ok_or_else(out_of_range)?;
        }
        Err("Unable to resolve local backup time".into())
    }

    pub(super) fn next<Tz: TimeZone>(
        &self,
        zone: &Tz,
        after: DateTime<Utc>,
        consumed: Option<NaiveDateTime>,
    ) -> Result<Slot, String> {
        let mut date = after.with_timezone(zone).date_naive();
        if let Some(consumed) = consumed {
            date = date.max(consumed.date().succ_opt().ok_or_else(out_of_range)?);
        }
        let day = self.on_or_after(date).ok_or_else(out_of_range)?;
        let slot = self.resolve(zone, day.and_time(self.time))?;
        if slot.utc > after {
            return Ok(slot);
        }
        let day = self
            .on_or_after(day.succ_opt().ok_or_else(out_of_range)?)
            .ok_or_else(out_of_range)?;
        self.resolve(zone, day.and_time(self.time))
    }

    fn on_or_after(&self, date: NaiveDate) -> Option<NaiveDate> {
        match self.frequency {
            Frequency::Daily => Some(date),
            Frequency::Weekly(weekday) => {
                let delta = i64::from(weekday.num_days_from_monday())
                    - i64::from(date.weekday().num_days_from_monday());
                date.checked_add_signed(Duration::days(delta.rem_euclid(7)))
            }
            Frequency::Monthly(day) => {
                let current = month_day(date.year(), date.month(), day)?;
                if current >= date {
                    Some(current)
                } else {
                    let first = date
                        .with_day(1)?
                        .checked_add_months(chrono::Months::new(1))?;
                    month_day(first.year(), first.month(), day)
                }
            }
        }
    }
}

fn month_day(year: i32, month: u32, day: u32) -> Option<NaiveDate> {
    (1..=day)
        .rev()
        .find_map(|day| NaiveDate::from_ymd_opt(year, month, day))
}

fn out_of_range() -> String {
    "Backup date falls outside the supported calendar".into()
}
