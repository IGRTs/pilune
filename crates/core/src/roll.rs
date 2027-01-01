//! Where a long list stands of which only the rows in view are built.

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Roll {
    pub at: f32,
    /// It goes there in a glide, so the rows on the way have to be there too.
    pub glide: bool,
}

/// What the user did to the list.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Do {
    /// By pixels and in a glide or not, down to this place at most.
    By { px: f32, glide: bool, max: f32 },
    To(f32),
}

/// The rows to build.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rows {
    pub start: usize,
    pub end: usize,
    pub total: usize,
    pub at: f32,
    pub glide: bool,
    pub row_h: f32,
}

impl Roll {
    pub fn on(&mut self, what: Do) {
        *self = match what {
            Do::By { px, glide, max } => Self { at: (self.at.min(max) + px).clamp(0.0, max.max(0.0)), glide },
            Do::To(at) => Self { at: at.max(0.0), glide: false },
        };
    }

    pub fn rows(&self, total: usize, row_h: f32, view_h: f32) -> Rows {
        let at = self.at.clamp(0.0, (total as f32 * row_h - view_h).max(0.0));
        // A glide starts one view away at most.
        let more = if self.glide { view_h } else { 0.0 };
        let start = (((at - more).max(0.0) / row_h) as usize).min(total);
        let end = (((at + view_h + more) / row_h).ceil() as usize).min(total);
        Rows { start, end, total, at, glide: self.glide, row_h }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_rows_in_view_or_on_the_way_are_built() {
        let mut roll = Roll::default();
        let seen = |roll: &Roll| { let r = roll.rows(500, 40.0, 200.0); (r.start, r.end, r.at) };
        assert_eq!(seen(&roll), (0, 5, 0.0));
        let max = 500.0 * 40.0 - 200.0;
        roll.on(Do::By { px: -80.0, glide: true, max });
        assert_eq!(roll.at, 0.0);
        roll.on(Do::To(2_010.0));
        assert_eq!(seen(&roll), (50, 56, 2_010.0));
        roll.on(Do::By { px: 80.0, glide: true, max });
        assert_eq!(seen(&roll), (47, 63, 2_090.0));
        roll.on(Do::By { px: 1e9, glide: false, max });
        assert_eq!(seen(&roll), (495, 500, max));
        // Fewer rows than before.
        assert_eq!(roll.rows(3, 40.0, 200.0), Rows { start: 0, end: 3, total: 3, at: 0.0, glide: false, row_h: 40.0 });
    }
}
