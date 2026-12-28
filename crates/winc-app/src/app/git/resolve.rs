//! 合并冲突窗口：预览逐段选择，应用时才保存并暂存结果。

use std::collections::HashSet;
use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};

use cpui_render::Rect;
use ropey::Rope;
use winc_editor::git::merge::{self, Conflict, Pick};
use winc_editor::git::{ConflictSide, Entry, Operation};
use winc_i18n::t;
use winit::window::{CursorIcon, ResizeDirection};

use super::changes::replace_lines;
use crate::app::input::context_menu::MenuCommand;
use crate::app::{App, Drag, Hover, NoticeKind, resize_cursor};

/// 窗口标题栏的高度（逻辑像素）。
const HEADER_H: f32 = 44.0;
const FRAME_EDGE: f32 = 6.0;
const MIN_W: f32 = 520.0;
const MIN_H: f32 = 380.0;
/// 右侧文件标题行的高度（逻辑像素）。
const RIGHT_HEADER_H: f32 = 40.0;
/// 三栏标题行的高度（逻辑像素）。
const PANE_HEADER_H: f32 = 28.0;
/// 底部操作栏的高度（逻辑像素）：两排按钮。
const FOOTER_H: f32 = 88.0;
/// 文件列表每一行的高度（逻辑像素）。
const FILE_ROW: f32 = 28.0;
/// 文件列表标题的高度（逻辑像素）。
const LIST_TITLE_H: f32 = 32.0;
/// 左侧文件列表的最大宽度（逻辑像素）。
const LIST_W: f32 = 220.0;
/// 底部按钮的固定宽度（逻辑像素）。
const MARK_W: f32 = 104.0;
const COMPLETE_W: f32 = 132.0;
const ABORT_W: f32 = 76.0;

/// 冲突文件在列表中的状态。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ResolveFileState {
    /// 文件仍有冲突标记。
    Unresolved,
    /// 二进制等没有文本冲突的文件：只能整份采用一侧。
    Unmarked,
    /// 冲突标记已清除，尚未标记为已解决（`git add`）。
    Ready,
    /// 已标记为已解决。
    Resolved,
}

pub(crate) struct ResolveFile {
    pub(crate) path: PathBuf,
    pub(crate) state: ResolveFileState,
    text: Option<ResolveFileText>,
}

pub(crate) struct ResolveLine {
    pub(crate) number: usize,
    pub(crate) text: String,
}

pub(crate) struct ResolveRow {
    pub(crate) lines: [Option<ResolveLine>; 3],
    pub(crate) conflict: Option<usize>,
}

pub(crate) struct ResolveFileText {
    source: String,
    pub(crate) conflicts: Vec<Conflict>,
    pub(crate) picks: Vec<Option<Pick>>,
    pub(crate) rows: Vec<ResolveRow>,
    pub(crate) ranges: Vec<Range<usize>>,
    pub(crate) error: Option<String>,
}

impl ResolveFileText {
    fn load(source: Result<String, String>) -> Self {
        let (source, error) = match source {
            Ok(source) => (source, None),
            Err(error) => (String::new(), Some(error)),
        };
        let conflicts = merge::find_conflicts(&Rope::from_str(&source));
        let mut text = Self {
            source,
            picks: vec![None; conflicts.len()],
            conflicts,
            rows: Vec::new(),
            ranges: Vec::new(),
            error,
        };
        text.build_rows();
        text
    }

    fn build_rows(&mut self) {
        self.rows.clear();
        self.ranges.clear();
        let rope = Rope::from_str(&self.source);
        let total =
            rope.len_lines() - usize::from(rope.line(rope.len_lines() - 1).len_chars() == 0);
        let mut numbers = [0; 3];
        let mut push_row = |rows: &mut Vec<ResolveRow>, indices: [Option<usize>; 3], conflict| {
            let lines = std::array::from_fn(|pane| {
                let index = indices[pane]?;
                numbers[pane] += 1;
                let line: String = rope.line(index).chunks().collect();
                Some(ResolveLine {
                    number: numbers[pane],
                    text: line.trim_end_matches(['\r', '\n']).replace('\t', "    "),
                })
            });
            rows.push(ResolveRow { lines, conflict });
        };
        let mut cursor = 0;
        for (index, conflict) in self.conflicts.iter().enumerate() {
            for line in cursor..conflict.start {
                push_row(&mut self.rows, [Some(line); 3], None);
            }
            let mut ours = conflict.ours();
            let mut theirs = conflict.theirs();
            let mut result: Vec<_> = match self.picks[index] {
                Some(Pick::Ours) => ours.clone().collect(),
                Some(Pick::Theirs) => theirs.clone().collect(),
                Some(Pick::Both) => ours.clone().chain(theirs.clone()).collect(),
                None => conflict
                    .base
                    .map_or_else(Vec::new, |base| (base + 1..conflict.middle).collect()),
            };
            let start = self.rows.len();
            let height = ours.len().max(theirs.len()).max(result.len()).max(1);
            for result_line in result
                .drain(..)
                .map(Some)
                .chain(std::iter::repeat(None))
                .take(height)
            {
                push_row(
                    &mut self.rows,
                    [ours.next(), result_line, theirs.next()],
                    Some(index),
                );
            }
            self.ranges.push(start..self.rows.len());
            cursor = conflict.end + 1;
        }
        for line in cursor..total {
            push_row(&mut self.rows, [Some(line); 3], None);
        }
    }

    fn has_picks(&self) -> bool {
        self.picks.iter().any(Option::is_some)
    }

    fn remaining(&self) -> usize {
        self.picks.iter().filter(|pick| pick.is_none()).count()
    }

    fn resolved_text(&self) -> Option<String> {
        if self.error.is_some() || self.remaining() != 0 {
            return None;
        }
        let rope = Rope::from_str(&self.source);
        let mut output = String::with_capacity(self.source.len());
        let mut cursor = 0;
        for (conflict, pick) in self.conflicts.iter().zip(&self.picks) {
            output.extend(
                rope.lines_at(cursor)
                    .take(conflict.start - cursor)
                    .flat_map(|line| line.chunks()),
            );
            output.push_str(&merge::resolution(&rope, conflict, (*pick)?));
            cursor = conflict.end + 1;
        }
        output.extend(rope.lines_at(cursor).flat_map(|line| line.chunks()));
        Some(output)
    }
}

