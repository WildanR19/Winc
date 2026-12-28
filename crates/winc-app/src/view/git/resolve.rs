//! 合并冲突窗口的三栏预览与操作。

use winc_editor::git::merge::Pick;
use winc_i18n::t;

use crate::app::git::resolve::{ResolveDialog, ResolveFileState, ResolveLayout};
use crate::view::*;

/// 文字区内的左右留白（逻辑像素）。
const TEXT_PAD: f32 = 10.0;
/// 行号栏的宽度（逻辑像素）。
const GUTTER_W: f32 = 46.0;

/// 绘制合并冲突解决窗口。
pub(in crate::view) fn draw_resolve_dialog(app: &App, frame: &mut Frame<'_>) {
    let Some(dialog) = app.overlays.resolve_dialog.as_ref() else {
        return;
    };
    let p = &*app.palette;
    let window = app.layout.window;
    let layout = ResolveLayout::compute(window, dialog);
    let panel = layout.panel;
    let (mx, my) = app.mouse_position();

    // 半透明遮罩与不透明的居中卡片。
    if dialog.expanded {
        frame.surface(panel, p.popup_bg);
    } else {
        frame.rect(window, p.scrim);
        draw_card(frame, p, panel, RADIUS_CARD, p.popup_bg);
    }

    // 标题栏：标题与关闭按钮。
    let title_row = Rect::new(
        panel.x + 16.0,
        panel.y + 8.0,
        (layout.expand.x - panel.x - 24.0).max(0.0),
        28.0,
    );
    ui_text(
        frame,
        app,
        title_row.x,
        title_row,
        t!("git-resolve-title"),
        p.text,
        panel,
    );
    let expand_hover = layout.expand.contains(mx, my);
    draw_button(frame, p, layout.expand, panel, expand_hover, false);
    icons::maximize(
        frame,
        center(layout.expand),
        11.0,
        dialog.expanded,
        if expand_hover { p.text } else { p.text_dim },
        panel,
    );
    let close_hover = layout.close.contains(mx, my);
    if close_hover {
        frame.rounded(layout.close, RADIUS_ROW, p.hover);
    }
    icons::close(
        frame,
        center(layout.close),
        11.0,
        if close_hover { p.text } else { p.text_dim },
        panel,
    );
    frame.rect(
        Rect::new(panel.x, layout.sidebar.y - 1.0, panel.w, 1.0),
        p.separator,
    );

    draw_file_list(app, frame, dialog, &layout, (mx, my));
    draw_file_header(app, frame, dialog, &layout, (mx, my));
    draw_compare(app, frame, dialog, &layout, (mx, my));
    draw_footer(app, frame, dialog, &layout, (mx, my));
}

/// 绘制左侧的冲突文件列表。
fn draw_file_list(
    app: &App,
    frame: &mut Frame<'_>,
    dialog: &ResolveDialog,
    layout: &ResolveLayout,
    (mx, my): (f32, f32),
) {
    let p = &*app.palette;
    let sidebar = layout.sidebar;
    frame.surface(sidebar, p.group_bg);
    ui_text_small(
        frame,
        app,
        layout.list_title.x,
        layout.list_title,
        t!("git-resolve-files-title"),
        p.text_dim,
        sidebar,
    );
    let list = layout.list;
    for (i, row) in layout.file_rows.iter().enumerate() {
        let Some(file) = dialog.files.get(i) else {
            continue;
        };
        if row.bottom() <= list.y || row.y >= list.bottom() {
            continue;
        }
        let selected = i == dialog.selected;
        let hovered = list.contains(mx, my) && row.contains(mx, my);
        if selected {
            frame.rect_clipped(*row, 0.0, p.selected, list);
        } else if hovered {
            frame.rect_clipped(*row, 0.0, p.hover, list);
        }
        let icon_at = (row.x + 16.0, row.y + row.h / 2.0);
        match file.state {
            ResolveFileState::Unresolved => icons::warning(frame, icon_at, p.error, list),
            ResolveFileState::Unmarked => icons::warning(frame, icon_at, p.warning, list),
            ResolveFileState::Ready => icons::check(frame, icon_at, 10.0, p.git_added, list),
            ResolveFileState::Resolved => icons::checkbox(
                frame,
                icon_at,
                Some(true),
                p.git_added,
                p.git_added,
                p.group_bg,
                list,
            ),
        }
        let rel = file.path.strip_prefix(&dialog.root).unwrap_or(&file.path);
        let name = rel.to_string_lossy().replace('\\', "/");
        let x = row.x + 30.0;
        let room = (row.right() - 10.0 - x).max(0.0);
        let name = ellipsize(frame, &name, app.fonts.ui_small, room);
        let color = if selected {
            p.text
        } else if file.state == ResolveFileState::Resolved {
            p.text_muted
        } else {
            p.text_dim
        };
        ui_text_small(frame, app, x, *row, &name, color, list);
    }
}

