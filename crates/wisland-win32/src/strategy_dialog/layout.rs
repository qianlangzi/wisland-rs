use super::{Cycle, Hover, RECT, pt_in_rect};

pub(super) struct FormLayout {
    pub size: (i32, i32),
    scale: f32,
    pub header_h: i32,
    pub close_rect: RECT,
    pub kind_rects: [RECT; Cycle::ALL.len()],
    pub chip_rects: Vec<RECT>,
    pub field_rects: [RECT; 5],
    pub add_rect: RECT,
    pub list_card: RECT,
    pub cancel_rect: RECT,
    pub save_rect: RECT,
}

impl FormLayout {
    pub(super) fn new(scale: f32, chips: &[(String, String)]) -> Self {
        let s = |v: f32| (v * scale).round() as i32;
        let has_chips = !chips.is_empty();

        let win_w = s(580.0);
        let pad = s(22.0);
        let inner_w = win_w - pad * 2;
        let header_h = s(54.0);

        // Type pills (6 in a row)
        let kind_top = header_h + s(6.0);
        let kind_gap = s(6.0);
        let count = Cycle::ALL.len() as i32;
        let kind_w = (inner_w - kind_gap * (count - 1)) / count;
        let kind_h = s(28.0);
        let kind_rects = std::array::from_fn(|i| RECT {
            left: pad + (kind_w + kind_gap) * i as i32,
            top: kind_top,
            right: pad + (kind_w + kind_gap) * i as i32 + kind_w,
            bottom: kind_top + kind_h,
        });

        // Optional quick-pick chips row
        let mut y = kind_top + kind_h + s(12.0);
        let mut chip_rects = Vec::new();
        if has_chips {
            let chip_h = s(22.0);
            let mut cx = pad + s(64.0);
            for (code, _) in chips {
                let cw = s((code.len() as f32 * 7.8 + 18.0).clamp(58.0, 96.0));
                if cx + cw > win_w - pad {
                    break;
                }
                chip_rects.push(RECT {
                    left: cx,
                    top: y,
                    right: cx + cw,
                    bottom: y + chip_h,
                });
                cx += cw + s(6.0);
            }
            y += chip_h + s(10.0);
        }

        // Code and amount above the date, rate/units and optional limit.
        let col_gap = s(14.0);
        let col_w = (inner_w - col_gap) / 2;
        let field_h = s(34.0);
        let label_gap = s(20.0);
        let row_gap = s(12.0);

        let r1_top = y + label_gap;
        let r2_top = r1_top + field_h + row_gap + label_gap;
        let third = (inner_w - 2 * col_gap) / 3;
        let field_rects = [
            RECT {
                left: pad,
                top: r1_top,
                right: pad + col_w,
                bottom: r1_top + field_h,
            },
            RECT {
                left: pad + col_w + col_gap,
                top: r1_top,
                right: win_w - pad,
                bottom: r1_top + field_h,
            },
            RECT {
                left: pad,
                top: r2_top,
                right: pad + third,
                bottom: r2_top + field_h,
            },
            RECT {
                left: pad + third + col_gap,
                top: r2_top,
                right: pad + 2 * third + col_gap,
                bottom: r2_top + field_h,
            },
            RECT {
                left: win_w - pad - third,
                top: r2_top,
                right: win_w - pad,
                bottom: r2_top + field_h,
            },
        ];

        // Add button row
        let add_top = r2_top + field_h + s(12.0);
        let add_h = s(30.0);
        let add_w = s(112.0);
        let add_rect = RECT {
            left: win_w - pad - add_w,
            top: add_top,
            right: win_w - pad,
            bottom: add_top + add_h,
        };

        // List card
        let list_top = add_top + add_h + s(14.0);
        let list_h = s(182.0);
        let list_card = RECT {
            left: pad,
            top: list_top,
            right: win_w - pad,
            bottom: list_top + list_h,
        };

        // Footer
        let btn_h = s(32.0);
        let btn_gap = s(10.0);
        let save_w = s(102.0);
        let cancel_w = s(82.0);
        let win_h = list_top + list_h + s(72.0);
        let footer_y = win_h - s(16.0) - btn_h;
        let save_rect = RECT {
            left: win_w - pad - save_w,
            top: footer_y,
            right: win_w - pad,
            bottom: footer_y + btn_h,
        };
        let cancel_rect = RECT {
            left: save_rect.left - btn_gap - cancel_w,
            top: footer_y,
            right: save_rect.left - btn_gap,
            bottom: footer_y + btn_h,
        };
        let close_sz = s(28.0);
        let close_rect = RECT {
            left: win_w - s(16.0) - close_sz,
            top: (header_h - close_sz) / 2,
            right: win_w - s(16.0),
            bottom: (header_h + close_sz) / 2,
        };

        Self {
            size: (win_w, win_h),
            scale,
            header_h,
            close_rect,
            kind_rects,
            chip_rects,
            field_rects,
            add_rect,
            list_card,
            cancel_rect,
            save_rect,
        }
    }
    pub(super) fn s(&self, v: f32) -> i32 {
        (v * self.scale).round() as i32
    }

