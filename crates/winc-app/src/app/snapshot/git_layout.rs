//! Git 界面的跨平台测试。

use super::*;
use winc_editor::git::{Change, Entry, Status};

/// 暂存区视图按暂存区和工作区分组；切换视图只改变分组，不改变仓库状态。
#[test]
fn staging_groups_partition_index_and_worktree_changes() {
    use crate::app::CommitGroup::{Changes, Conflicts, Staged, Untracked};

    let folder = sample_folder("git-staging-groups");
    let mut app = app_with(&folder, false);
    let root = app.editor.root().unwrap().to_path_buf();
    let status = Status {
        entries: [
            ("src/added.rs", Some(Change::Added), None),
            ("src/modified.rs", None, Some(Change::Modified)),
            (
                "src/partial.rs",
                Some(Change::Modified),
                Some(Change::Modified),
            ),
            ("src/untracked.rs", None, Some(Change::Untracked)),
            ("src/conflict.rs", None, Some(Change::Conflicted)),
        ]
        .into_iter()
        .map(|(path, staged, unstaged)| Entry {
            path: root.join(path),
            from: None,
            staged,
            unstaged,
            is_dir: false,
            is_submodule: false,
        })
        .collect(),
        ..Status::default()
    };
    app.git.root = Some(root);
    app.git.status = Some(status.clone());
    app.settings_toggle(Setting::GitStagingArea);

    let rows = app.commit_rows();
    assert_eq!(rows.group(Staged), [0, 2]);
    assert_eq!(rows.group(Changes), [1, 2, 3]);
    assert_eq!(rows.group(Conflicts), [4]);
    assert!(rows.group(Untracked).is_empty());

    // 显式切回勾选式会重新分组，但不能改动暂存区或工作区的状态。
    app.settings_toggle(Setting::GitStagingArea);
    let rows = app.commit_rows();
    assert!(rows.group(Staged).is_empty());
    assert_eq!(rows.group(Changes), [0, 1, 2]);
    assert_eq!(rows.group(Untracked), [3]);
    assert_eq!(app.git.status.as_ref(), Some(&status));

    std::fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn resolve_dialog_previews_cancels_and_applies_to_git() {
    use crate::app::git::resolve::ResolveLayout;
    use std::process::Command;
    use winc_editor::git::merge::Pick;
    use winit::event::MouseButton;
    use winit::keyboard::{Key, NamedKey};

    if Command::new("git").arg("--version").output().is_err() {
        assert!(std::env::var_os("CI").is_none(), "git is required in CI");
        return;
    }
    let repo = tempfile::tempdir().unwrap();
    let dir = repo.path();
    let git = |args: &[&str]| {
        Command::new("git")
            .arg("-C")
            .arg(dir)
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.com",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap()
    };
    let run = |args: &[&str]| {
        let output = git(args);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    };
    let path = dir.join("conflict.txt");
    let body = |line: &str| format!("head\n{line}\ntail\n");
    run(&["init", "-q", "-b", "main"]);
    std::fs::write(&path, body("base")).unwrap();
    run(&["add", "conflict.txt"]);
    run(&["commit", "-qm", "base"]);
    run(&["switch", "-qc", "other"]);
    std::fs::write(&path, body("theirs")).unwrap();
    run(&["commit", "-qam", "other"]);
    run(&["switch", "-q", "main"]);
    std::fs::write(&path, body("ours")).unwrap();
    run(&["commit", "-qam", "main"]);
    assert_eq!(git(&["merge", "other"]).status.code(), Some(1));
    let original = std::fs::read_to_string(&path).unwrap();
    let mut app = app_with(dir, false);
    // 测试中应用的 shell 环境没有系统 PATH，需要把命令行使用的 git 显式告知应用。
    if let Some(path) = std::env::var_os("PATH") {
        let exe = if cfg!(windows) { "git.exe" } else { "git" };
        if let Some(program) = std::env::split_paths(&path).find_map(|dir| {
            let candidate = dir.join(exe);
            winc_backend::fs::is_file(&candidate).then_some(candidate)
        }) {
            app.config.git_path = Some(program.to_string_lossy().into_owned());
        }
    }
    app.settings_toggle(Setting::GitModule);
    paint(&mut app);
    // 状态由后台线程读取，等冲突解决窗口自动弹出后再继续。
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while app.overlays.resolve_dialog.is_none() {
        assert!(std::time::Instant::now() < deadline, "等待冲突解决窗口超时");
        app.poll_git();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let choose_theirs = |app: &mut App| {
        let dialog = app.overlays.resolve_dialog.as_ref().unwrap();
        let layout = ResolveLayout::compute(app.layout.window, dialog);
        let button = layout
            .pick_button(dialog, 0, Pick::Theirs, app.fonts.line_height)
            .unwrap();
        app.press_resolve_dialog(button.x + button.w / 2.0, button.y + button.h / 2.0);
        let dialog = app.overlays.resolve_dialog.as_ref().unwrap();
        assert!(dialog.can_apply());
        assert!(dialog.text().unwrap().rows.iter().any(|row| {
            row.lines[1]
                .as_ref()
                .is_some_and(|line| line.text == "theirs")
        }));
    };
    let unmerged = || {
        let output = git(&["ls-files", "-u", "--", "conflict.txt"]);
        assert!(output.status.success());
        !output.stdout.is_empty()
    };

    choose_theirs(&mut app);
    let window = app.layout.window;
    let layout =
        |app: &App| ResolveLayout::compute(window, app.overlays.resolve_dialog.as_ref().unwrap());
    let drag = |app: &mut App, (x, y), (dx, dy)| {
        app.on_mouse_move(x, y);
        app.on_mouse_down(MouseButton::Left);
        app.on_mouse_move(x + dx, y + dy);
        app.on_mouse_up(MouseButton::Left);
    };
    let original_panel = layout(&app).panel;
    drag(
        &mut app,
        (original_panel.x + 65.0, original_panel.y + 20.0),
        (12.0, 10.0),
    );
    let moved = layout(&app).panel;
    assert_eq!(
        moved,
        Rect::new(
            original_panel.x + 12.0,
            original_panel.y + 10.0,
            original_panel.w,
            original_panel.h
        )
    );
    drag(
        &mut app,
        (moved.right() - 2.0, moved.bottom() - 2.0),
        (-60.0, -45.0),
    );
    let layout = layout(&app);
    assert_eq!(
        layout.panel,
        Rect::new(moved.x, moved.y, moved.w - 60.0, moved.h - 45.0)
    );
    app.press_resolve_dialog(layout.expand.x + 1.0, layout.expand.y + 1.0);
    paint(&mut app);
    let dialog = app.overlays.resolve_dialog.as_ref().unwrap();
    assert!(dialog.expanded && dialog.can_apply());
    let expanded = ResolveLayout::compute(window, dialog);
    assert!(expanded.panel.w == window.w && expanded.panel.h == window.h);
    assert!(expanded.middle_body.w >= layout.middle_body.w);
    app.resolve_dialog_key(&Key::Named(NamedKey::F11));
    let dialog = app.overlays.resolve_dialog.as_ref().unwrap();
    assert!(!dialog.expanded && dialog.can_apply());
    assert_eq!(ResolveLayout::compute(window, dialog).panel, layout.panel);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
    assert!(unmerged());
    app.resolve_dialog_key(&Key::Named(NamedKey::Escape));
    app.open_resolve_dialog_from_status();
    assert_eq!(app.overlays.resolve_dialog.as_ref().unwrap().remaining(), 1);

    choose_theirs(&mut app);
    let changed = format!("{original}// external edit\n");
    std::fs::write(&path, &changed).unwrap();
    app.resolve_dialog_key(&Key::Named(NamedKey::Enter));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), changed);
    assert!(unmerged());

    std::fs::write(&path, &original).unwrap();
    app.resolve_dialog_key(&Key::Named(NamedKey::Enter));
    app.poll_branch_ops();
    assert!(!unmerged());
    let result = std::fs::read_to_string(&path).unwrap();
    assert!(result.contains("theirs"));
    assert!(!result.contains("<<<<<<<"));
    assert_eq!(
        app.git.status.as_ref().unwrap().operation,
        Some(winc_editor::git::Operation::Merge)
    );
}
