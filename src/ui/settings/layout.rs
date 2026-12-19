//! 字段宽度与网络页响应式排布；只移动 HWND，不重建或提交草稿。
use super::*;
use windows_sys::Win32::Graphics::Gdi::{
    DT_CALCRECT, DT_EDITCONTROL, DT_NOPREFIX, DT_WORDBREAK, DrawTextW, GetDC, HFONT, ReleaseDC,
    SelectObject,
};

pub(super) const FORM_WIDTH_DIP: i32 = 688;
pub(super) const FIELD_X: i32 = 136;
pub(super) const FIRST_ROW: i32 = 100;
pub(super) const ROW_STEP: i32 = 38;
pub(super) const ACTION_GAP: i32 = 16;
pub(super) const ACTION_HEIGHT: i32 = 32;
pub(super) const WRAPPED_ACTION_STEP: i32 = 44;
pub(super) const BUTTON_COLUMNS: [(i32, i32); 4] = [(24, 148), (188, 196), (400, 148), (564, 148)];
pub(super) const PORT_WIDTH: i32 = 64;
const PORT_HINT_WIDTH: i32 = 204;
const INLINE_HINT_MIN_DIP: i32 = 528;
const HINT_ROW_DIP: i32 = 28;

pub(super) const NETWORK_TWO_COLUMNS_DIP: i32 = 680;
pub(super) const NETWORK_ROW_DIP: i32 = 84;
pub(super) const NETWORK_HINT_Y: i32 = 56;
pub(super) const NETWORK_HINT_HEIGHT: i32 = 22;
const NETWORK_COLUMN_MAX_DIP: i32 = 400;

pub(super) fn form_width(width: i32, dpi: u32) -> (i32, i32) {
    let width = width.min(scale(FORM_WIDTH_DIP, dpi)).max(1);
    // Largest d such that floor((d * dpi + 48) / 96) <= width. Rounding
    // 1375 px to the nearest DIP at 200% would clip the last button.
    let dip = (i64::from(width) * 96 + 47) / i64::from(dpi.max(1));
    (width, dip as i32)
}

// winuser.h SS_NOPREFIX | SS_EDITCONTROL: keep literal '&' and wrap long path
// components with the same edit-style line breaking used for measurement.
pub(super) const NOTE_STYLE: u32 = 0x0080 | 0x2000;

pub(super) fn note_height(control: HWND, width: i32) -> i32 {
    // SAFETY: Only owner-thread STATICs. Finish all window messages before
    // selecting the borrowed font; restore it and release the DC on every path.
    unsafe {
        // Include room for an extended-length Windows path plus the explanatory text.
        let len = GetWindowTextLengthW(control).clamp(0, 32_768 + 256);
        let mut caption = vec![0; len as usize + 1];
        let count = GetWindowTextW(control, caption.as_mut_ptr(), len + 1);
        let font = SendMessageW(control, WM_GETFONT, 0, 0) as HFONT;
        if count == 0 || font.is_null() {
            return 0;
        }
        let dc = GetDC(control);
        if dc.is_null() {
            return 0;
        }
        let previous = SelectObject(dc, font);
        let mut bounds = RECT {
            right: width,
            ..Default::default()
        };
        if !previous.is_null() && previous as isize != -1 {
            DrawTextW(
                dc,
                caption.as_ptr(),
                count,
                &mut bounds,
                DT_CALCRECT | DT_WORDBREAK | DT_NOPREFIX | DT_EDITCONTROL,
            );
            SelectObject(dc, previous);
        }
        ReleaseDC(control, dc);
        bounds.bottom
    }
}

fn wrapped_column(index: usize, width_dip: i32) -> (i32, i32) {
    // Below 408 DIP, share the remaining space instead of clipping only column two.
    let width = ((width_dip - 16) / 2).clamp(1, 196);
    (24 + (index % 2) as i32 * (width + 16), width)
}

fn column_width(x: i32, w: i32, available: i32, dpi: u32) -> i32 {
    // Rounding the last column's X and width independently can leave a pixel gap.
    if (x, w) == BUTTON_COLUMNS[3] {
        available
    } else {
        scale(w, dpi).min(available)
    }
}

