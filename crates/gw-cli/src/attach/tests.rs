use tempfile::TempDir;

use super::*;

fn test_args(dsh_home: PathBuf, plugin_path: PathBuf, dry_run: bool, apply: bool) -> AttachArgs {
    AttachArgs {
        detect: true,
        dry_run,
        apply,
        dsh_home: Some(dsh_home),
        gateway_url: "http://127.0.0.1:8787/".to_string(),
        plugin_path: Some(plugin_path),
        db: None,
    }
}

#[test]
fn attach_dry_run_never_writes_and_apply_is_idempotent_and_non_clobbering() {
    let tmp = TempDir::new().expect("tempdir");
    let home = tmp.path().join("home");
    let dsh_home = tmp.path().join("dsh");
    std::fs::create_dir_all(home.join(".codex")).expect("codex");
    std::fs::create_dir_all(home.join(".gemini")).expect("gemini");
    std::fs::create_dir_all(&dsh_home).expect("dsh");

    let existing_patch = r#"- insert:
    - id: user-custom-plugin
      name: "@user/custom"
      config:
        flag: true
    - id: mcp-manager
      name: "@deepseek-ai/dsh-mcp-manager"
      config:
        servers:
          existing_server:
            transport: stdio
            command: node
"#;
    std::fs::write(dsh_home.join("cordis.patch.yml"), existing_patch).expect("write patch");
    std::fs::write(
        home.join(".claude.json"),
        r#"{"mcpServers":{"user_srv":{"command":"npx"}},"custom":42}"#,
    )
    .expect("claude");
    std::fs::write(
        home.join(".codex").join("config.toml"),
        "# keep comment\n[mcp_servers.user_codex]\ncommand = \"uvx\"\n",
    )
    .expect("codex");
    std::fs::write(
        home.join(".gemini").join("settings.json"),
        r#"{"mcpServers":{"user_gem":{"command":"python"}},"other":"val"}"#,
    )
    .expect("gemini");

    let plugin_path = tmp
        .path()
        .join("companion/dsh-plugin-gateway-bridge/dist/index.js");
    std::fs::create_dir_all(plugin_path.parent().expect("parent")).expect("mkdir");
    std::fs::write(&plugin_path, "// bridge").expect("write dummy bridge");

    let env = AttachEnvironment {
        home_dir: Some(home.clone()),
        dsh_home_env: None,
        cwd: tmp.path().to_path_buf(),
        default_db_path: tmp.path().join("missing.db"),
    };

    // Dry run does not mutate
    let mut dry_out = Vec::new();
    run_attach(
        &test_args(dsh_home.clone(), plugin_path.clone(), true, false),
        &env,
        &mut dry_out,
    )
    .expect("dry run");
    assert_eq!(
        std::fs::read_to_string(dsh_home.join("cordis.patch.yml")).expect("read"),
        existing_patch
    );

    // First apply
    let mut apply_out = Vec::new();
    run_attach(
        &test_args(dsh_home.clone(), plugin_path.clone(), false, true),
        &env,
        &mut apply_out,
    )
    .expect("first apply");

    let patch_after_first =
        std::fs::read_to_string(dsh_home.join("cordis.patch.yml")).expect("read patch");
    assert!(patch_after_first.contains("user-custom-plugin"));
    assert!(patch_after_first.contains("existing_server"));
    assert!(patch_after_first.contains("gateway-bridge"));
    assert!(patch_after_first.contains("@deepseek-ai/dsh-llm-pi-ai/provider"));
    assert!(patch_after_first.contains("maxRetries: 0"));
    assert!(!patch_after_first.contains("apiKeyEnv"));
    // Merged into mcp-manager.servers without adding conflicting mcp-server-gateway row
    assert!(!patch_after_first.contains("mcp-server-gateway"));

    // Second apply is idempotent
    let mut second_out = Vec::new();
    run_attach(
        &test_args(dsh_home.clone(), plugin_path, false, true),
        &env,
        &mut second_out,
    )
    .expect("second apply");
    let patch_after_second =
        std::fs::read_to_string(dsh_home.join("cordis.patch.yml")).expect("read patch 2");
    assert_eq!(patch_after_first, patch_after_second);
    assert!(String::from_utf8(second_out)
        .expect("utf8")
        .contains("[unchanged]"));

    // Codex comment and existing table preserved
    let codex_after =
        std::fs::read_to_string(home.join(".codex").join("config.toml")).expect("codex");
    assert!(codex_after.contains("# keep comment"));
    assert!(codex_after.contains("[mcp_servers.user_codex]"));
    assert!(codex_after.contains("url = \"http://127.0.0.1:8787/mcp\""));

    assert_json_host_configs_preserved(&home);
}

fn assert_json_host_configs_preserved(home: &Path) {
    let claude_after: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(home.join(".claude.json")).expect("claude"))
            .expect("claude json");
    assert_eq!(claude_after["custom"], 42);
    assert!(claude_after["mcpServers"]["user_srv"].is_object());
    assert_eq!(
        claude_after["mcpServers"]["gateway"]["url"],
        "http://127.0.0.1:8787/mcp"
    );

    let gemini_after: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(home.join(".gemini").join("settings.json")).expect("gemini"),
    )
    .expect("gemini json");
    assert_eq!(gemini_after["other"], "val");
    assert!(gemini_after["mcpServers"]["user_gem"].is_object());
    assert_eq!(
        gemini_after["mcpServers"]["gateway"]["httpUrl"],
        "http://127.0.0.1:8787/mcp"
    );
}

#[test]
fn attach_initializes_absent_cordis_patch_with_standalone_mcp_server_row() {
    let tmp = TempDir::new().expect("tempdir");
    let dsh_home = tmp.path().join("fresh_dsh");
    let plugin_path = tmp.path().join("dist/index.js");

    let env = AttachEnvironment {
        home_dir: Some(tmp.path().join("home")),
        dsh_home_env: None,
        cwd: tmp.path().to_path_buf(),
        default_db_path: tmp.path().join("missing.db"),
    };

    let mut out = Vec::new();
    run_attach(
        &test_args(dsh_home.clone(), plugin_path, false, true),
        &env,
        &mut out,
    )
    .expect("apply fresh dsh");

    let content = std::fs::read_to_string(dsh_home.join("cordis.patch.yml")).expect("read patch");
    assert!(content.contains("gateway-bridge"));
    assert!(content.contains("llm-pi-ai-gateway"));
    assert!(content.contains("mcp-server-gateway"));
    assert!(content.contains("@deepseek-ai/dsh-mcp-manager/server"));
    assert!(!content.contains("apiKeyEnv"));
}
