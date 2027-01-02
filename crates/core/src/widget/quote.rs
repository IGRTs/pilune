//! The Quote of the day widget: proverbs in the language of the app. Vietnamese has folk verses, proverbs and famous
//! quotes (authors who died before 1950). A new language needs `quotes/<code>.txt`, with its word for "proverb" in the
//! first line.

use std::sync::OnceLock;

use super::time::day_number;
use super::{Bit, Block, Button, Do as WidgetDo, Face, Line, Tone};
use crate::app::App;
use crate::data::Ms;
use crate::msg::{Action, Effect};

/// The file of a language, or the English one.
fn raw(code: &str) -> &'static str {
    macro_rules! files {
        ($($code:literal)*) => {
            match code {
                $($code => include_str!(concat!("quotes/", $code, ".txt")),)*
                _ => include_str!("quotes/en.txt"),
            }
        };
    }
    files!("vi" "de" "es" "fr" "id" "it" "ja" "ko" "pl" "pt-br" "ru" "tr" "zh-cn" "zh-tw")
}

/// A step coprime with the length of every list, so neighbouring days are far apart in it.
const DAY_STRIDE: usize = 37;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Quote {
    pub author: String,
    pub text: String,
    /// `true` for Vietnamese folk verses and proverbs.
    pub folk: bool,
}

#[derive(Default)]
pub struct State {
    day: i64,
    offset: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Do {
    Next,
}

fn parse(code: &str) -> Vec<Quote> {
    let mut lines = raw(code).lines().map(str::trim).filter(|l| !l.is_empty());
    if code != "vi" {
        let author = lines.next().unwrap_or_default();
        return lines.map(|l| Quote { author: author.into(), text: l.into(), folk: true }).collect();
    }
    lines
        .filter_map(|line| {
            let (author, text) = line.split_once('|')?;
            let (author, text) = (author.trim(), text.trim().replace(" / ", "\n"));
            let folk = matches!(author, "Ca dao" | "Tục ngữ");
            (!author.is_empty() && !text.is_empty() && !line.starts_with('#')).then(|| Quote { author: author.into(), text, folk })
        })
        .collect()
}

/// The quotes of the language in use, each list read once from its embedded file.
pub fn all() -> &'static [Quote] {
    static LISTS: [OnceLock<Vec<Quote>>; 32] = [const { OnceLock::new() }; 32];
    let at = usize::from(crate::lang::active());
    // By the number of the language, which another thread may change meanwhile.
    let code = crate::lang::all().nth(at).map_or("en", |l| l.0);
    LISTS[at.min(LISTS.len() - 1)].get_or_init(|| parse(code))
}

fn today_key(app: &App) -> i64 {
    let c = &app.clock;
    if c.year > 0 && c.month > 0 && c.day > 0 {
        day_number(c.year, c.month, c.day)
    } else {
        0
    }
}

pub fn face(app: &App, id: &str) -> Option<Face> {
    if id != "quote" {
        return None;
    }
    let list = all();
    let n = list.len();
    if n == 0 {
        return Some(Face {
            chip: vec![Bit::Text(crate::t!("Ca dao", "Folk verse").into(), Tone::Muted)],
            card: vec![Block::Note(crate::t!("Chưa có dữ liệu câu nói.", "No quotes yet").into())],
        });
    }

    let today = today_key(app);
    let base = ((today.rem_euclid(n as i64) as usize) * DAY_STRIDE + 11) % n;
    let offset = if app.widgets.quote.day == today { app.widgets.quote.offset % n } else { 0 };
    let q = &list[(base + offset) % n];

    let copy_text = format!("{}\n{}", q.text, q.author);

    Some(Face {
        chip: vec![Bit::Text(q.author.clone(), Tone::Plain)],
        card: vec![
            Block::Note(q.text.clone()),
            Block::Lines(vec![
                Line::new(&q.author, if offset == 0 { crate::t!("Hôm nay", "Today") } else { "" }).tone(Tone::Muted),
            ]),
            Block::Buttons(vec![
                Button::new(crate::t!("Câu khác", "Next"), Action::Widget(WidgetDo::Quote(Do::Next))),
                Button::new(crate::t!("Chép", "Copy"), Action::Copy(copy_text)),
            ]),
        ],
    })
}