/// 绘制右侧顶部的文件路径、状态与上一处/下一处按钮。
fn draw_file_header(
    app: &App,
    frame: &mut Frame<'_>,
    dialog: &ResolveDialog,
    layout: &ResolveLayout,
    (mx, my): (f32, f32),
) {
    let p = &*app.palette;
    let header = layout.header;
    let Some(file) = dialog.selected_file() else {
        return;
    };
    let rel = file.path.strip_prefix(&dialog.root).unwrap_or(&file.path);
    let path_text = rel.to_string_lossy().replace('\\', "/");
    let x = header.x + 14.0;
    let room = (layout.prev.x - 12.0 - x).max(0.0);
    let path_text = ellipsize(frame, &path_text, app.fonts.ui, room);
    let line1 = Rect::new(x, header.y + 4.0, room, 20.0);
    ui_text(frame, app, x, line1, &path_text, p.text, header);

    let remaining = dialog.remaining();
    let (status, color) = match file.state {
        ResolveFileState::Unresolved if remaining > 0 => (
            t!("git-resolve-remaining", count = remaining).to_owned(),
            p.error,
        ),
        ResolveFileState::Unresolved | ResolveFileState::Ready if dialog.can_apply() => {
            (t!("git-resolve-ready").to_owned(), p.git_added)
        }
        ResolveFileState::Resolved => (t!("git-resolve-state-resolved").to_owned(), p.git_added),
        _ => (t!("git-resolve-unmarked").to_owned(), p.warning),
    };
    let status = ellipsize(frame, &status, app.fonts.ui_small, room);
    let line2 = Rect::new(x, header.y + 22.0, room, 16.0);
    ui_text_small(frame, app, x, line2, &status, color, header);

    let can_step =
        remaining > 0
            || dialog.files.iter().enumerate().any(|(i, file)| {
                i != dialog.selected && file.state == ResolveFileState::Unresolved
            });
    for (rect, direction) in [
        (layout.prev, icons::Direction::Up),
        (layout.next, icons::Direction::Down),
    ] {
        let hovered = can_step && rect.contains(mx, my);
        draw_button(frame, p, rect, header, hovered, false);
        let color = if can_step { p.text } else { p.text_muted };
        icons::chevron(frame, center(rect), 8.0, direction, color, header);
    }
}

