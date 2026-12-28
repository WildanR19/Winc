//! 分支菜单与新建分支对话框的测试：新建、切换、推送、删除，以及远程分支与提交并推送。

use super::*;

/// 分支选择器测试用的仓库：`feature/login`、`feature/search`、`fix/one` 三个分支，当前在 `main`。
fn picker_repo(name: &str, dark: bool) -> Option<(App, PathBuf)> {
    let (mut app, root) = git_app_in(name, false, dark)?;
    git_in(&root, &["add", "-A"]);
    git_in(&root, &["commit", "-q", "-m", "all"]);
    for branch in ["feature/login", "feature/search", "fix/one"] {
        git_in(&root, &["branch", branch]);
    }
    app.git_refresh();
    app.run_action(Action::ShowCommit);
    paint(&mut app);
    Some((app, root))
}

/// 只有未跟踪的文件阻止切换：选分支时不询问，切换后文件内容在储藏里，并提示无法应用。
#[test]
fn an_untracked_file_in_the_way_is_stashed_and_reported() {
    let Some((mut app, root)) = picker_repo("git-carry-untracked", false) else {
        return;
    };
    let file = root.join("new.txt");
    git_in(&root, &["switch", "-q", "-c", "other"]);
    std::fs::write(&file, "theirs\n").unwrap();
    git_in(&root, &["add", "-A"]);
    git_in(&root, &["commit", "-q", "-m", "other"]);
    git_in(&root, &["switch", "-q", "main"]);
    std::fs::write(&file, "mine\n").unwrap();
    app.git_refresh();
    let other = (app.git.branches.iter())
        .find(|b| b.name == "other")
        .unwrap()
        .clone();

    let other = (app.git.branches.iter()).position(|b| b.name == other.name);
    app.pick_branch(other.unwrap());
    app.git_refresh();
    let current = app.git.branches.iter().find(|b| b.current).unwrap();
    assert_eq!(current.name, "other");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "theirs\n");
    assert_eq!(app.git.stashes.len(), 1, "无法恢复的内容保留在储藏里");
    // 工作区没有冲突标记，提示不能说有。
    let conflict = winc_i18n::t!("git-switch-carry-conflict", branch = "other");
    assert_ne!(app.notices.text(), Some(conflict.as_str()));
    assert!(!app.notices.is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

/// 储藏并签出失败时把更改恢复回来，错误里写明。
#[test]
fn a_failed_switch_restores_the_stashed_changes() {
    let Some((mut app, root)) = picker_repo("git-stash-restore", false) else {
        return;
    };
    let file = root.join("a.txt");
    std::fs::write(&file, "changed\n").unwrap();
    app.git_refresh();
    let changed = app.git.status.as_ref().unwrap().entries.len();
    assert!(changed > 0);
    let mut missing = (app.git.branches.iter())
        .find(|b| b.name == "fix/one")
        .unwrap()
        .clone();
    missing.name = "no-such-branch".to_owned();
    app.stash_then_checkout(missing);
    app.git_refresh();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "changed\n");
    assert!(app.git.stashes.is_empty());
    assert_eq!(app.git.status.as_ref().unwrap().entries.len(), changed);
    let _ = std::fs::remove_dir_all(&root);
}

/// 储藏并签出时没有可储藏的内容、签出又失败：原有的储藏不动。
#[test]
fn a_failed_switch_with_nothing_to_stash_keeps_old_stashes() {
    let Some((mut app, root)) = picker_repo("git-stash-clean", false) else {
        return;
    };
    let file = root.join("a.txt");
    let committed = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, "kept\n").unwrap();
    git_in(&root, &["stash", "push", "-q", "--include-untracked"]);
    app.git_refresh();
    let mut missing = (app.git.branches.iter())
        .find(|b| b.name == "fix/one")
        .unwrap()
        .clone();
    missing.name = "no-such-branch".to_owned();
    app.stash_then_checkout(missing);
    app.git_refresh();
    assert_eq!(app.git.stashes.len(), 1);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), committed);
    let _ = std::fs::remove_dir_all(&root);
}

