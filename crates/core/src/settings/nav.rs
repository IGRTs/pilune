//! Placement and reset ownership for the existing Settings destinations.
use super::Tab;
use crate::config::{Config, page::Field};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Category {
    Overview,
    Bar,
    Panel,
    Appearance,
    Notifications,
    Windows,
    Time,
    Files,
    Ai,
    Plugins,
    System,
}
impl Category {
    pub const ALL: [Self; 11] = [
        Self::Overview,
        Self::Bar,
        Self::Panel,
        Self::Appearance,
        Self::Notifications,
        Self::Windows,
        Self::Time,
        Self::Files,
        Self::Ai,
        Self::Plugins,
        Self::System,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Self::Overview => crate::t!("Tổng quan", "Overview"),
            Self::Bar => crate::t!("Thanh", "Bar"),
            Self::Panel => crate::t!("Pill và bảng chính", "Pill and panel"),
            Self::Appearance => crate::t!("Giao diện", "Appearance"),
            Self::Notifications => crate::t!("Thông báo và tập trung", "Notifications and focus"),
            Self::Windows => crate::t!("Start, cửa sổ và phím", "Start, windows and keys"),
            Self::Time => crate::t!("Lịch, giờ và thư", "Time, mail and weather"),
            Self::Files => crate::t!("Tệp và dọn máy", "Files and cleanup"),
            Self::Ai => crate::t!("AI và lập trình", "AI and coding"),
            Self::Plugins => crate::t!("Plugin và dịch vụ", "Plugins and services"),
            Self::System => crate::t!("Hệ thống", "System"),
        }
    }
    pub fn pages(self) -> impl Iterator<Item = Tab> {
        Tab::ALL_WITH_HELLO.into_iter().filter(move |tab| tab.page().category == self)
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
    Panel,
    Windows,
    None,
    Desktop,
}

pub struct Page {
    pub category: Category,
    pub area: Area,
    pub icon: &'static str,
    pub name: fn() -> &'static str,
    pub about: fn() -> &'static str,
    pub parent: Option<Tab>,
    pub related: &'static [usize],
    pub fields: &'static [Field],
    pub changes: fn(&Config, &Config, &mut Vec<Field>),
}