pub(crate) struct ResolveDialog {
    pub(crate) root: PathBuf,
    pub(crate) files: Vec<ResolveFile>,
    pub(crate) selected: usize,
    pub(crate) conflict: usize,
    pub(crate) expanded: bool,
    frame: Option<Rect>,
    pub(crate) scroll: f32,
    pub(crate) scroll_x: [f32; 3],
    pub(crate) list_scroll: f32,
}

impl ResolveDialog {
    pub(crate) fn text(&self) -> Option<&ResolveFileText> {
        self.selected_file()?.text.as_ref()
    }

    pub(crate) fn remaining(&self) -> usize {
        self.text().map_or(0, ResolveFileText::remaining)
    }

    pub(crate) fn selected_file(&self) -> Option<&ResolveFile> {
        self.files.get(self.selected)
    }

    pub(crate) fn selected_state(&self) -> ResolveFileState {
        self.selected_file()
            .map_or(ResolveFileState::Resolved, |file| file.state)
    }

    pub(crate) fn all_resolved(&self) -> bool {
        self.files
            .iter()
            .all(|file| file.state == ResolveFileState::Resolved)
    }

    pub(crate) fn can_accept_whole(&self) -> bool {
        self.selected_state() != ResolveFileState::Resolved
    }

    pub(crate) fn can_pick_both(&self) -> bool {
        self.selected_state() == ResolveFileState::Unresolved
            && self
                .text()
                .is_some_and(|text| self.conflict < text.picks.len())
    }

    pub(crate) fn can_edit(&self) -> bool {
        self.text().is_some_and(|text| text.error.is_none())
            && self.selected_state() != ResolveFileState::Resolved
            && !self
                .files
                .iter()
                .any(|file| file.text.as_ref().is_some_and(ResolveFileText::has_picks))
    }

