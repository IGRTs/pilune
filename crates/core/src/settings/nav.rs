//! Placement and reset ownership for the existing Settings destinations.
use super::Tab;
use crate::config::{Config, page::Field};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Overview,
    Appearance,
    Everyday,
    System,
}

impl Category {
    pub const ALL: [Self; 4] = [
        Self::Overview,
        Self::Appearance,
        Self::Everyday,
        Self::System,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Overview => Tab::Hello.name(),
            Self::Appearance => crate::t!("Giao diện", "Appearance"),
            Self::Everyday => crate::t!("Hằng ngày", "Everyday"),
            Self::System => crate::t!("Hệ thống", "System"),
        }
    }

    pub fn pages(self) -> impl Iterator<Item = Tab> {
        Tab::ALL_WITH_HELLO
            .into_iter()
            .filter(move |tab| tab.page().category == self)
    }

    pub fn first(self) -> Tab {
        self.pages().next().expect("empty settings category")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Area {
    Screen,
    Bar,
    Pill,
    Start,
    Apps,
    Clock,
    Widgets,
    Desktop,
}

pub struct Page {
    pub category: Category,
    pub area: Area,
    pub icon: &'static str,
    pub name: fn() -> &'static str,
    pub about: fn() -> &'static str,
    pub parent: Option<Tab>,
    pub related: &'static [Tab],
    pub anchor: fn() -> Option<&'static str>,
    pub fields: &'static [Field],
    pub changes: fn(&Config, &Config, &mut Vec<Field>),
}

// Compare typed fields only. Private data and bookkeeping never enter page resets.
macro_rules! pages {
    ($($tab:ident { $($name:ident: $value:expr,)* @fields $($section:ident { $($key:ident),+ })* }),+ $(,)?) => {
        pub const ALL_WITH_HELLO: [Self; 16] = [$(Self::$tab),+];
        pub const ALL: [Self; 15] = {
            let [Self::Hello, rest @ ..] = Self::ALL_WITH_HELLO else { panic!("Overview must be first") };
            rest
        };

        pub fn page(self) -> &'static Page {
            match self {
                $(Self::$tab => {
                    const PAGE: Page = Page {
                        $($name: $value,)*
                        fields: &[$($((stringify!($section), stringify!($key)),)+)*],
                        changes: |cfg, defaults, out| {
                            let _ = (&cfg, &defaults, &out);
                            $($(if cfg.$section.$key != defaults.$section.$key {
                                out.push((stringify!($section), stringify!($key)));
                            })+)*
                        },
                    };
                    &PAGE
                },)+
            }
        }
    };
}

