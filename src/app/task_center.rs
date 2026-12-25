//! 轻量后台任务中心：把「后台执行 → 回主线程更新界面」收口到一处。
//!
//! 每个任务独立一条 `mpsc` 通道，主线程每帧 `try_recv` 轮询，不设全局锁，也不把
//! 所有结果塞进一个大队列；任务完成时主动 `request_repaint`。需要工作区隔离的
//! 任务走 [`TaskCenter::spawn_guarded`]，回主线程时校验槽位与解锁身份，晚到结果
//! 不会写进新工作区。导入会话等仍有独立 `ImportSession` 状态机的流程继续由
//! `import_flow` 管理，本模块只承接一次性后台任务。

use std::sync::mpsc::{self, Receiver};

use eframe::egui;

use super::GongwenApp;
use super::import_flow::{WorkerContextSnapshot, WorkspaceGuard};

/// 后台任务完成后投递回主线程执行的消息。
pub(crate) type BackgroundTaskMessage = Box<dyn FnOnce(&mut GongwenApp) + Send>;

/// 任务通道集合。调用方只通过 [`Self::spawn`] / [`Self::spawn_guarded`] 投递；
/// 轮询时用 `take_pending` / `set_pending` 与 `GongwenApp` 交换，保证回调里新
/// 投递的任务不会丢失。
#[derive(Default)]
pub(crate) struct TaskCenter {
    pending: Vec<Receiver<BackgroundTaskMessage>>,
}

impl TaskCenter {
    /// 在后台线程执行耗时纯计算/读盘 `work`，完成后回主线程执行 `on_done`。
    /// worker 自动携带父线程捕获的密钥句柄快照，不依赖也不修改进程全局句柄。
    pub(crate) fn spawn<R: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce() -> R + Send + 'static,
        on_done: impl FnOnce(&mut GongwenApp, R) + Send + 'static,
    ) {
        let worker_ctx = WorkerContextSnapshot::capture();
        let (tx, rx) = mpsc::channel::<BackgroundTaskMessage>();
        self.pending.push(rx);
        let wake = ctx.clone();
        std::thread::spawn(move || {
            let value = {
                let _worker_scope = worker_ctx.enter();
                work()
            };
            let message: BackgroundTaskMessage = Box::new(move |app| on_done(app, value));
            if tx.send(message).is_ok() {
                wake.request_repaint();
            }
        });
    }

    /// 强制 `WorkspaceGuard` 的后台任务：完成回到主线程时先校验工作区未切换/锁定，
    /// 一致才调 `on_done`，否则调 `on_stale`（用于回滚资源或写中性提示）。
    pub(crate) fn spawn_guarded<R: Send + 'static>(
        &mut self,
        ctx: &egui::Context,
        work: impl FnOnce() -> R + Send + 'static,
        on_done: impl FnOnce(&mut GongwenApp, R) + Send + 'static,
        on_stale: impl FnOnce(&mut GongwenApp, R) + Send + 'static,
    ) {
        let guard = WorkspaceGuard::capture();
        self.spawn(ctx, work, move |app, value| {
            if guard.verify().is_ok() {
                on_done(app, value);
            } else {
                on_stale(app, value);
            }
        });
    }

    pub(crate) fn take_pending(&mut self) -> Vec<Receiver<BackgroundTaskMessage>> {
        std::mem::take(&mut self.pending)
    }

    pub(crate) fn set_pending(&mut self, pending: Vec<Receiver<BackgroundTaskMessage>>) {
        self.pending = pending;
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }
}
