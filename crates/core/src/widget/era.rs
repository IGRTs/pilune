//! The calendar shown instead of the Gregorian one, or beside it.
use super::{hijri, jalali, time::day_number};
use crate::config::CalendarMode;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Era {
    Jalali,
    Hijri,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EraDate {
    pub era: Era,
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl CalendarMode {
    pub fn era(self) -> Option<Era> {
        match self {
            Self::Gregorian => None,
            Self::Jalali | Self::Both => Some(Era::Jalali),
            Self::Hijri | Self::HijriBoth => Some(Era::Hijri),
        }
    }

    /// The Gregorian date stays, with the other one next to it.
    pub fn both(self) -> bool {
        matches!(self, Self::Both | Self::HijriBoth)
    }
}

impl Era {
    pub fn date(self, dn: i64) -> Option<EraDate> {
        let (year, month, day) = match self {
            Self::Jalali => jalali::from_day(dn),
            Self::Hijri => hijri::from_day(dn),
        }?;
        Some(EraDate { era: self, year, month, day })
    }

    pub fn civil(self, y: i32, m: u8, d: u8) -> Option<EraDate> {
        self.date(day_number(y, m, d))
    }

    /// The civil day a month begins on.
    pub fn month_start(self, y: i32, m: u8) -> Option<i64> {
        match self {
            Self::Jalali => jalali::to_day(y, m, 1),
            Self::Hijri => hijri::to_day(y, m, 1),
        }
    }
}

impl EraDate {
    pub fn name(self) -> &'static str {
        match self.era {
            Era::Jalali => jalali::month(self.month),
            Era::Hijri => hijri::month(self.month),
        }
    }

    pub fn label(self) -> String {
        crate::tf!("{} {} {}", "{} {} {}", self.day, self.name(), self.year)
    }

    pub fn short(self) -> String {
        format!("{} {:02}", self.name(), self.day)
    }

    pub fn cell_label(self) -> String {
        if self.day == 1 { format!("1/{}", self.month) } else { self.day.to_string() }
    }
}
