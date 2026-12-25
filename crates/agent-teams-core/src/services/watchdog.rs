//! Background stall watchdog monitoring running tasks for silent hangs.

use crate::i18n;
use crate::orchestrator::Orchestrator;
use crate::services::report_batch::{CallbackSignal, SystemCallbackEvent};
use chrono::Utc;
use std::collections::HashSet;
use std::sync::Arc;

impl Orchestrator {
    pub(crate) async fn run_stall_watchdog(self: Arc<Self>) {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(30));
        loop {
            interval.tick().await;
            let timeout_mins = self
                .db
                .load_settings()
                .map(|s| s.stall_timeout_minutes)
                .unwrap_or(8)
                .max(1);
            let threshold_ms = timeout_mins * 60 * 1000;
            let now = Utc::now().timestamp_millis();

            if let Ok(tasks) = self.db.list_tasks(false) {
                let mut to_notify = Vec::new();
                {
                    let mut notified = self
                        .stalled_notified
                        .lock()
                        .unwrap_or_else(|e| e.into_inner());
                    let active_ids: HashSet<String> = tasks
                        .iter()
                        .filter(|t| t.status == "running")
                        .map(|t| t.id.clone())
                        .collect();
                    notified.retain(|id| active_ids.contains(id));

                    for t in tasks {
                        if t.status == "running" && !notified.contains(&t.id) {
                            let is_swarm_wait = t.latest_step_text.contains("等待团队")
                                || t.latest_step_text.contains("Swarm")
                                || t.latest_step_text.contains("swarm_wait");
                            let effective_threshold = if is_swarm_wait {
                                threshold_ms.saturating_mul(3)
                            } else {
                                threshold_ms
                            };
                            if now - t.last_activity_at >= effective_threshold {
                                notified.insert(t.id.clone());
                                to_notify.push(t);
                            }
                        }
                    }
                }

                for t in to_notify {
                    let mins = (now - t.last_activity_at) / 60_000;
                    let detail = format!(
                        "该任务已连续 {} 分钟没有新步骤输出（最后状态：{}），可能卡在长命令或外部依赖上。",
                        mins, t.latest_step_text
                    );
                    let loc = i18n::normalize_locale(
                        &self
                            .db
                            .load_settings()
                            .map(|s| s.language)
                            .unwrap_or_default(),
                    );
                    let stall_detail = match loc {
                        i18n::Locale::ZhCn => format!("已 {} 分钟无新进展", mins),
                        i18n::Locale::EnUs => format!("No output for {}m", mins),
                    };
                    let notif = i18n::notification_text_with_detail(
                        "stalled",
                        &t.project_name,
                        &t.title,
                        Some(&stall_detail),
                        loc,
                    );
                    self.send_native_notification(&notif.title, &notif.body);
                    let _ = self.system_callback_tx.send(CallbackSignal::Event(
                        SystemCallbackEvent {
                            task_id: t.id,
                            project_name: t.project_name,
                            task_title: t.title,
                            kind: "stalled".to_string(),
                            detail,
                        },
                    ));
                }
            }
        }
    }
}