impl Tab {
    pub fn name(self) -> &'static str {
        (self.page().name)()
    }
    pub fn about(self) -> &'static str {
        (self.page().about)()
    }

    pub fn path(self) -> String {
        if self == Self::Hello {
            self.name().into()
        } else {
            format!("{} › {}", self.page().category.name(), self.name())
        }
    }

    pages! {
        Hello {
            category: Category::Overview, area: Area::Screen, icon: "k-w-sunrise",
            name: || crate::t!("Tổng quan", "Overview"),
            about: || crate::t!("Bấm vào phần bạn muốn chỉnh", "Click the part you want to change"),
            parent: None, related: &[],
            anchor: || None,
            @fields
        },
        Bar {
            category: Category::Appearance, area: Area::Bar, icon: "k-apps-list",
            name: || crate::t!("Thanh", "Bar"),
            about: || crate::t!("Vị trí, kích cỡ, tự ẩn và tiện ích", "Position, size, hiding and widgets"),
            parent: None, related: &[Tab::Apps, Tab::Clock, Tab::Look],
            anchor: || Some(crate::t!("Vị trí thanh", "Bar position")),
            @fields
            bar {
                left, right, hidden_clusters, position, other_screens, desktop_corner, gap, shadow,
                hidden_screens, apps_per_screen, notices_on, fullscreen, auto_hide, reveal_delay, slide,
                wheel, double_click, middle_click, height, icon_size, icon_spacing, background_opacity,
                hidden_status
            }
            machine { show }
            quota { show }
        },
        Pill {
            category: Category::Appearance, area: Area::Pill, icon: "k-clock-alarm",
            name: || crate::t!("Pill và Notch", "Pill and notch"),
            about: || crate::t!("Dáng, vị trí và các ô trong bảng", "Shape, position and panel tiles"),
            parent: None, related: &[Tab::Look, Tab::Music, Tab::Alerts],
            anchor: || Some(crate::t!("Dáng của pill", "Pill shape")),
            @fields
            pill {
                shape, edge, reserve_space, hide_after, stay_for_music, open_by, tiles, pages,
                lyrics_page_removed
            }
            clipboard { enabled }
        },
        Look {
            category: Category::Appearance, area: Area::Screen, icon: "k-paint-brush",
            name: || crate::t!("Chủ đề và chữ", "Theme and text"),
            about: || crate::t!("Chủ đề, màu, cỡ chữ, ngôn ngữ và chuyển động", "Theme, colors, text size, language and motion"),
            parent: None, related: &[Tab::Bar, Tab::Pill],
            anchor: || Some(crate::t!("Cỡ giao diện", "UI size")),
            @fields
            appearance {
                language, size, font_weight, motion, motion_speed, glass, theme, material,
                background_top, background_bottom, corners, thin_border, glass_blur, glass_tint,
                glass_saturation
            }
            color { follow_app, accent }
        },
        Walls {
            category: Category::Appearance, area: Area::Desktop, icon: "k-image",
            name: || crate::t!("Hình nền", "Wallpaper"),
            about: || crate::t!("Đổi hình nền cho từng màn hình", "Change the wallpaper of each display"),
            parent: None, related: &[Tab::Look],
            anchor: || None,
            @fields
            wallpaper { folder }
        },
        Music {
            category: Category::Everyday, area: Area::Pill, icon: "k-headphones",
            name: || crate::t!("Nhạc và lời", "Music and lyrics"),
            about: || crate::t!("Lời bài hát và bìa album trên pill", "Lyrics and album art on the pill"),
            parent: None, related: &[Tab::Pill, Tab::Alerts],
            anchor: || Some(crate::t!("Lời bài hát", "Lyrics")),
            @fields
            music { lyrics, motion_cover, album_background, cover_quality }
        },
        Alerts {
            category: Category::Everyday, area: Area::Pill, icon: "f-alert",
            name: || crate::t!("Thông báo", "Notifications"),
            about: || crate::t!("Tin hiện trên pill, app bị chặn và tải xuống", "Alerts on the pill, muted apps and downloads"),
            parent: None, related: &[Tab::Pill, Tab::Music],
            anchor: || Some(crate::t!("Thời gian hiện tin trên pill", "Pill alert duration")),
            @fields
            pill { notice_seconds, hide_banners, ignored_apps, download_notices }
            downloads { folder, use_hyperdownload }
        },
        Plugins {
            category: Category::Appearance, area: Area::Widgets, icon: "k-puzzle-piece",
            name: || crate::t!("Plugin", "Plugins"),
            about: || crate::t!("Nối thêm dịch vụ khác vào thanh và pill", "Connect other services to the bar and pill"),
            parent: Some(Tab::Bar), related: &[Tab::Bar, Tab::Pill],
            anchor: || None,
            @fields
        },
        Apps {
            category: Category::Everyday, area: Area::Apps, icon: "k-apps",
            name: || crate::t!("Ứng dụng", "Apps"),
            about: || crate::t!("Biểu tượng ứng dụng trên thanh và giờ tập trung", "App icons on the bar and focus time"),
            parent: None, related: &[Tab::Bar, Tab::Start],
            anchor: || Some(crate::t!("Tên cạnh icon app đang mở", "Label open apps")),
            @fields
            dock { magnify, middle_click_closes, labels, split_windows, previews }
            tray { hidden }
            apps { hidden, icons }
            coding_time { enabled, apps }
            screen_time { enabled }
            dev_ports { extra }
        },
        Start {
            category: Category::Everyday, area: Area::Start, icon: "i-windows11",
            name: || crate::t!("Phím tắt và Start", "Shortcuts and Start"),
            about: || crate::t!("Phím Win, Alt+Tab, terminal và chụp màn hình", "Win key, Alt+Tab, terminal and screenshots"),
            parent: None, related: &[Tab::Apps, Tab::Bar],
            anchor: || Some(crate::t!("Chuyển cửa sổ", "Switch windows")),
            @fields
            start {
                terminal, hidden, pinned_only, project_folders, win_key, alt_tab, alt_tab_this_screen,
                alt_tab_delay, alt_tab_style, alt_tab_size, alt_tab_dim, alt_tab_titles, alt_tab_hints,
                web_search, search_engines
            }
            keys { block_win_in_games, win_a, win_b, win_v, win_n, win_s, win_x, ctrl_shift_esc, volume }
            terminal { enabled, shortcut, shell, height, font, font_size }
            screenshot { auto_name, tool, print_screen, shortcut, folder }
        },
        Ai {
            category: Category::Everyday, area: Area::Widgets, icon: "k-bot-sparkle",
            name: || crate::t!("AI và GitHub", "AI and GitHub"),
            about: || crate::t!("Trợ lý AI, GitHub và lệnh nhanh", "AI assistants, GitHub and quick commands"),
            parent: Some(Tab::Apps), related: &[Tab::Apps, Tab::Start],
            anchor: || None,
            @fields
            github { enabled }
            t3code { enabled }
            chat { enabled, shortcut, provider, api, address, model }
            quick_commands { commands }
            sites { server }
        },
        Clock {
            category: Category::Everyday, area: Area::Clock, icon: "k-calendar",
            name: || crate::t!("Lịch và thời tiết", "Date and weather"),
            about: || crate::t!("Đồng hồ, lịch, nhắc hẹn và nơi xem thời tiết", "Clock, calendar, reminders and weather location"),
            parent: None, related: &[Tab::Bar, Tab::Alerts],
            anchor: || Some(crate::t!("Hiện giây", "Seconds")),
            @fields
            calendar { early_reminder, final_reminder, chime, lunar, week_start }
            clock { twelve_hour, seconds, weekday, two_lines, date, pattern }
            weather { place, latitude, longitude }
            world_clock { places }
            news { sources }
        },
        Memory {
            category: Category::System, area: Area::Screen, icon: "k-ram",
            name: || crate::t!("Tệp và dọn dẹp", "Files and cleanup"),
            about: || crate::t!("Dọn máy, dọn RAM và sắp xếp file", "Clean up the PC and RAM, sort files"),
            parent: None, related: &[Tab::Privacy],
            anchor: || Some(crate::t!("Dự án coi là lâu không đụng", "Inactive projects")),
            @fields
            ram { zones, excluded, auto, quiet_windows }
            cleanup { project_days, ignored }
        },
        Sort {
            category: Category::System, area: Area::Screen, icon: "k-document-text",
            name: || crate::t!("Sắp xếp file", "Sort files"),
            about: || crate::t!("Tự chuyển file vào đúng thư mục", "Move files into the right folders"),
            parent: Some(Tab::Memory), related: &[Tab::Memory],
            anchor: || None,
            @fields
        },
        Privacy {
            category: Category::System, area: Area::Screen, icon: "k-shield-checkmark",
            name: || crate::t!("Riêng tư và đặt lại", "Privacy and reset"),
            about: || crate::t!("Pilune gửi gì ra mạng và đặt lại cài đặt", "What Pilune sends online, and reset"),
            parent: None, related: &[Tab::Memory, Tab::Apps],
            anchor: || Some(crate::t!("Ghi lịch sử tác vụ", "Record task history")),
            @fields
            task_manager { history }
        },
        About {
            category: Category::System, area: Area::Screen, icon: "k-lightbulb",
            name: || crate::t!("Giới thiệu", "About"),
            about: || crate::t!("Phiên bản, cập nhật, sao lưu và báo lỗi", "Version, updates, backup and bug reports"),
            parent: None, related: &[Tab::Privacy],
            anchor: || None,
            @fields
        },
    }
}

#[test]
fn each_reset_field_has_one_home() {
    let mut seen = std::collections::HashSet::new();
    for tab in Tab::ALL {
        for &field in tab.page().fields {
            assert!(seen.insert(field), "{tab:?} {field:?}");
        }
    }
    assert_eq!(seen.len(), 143);
}
