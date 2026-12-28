//! 「合并分支」表单：选择来源分支和目标分支，把来源合并到目标。
//!
//! 目标分支存在对话框的 `base` 里（`None` 表示当前分支），来源分支存在 [`MergeForm`] 里；
//! 两个字段都通过浮在表单上方的分支选择器选择（见 [`MergeSide`]）。

use super::{FormDialog, FormKind, FormPlan};
use crate::app::App;
use winc_i18n::t;
use winc_layout::DialogPart;

/// 合并表单的分支选择器正在选择哪一边。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum MergeSide {
    /// 要合并进来的来源分支。
    Source,
    /// 要合并到的目标分支。
    Target,
}

/// 合并表单的状态。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct MergeForm {
    /// 要合并进来的来源分支名；`None` 时还没有选择。
    pub source: Option<String>,
}

impl App {
    /// 打开「合并分支」对话框：`source` 是预设的来源分支，`None` 时打开来源分支选择器等待选择。
    pub(in crate::app) fn open_merge_dialog(&mut self, source: Option<String>) {
        if self.overlays.form_dialog.is_some() {
            return;
        }
        // 还没有来源时直接展开来源分支选择器；来源已预设时展开目标分支选择器。
        let anchor = if source.is_some() {
            crate::app::GitAnchor::FormBase
        } else {
            crate::app::GitAnchor::FormSource
        };
        self.open_form_dialog(FormKind::Merge(MergeForm { source }), None);
        if self.overlays.form_dialog.is_some() {
            self.open_branch_picker(anchor);
        }
    }

    /// 合并表单当前的分支选择器选的是来源还是目标；不是合并表单的选择器时返回 `None`。
    pub(crate) fn merge_picker_side(&self) -> Option<MergeSide> {
        let dialog = self.overlays.form_dialog.as_ref()?;
        if !matches!(dialog.kind, FormKind::Merge(_)) || !self.picker_chooses_form_base() {
            return None;
        }
        Some(match self.overlays.picker.anchor {
            crate::app::GitAnchor::FormSource => MergeSide::Source,
            _ => MergeSide::Target,
        })
    }

    /// 合并表单选择了来源分支。
    pub(in crate::app) fn choose_merge_source(&mut self, source: Option<String>) {
        if let Some(dialog) = &mut self.overlays.form_dialog
            && let FormKind::Merge(form) = &mut dialog.kind
        {
            form.source = source;
            dialog.error = None;
        }
        self.request_redraw();
    }

    /// 按合并表单填写的内容，说明「合并」能不能按、不能按时原因是什么。
    pub(super) fn merge_plan(&self, dialog: &FormDialog, form: &MergeForm) -> FormPlan {
        let current = (self.git.branches.iter())
            .find(|b| b.current && !b.remote)
            .map(|b| b.name.as_str());
        let target = dialog.base.as_deref().or(current);
        let source = form.source.as_deref();
        let (problem, problem_in) = match (source, target) {
            (Some(source), Some(target)) if source == target => (
                Some(t!("git-merge-form-same-branch")),
                Some(DialogPart::Branch),
            ),
            (_, None) => (
                Some(t!("git-merge-form-target-required")),
                Some(DialogPart::Base),
            ),
            _ => (None, None),
        };
        let base = match (dialog.base.as_deref(), current) {
            (Some(name), _) => name.to_owned(),
            (None, Some(_)) => self.base_label(None),
            (None, None) => t!("git-merge-form-source-placeholder").to_owned(),
        };
        FormPlan {
            enabled: source.is_some() && problem.is_none() && self.git.root.is_some(),
            problem: problem.map(str::to_owned),
            problem_in,
            confirm: t!("git-merge-form-button"),
            base,
            base_enabled: true,
            dir: None,
        }
    }

    /// 按「合并」：把 `source` 合并到 `target`（`None` 是当前分支）。
    pub(super) fn submit_merge(&mut self, source: String, target: Option<String>) {
        let current = (self.git.branches.iter())
            .find(|b| b.current && !b.remote)
            .map(|b| b.name.clone());
        let target = target.or(current).unwrap_or_default();
        if source.is_empty() || target.is_empty() || source == target {
            return;
        }
        self.git_merge_into(source, target);
    }
}