pub(crate) fn act(app: &mut App, _now: Ms, what: Do, _fx: &mut Vec<Effect>) {
    match what {
        Do::Next => {
            let today = today_key(app);
            let n = all().len().max(1);
            if app.widgets.quote.day != today {
                app.widgets.quote.day = today;
                app.widgets.quote.offset = 1 % n;
            } else {
                app.widgets.quote.offset = (app.widgets.quote.offset + 1) % n;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use crate::data::{Clock, Saved};
    use crate::msg::{Action, Effect, Msg};
    use crate::widget::{Bit, Block, Do as WidgetDo};
    use std::collections::HashSet;

    fn mk_app(day: u8) -> App {
        let mut app = App::new(Config::default(), Saved::default());
        app.clock = Clock { unix: 1_798_182_300, year: 2026, month: 12, day, weekday: 4, hour: 14, minute: 5 };
        app
    }

    #[test]
    fn quote_data_has_120_unique_valid_entries_with_at_least_two_thirds_vietnamese_folk() {
        let list = all();
        assert_eq!(list.len(), 120);
        let folk_count = list.iter().filter(|q| q.folk).count();
        assert!((80..120).contains(&folk_count));

        let mut seen = HashSet::new();
        for q in list {
            assert!(!q.author.trim().is_empty());
            assert!(!q.text.trim().is_empty());
            assert!(!q.text.contains('—') && !q.text.contains('–'), "không dùng gạch nối dài: {}", q.text);
            assert!(seen.insert(q.text.as_str()), "câu bị trùng: {}", q.text);
        }
    }

    #[test]
    fn every_language_has_proverbs_of_its_own() {
        let vi: HashSet<String> = parse("vi").into_iter().map(|q| q.text).collect();
        let mut names = HashSet::new();
        for (code, _) in crate::lang::all().filter(|l| l.0 != "vi") {
            assert!(code == "en" || raw(code) != raw("en"), "{code} has no quotes");
            let list = parse(code);
            assert_eq!(list.len(), 31, "{code}");
            let texts: HashSet<&str> = list.iter().map(|q| q.text.as_str()).collect();
            assert_eq!(texts.len(), list.len(), "{code} says something twice");
            assert!(list.iter().all(|q| !q.author.is_empty() && !vi.contains(&q.text)), "{code}");
            names.insert(list[0].text.clone());
        }
        assert_eq!(names.len(), crate::lang::all().count() - 1);
    }

    #[test]
    fn quote_changes_by_day_supports_next_and_copy_and_chip_has_author_or_genre() {
        let mut app = mk_app(25);
        let f1 = app.face("quote").unwrap();
        let f1_again = app.face("quote").unwrap();
        assert_eq!(f1, f1_again, "cùng một ngày phải cho cùng một câu");

        let app_next_day = mk_app(26);
        let f_tomorrow = app_next_day.face("quote").unwrap();
        assert_ne!(f1.card, f_tomorrow.card, "sang ngày khác phải đổi câu");

        // The bar only has the name of the author or the kind (not the whole quote).
        let chip_text: Vec<&str> = f1
            .chip
            .iter()
            .filter_map(|b| match b {
                Bit::Text(s, _) => Some(s.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(chip_text.len(), 1);
        assert!(all().iter().any(|q| q.author == chip_text[0]));

        // The "Câu khác" button changes the quote, the "Chép" button sends Action::Copy -> Effect::Copy.
        let Some(Block::Buttons(btns)) = f1.card.iter().find(|b| matches!(b, Block::Buttons(_))) else {
            panic!("thiếu hàng nút");
        };
        let next_btn = btns.iter().find(|b| b.label == "Câu khác").expect("thiếu nút Câu khác");
        let copy_btn = btns.iter().find(|b| b.label == "Chép").expect("thiếu nút Chép");
        assert_eq!(next_btn.action, Action::Widget(WidgetDo::Quote(Do::Next)));

        let fx = app.on(10, Msg::Do(0, copy_btn.action.clone()));
        assert!(fx.iter().any(|e| matches!(e, Effect::Copy(s) if !s.is_empty())));

        app.on(20, Msg::Do(0, next_btn.action.clone()));
        let f2 = app.face("quote").unwrap();
        assert_ne!(f1.card, f2.card, "bấm Câu khác phải đổi sang câu khác");
    }

    #[test]
    fn chip_matches_every_author() {
        let mut app = mk_app(25);
        for _ in all() {
            let f = app.face("quote").unwrap();
            let Block::Note(text) = &f.card[0] else { panic!() };
            let q = all().iter().find(|q| q.text == *text).unwrap();
            assert!(matches!(&f.chip[..], [Bit::Text(label, _)] if *label == q.author));
            act(&mut app, 0, Do::Next, &mut vec![]);
        }
    }
}