    pub(super) fn visible_rows(&self) -> usize {
        4
    }

    pub(super) fn row_rect(&self, slot: usize) -> RECT {
        let row_h = self.s(36.0);
        let top = self.list_card.top + self.s(30.0) + row_h * slot as i32;
        RECT {
            left: self.list_card.left + self.s(8.0),
            top,
            right: self.list_card.right - self.s(8.0),
            bottom: top + row_h - self.s(4.0),
        }
    }

    pub(super) fn del_rect(&self, row: RECT) -> RECT {
        RECT {
            left: row.right - self.s(46.0),
            top: row.top + self.s(4.0),
            right: row.right - self.s(6.0),
            bottom: row.bottom - self.s(4.0),
        }
    }

    pub(super) fn hit(&self, x: i32, y: i32, scroll: usize, len: usize) -> Hover {
        let mut next = Hover::None;
        if pt_in_rect(self.close_rect, x, y) {
            next = Hover::Close;
        } else if pt_in_rect(self.cancel_rect, x, y) {
            next = Hover::Cancel;
        } else if pt_in_rect(self.save_rect, x, y) {
            next = Hover::Save;
        } else if pt_in_rect(self.add_rect, x, y) {
            next = Hover::Add;
        } else if let Some((i, _)) = self
            .kind_rects
            .iter()
            .enumerate()
            .find(|(_, r)| pt_in_rect(**r, x, y))
        {
            next = Hover::Kind(i);
        } else if let Some((i, _)) = self
            .chip_rects
            .iter()
            .enumerate()
            .find(|(_, r)| pt_in_rect(**r, x, y))
        {
            next = Hover::Chip(i);
        } else {
            for slot in 0..self.visible_rows() {
                let idx = scroll + slot;
                if idx >= len {
                    break;
                }
                let rr = self.row_rect(slot);
                if pt_in_rect(self.del_rect(rr), x, y) {
                    next = Hover::Delete(idx);
                    break;
                } else if pt_in_rect(rr, x, y) {
                    next = Hover::Row(idx);
                    break;
                }
            }
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hit_targets_follow_dpi_suggestions_and_scroll() {
        let chips = [("sh600000".into(), "股票".into())];
        for scale in [1.0, 1.25, 1.5, 2.0, 2.5] {
            for items in [&chips[..], &[]] {
                let layout = FormLayout::new(scale, items);
                let hit =
                    |r: RECT| layout.hit((r.left + r.right) / 2, (r.top + r.bottom) / 2, 2, 5);
                assert!(hit(layout.save_rect) == Hover::Save);
                assert!(hit(layout.add_rect) == Hover::Add);
                assert!(hit(layout.kind_rects[3]) == Hover::Kind(3));
                if let Some(&chip) = layout.chip_rects.first() {
                    assert!(hit(chip) == Hover::Chip(0));
                }
                for i in 0..3 {
                    let row = layout.row_rect(i);
                    assert!(hit(row) == Hover::Row(i + 2));
                    assert!(hit(layout.del_rect(row)) == Hover::Delete(i + 2));
                }
                assert!(hit(layout.row_rect(3)) == Hover::None);
            }
        }
    }
}
