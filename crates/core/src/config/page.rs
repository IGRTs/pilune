//! Cùng một danh sách khoá dùng cho dấu thay đổi, đặt lại và hoàn tác.
//! Không đụng tới mật khẩu, tài khoản, tệp cá nhân hay quyền quản trị.
use super::{Config, table_mut};
use crate::settings::Tab;
use std::sync::{Arc, LazyLock, OnceLock};
use toml_edit::{DocumentMut, Item};

pub type Field = (&'static str, &'static str);

pub fn changed(tab: Tab, cfg: &Config) -> Vec<Field> {
    static DEFAULTS: LazyLock<Config> = LazyLock::new(Config::default);
    let mut fields = Vec::new();
    (tab.page().changes)(cfg, &DEFAULTS, &mut fields);
    fields
}

// Luồng ghi lấy giá trị trong lúc giữ khoá tệp. Chỉ giữ các khoá đã bỏ,
// không sao chép toàn bộ cấu hình hoặc ghi đè thay đổi mới khi hoàn tác.
type Backup = Vec<(Field, Item)>;

#[derive(Clone, Default)]
pub struct PageReset(Arc<OnceLock<Backup>>);

impl PartialEq for PageReset {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for PageReset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PageReset")
    }
}

impl PageReset {
    pub(super) fn apply(&self, doc: &mut DocumentMut, tab: Tab, undo: bool) -> Result<(), String> {
        if undo {
            let Some(backup) = self.0.get() else {
                return Err(crate::t!("Chưa có bản hoàn tác", "Nothing to undo").into());
            };
            for ((section, key), value) in backup {
                let table = table_mut(doc, section)?;
                if !table.contains_key(key) {
                    table.insert(key, value.clone());
                }
            }
        } else {
            let mut backup = Vec::new();
            for (section, key) in changed(tab, &super::parse(&doc.to_string())?) {
                if let Some(value) = table_mut(doc, section)?.remove(key) {
                    backup.push(((section, key), value));
                }
            }
            self.0
                .set(backup)
                .map_err(|_| crate::t!("Đã đặt lại", "Already reset"))?;
        }
        Ok(())
    }
}

#[test]
fn reset_and_undo_preserve_other_pages_and_newer_edits() {
    use super::{Edit, edit, parse};
    let src = "[music]\nlyrics = false # test\nmotion_cover = false\n[pill]\nnotice_seconds = 12\n";
    let backup = PageReset::default();
    let reset = edit(src, &Edit::Page(Tab::Music, backup.clone(), false)).unwrap();
    assert_eq!(parse(&reset).unwrap().music, Config::default().music);
    assert_eq!(parse(&reset).unwrap().pill.notice_seconds, 12);
    let edited = reset.replace("[music]", "[music]\nmotion_cover = true");
    let restored = edit(&edited, &Edit::Page(Tab::Music, backup, true)).unwrap();
    assert!(restored.contains("# test"));
    assert!(!parse(&restored).unwrap().music.lyrics);
    assert!(parse(&restored).unwrap().music.motion_cover);
}
