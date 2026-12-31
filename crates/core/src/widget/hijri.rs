//! Islamic dates of the Umm al-Qura calendar, for the years it is published: 1318..=1500.
use crate::widget::time::day_number;

/// One year each, bit 0 for Muharram: set for a month of 30 days, clear for 29.
const LONG: [u16; 183] = [
    0x2ea, 0x6e9, 0xed2, 0xea4, 0xd4a, 0xa96, 0x536, 0xab5, 0xdaa, 0xba4, 0xb49, 0xa93,
    0x52b, 0xa57, 0x4b6, 0xab5, 0x5aa, 0xd55, 0xd2a, 0xa56, 0x4ae, 0x95d, 0x2ec, 0x6d5,
    0x6aa, 0x555, 0x4ab, 0x95b, 0x2ba, 0x575, 0xbb2, 0x764, 0x749, 0x655, 0x2ab, 0x55b,
    0xada, 0x6d4, 0xec9, 0xd92, 0xd25, 0xa4d, 0x2ad, 0x56d, 0xb6a, 0xb52, 0xaa5, 0xa4b,
    0x497, 0x937, 0x2b6, 0x575, 0xd6a, 0xd52, 0xa96, 0x92d, 0x25d, 0x4dd, 0xada, 0x5d4,
    0xda9, 0xd52, 0xaaa, 0x4d6, 0x9b6, 0x374, 0x769, 0x752, 0x6a5, 0x54b, 0xaab, 0x55a,
    0xad5, 0xdd2, 0xda4, 0xd49, 0xa95, 0x52d, 0xa5d, 0x55a, 0xad5, 0x6aa, 0x695, 0x52b,
    0xa57, 0x4ae, 0x976, 0x56c, 0xb55, 0xaaa, 0xa55, 0x4ad, 0x95d, 0x2da, 0x5d9, 0xdb2,
    0xba4, 0xb4a, 0xa55, 0x2b5, 0x575, 0xb6a, 0xbd2, 0xbc4, 0xb89, 0xa95, 0x52d, 0x5ad,
    0xb6a, 0x6d4, 0xdc9, 0xd92, 0xaa6, 0x956, 0x2ae, 0x56d, 0x36a, 0xb55, 0xaaa, 0x94d,
    0x49d, 0x95d, 0x2ba, 0x5b5, 0x5aa, 0xd55, 0xa9a, 0x92e, 0x26e, 0x55d, 0xada, 0x6d4,
    0x6a5, 0x54b, 0xa97, 0x54e, 0xaae, 0x5ac, 0xba9, 0xd92, 0xb25, 0x64b, 0xcab, 0x55a,
    0xb55, 0x6d2, 0xea5, 0xe4a, 0xa95, 0x52d, 0xaad, 0x36c, 0x759, 0x6d2, 0x695, 0x52d,
    0xa5b, 0x4ba, 0x9ba, 0x3b4, 0xb69, 0xb52, 0xaa6, 0x4b6, 0x96d, 0x2ec, 0x6d9, 0xeb2,
    0xd54, 0xd2a, 0xa56, 0x4ae, 0x96d, 0xd6a, 0xb54, 0xb29, 0xa93, 0x52b, 0xa57, 0x536,
    0xab5, 0x6aa, 0xe93,
];
const FIRST: i32 = 1318;

fn start() -> i64 {
    day_number(1900, 4, 30)
}

fn month_len(long: u16, m: u8) -> i64 {
    29 + i64::from(long >> (m - 1) & 1)
}

fn year_len(long: u16) -> i64 {
    348 + i64::from(long.count_ones())
}

pub fn to_day(y: i32, m: u8, d: u8) -> Option<i64> {
    let index = usize::try_from(y - FIRST).ok()?;
    let long = *LONG.get(index)?;
    if !(1..=12).contains(&m) || d == 0 || i64::from(d) > month_len(long, m) {
        return None;
    }
    let years: i64 = LONG[..index].iter().copied().map(year_len).sum();
    let months: i64 = (1..m).map(|m| month_len(long, m)).sum();
    Some(start() + years + months + i64::from(d - 1))
}

pub fn from_day(dn: i64) -> Option<(i32, u8, u8)> {
    let mut left = dn.checked_sub(start()).filter(|n| *n >= 0)?;
    for (y, long) in (FIRST..).zip(LONG) {
        if left >= year_len(long) {
            left -= year_len(long);
            continue;
        }
        for m in 1..=12 {
            if left < month_len(long, m) {
                return Some((y, m, left as u8 + 1));
            }
            left -= month_len(long, m);
        }
    }
    None
}

pub fn month(m: u8) -> &'static str {
    match m {
        1 => crate::t!("Muharram", "Muharram"),
        2 => crate::t!("Safar", "Safar"),
        3 => crate::t!("Rabi al-Awwal", "Rabi al-Awwal"),
        4 => crate::t!("Rabi al-Thani", "Rabi al-Thani"),
        5 => crate::t!("Jumada al-Ula", "Jumada al-Ula"),
        6 => crate::t!("Jumada al-Akhirah", "Jumada al-Akhirah"),
        7 => crate::t!("Rajab", "Rajab"),
        8 => crate::t!("Shaban", "Shaban"),
        9 => crate::t!("Ramadan", "Ramadan"),
        10 => crate::t!("Shawwal", "Shawwal"),
        11 => crate::t!("Dhu al-Qadah", "Dhu al-Qadah"),
        _ => crate::t!("Dhu al-Hijjah", "Dhu al-Hijjah"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_dates_and_every_day_of_the_table() {
        for (civil, hijri) in [
            ((1900, 4, 30), (1318, 1, 1)),
            ((2000, 1, 1), (1420, 9, 24)),
            ((2024, 3, 11), (1445, 9, 1)),
            ((2026, 12, 31), (1448, 7, 22)),
            ((2077, 11, 16), (1500, 12, 30)),
        ] {
            let dn = day_number(civil.0, civil.1, civil.2);
            assert_eq!(from_day(dn), Some(hijri), "{civil:?}");
            assert_eq!(to_day(hijri.0, hijri.1, hijri.2), Some(dn));
        }
        for dn in start()..=day_number(2077, 11, 16) {
            let (y, m, d) = from_day(dn).unwrap();
            assert_eq!(to_day(y, m, d), Some(dn));
        }
    }

    #[test]
    fn dates_outside_the_table_are_refused() {
        assert_eq!(from_day(start() - 1), None);
        assert_eq!(from_day(day_number(2077, 11, 17)), None);
        assert_eq!(from_day(i64::MIN), None);
        for (y, m, d) in [(1317, 1, 1), (1501, 1, 1), (1448, 0, 1), (1448, 13, 1), (1448, 7, 0), (1448, 7, 31)] {
            assert_eq!(to_day(y, m, d), None);
        }
    }
}