fn draw_compare(
    app: &App,
    frame: &mut Frame<'_>,
    dialog: &ResolveDialog,
    layout: &ResolveLayout,
    (mx, my): (f32, f32),
) {
    let p = &*app.palette;
    let bodies = layout.bodies();
    for body in bodies {
        frame.surface(body, p.editor_bg);
    }
    for body in &bodies[..2] {
        frame.rect(Rect::new(body.right(), body.y, 1.0, body.h), p.separator);
    }

    let text = dialog.text();
    let labels = text.and_then(|text| text.conflicts.first());
    let targets = app
        .git
        .status
        .as_ref()
        .map(|status| status.conflict_targets())
        .unwrap_or_default();
    let ours = targets[0]
        .as_deref()
        .or_else(|| labels.map(|conflict| conflict.ours_label.as_str()))
        .unwrap_or("");
    let theirs = targets[1]
        .as_deref()
        .or_else(|| labels.map(|conflict| conflict.theirs_label.as_str()))
        .unwrap_or("");
    draw_pane_header(
        app,
        frame,
        layout.left_header,
        t!("git-resolve-yours"),
        ours,
        p.diff_modified.head,
        p.diff_modified.edge,
    );
    let header = layout.middle_header;
    frame.surface(header, p.group_bg);
    ui_text_small(
        frame,
        app,
        header.x + 12.0,
        header,
        t!("git-resolve-result"),
        p.text,
        header,
    );
    draw_pane_header(
        app,
        frame,
        layout.right_header,
        t!("git-resolve-theirs"),
        theirs,
        p.diff_added.head,
        p.diff_added.edge,
    );

    let area = Rect::new(
        bodies[0].x,
        bodies[0].y,
        bodies[2].right() - bodies[0].x,
        bodies[0].h,
    );
    if dialog.selected_state() == ResolveFileState::Unmarked {
        draw_center_message(app, frame, area, t!("git-resolve-unmarked"), p.text_dim);
        return;
    }
    let Some(text) = text else {
        return;
    };
    if let Some(error) = &text.error {
        draw_center_message(app, frame, area, error, p.error);
        return;
    }

    let lh = app.fonts.line_height;
    let scroll = layout.scroll_top(dialog, lh);
    let first = (scroll / lh).floor() as usize;
    let font = Font::mono(app.fonts.code);
    for (pane, body) in bodies.into_iter().enumerate() {
        let gutter_x = body.x + GUTTER_W + if pane == 2 { 24.0 } else { 0.0 };
        let right_pad = if pane == 0 { 24.0 } else { 0.0 };
        let content = Rect::new(
            gutter_x,
            body.y,
            (body.right() - right_pad - gutter_x).max(0.0),
            body.h,
        );
        for (index, row) in text.rows.iter().enumerate().skip(first) {
            let y = body.y + index as f32 * lh - scroll;
            if y >= body.bottom() {
                break;
            }
            let band = Rect::new(body.x, y, body.w, lh);
            if let Some(conflict) = row.conflict {
                let pending = text.picks[conflict].is_none();
                let shade = if pending {
                    &p.diff_deleted
                } else {
                    &p.diff_added
                };
                let active = dialog.conflict == conflict;
                frame.rect_clipped(
                    band,
                    0.0,
                    if active { shade.head } else { shade.line },
                    body,
                );
                if text.ranges[conflict].start == index {
                    frame.rect_clipped(Rect::new(body.x, y, body.w, 1.0), 0.0, shade.edge, body);
                }
                if active {
                    frame.rect_clipped(Rect::new(body.x, y, 2.0, lh), 0.0, shade.edge, body);
                }
            }
            let baseline = baseline_in(band, app.metrics.mono.ascent, app.metrics.mono.descent);
            if let Some(line) = &row.lines[pane] {
                let number = line.number.to_string();
                let number_x = gutter_x - TEXT_PAD - number.len() as f32 * app.metrics.cell;
                frame.text(font, (number_x, baseline), &number, p.gutter_text, body);
                frame.text(
                    font,
                    (gutter_x + TEXT_PAD - dialog.scroll_x[pane], baseline),
                    &line.text,
                    p.text,
                    content,
                );
            } else if pane == 1
                && let Some(conflict) = row.conflict
                && text.ranges[conflict].start == index
                && text.picks[conflict].is_none()
            {
                ui_text_small(
                    frame,
                    app,
                    gutter_x + TEXT_PAD,
                    band,
                    t!("git-resolve-pending-block"),
                    p.text_dim,
                    content,
                );
            }
        }
        if pane != 1 {
            let pick = if pane == 0 { Pick::Ours } else { Pick::Theirs };
            let first_block = text.ranges.partition_point(|range| range.end <= first);
            let last_row = first + (body.h / lh).ceil() as usize + 1;
            for index in first_block..text.ranges.partition_point(|range| range.start < last_row) {
                if let Some(button) = layout.pick_button(dialog, index, pick, lh) {
                    let chosen = text.picks[index]
                        .is_some_and(|choice| choice == pick || choice == Pick::Both);
                    draw_button(frame, p, button, body, button.contains(mx, my), chosen);
                    let direction = if pane == 0 {
                        icons::Direction::Right
                    } else {
                        icons::Direction::Left
                    };
                    icons::chevron(
                        frame,
                        center(button),
                        8.0,
                        direction,
                        if chosen { p.git_added } else { p.text },
                        body,
                    );
                }
            }
        }
        frame.rect_clipped(
            Rect::new(gutter_x, body.y, 1.0, body.h),
            0.0,
            p.separator.alpha(p.separator.a * 0.6),
            body,
        );
    }
}

