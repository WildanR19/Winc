//! 「合并分支」表单的来源、目标分支选择器：来源可以选本地或远程分支，目标只能选本地分支。

use super::rows::branch_rows_for_base;
use super::*;
use crate::app::git::form::{FormKind, MergeSide};

impl App {
    /// 合并表单选择器里的行：排除另一边已选的分支，目标只列本地分支（且未被其他工作树签出）。
    pub(super) fn merge_picker_rows(
        &self,
        list: &BranchList<'_>,
        side: MergeSide,
    ) -> Vec<BranchRow> {
        let dialog = self.overlays.form_dialog.as_ref();
        let source = match dialog.map(|d| &d.kind) {
            Some(FormKind::Merge(form)) => form.source.as_deref(),
            _ => None,
        };
        let current = (self.git.branches.iter())
            .find(|b| b.current && !b.remote)
            .map(|b| b.name.as_str());
        let target = dialog.and_then(|d| d.base.as_deref()).or(current);
        let keep = |b: &Branch| match side {
            MergeSide::Source => Some(b.name.as_str()) != target,
            MergeSide::Target => {
                !b.remote
                    && Some(b.name.as_str()) != source
                    && self.git.worktree_holding(&b.name).is_none()
            }
        };
        let kept: Vec<(usize, Branch)> = (list.branches.iter().enumerate())
            .filter(|(_, b)| keep(b))
            .map(|(index, branch)| (index, branch.clone()))
            .collect();
        let branches: Vec<Branch> = kept.iter().map(|(_, b)| b.clone()).collect();
        let base = self
            .form_base_index()
            .and_then(|wanted| kept.iter().position(|(original, _)| *original == wanted));
        let mut rows = branch_rows_for_base(
            &BranchList {
                branches: &branches,
                ..*list
            },
            base,
        );
        rows.retain(|row| !matches!(row, BranchRow::Create(_)));
        // 各行的下标换算回含全部分支的列表。
        for row in &mut rows {
            if let BranchRow::Branch { index, .. } = row {
                *index = kept[*index].0;
            }
        }
        rows
    }
}