/// 推送按预览中的源和目标写入。发布新分支时设置上游，评审提交不能改写远端分支。
#[test]
fn push_uses_the_confirmed_source_and_target() {
    use crate::app::git::branch::BranchOp;
    use crate::app::git::commit::PushIntent;
    use crate::app::git::form::{Direction, FormKind, PushSource};
    use crate::app::input::context_menu::MenuCommand;
    use winc_layout::DialogPart;

    let Some((mut app, root)) = git_app("git-push-other-branch", false) else {
        return;
    };
    git_in(&root, &["add", "-A"]);
    git_in(&root, &["commit", "-q", "-m", "base"]);
    let remote = root.with_extension("remote.git");
    let _ = std::fs::remove_dir_all(&remote);
    git_in(
        root.parent().unwrap(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    git_in(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git_in(&root, &["push", "-u", "-q", "origin", "HEAD:main"]);
    git_in(&root, &["branch", "fresh"]);
    git_in(&root, &["switch", "-q", "-c", "feature"]);
    git_in(&root, &["push", "-u", "-q", "origin", "HEAD:feature"]);
    git_in(
        &root,
        &["commit", "-q", "--allow-empty", "-m", "feature tip"],
    );
    git_in(&root, &["switch", "-q", "main"]);
    git_in(&root, &["commit", "-q", "--allow-empty", "-m", "on main"]);
    let rev = |dir: &Path, name: &str| {
        let out = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["rev-parse", "--verify", "-q", name])
            .output()
            .unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    let push = |app: &mut App, name: &str| {
        app.git_refresh();
        let index = (app.git.branches.iter())
            .position(|b| b.name == name && !b.remote)
            .unwrap();
        choose_in_branch_menu(app, MenuCommand::GitBranch(BranchOp::Push, index));
        paint(app);
    };

    push(&mut app, "feature");
    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    let FormKind::Transfer(form) = &dialog.kind else {
        panic!("{:?}", dialog.kind);
    };
    assert_eq!(form.source, PushSource::Branch("feature".into()));
    assert_eq!(form.branch, "feature");
    let target = (form.remote.as_str(), dialog.name.text());
    assert_eq!(target, ("origin", "feature"));
    assert_eq!(form.commits.as_ref().unwrap().subjects, ["feature tip"]);
    // 与推送当前分支相同，可以勾选「不再询问」。
    let options = app.dialog_layout().options;
    assert!(
        options
            .iter()
            .any(|(part, _)| *part == DialogPart::NewWindow)
    );
    press_alert(&mut app, 0);
    assert_eq!(rev(&remote, "refs/heads/feature"), rev(&root, "feature"));

    push(&mut app, "fresh");
    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    let FormKind::Transfer(form) = &dialog.kind else {
        panic!("{:?}", dialog.kind);
    };
    let publish = Direction::Push(PushIntent::Publish("origin".into()));
    assert_eq!(form.direction, publish);
    assert_eq!(dialog.name.text(), "fresh");
    press_alert(&mut app, 0);
    assert_eq!(rev(&remote, "refs/heads/fresh"), rev(&root, "fresh"));
    assert_eq!(rev(&root, "fresh@{upstream}"), rev(&root, "fresh"));

    // 确认前更改配置也不能把评审提交写进远端主分支。
    let base = rev(&remote, "refs/heads/main");
    git_in(
        &root,
        &["config", "remote.origin.push", "HEAD:refs/for/main"],
    );
    app.git_refresh();
    app.push_to();
    git_in(&root, &["config", "--unset", "remote.origin.push"]);
    press_alert(&mut app, 0);
    assert_eq!(rev(&remote, "refs/for/main"), rev(&root, "main"));
    assert_eq!(rev(&remote, "refs/heads/main"), base);
    let _ = std::fs::remove_dir_all(&remote);
    let _ = std::fs::remove_dir_all(&root);
}

/// 本地与远程分支的删除：只有同名且跟踪它的一对可以勾选一并删除；从远程主分支新建的分支以主
/// 分支为上游，删它时不提供删除主分支。未完全合并的二次确认沿用第一次的勾选。
#[test]
fn deleting_a_branch_can_take_its_same_named_pair() {
    use crate::app::git::branch::BranchOp;
    use crate::app::input::context_menu::MenuCommand;

    let Some((mut app, root)) = git_app("git-delete-branch-pair", false) else {
        return;
    };
    let remote = root.with_extension("remote.git");
    let _ = std::fs::remove_dir_all(&remote);
    git_in(
        root.parent().unwrap(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    git_in(&root, &["add", "."]);
    git_in(&root, &["commit", "-q", "-m", "second"]);
    git_in(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git_in(&root, &["push", "-q", "-u", "origin", "main"]);
    git_in(&root, &["branch", "--track", "topic", "origin/main"]);
    git_in(&root, &["switch", "-q", "-c", "side"]);
    git_in(&root, &["push", "-q", "-u", "origin", "side"]);
    git_in(
        &root,
        &["commit", "-q", "--allow-empty", "-m", "local only"],
    );
    git_in(&root, &["switch", "-q", "main"]);
    app.git_refresh();

    let delete = |app: &mut App, name: &str| {
        let index = app
            .git
            .branches
            .iter()
            .position(|b| b.name == name)
            .unwrap();
        choose_in_branch_menu(app, MenuCommand::GitBranch(BranchOp::Delete, index));
    };
    let offers_pair = |app: &mut App| {
        let offered = app.overlays.alert.as_ref().unwrap().suppression.is_some();
        app.overlays.alert = None;
        offered
    };
    delete(&mut app, "topic");
    assert!(!offers_pair(&mut app));
    delete(&mut app, "origin/main");
    assert!(!offers_pair(&mut app));

    // `side` 有只在本地的提交：勾选一并删除后进入二次确认，两边都删掉。
    delete(&mut app, "side");
    app.overlays.alert.as_mut().unwrap().checked = true;
    press_alert(&mut app, 0);
    press_alert(&mut app, 0);
    let names: Vec<_> = app.git.branches.iter().map(|b| b.name.as_str()).collect();
    assert!(
        !names.contains(&"side") && !names.contains(&"origin/side"),
        "{names:?}"
    );

    // 从远程一侧删除，不勾选时本地分支保留。
    git_in(&root, &["branch", "feat"]);
    git_in(&root, &["push", "-q", "-u", "origin", "feat"]);
    app.git_refresh();
    delete(&mut app, "origin/feat");
    assert!(app.overlays.alert.as_ref().unwrap().suppression.is_some());
    press_alert(&mut app, 0);
    let names: Vec<_> = app.git.branches.iter().map(|b| b.name.as_str()).collect();
    assert!(
        names.contains(&"feat") && !names.contains(&"origin/feat"),
        "{names:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&remote);
}

#[test]
fn push_dialog_branch_suggestions_respect_visibility_and_selection() {
    use crate::app::git::branch::BranchOp;
    use crate::app::input::context_menu::MenuCommand;
    use winit::keyboard::{Key, NamedKey};

    let Some((mut app, root)) = git_app("git-push-branch-suggestions", false) else {
        return;
    };
    let remote = root.with_extension("remote.git");
    let _ = std::fs::remove_dir_all(&remote);
    git_in(
        root.parent().unwrap(),
        &["init", "-q", "--bare", remote.to_str().unwrap()],
    );
    git_in(&root, &["add", "."]);
    git_in(&root, &["commit", "-q", "-m", "initial"]);
    git_in(
        &root,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    for branch in ["feat/find-word", "fix/find-and-push", "fix/find-history"] {
        git_in(&root, &["branch", branch]);
    }
    git_in(
        &root,
        &[
            "push",
            "-q",
            "-u",
            "origin",
            "main",
            "feat/find-word",
            "fix/find-and-push",
            "fix/find-history",
        ],
    );
    app.git_refresh();

    let main = app
        .git
        .branches
        .iter()
        .position(|b| b.name == "main" && !b.remote)
        .unwrap();
    choose_in_branch_menu(&mut app, MenuCommand::GitBranch(BranchOp::Push, main));
    paint(&mut app);

    let trigger = |app: &mut App, text: &str| {
        let dialog = app.overlays.form_dialog.as_mut().unwrap();
        dialog.name.set_text(text);
        app.suggest_branches();
        for _ in 0..100 {
            app.handle_event(UserEvent::GitStatus);
            if app
                .branch_suggestions()
                .is_some_and(|list| !list.hits().is_empty())
            {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        paint(app);
    };

    // 可见时支持方向键选中与回车回填。
    trigger(&mut app, "find");
    assert!(
        app.branch_suggestions()
            .is_some_and(|list| list.rows > 0 && list.hits().len() >= 3)
    );
    let expected = app.branch_suggestions().unwrap().name(0).to_owned();
    assert!(app.branch_suggestion_key(&Key::Named(NamedKey::ArrowDown)));
    assert!(app.branch_suggestion_key(&Key::Named(NamedKey::Enter)));
    assert_eq!(
        app.overlays.form_dialog.as_ref().unwrap().name.text(),
        expected
    );
    assert!(app.branch_suggestions().is_none());

    // 未选中候选项时按 Enter 不拦截，保留用户自己输入的新分支名。
    trigger(&mut app, "find");
    assert!(!app.branch_suggestion_key(&Key::Named(NamedKey::Enter)));
    assert_eq!(
        app.overlays.form_dialog.as_ref().unwrap().name.text(),
        "find"
    );

    // 窗口过窄导致候选列表放不下（rows == 0）时，不静默选中也不吞掉 Escape。
    app.frame.renderer = Some(offscreen(&app, (100.0, 120.0), SCALE));
    app.relayout();
    trigger(&mut app, "find");
    let list = app.branch_suggestions().unwrap();
    assert_eq!(list.rows, 0);
    assert_eq!(list.card, Rect::default());
    assert!(!app.branch_suggestion_key(&Key::Named(NamedKey::ArrowDown)));
    assert_eq!(app.branch_suggestions().unwrap().selected, None);
    assert!(!app.branch_suggestion_key(&Key::Named(NamedKey::Escape)));
    assert!(!app.branch_suggestion_key(&Key::Named(NamedKey::Enter)));

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&remote);
}

/// 在打开的分支选择器里搜索并选中分支 `name`，然后确认。
fn pick_branch_row(app: &mut App, name: &str) {
    use crate::app::git::branch::picker::BranchRow;

    app.overlays.picker.input.set_text(name);
    app.branch_picker_refresh();
    let rows = app.overlays.picker.branch_rows().unwrap();
    let selected = rows.iter().position(|row| match row {
        BranchRow::Branch { index, .. } => app
            .git
            .branches
            .get(*index)
            .is_some_and(|branch| branch.name == name),
        _ => false,
    });
    app.overlays.picker.selected =
        selected.unwrap_or_else(|| panic!("分支选择器里没有 {name}：{rows:?}"));
    app.branch_picker_accept();
}

/// 「合并分支」对话框：选来源和目标分支，把来源合并到不是当前分支的目标上。
#[test]
fn merge_dialog_merges_selected_source_into_selected_target() {
    use crate::app::git::form::MergeSide;

    let Some((mut app, root)) = picker_repo("git-merge-dialog", false) else {
        return;
    };
    git_in(&root, &["branch", "release"]);
    git_in(&root, &["switch", "-q", "feature/login"]);
    std::fs::write(root.join("login.txt"), "login\n").unwrap();
    git_in(&root, &["add", "login.txt"]);
    git_in(&root, &["commit", "-q", "-m", "login"]);
    git_in(&root, &["switch", "-q", "main"]);
    app.git_refresh();

    app.run_action(Action::GitMergeBranch);
    paint(&mut app);
    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    assert!(matches!(dialog.kind, FormKind::Merge(_)));
    assert!(!app.form_plan(dialog).enabled, "还没选来源分支");
    // 打开时直接展开来源分支选择器。
    assert_eq!(app.merge_picker_side(), Some(MergeSide::Source));
    pick_branch_row(&mut app, "feature/login");

    let dialog = app.overlays.form_dialog.as_ref().unwrap();
    let FormKind::Merge(form) = &dialog.kind else {
        panic!("{:?}", dialog.kind);
    };
    assert_eq!(form.source.as_deref(), Some("feature/login"));
    assert_eq!(dialog.base, None, "目标默认是当前分支");
    assert!(app.form_plan(dialog).enabled);

    // 点击目标字段，打开目标分支选择器，选 release。
    paint(&mut app);
    let base = app.dialog_layout().base;
    app.click_form_dialog(base.x + 4.0, base.y + 4.0);
    assert_eq!(app.merge_picker_side(), Some(MergeSide::Target));
    pick_branch_row(&mut app, "release");
    assert_eq!(
        app.overlays.form_dialog.as_ref().unwrap().base.as_deref(),
        Some("release")
    );

    paint(&mut app);
    let confirm = app.dialog_layout().confirm;
    app.click_form_dialog(confirm.x + 4.0, confirm.y + 4.0);
    git_wait(&mut app, |app| {
        app.overlays.form_dialog.is_none() && app.git.branch.running.is_none()
    });
    app.git_refresh();
    let current = (app.git.branches.iter()).find(|b| b.current).unwrap();
    assert_eq!(current.name, "release");
    assert!(root.join("login.txt").exists());
    let merged = Command::new("git")
        .arg("-C")
        .arg(&root)
        .args(["merge-base", "--is-ancestor", "feature/login", "release"])
        .status()
        .unwrap();
    assert!(merged.success());
    let _ = std::fs::remove_dir_all(&root);
}

/// 合并停在冲突时关闭对话框、留下合并状态，随后可在冲突界面里解决并完成合并。
#[test]
fn merge_dialog_conflict_leaves_merge_for_resolution() {
    use crate::app::git::merge::MergeTarget;
    use winc_editor::git::merge::Pick;

    let Some((mut app, root)) = picker_repo("git-merge-dialog-conflict", false) else {
        return;
    };
    let file = root.join("src/main.rs");
    let base = std::fs::read_to_string(&file).unwrap();
    git_in(&root, &["switch", "-q", "-c", "side"]);
    std::fs::write(&file, format!("// side\n{base}")).unwrap();
    git_in(&root, &["commit", "-q", "-am", "side"]);
    git_in(&root, &["switch", "-q", "main"]);
    std::fs::write(&file, format!("// main\n{base}")).unwrap();
    git_in(&root, &["commit", "-q", "-am", "main"]);
    app.git_refresh();

    app.run_action(Action::GitMergeBranch);
    paint(&mut app);
    pick_branch_row(&mut app, "side");
    paint(&mut app);
    let confirm = app.dialog_layout().confirm;
    app.click_form_dialog(confirm.x + 4.0, confirm.y + 4.0);
    git_wait(&mut app, |app| {
        app.overlays.form_dialog.is_none() && app.git.branch.running.is_none()
    });
    app.git_refresh();
    let status = app.git.status.clone().unwrap();
    assert_eq!(status.operation, Some(winc_editor::git::Operation::Merge));
    assert_eq!(status.unresolved.len(), 1);
    assert!(!app.notices.is_empty(), "提示合并停在冲突");
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.contains("<<<<<<<"), "{text}");
    // 合并因冲突停下时，冲突解决窗口自动打开并列出冲突文件；先关掉它，改在编辑器的冲突界面里解决。
    assert!(
        app.overlays.resolve_dialog.is_some(),
        "冲突解决窗口自动打开"
    );
    app.close_resolve_dialog();
    assert!(app.overlays.resolve_dialog.is_none());

    // 在编辑器的冲突界面采用对方版本并完成合并。
    app.open_path(&file);
    app.run_action(Action::ShowCommit);
    paint(&mut app);
    app.press_merge(MergeTarget::Pick(0, Pick::Theirs));
    app.git_commit();
    app.git_refresh();
    let status = app.git.status.clone().unwrap();
    assert_eq!(status.operation, None);
    assert!(status.unresolved.is_empty());
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.starts_with("// side\n"), "{text}");
    let _ = std::fs::remove_dir_all(&root);
}