/// 绘制一栏的标题：只读的锁图标、版本名与分支名。
fn draw_pane_header(
    app: &App,
    frame: &mut Frame<'_>,
    header: Rect,
    side: &str,
    label: &str,
    tint: Color,
    edge: Color,
) {
    let p = &*app.palette;
    frame.surface(header, p.editor_bg);
    frame.rect_clipped(header, 0.0, tint, header);
    frame.rect(Rect::new(header.x, header.y, 3.0, header.h), edge);
    frame.rect(
        Rect::new(header.x, header.bottom() - 1.0, header.w, 1.0),
        p.separator,
    );
    let cy = header.y + header.h / 2.0;
    icons::lock(frame, (header.x + 18.0, cy), p.text_dim, header);
    let title = if label.is_empty() {
        side.to_owned()
    } else {
        format!("{side} · {label}")
    };
    let x = header.x + 30.0;
    let room = (header.right() - 10.0 - x).max(0.0);
    let title = ellipsize(frame, &title, app.fonts.ui_small, room);
    ui_text_small(frame, app, x, header, &title, p.text, header);
}

/// 在比较区中间绘制一条提示（读取失败、二进制冲突等）。
fn draw_center_message(app: &App, frame: &mut Frame<'_>, area: Rect, message: &str, color: Color) {
    let text = ellipsize(frame, message, app.fonts.ui, (area.w - 48.0).max(0.0));
    let w = frame.measure(Font::ui(app.fonts.ui), &text);
    let row = Rect::new(
        area.x + ((area.w - w) / 2.0).max(0.0),
        area.y + area.h / 2.0 - 10.0,
        w.max(1.0),
        20.0,
    );
    ui_text(frame, app, row.x, row, &text, color, area);
}

fn draw_footer(
    app: &App,
    frame: &mut Frame<'_>,
    dialog: &ResolveDialog,
    layout: &ResolveLayout,
    (mx, my): (f32, f32),
) {
    let footer = layout.footer;
    frame.rect(
        Rect::new(footer.x, footer.y, footer.w, 1.0),
        app.palette.separator,
    );
    let operation = app.git.status.as_ref().and_then(|status| status.operation);
    let idle = app.git.branch.running.is_none();
    let complete = idle && operation.is_some() && dialog.all_resolved();
    let complete_label = match operation {
        Some(winc_editor::git::Operation::Merge) | None => t!("git-merge-complete"),
        Some(_) => t!("menu-git-continue"),
    };
    let can_whole = idle && dialog.can_accept_whole();
    let can_both = dialog.can_pick_both();
    for (rect, label, role, enabled) in [
        (
            layout.accept_both,
            t!("git-resolve-merge-both"),
            ButtonRole::Normal,
            can_both,
        ),
        (
            layout.edit,
            t!("git-resolve-edit"),
            ButtonRole::Normal,
            dialog.can_edit(),
        ),
        (
            layout.cancel,
            t!("git-resolve-cancel"),
            ButtonRole::Normal,
            true,
        ),
        (
            layout.abort,
            t!("git-operation-abort"),
            ButtonRole::Destructive,
            idle && operation.is_some(),
        ),
        (
            layout.accept_all_left,
            t!("git-resolve-accept-file-yours"),
            ButtonRole::Normal,
            can_whole,
        ),
        (
            layout.accept_all_right,
            t!("git-resolve-accept-file-theirs"),
            ButtonRole::Normal,
            can_whole,
        ),
        (
            layout.mark_resolved,
            t!("git-resolve-apply"),
            if complete {
                ButtonRole::Normal
            } else {
                ButtonRole::Primary
            },
            idle && dialog.can_apply(),
        ),
        (
            layout.complete,
            complete_label,
            if complete {
                ButtonRole::Primary
            } else {
                ButtonRole::Normal
            },
            complete,
        ),
    ] {
        draw_action_button(
            app,
            frame,
            rect,
            label,
            role,
            enabled,
            enabled && rect.contains(mx, my),
        );
    }
}
