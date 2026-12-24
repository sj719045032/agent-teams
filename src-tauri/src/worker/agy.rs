use crate::attachments;
use crate::logging;
use crate::worker::{enriched_path_env, kill_process_group, WorkerEvent, WorkerPool};
use serde_json::Value;
use std::collections::HashMap;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, oneshot};

pub struct AgyRunOptions {
    pub agy_path: String,
    pub task_id: String,
    pub run_id: u64,
    pub workdir: String,
    pub prompt: String,
    pub mode: String, // turbo | auto | accept-edits | plan
    pub model: String,
    pub conversation_id: Option<String>,
    pub skip_permissions: bool,
    pub attachment_paths: Vec<String>,
}

fn format_tool_summary(step_obj: &Value) -> (String, String, bool) {
    let tool_name = step_obj
        .get("tool_name")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let state = step_obj
        .get("state")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let is_error = state.eq_ignore_ascii_case("ERROR");

    let param_hint = step_obj
        .get("tool_info")
        .and_then(|ti| ti.get("parameters"))
        .and_then(|p| {
            p.get("Path")
                .or_else(|| p.get("AbsolutePath"))
                .or_else(|| p.get("CommandLine"))
                .or_else(|| p.get("Query"))
                .or_else(|| p.get("TargetFile"))
                .and_then(|v| v.as_str())
        })
        .map(|s| {
            let short: String = s.chars().take(64).collect();
            if s.chars().count() > 64 {
                format!("{}…", short)
            } else {
                short
            }
        })
        .unwrap_or_default();

    let label = match tool_name {
        "read_file" | "view_file" => "读取文件",
        "write_file" | "write_to_file" => "写入文件",
        "edit_file" | "replace_file_content" | "multi_replace_file_content" => "修改代码",
        "run_command" => "执行命令",
        "grep_search" | "find_by_name" => "搜索代码",
        "list_dir" => "浏览目录",
        other => other,
    };

    let summary = if param_hint.is_empty() {
        format!("{} ({})", label, state.to_lowercase())
    } else if is_error {
        format!("⚠ {} 失败: {}", label, param_hint)
    } else {
        format!("{}: {}", label, param_hint)
    };
    let raw = format!("[tool:{} {}] {}", tool_name, state, param_hint);
    (summary, raw, is_error)
}