pub(super) fn network_columns(width_dip: i32) -> usize {
    if width_dip >= NETWORK_TWO_COLUMNS_DIP {
        2
    } else {
        1
    }
}
pub(super) fn network_actions_y(width_dip: i32) -> i32 {
    let rows = numeric::NETWORK.len().div_ceil(network_columns(width_dip));
    FIRST_ROW
        + (rows as i32 - 1) * NETWORK_ROW_DIP
        + NETWORK_HINT_Y
        + NETWORK_HINT_HEIGHT
        + ACTION_GAP
}

impl Settings {
    // Use the same wrapped rows to measure the document and to move its HWNDs.
    pub(super) fn form_row(
        &self,
        width_dip: i32,
        (control, x, y, w, h): (HWND, i32, i32, i32, i32),
    ) -> (i32, i32, i32, i32) {
        if width_dip >= FORM_WIDTH_DIP {
            return (x, y, w, h);
        }
        if width_dip < INLINE_HINT_MIN_DIP
            && [
                self.key,
                self.key_visibility,
                self.injection,
                self.base_labels[2],
                self.base_labels[3],
            ]
            .contains(&control)
        {
            return (x, y + HINT_ROW_DIP, w, h);
        }
        if control == self.login {
            return (24, y, FORM_WIDTH_DIP, h);
        }
        if control == self.login_status {
            return (24, y + ROW_STEP, w, h);
        }
        // SAFETY: Same-thread live child ID query only.
        let id = unsafe { GetDlgCtrlID(control) as u32 };
        if id == LOGIN_QUERY {
            return (24, y + ROW_STEP, w, h);
        }
        if let Some(index) = [ROLLBACK, EXPORT, IMPORT, RESTORE, DISCARD, 2038]
            .iter()
            .position(|candidate| *candidate == id)
        {
            // The query occupies one extra row, then the four file actions split in two.
            let extra = if index < 2 { 1 } else { 2 };
            let (x, w) = wrapped_column(index, width_dip);
            return (x, y + extra * ROW_STEP, w, h);
        }
        (x, y, w, h)
    }

    pub(super) fn row_geometry(
        &self,
        dpi: u32,
        width: i32,
        row: (HWND, i32, i32, i32, i32),
    ) -> (i32, i32, i32, i32) {
        let control = row.0;
        let (x, y, w, h) = self.form_row(self.layout_width.get(), row);
        let px = |dip| scale(dip, dpi);
        let available = |left: i32| (px(24) + width - left).max(1);
        let fixed = |left: i32| (left, px(y), column_width(x, w, available(left), dpi), px(h));
        let left = px(FIELD_X);
        // Budget for the longest rejection/clipboard message, not just “1–65535”.
        // The IP Edit gets 96..256 DIP over the supported 528..688 DIP range.
        let before_port = px(8) + px(32) + px(4);
        let inline_hint = self.layout_width.get() >= INLINE_HINT_MIN_DIP;
        let after_port = if inline_hint {
            px(8) + px(PORT_HINT_WIDTH)
        } else {
            0
        };
        let ip_width =
            px(256).min((available(left) - before_port - px(PORT_WIDTH) - after_port).max(1));
        if control == self.ip {
            return (left, px(y), ip_width, px(h));
        }
        if let Some(number) = self
            .numbers
            .iter()
            .find(|number| number.control == self.port)
        {
            let port_x = left + ip_width + before_port;
            if control == number.label {
                return fixed(left + ip_width + px(8));
            }
            if control == number.control {
                return fixed(port_x);
            }
            if control == number.hint {
                if !inline_hint {
                    return (left, px(y + 30), available(left), px(h));
                }
                return fixed(port_x + px(PORT_WIDTH) + px(8));
            }
        }
        let key_button_width = px(148).min(available(left) / 2);
        let key_button_x = left + available(left) - key_button_width;
        if control == self.key {
            return (left, px(y), (key_button_x - left - px(8)).max(1), px(h));
        }
        if control == self.key_visibility {
            return (key_button_x, px(y), key_button_width.max(1), px(h));
        }
        for (index, number) in self
            .numbers
            .iter()
            .filter(|n| n.spec.section == "network")
            .enumerate()
        {
            let columns = network_columns(self.layout_width.get());
            let column_width = ((width - px(24) * (columns as i32 - 1)) / columns as i32)
                .min(px(NETWORK_COLUMN_MAX_DIP))
                .max(1);
            let column = index % columns;
            let row = index / columns;
            let left = px(24) + column as i32 * (column_width + px(24));
            let top = px(FIRST_ROW + row as i32 * NETWORK_ROW_DIP);
            if control == number.label {
                return (left, top, column_width, px(22));
            }
            if control == number.control {
                return (left, top + px(24), px(148).min(column_width), px(30));
            }
            if control == number.hint {
                return (
                    left,
                    top + px(NETWORK_HINT_Y),
                    column_width,
                    px(NETWORK_HINT_HEIGHT),
                );
            }
        }
        fixed(px(x))
    }