    pub(crate) fn can_apply(&self) -> bool {
        self.selected_state() != ResolveFileState::Resolved
            && self.text().is_some_and(|text| {
                text.error.is_none()
                    && text.remaining() == 0
                    && (text.has_picks() || self.selected_state() == ResolveFileState::Ready)
            })
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum ResolveGrab {
    Title,
    Edge(ResizeDirection),
}

impl ResolveGrab {
    fn cursor(self, dragging: bool) -> CursorIcon {
        match self {
            Self::Title if dragging => CursorIcon::Grabbing,
            Self::Title => CursorIcon::Grab,
            Self::Edge(edge) => resize_cursor(edge),
        }
    }

    fn adjust(self, rect: Rect, window: Rect, (dx, dy): (f32, f32)) -> Rect {
        use ResizeDirection::*;
        let rect = fit_panel(rect, window);
        let Self::Edge(edge) = self else {
            return fit_panel(Rect::new(rect.x + dx, rect.y + dy, rect.w, rect.h), window);
        };

        let (mut left, mut top, mut right, mut bottom) =
            (rect.x, rect.y, rect.right(), rect.bottom());
        let min_w = MIN_W.min(window.w);
        let min_h = MIN_H.min(window.h);
        match edge {
            NorthWest | West | SouthWest => {
                left = (left + dx).clamp(window.x, (right - min_w).max(window.x));
            }
            NorthEast | East | SouthEast => {
                right = (right + dx).clamp((left + min_w).min(window.right()), window.right());
            }
            North | South => {}
        }
        match edge {
            NorthWest | North | NorthEast => {
                top = (top + dy).clamp(window.y, (bottom - min_h).max(window.y));
            }
            SouthWest | South | SouthEast => {
                bottom = (bottom + dy).clamp((top + min_h).min(window.bottom()), window.bottom());
            }
            West | East => {}
        }
        Rect::new(left, top, right - left, bottom - top)
    }
}

fn fit_panel(rect: Rect, window: Rect) -> Rect {
    let w = rect.w.max(MIN_W).min(window.w);
    let h = rect.h.max(MIN_H).min(window.h);
    let x = rect.x.clamp(window.x, (window.right() - w).max(window.x));
    let y = rect.y.clamp(window.y, (window.bottom() - h).max(window.y));
    Rect::new(x, y, w, h)
}

/// 冲突解决窗口中各交互元素的位置。
pub(crate) struct ResolveLayout {
    pub(crate) panel: Rect,
    pub(crate) close: Rect,
    pub(crate) expand: Rect,
    /// 左侧文件列表一栏（含标题）。
    pub(crate) sidebar: Rect,
    pub(crate) list_title: Rect,
    /// 文件列表的行区域（可滚动，超出的行裁掉）。
    pub(crate) list: Rect,
    pub(crate) file_rows: Vec<Rect>,
    pub(crate) header: Rect,
    pub(crate) prev: Rect,
    pub(crate) next: Rect,
    pub(crate) left_header: Rect,
    pub(crate) middle_header: Rect,
    pub(crate) right_header: Rect,
    pub(crate) left_body: Rect,
    pub(crate) middle_body: Rect,
    pub(crate) right_body: Rect,
    pub(crate) footer: Rect,
    pub(crate) edit: Rect,
    pub(crate) cancel: Rect,
    pub(crate) accept_both: Rect,
    /// 底栏的整份采用左侧/右侧按钮。
    pub(crate) accept_all_left: Rect,
    pub(crate) accept_all_right: Rect,
    pub(crate) mark_resolved: Rect,
    pub(crate) complete: Rect,
    pub(crate) abort: Rect,
}

impl ResolveLayout {
    /// 按窗口大小和对话框状态计算各区域的位置。
    pub(crate) fn compute(window: Rect, dialog: &ResolveDialog) -> Self {
        let panel = if dialog.expanded {
            window
        } else if let Some(frame) = dialog.frame {
            fit_panel(frame, window)
        } else {
            let w = (window.w - 40.0)
                .clamp(MIN_W, 1600.0)
                .min(window.w.max(0.0));
            let h = (window.h - 56.0).clamp(MIN_H, 820.0).min(window.h.max(0.0));
            let x = window.x + ((window.w - w) / 2.0).round();
            let y = window.y + ((window.h - h) / 2.0).round();
            Rect::new(x, y, w, h)
        };

        let close = Rect::new(panel.right() - 42.0, panel.y + 8.0, 28.0, 28.0);
        let expand = Rect::new(close.x - 32.0, close.y, close.w, close.h);
        let body_y = panel.y + HEADER_H;
        let footer = Rect::new(panel.x, panel.bottom() - FOOTER_H, panel.w, FOOTER_H);
        let body_h = (footer.y - body_y).max(0.0);

        let list_w = (panel.w * 0.18).clamp(100.0, LIST_W).round();
        let sidebar = Rect::new(panel.x, body_y, list_w, body_h);
        let list_title = Rect::new(
            sidebar.x + 12.0,
            sidebar.y + 8.0,
            (sidebar.w - 24.0).max(0.0),
            20.0,
        );
        let list = Rect::new(
            sidebar.x,
            sidebar.y + LIST_TITLE_H,
            sidebar.w,
            (body_h - LIST_TITLE_H).max(0.0),
        );
        let max_list = (dialog.files.len() as f32 * FILE_ROW - list.h).max(0.0);
        let list_scroll = dialog.list_scroll.clamp(0.0, max_list);
        let file_rows = (0..dialog.files.len())
            .map(|i| {
                Rect::new(
                    list.x,
                    list.y + i as f32 * FILE_ROW - list_scroll,
                    list.w,
                    FILE_ROW,
                )
            })
            .collect();

        let right_x = panel.x + list_w + 1.0;
        let right_w = (panel.right() - right_x).max(0.0);
        let header = Rect::new(right_x, body_y, right_w, RIGHT_HEADER_H);
        let button = winc_theme::BUTTON_SMALL;
        let next = Rect::new(
            header.right() - 12.0 - button,
            header.y + (RIGHT_HEADER_H - button) / 2.0,
            button,
            button,
        );
        let prev = Rect::new(next.x - 4.0 - button, next.y, button, button);

        let panes_y = header.bottom();
        let panes_h = (footer.y - panes_y).max(0.0);
        let gap = 1.0;
        let pane_w = ((right_w - 2.0 * gap) / 3.0).floor().max(0.0);
        let left_pane = Rect::new(right_x, panes_y, pane_w, panes_h);
        let middle_pane = Rect::new(left_pane.right() + gap, panes_y, pane_w, panes_h);
        let right_pane = Rect::new(
            middle_pane.right() + gap,
            panes_y,
            (right_w - pane_w * 2.0 - gap * 2.0).max(0.0),
            panes_h,
        );
        let left_header = Rect::new(left_pane.x, panes_y, left_pane.w, PANE_HEADER_H);
        let middle_header = Rect::new(middle_pane.x, panes_y, middle_pane.w, PANE_HEADER_H);
        let right_header = Rect::new(right_pane.x, panes_y, right_pane.w, PANE_HEADER_H);
        let body_h_pane = (panes_h - PANE_HEADER_H).max(0.0);
        let body_y = panes_y + PANE_HEADER_H;
        let left_body = Rect::new(left_pane.x, body_y, left_pane.w, body_h_pane);
        let middle_body = Rect::new(middle_pane.x, body_y, middle_pane.w, body_h_pane);
        let right_body = Rect::new(right_pane.x, body_y, right_pane.w, body_h_pane);

        let control_h = winc_theme::SETTINGS_CONTROL_H;
        let compact = panel.w < 860.0;
        let row1_y = footer.y + 12.0;
        let row2_y = row1_y + control_h + 8.0;
        let margin = 16.0;
        let action_w = ((panel.w - 2.0 * margin - 16.0) / 3.0).clamp(0.0, 152.0);
        let accept_both = Rect::new(footer.x + margin, row1_y, action_w, control_h);
        let edit = Rect::new(accept_both.right() + 8.0, row1_y, action_w, control_h);
        let cancel = Rect::new(
            footer.right() - margin - action_w,
            row1_y,
            action_w,
            control_h,
        );

        let ideal_abort = if compact { 60.0 } else { ABORT_W };
        let ideal_all = if compact { 100.0 } else { 132.0 };
        let ideal_mark = if compact { 112.0 } else { MARK_W };
        let ideal_complete = if compact { 104.0 } else { COMPLETE_W };
        let gap2 = if compact { 4.0 } else { 6.0 };
        // 窄窗口按比例收缩第二排按钮，避免「全部采用」与「标记/完成」互相覆盖。
        let inner = (panel.w - 2.0 * margin).max(0.0);
        let ideal_buttons = ideal_abort + 2.0 * ideal_all + ideal_mark + ideal_complete;
        let scale = ((inner - 4.0 * gap2) / ideal_buttons.max(1.0)).clamp(0.0, 1.0);
        let abort_w = ideal_abort * scale;
        let all_w = ideal_all * scale;
        let mark_w = ideal_mark * scale;
        let complete_w = ideal_complete * scale;
        let abort = Rect::new(footer.x + margin, row2_y, abort_w, control_h);
        let accept_all_left = Rect::new(abort.right() + gap2, row2_y, all_w, control_h);
        let accept_all_right = Rect::new(accept_all_left.right() + gap2, row2_y, all_w, control_h);
        let complete = Rect::new(
            footer.right() - margin - complete_w,
            row2_y,
            complete_w,
            control_h,
        );
        let mark_resolved = Rect::new(complete.x - gap2 - mark_w, row2_y, mark_w, control_h);

        Self {
            panel,
            close,
            expand,
            sidebar,
            list_title,
            list,
            file_rows,
            header,
            prev,
            next,
            left_header,
            middle_header,
            right_header,
            left_body,
            middle_body,
            right_body,
            footer,
            edit,
            cancel,
            accept_both,
            accept_all_left,
            accept_all_right,
            mark_resolved,
            complete,
            abort,
        }
    }

    fn grab_at(&self, dialog: &ResolveDialog, x: f32, y: f32) -> Option<ResolveGrab> {
        if dialog.expanded {
            return None;
        }
        if let Some(edge) = winc_layout::resize_direction(self.panel, FRAME_EDGE, x, y) {
            return Some(ResolveGrab::Edge(edge));
        }
        (self.panel.contains(x, y)
            && y < self.panel.y + HEADER_H
            && !self.close.contains(x, y)
            && !self.expand.contains(x, y))
        .then_some(ResolveGrab::Title)
    }

    pub(crate) fn bodies(&self) -> [Rect; 3] {
        [self.left_body, self.middle_body, self.right_body]
    }

    pub(crate) fn pick_button(
        &self,
        dialog: &ResolveDialog,
        index: usize,
        pick: Pick,
        lh: f32,
    ) -> Option<Rect> {
        let range = dialog.text()?.ranges.get(index)?;
        let body = if pick == Pick::Ours {
            self.left_body
        } else {
            self.right_body
        };
        let scroll = self.scroll_top(dialog, lh);
        let top = body.y + range.start as f32 * lh - scroll;
        let bottom = body.y + range.end as f32 * lh - scroll;
        let y = top.max(body.y);
        let x = if pick == Pick::Ours {
            body.right() - 24.0
        } else {
            body.x
        };
        (y + lh <= bottom.min(body.bottom()) && body.w >= 72.0).then(|| Rect::new(x, y, 24.0, lh))
    }

    fn pick_at(&self, dialog: &ResolveDialog, lh: f32, x: f32, y: f32) -> Option<(usize, Pick)> {
        let pick = if self.left_body.contains(x, y) {
            Pick::Ours
        } else if self.right_body.contains(x, y) {
            Pick::Theirs
        } else {
            return None;
        };
        if dialog.selected_state() == ResolveFileState::Unmarked {
            return None;
        }
        let row = ((y - self.left_body.y + self.scroll_top(dialog, lh)) / lh) as usize;
        let index = dialog.text()?.rows.get(row)?.conflict?;
        self.pick_button(dialog, index, pick, lh)?
            .contains(x, y)
            .then_some((index, pick))
    }

    /// 三栏文字区的最大竖直滚动偏移（逻辑像素）。
    pub(crate) fn max_scroll(&self, dialog: &ResolveDialog, line_height: f32) -> f32 {
        let lines = dialog.text().map_or(0, |text| text.rows.len());
        (lines as f32 * line_height - self.left_body.h).max(0.0)
    }

    pub(crate) fn scroll_top(&self, dialog: &ResolveDialog, line_height: f32) -> f32 {
        dialog.scroll.min(self.max_scroll(dialog, line_height))
    }

    /// 左侧文件列表的最大滚动偏移（逻辑像素）。
    pub(crate) fn max_list_scroll(&self, dialog: &ResolveDialog) -> f32 {
        (dialog.files.len() as f32 * FILE_ROW - self.list.h).max(0.0)
    }
}

impl App {
    /// 打开冲突解决窗口，列出仓库 `root` 中的冲突文件 `conflicted`。
    pub(in crate::app) fn open_resolve_dialog(&mut self, root: PathBuf, conflicted: Vec<PathBuf>) {
        let mut paths = conflicted;
        paths.sort();
        paths.dedup();
        if paths.is_empty() {
            return;
        }
        let (unresolved, unmarked) = match self.git.status.as_ref() {
            Some(status) => (
                status.unresolved.iter().cloned().collect::<HashSet<_>>(),
                status.unmarked.clone(),
            ),
            None => (HashSet::new(), HashSet::new()),
        };
        let files = (paths.into_iter())
            .map(|path| {
                let state = if unmarked.contains(&path) {
                    ResolveFileState::Unmarked
                } else if unresolved.contains(&path) {
                    ResolveFileState::Unresolved
                } else {
                    ResolveFileState::Ready
                };
                ResolveFile {
                    path,
                    state,
                    text: None,
                }
            })
            .collect();
        self.overlays.resolve_dialog = Some(ResolveDialog {
            root,
            files,
            selected: 0,
            conflict: 0,
            expanded: false,
            frame: None,
            scroll: 0.0,
            scroll_x: [0.0; 3],
            list_scroll: 0.0,
        });
        self.resolve_reload();
        self.resolve_scroll_to_conflict();
        self.set_hover(Hover::None);
        self.request_redraw();
    }

    /// 从当前仓库状态打开冲突解决窗口；没有冲突文件时什么也不做。
    pub(in crate::app) fn open_resolve_dialog_from_status(&mut self) {
        let Some(root) = self.git.root.clone() else {
            return;
        };
        let conflicted: Vec<PathBuf> = match self.git.status.as_ref() {
            Some(status) => (status.entries.iter())
                .filter(|entry| entry.conflicted())
                .map(|entry| entry.path.clone())
                .collect(),
            None => return,
        };
        if conflicted.is_empty() {
            return;
        }
        self.git.resolve_dismissed = None;
        self.open_resolve_dialog(root, conflicted);
    }

    /// 关闭冲突解决窗口；冲突仍在时本次操作期间不再自动弹出。
    pub(in crate::app) fn close_resolve_dialog(&mut self) {
        let Some(dialog) = self.overlays.resolve_dialog.take() else {
            return;
        };
        let conflicted = self
            .git
            .status
            .as_ref()
            .is_some_and(|status| status.entries.iter().any(Entry::conflicted));
        if conflicted {
            self.git.resolve_dismissed = Some(dialog.root);
        }
        self.end_resolve_drag();
        self.set_hover(Hover::None);
        self.request_redraw();
    }

    /// 收到新的仓库状态后更新冲突解决窗口：必要时自动打开，同步文件状态并重新读取选中文件。
    pub(in crate::app) fn resolve_sync(&mut self) {
        let Some(root) = self.git.root.clone() else {
            self.overlays.resolve_dialog = None;
            return;
        };
        let Some(status) = self.git.status.as_ref() else {
            self.overlays.resolve_dialog = None;
            return;
        };
        let conflicted: Vec<PathBuf> = (status.entries.iter())
            .filter(|entry| entry.conflicted())
            .map(|entry| entry.path.clone())
            .collect();
        let operation = status.operation;
        let unresolved: HashSet<PathBuf> = status.unresolved.iter().cloned().collect();
        let unmarked = status.unmarked.clone();
        if conflicted.is_empty() {
            self.git.resolve_dismissed = None;
        }
        if self.overlays.resolve_dialog.is_none() {
            if operation.is_some()
                && !conflicted.is_empty()
                && self.git.resolve_dismissed.as_deref() != Some(root.as_path())
            {
                self.open_resolve_dialog(root, conflicted);
            }
            return;
        }
        let wrong_root = self
            .overlays
            .resolve_dialog
            .as_ref()
            .is_some_and(|dialog| dialog.root != root);
        if wrong_root || (operation.is_none() && conflicted.is_empty()) {
            self.overlays.resolve_dialog = None;
            self.request_redraw();
            return;
        }
        let conflicted_set: HashSet<PathBuf> = conflicted.iter().cloned().collect();
        if let Some(dialog) = self.overlays.resolve_dialog.as_mut() {
            let previous = dialog.selected_state();
            for file in &mut dialog.files {
                file.state = if !conflicted_set.contains(&file.path) {
                    file.text = None;
                    ResolveFileState::Resolved
                } else if unmarked.contains(&file.path) {
                    ResolveFileState::Unmarked
                } else if unresolved.contains(&file.path) {
                    ResolveFileState::Unresolved
                } else {
                    ResolveFileState::Ready
                };
            }
            for path in &conflicted {
                if !dialog.files.iter().any(|file| &file.path == path) {
                    let state = if unmarked.contains(path) {
                        ResolveFileState::Unmarked
                    } else if unresolved.contains(path) {
                        ResolveFileState::Unresolved
                    } else {
                        ResolveFileState::Ready
                    };
                    dialog.files.push(ResolveFile {
                        path: path.clone(),
                        state,
                        text: None,
                    });
                }
            }
            if previous != ResolveFileState::Resolved
                && dialog.selected_state() == ResolveFileState::Resolved
                && let Some(next) = (dialog.selected + 1..dialog.files.len())
                    .chain(0..dialog.selected)
                    .find(|&i| dialog.files[i].state != ResolveFileState::Resolved)
            {
                self.resolve_select(next);
                return;
            }
        }
        self.resolve_reload();
        self.request_redraw();
    }

    /// 重新读取选中文件的内容并限制冲突下标与滚动位置。
    fn resolve_reload(&mut self) {
        let Some(file) = self
            .overlays
            .resolve_dialog
            .as_ref()
            .and_then(ResolveDialog::selected_file)
        else {
            return;
        };
        if matches!(
            file.state,
            ResolveFileState::Resolved | ResolveFileState::Unmarked
        ) || file.text.as_ref().is_some_and(ResolveFileText::has_picks)
        {
            return;
        }
        let loaded = ResolveFileText::load(self.resolve_source_text(&file.path));
        let dialog = self.overlays.resolve_dialog.as_mut().unwrap();
        let file = &mut dialog.files[dialog.selected];
        if loaded.error.is_none() {
            file.state = if loaded.conflicts.is_empty() {
                ResolveFileState::Ready
            } else {
                ResolveFileState::Unresolved
            };
        }
        dialog.conflict = dialog
            .conflict
            .min(loaded.conflicts.len().saturating_sub(1));
        file.text = Some(loaded);
        let layout = ResolveLayout::compute(self.layout.window, dialog);
        dialog.scroll = dialog
            .scroll
            .min(layout.max_scroll(dialog, self.fonts.line_height));
    }

    /// 读取文件 `path` 当前显示的文字：在编辑器中打开时取文档内容，否则读取磁盘。
    fn resolve_source_text(&self, path: &Path) -> Result<String, String> {
        if let Some(doc) = self.open_doc_at(path)
            && doc.shows_text()
            && let Some(rope) = doc.text().rope()
        {
            return Ok(rope.to_string());
        }
        let bytes = winc_backend::fs::read(path).map_err(|error| error.to_string())?;
        String::from_utf8(bytes).map_err(|_| {
            t!("git-merge-not-utf8", name = winc_editor::display_name(path)).to_owned()
        })
    }

    /// 选中列表中的第 `index` 个文件。
    fn resolve_select(&mut self, index: usize) {
        let Some(dialog) = self.overlays.resolve_dialog.as_mut() else {
            return;
        };
        if index >= dialog.files.len() || index == dialog.selected {
            return;
        }
        dialog.selected = index;
        dialog.conflict = 0;
        dialog.scroll = 0.0;
        dialog.scroll_x = [0.0; 3];
        self.resolve_reload();
        self.resolve_scroll_to_conflict();
        self.request_redraw();
    }

    /// 在文件列表中向上或向下移动选中项。
    fn resolve_step_file(&mut self, delta: isize) {
        let Some(dialog) = self.overlays.resolve_dialog.as_ref() else {
            return;
        };
        let len = dialog.files.len();
        if len == 0 {
            return;
        }
        let next = (dialog.selected as isize + delta).clamp(0, len as isize - 1) as usize;
        self.resolve_select(next);
    }

    /// 跳到当前文件里的上一处或下一处冲突；当前文件没有更多冲突时切到相邻的冲突文件。
    fn resolve_step_conflict(&mut self, delta: isize) {
        let Some(dialog) = self.overlays.resolve_dialog.as_ref() else {
            return;
        };
        if let Some(text) = dialog.text() {
            let current = dialog.conflict;
            let next = if delta > 0 {
                (current + 1..text.picks.len()).find(|&i| text.picks[i].is_none())
            } else {
                (0..current).rev().find(|&i| text.picks[i].is_none())
            };
            if let Some(next) = next {
                self.overlays.resolve_dialog.as_mut().unwrap().conflict = next;
                self.resolve_scroll_to_conflict();
                self.request_redraw();
                return;
            }
        }
        let files = dialog.files.len() as isize;
        for step in 1..files {
            let index = (dialog.selected as isize + delta * step).rem_euclid(files) as usize;
            let file = &dialog.files[index];
            if file.state == ResolveFileState::Unresolved
                && file.text.as_ref().is_none_or(|text| text.remaining() > 0)
            {
                self.resolve_select(index);
                let dialog = self.overlays.resolve_dialog.as_mut().unwrap();
                if let Some(text) = dialog.text() {
                    let mut unresolved = text
                        .picks
                        .iter()
                        .enumerate()
                        .filter(|(_, pick)| pick.is_none());
                    let next = if delta > 0 {
                        unresolved.next()
                    } else {
                        unresolved.next_back()
                    };
                    if let Some((index, _)) = next {
                        dialog.conflict = index;
                    }
                }
                self.resolve_scroll_to_conflict();
                return;
            }
        }
        self.flash(if delta > 0 {
            t!("git-merge-no-next")
        } else {
            t!("git-merge-no-previous")
        });
    }

    /// 把三栏文字区滚动到当前冲突附近。
    fn resolve_scroll_to_conflict(&mut self) {
        let window = self.layout.window;
        let line_height = self.fonts.line_height;
        let Some(dialog) = self.overlays.resolve_dialog.as_mut() else {
            return;
        };
        let layout = ResolveLayout::compute(window, dialog);
        let Some(range) = dialog
            .text()
            .and_then(|text| text.ranges.get(dialog.conflict))
        else {
            return;
        };
        let max = layout.max_scroll(dialog, line_height);
        let want = range.start as f32 * line_height - layout.left_body.h * 0.3;
        dialog.scroll = want.clamp(0.0, max);
    }

    /// 返回文件 `path` 在编辑器中的文档下标。
    fn resolve_doc_index(&self, path: &Path) -> Option<usize> {
        let doc = self.open_doc_at(path)?;
        self.editor.index_of(doc.id)
    }

    /// 写出选中文件的完整文字：打开的文档按一步可撤销的编辑更新并保存，否则写到磁盘。
    fn resolve_write_text(&mut self, path: &Path, text: String) -> bool {
        if let Some(doc_index) = self.resolve_doc_index(path) {
            let lines = self.editor.documents[doc_index]
                .text()
                .rope()
                .map_or(0, |rope| rope.len_lines());
            let doc = &mut self.editor.documents[doc_index];
            if let Err(reason) = replace_lines(doc, 0..lines, text) {
                self.flash(reason);
                return false;
            }
            let id = self.editor.documents[doc_index].id;
            // 原样写出：不整理行尾空白等，保持解决结果与选择一致。
            return self.write_document_as(id, None, true, false, true);
        }
        let options = winc_backend::fs::SaveOptions {
            in_memory: true,
            ..Default::default()
        };
        let write = |writer: &mut dyn Write| writer.write_all(text.as_bytes());
        if let Err(error) = winc_backend::fs::save(path, &options, write) {
            self.notify(
                NoticeKind::Error,
                t!(
                    "git-resolve-write-failed",
                    name = winc_editor::display_name(path),
                    error = error.to_string()
                ),
            );
            return false;
        }
        true
    }

    fn resolve_pick(&mut self, index: usize, pick: Pick) {
        let dialog = self.overlays.resolve_dialog.as_mut().unwrap();
        let Some(text) = dialog.files[dialog.selected].text.as_mut() else {
            return;
        };
        let Some(choice) = text.picks.get_mut(index) else {
            return;
        };
        let cleared = *choice == Some(pick);
        *choice = (!cleared).then_some(pick);
        dialog.conflict = index;
        if !cleared {
            dialog.conflict = (index + 1..text.picks.len())
                .chain(0..index)
                .find(|&i| text.picks[i].is_none())
                .unwrap_or(index);
        }
        text.build_rows();
        let layout = ResolveLayout::compute(self.layout.window, dialog);
        dialog.scroll = dialog
            .scroll
            .min(layout.max_scroll(dialog, self.fonts.line_height));
        if dialog.conflict != index {
            self.resolve_scroll_to_conflict();
        }
        self.request_redraw();
    }

    fn resolve_edit(&mut self) {
        let Some(dialog) = self
            .overlays
            .resolve_dialog
            .as_ref()
            .filter(|dialog| dialog.can_edit())
        else {
            return;
        };
        let Some(path) = dialog.selected_file().map(|file| file.path.clone()) else {
            return;
        };
        let conflict = dialog.conflict;
        self.close_resolve_dialog();
        self.open_path_then(&path, move |app| {
            if !app.merge_panes_shown() {
                app.press_merge(super::merge::MergeTarget::ThreePane);
            }
            app.press_merge(super::merge::MergeTarget::EditConflict(conflict));
        });
    }

    /// 把选中的无文本冲突文件整份采用 `side` 一侧并标记为已解决。
    fn resolve_accept_whole(&mut self, side: ConflictSide) {
        let Some((root, path)) = self.overlays.resolve_dialog.as_ref().and_then(|dialog| {
            dialog
                .selected_file()
                .map(|file| (dialog.root.clone(), file.path.clone()))
        }) else {
            return;
        };
        self.confirm_resolve_conflicts(root, vec![path], side);
    }

    fn resolve_apply(&mut self) {
        let Some(dialog) = self
            .overlays
            .resolve_dialog
            .as_ref()
            .filter(|dialog| dialog.can_apply())
        else {
            return;
        };
        if self.git.branch.running.is_some() {
            self.flash(t!("git-op-busy"));
            return;
        }
        let root = dialog.root.clone();
        let file = &dialog.files[dialog.selected];
        let path = file.path.clone();
        if !self.all_commit_paths_conflicted(&root, std::slice::from_ref(&path)) {
            return;
        }
        let text = file.text.as_ref().unwrap();
        if text.has_picks() {
            let Some(result) = text.resolved_text() else {
                return;
            };
            if !merge::find_conflicts(&Rope::from_str(&result)).is_empty() {
                self.flash(t!("git-merge-unresolved-left"));
                return;
            }
            match self.resolve_source_text(&path) {
                Ok(current) if current == text.source || current == result => {}
                Ok(_) => {
                    self.flash(t!("git-resolve-source-changed"));
                    return;
                }
                Err(error) => {
                    self.notify(NoticeKind::Error, error);
                    return;
                }
            }
            if !self.resolve_write_text(&path, result) {
                return;
            }
            if let Some(dialog) = self.overlays.resolve_dialog.as_mut() {
                dialog.files[dialog.selected].text = None;
            }
            self.resolve_reload();
        }
        self.mark_conflicts_resolved(root, vec![path]);
        self.request_redraw();
    }

    /// 所有冲突解决后完成当前操作：合并提交，或继续变基、拣选、还原。
    fn resolve_complete(&mut self) {
        let Some(status) = self.git.status.as_ref() else {
            return;
        };
        let conflicted = (status.entries.iter())
            .filter(|entry| entry.conflicted())
            .count();
        if conflicted > 0 {
            self.flash(t!("git-commit-unresolved-conflicts", count = conflicted));
            return;
        }
        match status.operation {
            Some(Operation::Merge) => {
                if self.git.commit.message_unwritten() {
                    // 还没有提交信息：收起窗口，到提交视图里写好信息再提交。
                    self.overlays.resolve_dialog = None;
                    self.show_commit();
                } else {
                    self.git_commit();
                }
            }
            Some(_) => self.run_branch_command(MenuCommand::GitContinue),
            None => {}
        }
    }

    pub(in crate::app) fn resolve_dialog_cursor(&self, x: f32, y: f32) -> CursorIcon {
        if let Drag::ResolveDialog { grab, .. } = self.pointer.drag {
            return grab.cursor(true);
        }
        let Some(dialog) = self.overlays.resolve_dialog.as_ref() else {
            return CursorIcon::Default;
        };
        let layout = ResolveLayout::compute(self.layout.window, dialog);
        if let Some(grab) = layout.grab_at(dialog, x, y) {
            return grab.cursor(false);
        }
        let button = layout.close.contains(x, y)
            || layout.expand.contains(x, y)
            || layout.cancel.contains(x, y)
            || (layout.list.contains(x, y)
                && layout.file_rows.iter().any(|row| row.contains(x, y)))
            || layout.prev.contains(x, y)
            || layout.next.contains(x, y)
            || layout
                .pick_at(dialog, self.fonts.line_height, x, y)
                .is_some()
            || (dialog.can_edit() && layout.edit.contains(x, y))
            || (dialog.can_pick_both() && layout.accept_both.contains(x, y))
            || (self.git.branch.running.is_none()
                && ((dialog.can_accept_whole()
                    && (layout.accept_all_left.contains(x, y)
                        || layout.accept_all_right.contains(x, y)))
                    || (dialog.can_apply() && layout.mark_resolved.contains(x, y))
                    || (dialog.all_resolved() && layout.complete.contains(x, y))
                    || (self
                        .git
                        .status
                        .as_ref()
                        .is_some_and(|status| status.operation.is_some())
                        && layout.abort.contains(x, y))));
        if button {
            CursorIcon::Pointer
        } else {
            CursorIcon::Default
        }
    }

    pub(in crate::app) fn press_resolve_dialog(&mut self, x: f32, y: f32) {
        let Some(dialog) = self.overlays.resolve_dialog.as_ref() else {
            return;
        };
        let layout = ResolveLayout::compute(self.layout.window, dialog);
        let at = |rect: Rect| rect.contains(x, y);
        if at(layout.close) || at(layout.cancel) {
            self.close_resolve_dialog();
        } else if at(layout.expand) {
            self.toggle_resolve_size();
        } else if let Some(grab) = layout.grab_at(dialog, x, y) {
            self.pointer.drag = Drag::ResolveDialog {
                grab,
                from: (x, y),
                rect: layout.panel,
            };
            self.update_cursor_icon();
        } else if at(layout.list)
            && let Some(index) = layout.file_rows.iter().position(|row| at(*row))
        {
            self.resolve_select(index);
        } else if at(layout.prev) {
            self.resolve_step_conflict(-1);
        } else if at(layout.next) {
            self.resolve_step_conflict(1);
        } else if let Some((index, pick)) = layout.pick_at(dialog, self.fonts.line_height, x, y) {
            self.resolve_pick(index, pick);
        } else if at(layout.edit) && dialog.can_edit() {
            self.resolve_edit();
        } else if at(layout.accept_both) && dialog.can_pick_both() {
            self.resolve_pick(dialog.conflict, Pick::Both);
        } else if at(layout.middle_body) {
            let lh = self.fonts.line_height;
            let row = ((y - layout.middle_body.y + layout.scroll_top(dialog, lh)) / lh) as usize;
            if let Some(index) = dialog
                .text()
                .and_then(|text| text.rows.get(row))
                .and_then(|row| row.conflict)
            {
                self.overlays.resolve_dialog.as_mut().unwrap().conflict = index;
                self.request_redraw();
            }
        } else if self.git.branch.running.is_none() {
            if at(layout.accept_all_left) && dialog.can_accept_whole() {
                self.resolve_accept_whole(ConflictSide::Ours);
            } else if at(layout.accept_all_right) && dialog.can_accept_whole() {
                self.resolve_accept_whole(ConflictSide::Theirs);
            } else if at(layout.mark_resolved) {
                self.resolve_apply();
            } else if at(layout.complete) && dialog.all_resolved() {
                self.resolve_complete();
            } else if at(layout.abort) {
                self.confirm_abort();
            }
        }
    }

    pub(in crate::app) fn drag_resolve_dialog(&mut self, x: f32, y: f32) {
        let Drag::ResolveDialog { grab, from, rect } = self.pointer.drag else {
            return;
        };
        if let Some(dialog) = self
            .overlays
            .resolve_dialog
            .as_mut()
            .filter(|dialog| !dialog.expanded)
        {
            dialog.frame = Some(grab.adjust(rect, self.layout.window, (x - from.0, y - from.1)));
        }
    }

    fn end_resolve_drag(&mut self) {
        if matches!(self.pointer.drag, Drag::ResolveDialog { .. }) {
            self.end_pointer_drag();
            self.update_cursor_icon();
        }
    }

    fn toggle_resolve_size(&mut self) {
        if let Some(dialog) = self.overlays.resolve_dialog.as_mut() {
            dialog.expanded = !dialog.expanded;
            self.end_resolve_drag();
            self.request_redraw();
        }
    }

    /// 处理冲突解决窗口的键盘操作，包括 F11 最大化或还原。
    pub(in crate::app) fn resolve_dialog_key(&mut self, key: &winit::keyboard::Key) {
        use winit::keyboard::{Key, NamedKey};
        let shortcut = self.command_held() && self.pointer.modifiers.shift_key();
        match key {
            Key::Named(direction @ (NamedKey::ArrowLeft | NamedKey::ArrowRight)) if shortcut => {
                let dialog = self.overlays.resolve_dialog.as_ref().unwrap();
                if dialog.selected_state() == ResolveFileState::Unresolved {
                    let pick = if *direction == NamedKey::ArrowRight {
                        Pick::Ours
                    } else {
                        Pick::Theirs
                    };
                    self.resolve_pick(dialog.conflict, pick);
                }
            }
            Key::Named(NamedKey::F11) => self.toggle_resolve_size(),
            Key::Named(NamedKey::Escape) => self.close_resolve_dialog(),
            Key::Named(NamedKey::Enter) => self.resolve_apply(),
            Key::Named(NamedKey::ArrowUp) => self.resolve_step_file(-1),
            Key::Named(NamedKey::ArrowDown) => self.resolve_step_file(1),
            Key::Named(NamedKey::ArrowLeft | NamedKey::F7) => self.resolve_step_conflict(-1),
            Key::Named(NamedKey::ArrowRight | NamedKey::F8) => self.resolve_step_conflict(1),
            _ => {}
        }
    }

    /// 冲突解决窗口打开期间的滚轮：在文件列表上滚动列表，在两侧文字区滚动比较内容。
    pub(in crate::app) fn resolve_dialog_wheel(
        &mut self,
        x: f32,
        y: f32,
        dy: f32,
        sx: f32,
        sy: f32,
    ) {
        let Some(dialog) = self.overlays.resolve_dialog.as_mut() else {
            return;
        };
        let layout = ResolveLayout::compute(self.layout.window, dialog);
        if layout.list.contains(x, y) {
            dialog.list_scroll =
                (dialog.list_scroll - dy).clamp(0.0, layout.max_list_scroll(dialog));
        } else if let Some(pane) = layout.bodies().iter().position(|body| body.contains(x, y)) {
            let rule = winc_core::text::CellRule::new(self.editor.active_tab_width(), false);
            let width = dialog.text().map_or(0, |text| {
                text.rows
                    .iter()
                    .filter_map(|row| row.lines[pane].as_ref())
                    .map(|line| winc_core::text::text_units(line.text.chars(), 0, rule))
                    .max()
                    .unwrap_or(0)
            });
            let max_x =
                (width as f32 * self.metrics.cell + 96.0 - layout.bodies()[pane].w).max(0.0);
            dialog.scroll_x[pane] = (dialog.scroll_x[pane] - sx).clamp(0.0, max_x);
            let lh = self.fonts.line_height;
            dialog.scroll =
                (layout.scroll_top(dialog, lh) - sy).clamp(0.0, layout.max_scroll(dialog, lh));
        }
        self.request_redraw();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preview_preserves_sources_and_resolves_uneven_diff3_blocks() {
        let source = "head\r\n<<<<<<< HEAD\r\na\r\n||||||| base\r\nold\r\n=======\r\nb\r\nc\r\n>>>>>>> side\r\nkeep\r\n<<<<<<< HEAD\r\n=======\r\ndeleted\r\n>>>>>>> side\r\ntail";
        let mut text = ResolveFileText::load(Ok(source.into()));
        assert_eq!(text.ranges, [1..3, 4..5]);
        assert_eq!(text.rows[1].lines[1].as_ref().unwrap().text, "old");
        assert!(text.rows[2].lines[0].is_none());
        assert_eq!(text.rows[3].lines[0].as_ref().unwrap().number, 3);
        text.picks[0] = Some(Pick::Both);
        text.build_rows();
        assert_eq!(text.rows[3].lines[1].as_ref().unwrap().text, "c");
        assert_eq!(text.remaining(), 1);
        assert!(text.resolved_text().is_none());
        text.picks[1] = Some(Pick::Ours);
        assert_eq!(
            text.resolved_text().as_deref(),
            Some("head\r\na\r\nb\r\nc\r\nkeep\r\ntail")
        );
        assert_eq!(text.source, source);
    }

    #[test]
    fn controls_fit_window() {
        let dialog = ResolveDialog {
            root: PathBuf::new(),
            files: Vec::new(),
            selected: 0,
            conflict: 0,
            expanded: false,
            frame: None,
            scroll: 0.0,
            scroll_x: [0.0; 3],
            list_scroll: 0.0,
        };
        for width in [320.0, 800.0, 1440.0] {
            let layout = ResolveLayout::compute(Rect::new(0.0, 0.0, width, 600.0), &dialog);
            assert!(layout.panel.w <= width);
            assert!(layout.expand.right() <= layout.close.x);
            assert!(layout.left_body.right() <= layout.middle_body.x);
            assert!(layout.middle_body.right() <= layout.right_body.x);
            assert!(layout.edit.right() <= layout.cancel.x + 0.01);
            assert!(layout.accept_all_right.right() <= layout.mark_resolved.x);
        }
    }
}
