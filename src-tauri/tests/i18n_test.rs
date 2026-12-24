#[path = "../src/i18n.rs"]
mod i18n;

use i18n::{
    master_busy_text, master_language_instruction, master_tool_title, normalize_locale,
    notification_text, notification_text_with_detail, status_label, Locale,
};

#[test]
fn normalize_locale_handles_variants_and_fallbacks() {
    assert_eq!(normalize_locale("zh-CN"), Locale::ZhCn);
    assert_eq!(normalize_locale("zh_CN"), Locale::ZhCn);
    assert_eq!(normalize_locale("zh-Hans"), Locale::ZhCn);
    assert_eq!(normalize_locale("zh"), Locale::ZhCn);
    assert_eq!(normalize_locale("Chinese"), Locale::ZhCn);

    assert_eq!(normalize_locale("en-US"), Locale::EnUs);
    assert_eq!(normalize_locale("en_US"), Locale::EnUs);
    assert_eq!(normalize_locale("en-GB"), Locale::EnUs);
    assert_eq!(normalize_locale("EN"), Locale::EnUs);
    assert_eq!(normalize_locale("english"), Locale::EnUs);

    assert_eq!(normalize_locale(""), Locale::ZhCn);
    assert_eq!(normalize_locale("   "), Locale::ZhCn);
    assert_eq!(normalize_locale("ja-JP"), Locale::ZhCn);
}

#[test]
fn locale_codes_display_and_serde_roundtrip() {
    assert_eq!(Locale::default(), Locale::ZhCn);
    assert_eq!(Locale::ZhCn.as_code(), "zh-CN");
    assert_eq!(Locale::EnUs.as_code(), "en-US");
    assert_eq!(Locale::ZhCn.display_name(), "简体中文");
    assert_eq!(Locale::EnUs.display_name(), "English");
    assert_eq!(Locale::ZhCn.to_string(), "zh-CN");
    assert_eq!(Locale::EnUs.to_string(), "en-US");

    let zh_json = serde_json::to_string(&Locale::ZhCn).expect("serialize zh-CN");
    let en_json = serde_json::to_string(&Locale::EnUs).expect("serialize en-US");
    assert_eq!(zh_json, "\"zh-CN\"");
    assert_eq!(en_json, "\"en-US\"");

    let zh_back: Locale = serde_json::from_str(&zh_json).expect("deserialize zh-CN");
    let en_back: Locale = serde_json::from_str(&en_json).expect("deserialize en-US");
    assert_eq!(zh_back, Locale::ZhCn);
    assert_eq!(en_back, Locale::EnUs);
}

#[test]
fn master_language_instruction_covers_next_actions_and_locale() {
    let zh = master_language_instruction(Locale::ZhCn);
    let en = master_language_instruction(Locale::EnUs);

    assert!(zh.contains("zh-CN"));
    assert!(zh.contains("简体中文"));
    assert!(zh.contains("<next_actions>"));

    assert!(en.contains("en-US"));
    assert!(en.contains("English"));
    assert!(en.contains("<next_actions>"));
}

#[test]
fn status_label_translates_all_task_statuses() {
    let statuses = [
        ("queued", "排队中", "Queued"),
        ("running", "运行中", "Running"),
        ("waiting_input", "待处理", "Needs Attention"),
        ("done", "已完成", "Done"),
        ("error", "报错", "Error"),
        ("stopped", "已停止", "Stopped"),
        ("archived", "已归档", "Archived"),
        ("stalled", "疑似卡住", "Stalled"),
    ];

    for (raw, expected_zh, expected_en) in statuses {
        assert_eq!(status_label(raw, Locale::ZhCn), expected_zh);
        assert_eq!(status_label(raw, Locale::EnUs), expected_en);
    }

    assert_eq!(status_label("  RUNNING  ", Locale::EnUs), "Running");
    assert_eq!(status_label("other", Locale::ZhCn), "未知状态");
    assert_eq!(status_label("other", Locale::EnUs), "Unknown");
}

#[test]
fn notification_text_formats_all_kinds_and_details() {
    let done_zh = notification_text("done", "agent-teams", "新增 i18n 模块", Locale::ZhCn);
    assert!(done_zh.title.contains("[agent-teams]"));
    assert!(done_zh.title.contains("已完成"));
    assert!(done_zh.body.contains("新增 i18n 模块"));

    let done_en = notification_text("done", "agent-teams", "Add i18n module", Locale::EnUs);
    assert!(done_en.title.contains("[agent-teams]"));
    assert!(done_en.title.contains("Completed"));
    assert!(done_en.body.contains("Add i18n module"));

    let wait_en = notification_text("waiting_input", "repo-a", "Run migration", Locale::EnUs);
    assert!(wait_en.title.contains("Attention"));

    let err_zh = notification_text_with_detail(
        "error",
        "repo-a",
        "构建修复",
        Some("exit code 1"),
        Locale::ZhCn,
    );
    assert!(err_zh.title.contains("出错"));
    assert!(err_zh.body.contains("构建修复"));
    assert!(err_zh.body.contains("exit code 1"));

    let stalled_en = notification_text_with_detail(
        "stalled",
        "repo-b",
        "Long test suite",
        Some("No output for 8m"),
        Locale::EnUs,
    );
    assert!(stalled_en.title.contains("Stalled"));
    assert!(stalled_en.body.contains("No output for 8m"));

    let stopped_zh = notification_text("stopped", "repo-c", "重构", Locale::ZhCn);
    assert!(stopped_zh.title.contains("已停止"));

    let fallback_en = notification_text("custom", "repo-d", "Ping", Locale::EnUs);
    assert!(fallback_en.title.contains("Task Update"));
}

#[test]
fn master_tool_title_and_busy_text_localized() {
    assert_eq!(
        master_tool_title("dispatch_task", Locale::ZhCn),
        "派发子 Agent 任务"
    );
    assert_eq!(
        master_tool_title("dispatch_task", Locale::EnUs),
        "Dispatch worker task"
    );
    assert_eq!(
        master_tool_title("scan_local_repos", Locale::EnUs),
        "Scan local repositories"
    );
    assert_eq!(master_tool_title("", Locale::ZhCn), "执行调度工具");
    assert_eq!(master_tool_title("", Locale::EnUs), "Run orchestration tool");
    assert_eq!(master_tool_title("custom_tool", Locale::EnUs), "custom_tool");

    assert_eq!(
        master_busy_text("派发子 Agent 任务", Locale::ZhCn),
        "总控正在派发子 Agent 任务..."
    );
    assert_eq!(
        master_busy_text("Dispatch worker task", Locale::EnUs),
        "Master: Dispatch worker task..."
    );
}