    pub(super) fn action_geometry(
        &self,
        dpi: u32,
        width: i32,
        id: u32,
        y: i32,
    ) -> Option<(i32, i32, i32, i32)> {
        let index = [SAVE, START, STOP, LOAD]
            .iter()
            .position(|candidate| *candidate == id)?;
        let (x, y, w) = if self.layout_width.get() < FORM_WIDTH_DIP {
            let (x, w) = wrapped_column(index, self.layout_width.get());
            (x, y + (index / 2) as i32 * WRAPPED_ACTION_STEP, w)
        } else {
            let (x, w) = BUTTON_COLUMNS[index];
            (x, y, w)
        };
        let left = scale(x, dpi);
        let available = (scale(24, dpi) + width - left).max(1);
        Some((
            left,
            scale(y, dpi),
            column_width(x, w, available, dpi),
            scale(ACTION_HEIGHT, dpi),
        ))
    }

    pub(super) fn reorder_navigation(&self) {
        // The category is created last and storage controls precede network
        // controls in creation order. Explicit ordering keeps native Tab/Shift+Tab
        // aligned with the visible form, including the reveal button after Key.
        let mut order: Vec<_> = self.controls.iter().map(|&(handle, ..)| handle).collect();
        order.sort_by_key(|handle| {
            if *handle == self.category {
                return (0, 0, 0);
            }
            // SAFETY: Owner-thread live child ID query only.
            let id = unsafe { GetDlgCtrlID(*handle) as u32 };

            if matches!(id, SAVE | START | STOP | LOAD) {
                return (
                    2,
                    0,
                    match id {
                        SAVE => 0,
                        START => 1,
                        STOP => 2,
                        _ => 3,
                    },
                );
            }
            let labelled = self
                .numbers
                .iter()
                .find(|number| number.label == *handle)
                .map(|number| number.control)
                .or_else(|| {
                    self.field_rows
                        .iter()
                        .find(|(label, _)| *label == *handle)
                        .map(|(_, control)| *control)
                })
                .or_else(|| {
                    self.base_labels
                        .iter()
                        .position(|label| *label == *handle)
                        .map(|index| {
                            [
                                self.url,
                                self.ip,
                                self.key,
                                self.injection,
                                self.storage,
                                self.secrets,
                            ][index]
                        })
                });
            let anchor = if *handle == self.key_visibility {
                self.key
            } else {
                labelled.unwrap_or(*handle)
            };
            let row = self.controls.iter().find(|row| row.0 == anchor);
            let (x, y) = row.map_or((0, 0), |row| (row.1, row.2));
            (
                1,
                y,
                if *handle == self.key_visibility {
                    x + 1
                } else {
                    x - i32::from(labelled.is_some())
                },
            )
        });
        // SAFETY: Owned sibling controls; reorder only, no activation or geometry.
        unsafe {
            for handle in order {
                SetWindowPos(
                    handle,
                    HWND_BOTTOM,
                    0,
                    0,
                    0,
                    0,
                    SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOREDRAW,
                );
            }
        }
    }
}
