//! Solar Hijri dates using the Borkowski break-year algorithm (-61..3177).
use crate::widget::time::day_number;
pub const MONTHS: [&str; 12] = [
    "Farvardin",
    "Ordibehesht",
    "Khordad",
    "Tir",
    "Mordad",
    "Shahrivar",
    "Mehr",
    "Aban",
    "Azar",
    "Dey",
    "Bahman",
    "Esfand",
];
fn new_year(jy: i32) -> i64 {
    let breaks = [
        -61, 9, 38, 199, 426, 686, 756, 818, 1111, 1181, 1210, 1635, 2060, 2097, 2192, 2262, 2324,
        2394, 2456, 3178,
    ];
    let gy = jy + 621;
    let mut leap_j = -14;
    let mut jp = breaks[0];
    let mut jump = 0;
    for jm in breaks.into_iter().skip(1) {
        jump = jm - jp;
        if jy < jm {
            break;
        }
        leap_j += jump / 33 * 8 + jump % 33 / 4;
        jp = jm;
    }
    let n = jy - jp;
    leap_j += n / 33 * 8 + (n % 33 + 3) / 4;
    if jump % 33 == 4 && jump - n == 4 {
        leap_j += 1;
    }
    let leap_g = gy / 4 - (gy / 100 + 1) * 3 / 4 - 150;
    day_number(gy, 3, (20 + leap_j - leap_g) as u8)
}
/// Convert a valid Jalali date to a civil day, within years -61..=3177.
pub fn to_day(y: i32, m: u8, d: u8) -> Option<i64> {
    if !(-61..=3177).contains(&y) || !(1..=12).contains(&m) {
        return None;
    }
    let count = if m <= 6 {
        31
    } else if m < 12 {
        30
    } else {
        new_year(y + 1) - new_year(y) - 336
    };
    if d == 0 || i64::from(d) > count {
        return None;
    }
    Some(
        new_year(y)
            + if m <= 7 {
                i64::from(m - 1) * 31
            } else {
                186 + i64::from(m - 7) * 30
            }
            + i64::from(d - 1),
    )
}
/// Convert a civil day; dates outside the break-year table return None.
pub fn from_day(dn: i64) -> Option<(i32, u8, u8)> {
    if dn < new_year(-61) || dn >= new_year(3178) {
        return None;
    }
    let mut y = crate::widget::time::date_of(dn).0 - 621;
    if dn < new_year(y) {
        y -= 1;
    }
    let n = dn - new_year(y);
    Some(if n < 186 {
        (y, (n / 31 + 1) as u8, (n % 31 + 1) as u8)
    } else {
        (y, ((n - 186) / 30 + 7) as u8, ((n - 186) % 30 + 1) as u8)
    })
}
pub fn short(dn: i64) -> Option<String> {
    let (_, m, d) = from_day(dn)?;
    Some(format!("{} {d:02}", MONTHS[usize::from(m - 1)]))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn anchors_and_round_trip() {
        assert_eq!(from_day(day_number(2026, 12, 30)), Some((1405, 10, 9)));
        assert_eq!(from_day(day_number(2025, 3, 20)), Some((1403, 12, 30)));
        assert_eq!(from_day(day_number(2025, 3, 21)), Some((1404, 1, 1)));
        for dn in day_number(1900, 1, 1)..day_number(2101, 1, 1) {
            let (y, m, d) = from_day(dn).unwrap();
            assert_eq!(to_day(y, m, d), Some(dn));
        }
    }
    #[test]
    fn leap_days_invalid_dates_and_supported_boundaries() {
        assert!(to_day(1403, 12, 30).is_some());
        assert!(to_day(1404, 12, 30).is_none());
        for date in [
            (1405, 0, 1),
            (1405, 13, 1),
            (1405, 1, 0),
            (1405, 7, 31),
            (-62, 1, 1),
            (3178, 1, 1),
        ] {
            assert!(to_day(date.0, date.1, date.2).is_none());
        }
        for y in -61..=3177 {
            for m in 1..=12 {
                let dn = to_day(y, m, 1).unwrap();
                assert_eq!(from_day(dn), Some((y, m, 1)));
            }
        }
        assert!(from_day(new_year(-61) - 1).is_none());
        assert!(from_day(new_year(3178)).is_none());
        assert!(short(i64::MAX).is_none());
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Jalali {
    pub year: i32,
    pub month: u8,
    pub day: u8,
}

impl Jalali {
    pub fn from_solar(y: i32, m: u8, d: u8) -> Option<Self> {
        from_day(day_number(y, m, d)).map(|(year, month, day)| Self { year, month, day })
    }

    pub fn name(self) -> &'static str {
        match self.month {
            1 => crate::t!("Farvardin", "Farvardin"),
            2 => crate::t!("Ordibehesht", "Ordibehesht"),
            3 => crate::t!("Khordad", "Khordad"),
            4 => crate::t!("Tir", "Tir"),
            5 => crate::t!("Mordad", "Mordad"),
            6 => crate::t!("Shahrivar", "Shahrivar"),
            7 => crate::t!("Mehr", "Mehr"),
            8 => crate::t!("Aban", "Aban"),
            9 => crate::t!("Azar", "Azar"),
            10 => crate::t!("Dey", "Dey"),
            11 => crate::t!("Bahman", "Bahman"),
            12 => crate::t!("Esfand", "Esfand"),
            _ => unreachable!(),
        }
    }

    pub fn label(self) -> String {
        crate::tf!("{} {} {}", "{} {} {}", self.day, self.name(), self.year)
    }

    pub fn cell_label(self) -> String {
        if self.day == 1 {
            format!("1/{}", self.month)
        } else {
            self.day.to_string()
        }
    }
}

#[cfg(test)]
mod compatibility_tests {
    use super::*;
    use crate::widget::time::date_of;

    #[test]
    fn jalali_nowruz_and_month_boundaries() {
        for (y, m, d, year, month, day) in [
            (2020, 3, 20, 1399, 1, 1),
            (2021, 3, 20, 1399, 12, 30),
            (2021, 3, 21, 1400, 1, 1),
            (2024, 3, 19, 1402, 12, 29),
            (2024, 3, 20, 1403, 1, 1),
            (2024, 9, 21, 1403, 6, 31),
            (2024, 9, 22, 1403, 7, 1),
            (2025, 3, 20, 1403, 12, 30),
            (2025, 3, 21, 1404, 1, 1),
            (2026, 3, 21, 1405, 1, 1),
        ] {
            let date = Jalali::from_solar(y, m, d).unwrap();
            assert_eq!(date, Jalali { year, month, day });
            let months = i64::from(date.month - 1);
            let n = new_year(date.year) + 30 * months + months.min(6) + i64::from(date.day - 1);
            assert_eq!(date_of(n), (y, m, d));
        }
    }
}