pub async fn run_agy_worker(
    opts: AgyRunOptions,
    workers: Arc<WorkerPool>,
    event_tx: mpsc::UnboundedSender<WorkerEvent>,
    mut cancel_rx: oneshot::Receiver<()>,
) {
    // Map our 4 user-facing modes to exact agy CLI flags:
    // - turbo        => --mode auto --dangerously-skip-permissions (full autonomous, zero blocks)
    // - auto         => --mode auto
    // - accept-edits => --mode accept-edits
    // - plan         => --mode plan
    let (cli_mode, auto_skip_perms) = match opts.mode.as_str() {
        "turbo" => ("auto", true),
        "accept-edits" => ("accept-edits", false),
        "plan" => ("plan", false),
        _ => ("auto", false),
    };

    let effective_prompt = if opts.attachment_paths.is_empty() {
        opts.prompt.clone()
    } else {
        let list = opts
            .attachment_paths
            .iter()
            .enumerate()
            .map(|(i, p)| format!("{}. {}", i + 1, p))
            .collect::<Vec<_>>()
            .join("\n");
        format!(
            "{}\n\n[用户附带了以下图片附件，请先调用 read_file 工具查看图片内容再结合执行]\n{}",
            opts.prompt, list
        )
    };

    let mut cmd = Command::new(&opts.agy_path);
    cmd.current_dir(&opts.workdir)
        .env("PATH", enriched_path_env())
        .arg("-p")
        .arg(&effective_prompt)
        .arg("--output-format")
        .arg("stream-json")
        .arg("--disable-slash-commands")
        .arg("--mode")
        .arg(cli_mode)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null())
        .kill_on_drop(true);

    #[cfg(unix)]
    {
        cmd.process_group(0);
    }

    if !opts.attachment_paths.is_empty() {
        let att_dir = attachments::attachments_dir();
        let _ = std::fs::create_dir_all(&att_dir);
        cmd.arg("--add-dir").arg(att_dir.to_string_lossy().to_string());
    }

    let (base_model, effort) = crate::worker::provider::split_model_and_effort(&opts.model);
    if !base_model.is_empty() {
        cmd.arg("--model").arg(base_model);
    }
    if let Some(eff) = effort {
        cmd.arg("--effort").arg(eff);
    }

    if opts.skip_permissions || auto_skip_perms {
        cmd.arg("--dangerously-skip-permissions");
    }

    if let Some(ref cid) = opts.conversation_id {
        if !cid.is_empty() {
            cmd.arg("--conversation").arg(cid);
        }
    }

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("无法启动 agy ({}): {}", opts.agy_path, e);
            logging::error("worker", &msg);
            let _ = event_tx.send(WorkerEvent::Error {
                task_id: opts.task_id,
                run_id: opts.run_id,
                message: msg,
            });
            return;
        }
    };

    let child_pid = child.id().unwrap_or(0);
    if child_pid > 0 {
        workers.set_pid(&opts.task_id, opts.run_id, child_pid);
    }

    let stdout = match child.stdout.take() {
        Some(s) => s,
        None => {
            let _ = event_tx.send(WorkerEvent::Error {
                task_id: opts.task_id,
                run_id: opts.run_id,
                message: "无法捕获 agy 标准输出".to_string(),
            });
            return;
        }
    };

    let task_id_for_stderr = opts.task_id.clone();
    let stderr = child.stderr.take();
    let stderr_handle = tokio::spawn(async move {
        let mut buf = String::new();
        if let Some(se) = stderr {
            let mut reader = BufReader::new(se).lines();
            while let Ok(Some(line)) = reader.next_line().await {
                logging::warn(
                    "worker-stderr",
                    &format!("[{}] {}", task_id_for_stderr, line),
                );
                if buf.len() < 8000 {
                    buf.push_str(&line);
                    buf.push('\n');
                }
            }
        }
        buf
    });

    let mut reader = BufReader::new(stdout).lines();
    let mut saw_result = false;
    let mut accumulated_response = String::new();
    // Coalesce agent_response text_deltas per step_index so DB isn't spammed with 4-char chunks!
    let mut response_buffers: HashMap<i64, String> = HashMap::new();
    let mut last_preview_emit = Instant::now() - Duration::from_secs(10);
    let mut last_stream_emit = Instant::now() - Duration::from_secs(10);
    let mut failed_tools: Vec<String> = Vec::new();

    loop {
        tokio::select! {
            _ = &mut cancel_rx => {
                kill_process_group(child_pid);
                let _ = child.kill().await;
                let _ = event_tx.send(WorkerEvent::Stopped {
                    task_id: opts.task_id.clone(),
                    run_id: opts.run_id,
                });
                return;
            }
            line_res = reader.next_line() => {
                match line_res {
                    Ok(Some(line)) => {
                        let trimmed = line.trim();
                        if trimmed.is_empty() {
                            continue;
                        }
                        match serde_json::from_str::<Value>(trimmed) {
                            Ok(val) => {
                            let evt_kind = val.get("event").and_then(|v| v.as_str()).unwrap_or("");
                            match evt_kind {
                                "init" => {
                                    if let Some(cid) = val.get("conversation_id").and_then(|v| v.as_str()) {
                                        let resolved_model = val
                                            .get("init")
                                            .and_then(|i| i.get("model"))
                                            .and_then(|v| v.as_str())
                                            .map(|s| s.to_string());
                                        let _ = event_tx.send(WorkerEvent::Init {
                                            task_id: opts.task_id.clone(),
                                            run_id: opts.run_id,
                                            conversation_id: cid.to_string(),
                                            model: resolved_model,
                                        });
                                    }
                                }
                                "step_update" => {
                                    if let Some(su) = val.get("step_update") {
                                        let step_index = su.get("step_index").and_then(|v| v.as_i64()).unwrap_or(0);
                                        let step_type = su.get("step_type").and_then(|v| v.as_str()).unwrap_or("step");
                                        let state = su.get("state").and_then(|v| v.as_str()).unwrap_or("");
                                        let total_tokens = su
                                            .get("usage")
                                            .and_then(|u| u.get("total_tokens"))
                                            .and_then(|v| v.as_i64());

                                        match step_type {
                                            "tool" => {
                                                let (summary, raw, is_err) = format_tool_summary(su);
                                                if is_err {
                                                    failed_tools.push(summary.clone());
                                                }
                                                // Record ACTIVE (so user sees what tool is running) or ERROR; skip redundant DONE spam unless error
                                                if state.eq_ignore_ascii_case("ACTIVE") || is_err {
                                                    let _ = event_tx.send(WorkerEvent::Step {
                                                        task_id: opts.task_id.clone(),
                                                        run_id: opts.run_id,
                                                        step_index: Some(step_index),
                                                        step_type: "tool".to_string(),
                                                        summary_text: summary,
                                                        raw_content: raw,
                                                        total_tokens,
                                                    });
                                                }
                                            }
                                            "agent_response" => {
                                                if let Some(delta) = su.get("text_delta").and_then(|v| v.as_str()) {
                                                    accumulated_response.push_str(delta);
                                                    response_buffers.entry(step_index).or_default().push_str(delta);
                                                }
                                                if state.eq_ignore_ascii_case("DONE") {
                                                    let full_step = response_buffers.remove(&step_index).unwrap_or_default();
                                                    let _ = event_tx.send(WorkerEvent::Stream {
                                                        task_id: opts.task_id.clone(),
                                                        run_id: opts.run_id,
                                                        active: false,
                                                        text: String::new(),
                                                    });
                                                    let clean = full_step.trim();
                                                    if !clean.is_empty() {
                                                        let preview: String = clean.chars().take(72).collect();
                                                        let _ = event_tx.send(WorkerEvent::Step {
                                                            task_id: opts.task_id.clone(),
                                                            run_id: opts.run_id,
                                                            step_index: Some(step_index),
                                                            step_type: "agent_response".to_string(),
                                                            summary_text: preview,
                                                            raw_content: clean.to_string(),
                                                            total_tokens,
                                                        });
                                                    }
                                                } else {
                                                    // Fast in-memory live stream for focused modal (~120ms throttle, zero SQLite writes)
                                                    if last_stream_emit.elapsed() >= Duration::from_millis(120) {
                                                        last_stream_emit = Instant::now();
                                                        let buf = response_buffers.get(&step_index).cloned().unwrap_or_default();
                                                        if !buf.trim().is_empty() {
                                                            let _ = event_tx.send(WorkerEvent::Stream {
                                                                task_id: opts.task_id.clone(),
                                                                run_id: opts.run_id,
                                                                active: true,
                                                                text: buf,
                                                            });
                                                        }
                                                    }
                                                    if last_preview_emit.elapsed() >= Duration::from_millis(550) {
                                                        last_preview_emit = Instant::now();
                                                        let buf = response_buffers.get(&step_index).map(|s| s.as_str()).unwrap_or("");
                                                        let tail: String = buf.trim().chars().rev().take(68).collect::<String>().chars().rev().collect();
                                                        let preview = if tail.is_empty() {
                                                            "正在生成回复...".to_string()
                                                        } else {
                                                            format!("回复中: {}", tail.replace('\n', " "))
                                                        };
                                                        let _ = event_tx.send(WorkerEvent::Preview {
                                                            task_id: opts.task_id.clone(),
                                                            run_id: opts.run_id,
                                                            summary_text: preview,
                                                            total_tokens,
                                                        });
                                                    }
                                                }
                                            }
                                            "thinking" => {
                                                if last_preview_emit.elapsed() >= Duration::from_millis(700) {
                                                    last_preview_emit = Instant::now();
                                                    let _ = event_tx.send(WorkerEvent::Preview {
                                                        task_id: opts.task_id.clone(),
                                                        run_id: opts.run_id,
                                                        summary_text: "思考分析中...".to_string(),
                                                        total_tokens,
                                                    });
                                                }
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                                "result" => {
                                    saw_result = true;
                                    if let Some(res) = val.get("result") {
                                        let status = res.get("status").and_then(|v| v.as_str()).unwrap_or("SUCCESS");
                                        let response = res
                                            .get("response")
                                            .and_then(|v| v.as_str())
                                            .map(|s| s.to_string())
                                            .filter(|s| !s.trim().is_empty())
                                            .unwrap_or_else(|| accumulated_response.clone());
                                        let total_tokens = res
                                            .get("usage")
                                            .and_then(|u| u.get("total_tokens"))
                                            .and_then(|v| v.as_i64());
                                        let mut denied_actions: Vec<String> = res
                                            .get("denied_actions")
                                            .and_then(|v| v.as_array())
                                            .map(|arr| {
                                                arr.iter()
                                                    .map(|item| {
                                                        item.get("tool_name")
                                                            .or_else(|| item.get("action"))
                                                            .or_else(|| item.get("reason"))
                                                            .and_then(|x| x.as_str())
                                                            .map(|s| s.to_string())
                                                            .unwrap_or_else(|| item.to_string())
                                                    })
                                                    .collect()
                                            })
                                            .unwrap_or_default();

                                        // If agy returned empty response + tool error in non-turbo mode, surface as permission block
                                        if denied_actions.is_empty() && response.trim().is_empty() && !failed_tools.is_empty() && !auto_skip_perms {
                                            denied_actions.push(failed_tools.last().cloned().unwrap_or_else(|| "需要执行权限".to_string()));
                                        }

                                        if status.eq_ignore_ascii_case("SUCCESS") {
                                            let _ = event_tx.send(WorkerEvent::Done {
                                                task_id: opts.task_id.clone(),
                                                run_id: opts.run_id,
                                                response,
                                                total_tokens,
                                                denied_actions,
                                            });
                                        } else {
                                            let err_msg = res
                                                .get("error")
                                                .and_then(|v| v.as_str())
                                                .unwrap_or("任务执行返回非成功状态")
                                                .to_string();
                                            let _ = event_tx.send(WorkerEvent::Error {
                                                task_id: opts.task_id.clone(),
                                                run_id: opts.run_id,
                                                message: err_msg,
                                            });
                                        }
                                    }
                                }
                                _ => {}
                            }
                            }
                            Err(_) => {
                                logging::warn(
                                    "worker-stdout",
                                    &format!(
                                        "[{}] non-json: {}",
                                        opts.task_id,
                                        trimmed.chars().take(240).collect::<String>()
                                    ),
                                );
                            }
                        }
                    }
                    Ok(None) => break,
                    Err(_) => break,
                }
            }
        }
    }

    let exit_status = child.wait().await;
    let stderr_text = stderr_handle.await.unwrap_or_default();

    if !saw_result {
        match exit_status {
            Ok(st) if st.success() => {
                let _ = event_tx.send(WorkerEvent::Done {
                    task_id: opts.task_id,
                    run_id: opts.run_id,
                    response: if accumulated_response.trim().is_empty() {
                        "任务已执行结束。".to_string()
                    } else {
                        accumulated_response
                    },
                    total_tokens: None,
                    denied_actions: vec![],
                });
            }
            Ok(st) => {
                let msg = if stderr_text.trim().is_empty() {
                    format!("agy 异常退出 (code: {:?})", st.code())
                } else {
                    format!("agy 异常退出: {}", stderr_text.trim())
                };
                let _ = event_tx.send(WorkerEvent::Error {
                    task_id: opts.task_id,
                    run_id: opts.run_id,
                    message: msg,
                });
            }
            Err(e) => {
                let _ = event_tx.send(WorkerEvent::Error {
                    task_id: opts.task_id,
                    run_id: opts.run_id,
                    message: format!("等待 agy 进程失败: {}", e),
                });
            }
        }
    }
}