// Compare typed fields only. Private data and bookkeeping never enter page resets.
macro_rules! pages {
    ($($tab:ident { $($name:ident: $value:expr,)* @fields $($section:ident { $($key:ident),+ })* }),+ $(,)?) => {
        pub const ALL_WITH_HELLO: [Self; 36] = [$(Self::$tab),+];
        pub const ALL: [Self; 35] = {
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
        if self == Self::Hello { self.name().into() } else { format!("{} › {}", self.page().category.name(), self.name()) }
    }

    pages! {
        Hello {
            category: Category::Overview, area: Area::Screen, icon: "k-w-sunrise",
            name: || crate::t!("Tổng quan", "Overview"),
            about: || crate::t!("Chỉnh nhanh các mục hay dùng, bản đồ màn hình và hoàn tác thay đổi gần đây", "Quick access to common settings, screen map and recent changes"),
            parent: None, related: &[],
            @fields
        },
        Bar {
            category: Category::Bar, area: Area::Bar, icon: "k-apps-list",
            name: || crate::t!("Vị trí và tự ẩn", "Position and hiding"),
            about: || crate::t!("Vị trí, kích cỡ, tự ẩn, biểu tượng ứng dụng, tiện ích và khay hệ thống", "Position, size, hiding, app icons, widgets and system tray"),
            parent: None, related: &[181, 177, 58, 36],
            @fields
            bar { auto_hide, background_opacity, desktop_corner, double_click, fullscreen, gap, height, middle_click, position, reveal_delay, shadow, slide, wheel }
        },
        Apps {
            category: Category::Bar, area: Area::Bar, icon: "k-apps-list",
            name: || crate::t!("Ứng dụng trên thanh", "Apps on the bar"),
            about: || crate::t!("Vị trí, kích cỡ, tự ẩn, biểu tượng ứng dụng, tiện ích và khay hệ thống", "Position, size, hiding, app icons, widgets and system tray"),
            parent: None, related: &[184, 105, 89],
            @fields
            bar { icon_size, icon_spacing }
            dock { labels, magnify, middle_click_closes, previews, split_windows }
            apps { hidden, icons }
        },
        Widgets {
            category: Category::Bar, area: Area::Bar, icon: "k-apps-list",
            name: || crate::t!("Tiện ích trên thanh", "Bar widgets"),
            about: || crate::t!("Vị trí, kích cỡ, tự ẩn, biểu tượng ứng dụng, tiện ích và khay hệ thống", "Position, size, hiding, app icons, widgets and system tray"),
            parent: None, related: &[44, 172, 183],
            @fields
            bar { left, right }
            machine { show }
            quota { show }
        },
        Status {
            category: Category::Bar, area: Area::Bar, icon: "k-apps-list",
            name: || crate::t!("Khay và trạng thái", "Status and tray"),
            about: || crate::t!("Vị trí, kích cỡ, tự ẩn, biểu tượng ứng dụng, tiện ích và khay hệ thống", "Position, size, hiding, app icons, widgets and system tray"),
            parent: None, related: &[120, 121, 102],
            @fields
            bar { hidden_status }
            tray { hidden }
        },
        Pill {
            category: Category::Panel, area: Area::Pill, icon: "k-clock-alarm",
            name: || crate::t!("Dáng và cách mở", "Shape and opening"),
            about: || crate::t!("Pill hoặc Notch ở giữa mép màn hình, các ô trong bảng và nhạc", "Center pill or notch, panel tiles, music and lyrics"),
            parent: None, related: &[1, 73, 45, 99],
            @fields
            pill { edge, hide_after, open_by, reserve_space, shape, stay_for_music }
            clipboard { enabled }
        },
        Tiles {
            category: Category::Panel, area: Area::Panel, icon: "k-clock-alarm",
            name: || crate::t!("Các ô trong bảng", "Panel tiles"),
            about: || crate::t!("Pill hoặc Notch ở giữa mép màn hình, các ô trong bảng và nhạc", "Center pill or notch, panel tiles, music and lyrics"),
            parent: None, related: &[24, 172],
            @fields
            pill { lyrics_page_removed, pages, tiles }
        },
        Music {
            category: Category::Panel, area: Area::Pill, icon: "k-clock-alarm",
            name: || crate::t!("Nhạc và lời bài hát", "Music and lyrics"),
            about: || crate::t!("Pill hoặc Notch ở giữa mép màn hình, các ô trong bảng và nhạc", "Center pill or notch, panel tiles, music and lyrics"),
            parent: None, related: &[40, 43, 189],
            @fields
            music { album_background, cover_quality, lyrics, motion_cover }
        },
        Look {
            category: Category::Appearance, area: Area::Screen, icon: "k-paint-brush",
            name: || crate::t!("Chủ đề và màu sắc", "Theme and colors"),
            about: || crate::t!("Chủ đề, màu sắc, kính mờ, cỡ chữ, chuyển động và hình nền", "Themes, colors, frosted glass, text size, motion and wallpaper"),
            parent: None, related: &[58, 3, 71],
            @fields
            appearance { background_bottom, background_top, theme }
            color { accent, follow_app }
        },
        Glass {
            category: Category::Appearance, area: Area::Screen, icon: "k-paint-brush",
            name: || crate::t!("Kính mờ và khung", "Glass and borders"),
            about: || crate::t!("Chủ đề, màu sắc, kính mờ, cỡ chữ, chuyển động và hình nền", "Themes, colors, frosted glass, text size, motion and wallpaper"),
            parent: None, related: &[3, 11, 49],
            @fields
            appearance { corners, glass, glass_blur, glass_saturation, glass_tint, material, thin_border }
        },
        Text {
            category: Category::Appearance, area: Area::Screen, icon: "k-paint-brush",
            name: || crate::t!("Cỡ chữ và chuyển động", "Text and motion"),
            about: || crate::t!("Chủ đề, màu sắc, kính mờ, cỡ chữ, chuyển động và hình nền", "Themes, colors, frosted glass, text size, motion and wallpaper"),
            parent: None, related: &[175, 2, 14, 12],
            @fields
            appearance { font_weight, motion, motion_speed, size }
        },
        Walls {
            category: Category::Appearance, area: Area::Desktop, icon: "k-paint-brush",
            name: || crate::t!("Hình nền", "Wallpaper"),
            about: || crate::t!("Chủ đề, màu sắc, kính mờ, cỡ chữ, chuyển động và hình nền", "Themes, colors, frosted glass, text size, motion and wallpaper"),
            parent: None, related: &[49, 182],
            @fields
            wallpaper { folder }
        },
        Alerts {
            category: Category::Notifications, area: Area::Pill, icon: "f-alert",
            name: || crate::t!("Thông báo", "Notifications"),
            about: || crate::t!("Tin báo trên pill, chặn ứng dụng làm phiền và phiên tập trung", "Alerts on the pill, muted apps, focus blocking and screen time"),
            parent: None, related: &[185, 154, 159, 100],
            @fields
            pill { download_notices, hide_banners, ignored_apps, notice_seconds }
        },
        Focus {
            category: Category::Notifications, area: Area::Windows, icon: "f-alert",
            name: || crate::t!("Tập trung và thời gian dùng", "Focus and screen time"),
            about: || crate::t!("Tin báo trên pill, chặn ứng dụng làm phiền và phiên tập trung", "Alerts on the pill, muted apps, focus blocking and screen time"),
            parent: None, related: &[76, 44],
            @fields
            screen_time { enabled }
            coding_time { apps, enabled }
        },
        Start {
            category: Category::Windows, area: Area::Start, icon: "i-windows11",
            name: || crate::t!("Menu Start và tìm kiếm", "Start and search"),
            about: || crate::t!("Menu Start, chuyển cửa sổ Alt+Tab, phím tắt, chụp màn hình và Terminal", "Start menu, Alt+Tab switcher, shortcuts, screenshots and Terminal"),
            parent: None, related: &[98, 97, 115],
            @fields
            start { hidden, pinned_only, project_folders, search_engines, web_search, win_key }
        },
        Switch {
            category: Category::Windows, area: Area::Windows, icon: "i-windows11",
            name: || crate::t!("Chuyển cửa sổ (Alt+Tab)", "Window switcher (Alt+Tab)"),
            about: || crate::t!("Menu Start, chuyển cửa sổ Alt+Tab, phím tắt, chụp màn hình và Terminal", "Start menu, Alt+Tab switcher, shortcuts, screenshots and Terminal"),
            parent: None, related: &[19, 18],
            @fields
            start { alt_tab, alt_tab_delay, alt_tab_dim, alt_tab_hints, alt_tab_size, alt_tab_style, alt_tab_this_screen, alt_tab_titles }
        },
        Keys {
            category: Category::Windows, area: Area::None, icon: "i-windows11",
            name: || crate::t!("Phím tắt", "Keyboard shortcuts"),
            about: || crate::t!("Menu Start, chuyển cửa sổ Alt+Tab, phím tắt, chụp màn hình và Terminal", "Start menu, Alt+Tab switcher, shortcuts, screenshots and Terminal"),
            parent: None, related: &[83, 109, 113, 178],
            @fields
            keys { block_win_in_games, ctrl_shift_esc, volume, win_a, win_b, win_n, win_s, win_v, win_x }
        },
        Capture {
            category: Category::Windows, area: Area::Screen, icon: "i-windows11",
            name: || crate::t!("Chụp màn hình", "Screenshots"),
            about: || crate::t!("Menu Start, chuyển cửa sổ Alt+Tab, phím tắt, chụp màn hình và Terminal", "Start menu, Alt+Tab switcher, shortcuts, screenshots and Terminal"),
            parent: None, related: &[7, 42],
            @fields
            screenshot { auto_name, folder, print_screen, shortcut, tool }
        },
        Terminal {
            category: Category::Windows, area: Area::Windows, icon: "i-windows11",
            name: || crate::t!("Terminal nhanh", "Quick terminal"),
            about: || crate::t!("Menu Start, chuyển cửa sổ Alt+Tab, phím tắt, chụp màn hình và Terminal", "Start menu, Alt+Tab switcher, shortcuts, screenshots and Terminal"),
            parent: None, related: &[88, 169, 178],
            @fields
            terminal { admin, enabled, font, font_size, height, shell, shortcut }
            start { terminal }
        },
        Clock {
            category: Category::Time, area: Area::Bar, icon: "k-calendar",
            name: || crate::t!("Đồng hồ và giờ thế giới", "Clock and world time"),
            about: || crate::t!("Đồng hồ, lịch âm dương, nhắc họp, hòm thư và thời tiết", "Clock, lunar calendar, reminders, mail accounts and weather"),
            parent: None, related: &[32, 33, 127],
            @fields
            clock { date, pattern, seconds, twelve_hour, two_lines, weekday }
            world_clock { places }
        },
        Calendar {
            category: Category::Time, area: Area::Panel, icon: "k-calendar",
            name: || crate::t!("Lịch và nhắc hẹn", "Calendar and reminders"),
            about: || crate::t!("Đồng hồ, lịch âm dương, nhắc họp, hòm thư và thời tiết", "Clock, lunar calendar, reminders, mail accounts and weather"),
            parent: None, related: &[74, 186],
            @fields
            calendar { chime, early_reminder, final_reminder, lunar, week_start }
        },
        Mail {
            category: Category::Time, area: Area::Bar, icon: "k-calendar",
            name: || crate::t!("Hòm thư", "Mail"),
            about: || crate::t!("Đồng hồ, lịch âm dương, nhắc họp, hòm thư và thời tiết", "Clock, lunar calendar, reminders, mail accounts and weather"),
            parent: None, related: &[24, 186],
            @fields
        },
        Weather {
            category: Category::Time, area: Area::Panel, icon: "k-calendar",
            name: || crate::t!("Thời tiết và tin tức", "Weather and news"),
            about: || crate::t!("Đồng hồ, lịch âm dương, nhắc họp, hòm thư và thời tiết", "Clock, lunar calendar, reminders, mail accounts and weather"),
            parent: None, related: &[24, 44],
            @fields
            weather { latitude, longitude, place }
            news { sources }
        },
        Memory {
            category: Category::Files, area: Area::None, icon: "k-document-text",
            name: || crate::t!("Dọn rác và RAM", "Clean up PC and RAM"),
            about: || crate::t!("Dọn file rác, giải phóng RAM, tự sắp xếp thư mục và tải xuống", "Clean junk files, free up RAM, auto-sort folders and downloads"),
            parent: None, related: &[178, 179, 189],
            @fields
            cleanup { ignored, project_days }
            ram { auto, excluded, zones }
        },
        Sort {
            category: Category::Files, area: Area::Panel, icon: "k-document-text",
            name: || crate::t!("Sắp xếp file", "Sort files"),
            about: || crate::t!("Dọn file rác, giải phóng RAM, tự sắp xếp thư mục và tải xuống", "Clean junk files, free up RAM, auto-sort folders and downloads"),
            parent: None, related: &[154, 137],
            @fields
        },
        Downloads {
            category: Category::Files, area: Area::Pill, icon: "k-document-text",
            name: || crate::t!("Tải xuống", "Downloads"),
            about: || crate::t!("Dọn file rác, giải phóng RAM, tự sắp xếp thư mục và tải xuống", "Clean junk files, free up RAM, auto-sort folders and downloads"),
            parent: None, related: &[75, 150],
            @fields
            downloads { folder, use_hyperdownload }
        },
        Ai {
            category: Category::Ai, area: Area::Bar, icon: "k-bot-sparkle",
            name: || crate::t!("Hạn mức AI và agent", "AI usage and agents"),
            about: || crate::t!("Hạn mức công cụ AI, trò chuyện nhanh, GitHub, theo dõi server và cổng dev", "AI tool quotas, quick chat, GitHub, server checks and dev ports"),
            parent: None, related: &[26, 186],
            @fields
            quota { command_code, cursor }
            t3code { enabled }
        },
        Chat {
            category: Category::Ai, area: Area::Panel, icon: "k-bot-sparkle",
            name: || crate::t!("Hỏi AI", "Ask AI"),
            about: || crate::t!("Hạn mức công cụ AI, trò chuyện nhanh, GitHub, theo dõi server và cổng dev", "AI tool quotas, quick chat, GitHub, server checks and dev ports"),
            parent: None, related: &[186, 98],
            @fields
            chat { address, api, enabled, model, provider, shortcut }
        },
        Developer {
            category: Category::Ai, area: Area::Bar, icon: "k-bot-sparkle",
            name: || crate::t!("GitHub, server và lệnh dev", "GitHub, servers and dev tools"),
            about: || crate::t!("Hạn mức công cụ AI, trò chuyện nhanh, GitHub, theo dõi server và cổng dev", "AI tool quotas, quick chat, GitHub, server checks and dev ports"),
            parent: None, related: &[88, 81, 172],
            @fields
            github { enabled }
            sites { server }
            quick_commands { commands }
            dev_ports { extra }
        },
        Plugins {
            category: Category::Plugins, area: Area::Bar, icon: "k-puzzle-piece",
            name: || crate::t!("Plugin và dịch vụ", "Plugins and services"),
            about: || crate::t!("Gắn thêm dịch vụ web, bán hàng, tiền số và công cụ riêng lên thanh hoặc bảng", "Connect web, store, finance and custom plugins to the bar or panel"),
            parent: None, related: &[24, 44, 186],
            @fields
        },
        Language {
            category: Category::System, area: Area::Screen, icon: "k-settings",
            name: || crate::t!("Ngôn ngữ", "Language"),
            about: || crate::t!("Ngôn ngữ, khởi động cùng Windows, nhiều màn hình, riêng tư, sao lưu và cập nhật", "Language, Windows startup, displays, privacy, backup, reset and updates"),
            parent: None, related: &[27, 123, 65],
            @fields
            appearance { language }
        },
        Startup {
            category: Category::System, area: Area::Bar, icon: "k-settings",
            name: || crate::t!("Khởi động và Windows", "Startup and Windows"),
            about: || crate::t!("Ngôn ngữ, khởi động cùng Windows, nhiều màn hình, riêng tư, sao lưu và cập nhật", "Language, Windows startup, displays, privacy, backup, reset and updates"),
            parent: None, related: &[83, 104, 140],
            @fields
            ram { quiet_windows }
        },
        Displays {
            category: Category::System, area: Area::Bar, icon: "k-settings",
            name: || crate::t!("Màn hình", "Displays"),
            about: || crate::t!("Ngôn ngữ, khởi động cùng Windows, nhiều màn hình, riêng tư, sao lưu và cập nhật", "Language, Windows startup, displays, privacy, backup, reset and updates"),
            parent: None, related: &[1, 92, 70],
            @fields
            bar { apps_per_screen, hidden_clusters, hidden_screens, notices_on, other_screens }
        },
        Privacy {
            category: Category::System, area: Area::None, icon: "k-settings",
            name: || crate::t!("Riêng tư và dữ liệu", "Privacy and data"),
            about: || crate::t!("Ngôn ngữ, khởi động cùng Windows, nhiều màn hình, riêng tư, sao lưu và cập nhật", "Language, Windows startup, displays, privacy, backup, reset and updates"),
            parent: None, related: &[193, 157, 158, 80],
            @fields
            task_manager { history }
        },
        Backup {
            category: Category::System, area: Area::None, icon: "k-settings",
            name: || crate::t!("Sao lưu và đặt lại", "Backup and reset"),
            about: || crate::t!("Ngôn ngữ, khởi động cùng Windows, nhiều màn hình, riêng tư, sao lưu và cập nhật", "Language, Windows startup, displays, privacy, backup, reset and updates"),
            parent: None, related: &[57, 186],
            @fields
        },
        About {
            category: Category::System, area: Area::None, icon: "k-settings",
            name: || crate::t!("Cập nhật và giới thiệu", "Updates and about"),
            about: || crate::t!("Ngôn ngữ, khởi động cùng Windows, nhiều màn hình, riêng tư, sao lưu và cập nhật", "Language, Windows startup, displays, privacy, backup, reset and updates"),
            parent: None, related: &[176, 190, 193],
            @fields
            updates { auto }
        },
    }
}
