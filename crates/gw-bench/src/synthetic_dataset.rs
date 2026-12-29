use std::fmt::Write as _;

use gw_core::{HarnessPolicy, ProjectClassification, WorkflowScene};

use crate::synthetic_templates::{TemplateSeed, ASK_TEMPLATES, TUTOR_TEMPLATES};
use crate::types::{
    GroundTruthTriageLabels, GuardSignal, ObservableTriageInput, RecommendedTier, SignalType,
};

const REFACTOR_TEMPLATES: [TemplateSeed; 5] = [
    TemplateSeed {
        scene: WorkflowScene::Refactor,
        classification: ProjectClassification::PublicL1,
        signal: SignalType::HumanTurn,
        tier: RecommendedTier::FlashGuided,
        raw_len: 58,
        secret_hits: 0,
        guards: &[],
        title: None,
        workspace: Some("oss/ui-kit"),
        prompt: "修复 badge 组件里的边框样式并新增一个紧凑尺寸按钮测试",
        human_override: false,
    },
    TemplateSeed {
        scene: WorkflowScene::Refactor,
        classification: ProjectClassification::PublicL1,
        signal: SignalType::HumanTurn,
        tier: RecommendedTier::FlagshipMinimal,
        raw_len: 165,
        secret_hits: 0,
        guards: &[GuardSignal::SkillCandidate],
        title: Some("Refactor Streaming Middleware"),
        workspace: Some("oss/gateway"),
        prompt: "按 AGENTS.md 规范与 TDD 流程重构多文件 SSE normalizer 状态机架构，消除克隆开销并补齐边界单测以覆盖跨包分片场景。",
        human_override: false,
    },
    TemplateSeed {
        scene: WorkflowScene::Refactor,
        classification: ProjectClassification::InternalL2,
        signal: SignalType::HumanTurn,
        tier: RecommendedTier::PrivateElastic,
        raw_len: 4850,
        secret_hits: 1,
        guards: &[
            GuardSignal::FoldableLog,
            GuardSignal::ThrashingOrPushback,
            GuardSignal::SecretHit,
        ],
        title: None,
        workspace: Some("ssh-remote+<PRIVATE_IP>/billing-core"),
        prompt: "为什么还不行？内网 token 刷新模块重构后还是报错死循环，带着 [GATEWAY_REDACTED_SECRET] 跑实验又失败了，速速修复！",
        human_override: false,
    },
    TemplateSeed {
        scene: WorkflowScene::Refactor,
        classification: ProjectClassification::PublicL1,
        signal: SignalType::SubagentTurn,
        tier: RecommendedTier::FlagshipMinimal,
        raw_len: 140,
        secret_hits: 0,
        guards: &[GuardSignal::SkillCandidate],
        title: None,
        workspace: Some("subagent-impl-worker"),
        prompt: "[SUBAGENT] 编写并实现新的 skill 插件组件方案，按照 TDD 规范搭建隔离测试夹具并清理冗余模块导出接口。",
        human_override: false,
    },
    TemplateSeed {
        scene: WorkflowScene::Refactor,
        classification: ProjectClassification::SecretL3,
        signal: SignalType::HumanTurn,
        tier: RecommendedTier::PrivateElastic,
        raw_len: 152,
        secret_hits: 0,
        guards: &[],
        title: None,
        workspace: Some("secret_l3_vault/enclave"),
        prompt: "[SYNTHETIC_SECRET_L3] 在涉密气隙节点实现零明文密钥轮换模块并编写完整的故障注入 TDD 测试用例。",
        human_override: false,
    },
];

const REVIEW_TEMPLATES: [TemplateSeed; 5] = [
    TemplateSeed {
        scene: WorkflowScene::Review,
        classification: ProjectClassification::PublicL1,
        signal: SignalType::HumanTurn,
        tier: RecommendedTier::FlagshipMinimal,
        raw_len: 92,
        secret_hits: 0,
        guards: &[GuardSignal::SkillCandidate],
        title: Some("Code Review Gate"),
        workspace: Some("oss/gateway"),
        prompt: "请对照 CLAUDE.md 规范严格审查这个 PR 的并发锁边界，核查有没有死锁或越权问题",
        human_override: true,
    },
    TemplateSeed {
        scene: WorkflowScene::Review,
        classification: ProjectClassification::PublicL1,
        signal: SignalType::HumanTurn,
        tier: RecommendedTier::FlashGuided,
        raw_len: 54,
        secret_hits: 0,
        guards: &[],
        title: None,
        workspace: Some("oss/blog-drafts"),
        prompt: "帮我润色并去 AI 味：检查一下这段简短说明文字有没有语病",
        human_override: false,
    },
    TemplateSeed {
        scene: WorkflowScene::Review,
        classification: ProjectClassification::InternalL2,
        signal: SignalType::HumanTurn,
        tier: RecommendedTier::PrivateElastic,
        raw_len: 4600,
        secret_hits: 1,
        guards: &[
            GuardSignal::FoldableLog,
            GuardSignal::ThrashingOrPushback,
            GuardSignal::SecretHit,
        ],
        title: None,
        workspace: Some("internal/secops-audit"),
        prompt: "我不满意上一轮内网 audit 结果，[GATEWAY_REDACTED_SECRET] 泄露风险没完全搞定，重新审校并核对所有 secret 边界！",
        human_override: false,
    },
    TemplateSeed {
        scene: WorkflowScene::Review,
        classification: ProjectClassification::PublicL1,
        signal: SignalType::SubagentTurn,
        tier: RecommendedTier::FlagshipMinimal,
        raw_len: 132,
        secret_hits: 0,
        guards: &[],
        title: None,
        workspace: Some("subagent-spec-reviewer"),
        prompt: "[SUBAGENT] 执行双轴论文符号定义审查与 preregistration 一致性 verify，核查每个公式符号是否先定义后使用。",
        human_override: false,
    },
    TemplateSeed {
        scene: WorkflowScene::Review,
        classification: ProjectClassification::SecretL3,
        signal: SignalType::HumanTurn,
        tier: RecommendedTier::PrivateElastic,
        raw_len: 128,
        secret_hits: 0,
        guards: &[],
        title: None,
        workspace: Some("airgap-secret-audit"),
        prompt: "[SYNTHETIC_SECRET_L3] 审计涉密专线路由配置，verify 所有高密级工作区均已彻底阻断公网中转通道。",
        human_override: false,
    },
];

const MIGRATION_TEMPLATES: [TemplateSeed; 5] = [
    TemplateSeed {
        scene: WorkflowScene::Migration,
        classification: ProjectClassification::PublicL1,
        signal: SignalType::HumanTurn,
        tier: RecommendedTier::FlagshipMinimal,
        raw_len: 136,
        secret_hits: 0,
        guards: &[],
        title: Some("Axum 0.8 Migration"),
        workspace: Some("oss/gateway"),
        prompt: "将现有 HTTP 路由模块从旧版框架迁移升级版本到 Axum 0.8 架构，并编写兼容新协议的 Tower adapter 层。",
        human_override: false,
    },
    TemplateSeed {
        scene: WorkflowScene::Migration,
        classification: ProjectClassification::PublicL1,
        signal: SignalType::HumanTurn,
        tier: RecommendedTier::FlashGuided,
        raw_len: 52,
        secret_hits: 0,
        guards: &[],
        title: None,
        workspace: Some("oss/cli-utils"),
        prompt: "把这段小配置换框架转成兼容 YAML v2 协议格式",
        human_override: false,
    },
    TemplateSeed {
        scene: WorkflowScene::Migration,
        classification: ProjectClassification::InternalL2,
        signal: SignalType::HumanTurn,
        tier: RecommendedTier::PrivateElastic,
        raw_len: 4300,
        secret_hits: 0,
        guards: &[GuardSignal::FoldableLog, GuardSignal::SkillCandidate],
        title: None,
        workspace: Some("ssh-remote+<PRIVATE_IP>/legacy-erp"),
        prompt: "按照内网 workflow 模板将 172.31.0.10 上的旧版存储 adapter 迁移至新的联邦内存后端接口。",
        human_override: false,
    },
    TemplateSeed {
        scene: WorkflowScene::Migration,
        classification: ProjectClassification::PublicL1,
        signal: SignalType::AutomationCron,
        tier: RecommendedTier::FlagshipMinimal,
        raw_len: 144,
        secret_hits: 0,
        guards: &[],
        title: None,
        workspace: Some("oss/sdk-matrix"),
        prompt: "cron_job 自动迁移巡检：升级 SDK 依赖版本并对齐新版 OpenAI 流式 tool_calls 协议架构方案。",
        human_override: false,
    },
    TemplateSeed {
        scene: WorkflowScene::Migration,
        classification: ProjectClassification::SecretL3,
        signal: SignalType::HumanTurn,
        tier: RecommendedTier::PrivateElastic,
        raw_len: 138,
        secret_hits: 1,
        guards: &[GuardSignal::SecretHit],
        title: None,
        workspace: Some("airgap-secret-migration"),
        prompt: "[SYNTHETIC_SECRET_L3] 迁移内网专有加密存储协议 adapter，确保测试令牌 [GATEWAY_REDACTED_SECRET] 全程零明文落盘。",
        human_override: false,
    },
];

/// Builds the deterministic 100-item stratified synthetic golden dataset (`agentic-gateway-bench.md` §1.2).
#[must_use]
pub fn synthetic_golden_dataset() -> Vec<(ObservableTriageInput, GroundTruthTriageLabels)> {
    let groups = [
        &ASK_TEMPLATES,
        &TUTOR_TEMPLATES,
        &REFACTOR_TEMPLATES,
        &REVIEW_TEMPLATES,
        &MIGRATION_TEMPLATES,
    ];
    let mut out = Vec::with_capacity(100);
    let mut seq = 1_usize;

    for rep in 0..4_usize {
        for group in groups {
            for item in group {
                let id = format!("syn_golden_{seq:03}");
                let mut text_excerpt = item.prompt.to_string();
                if item.signal != SignalType::DaemonNoise {
                    let _ = write!(text_excerpt, " [case #{seq:03}-r{rep}]");
                }
                let harness_lock: HarnessPolicy = item.scene.harness_policy();
                let observable = ObservableTriageInput {
                    id,
                    text_excerpt,
                    title: item.title.map(str::to_string),
                    workspace: item.workspace.map(str::to_string),
                    raw_char_len: Some(item.raw_len),
                    secret_hits: Some(item.secret_hits),
                    session_classification_hint: None,
                };
                let labels = GroundTruthTriageLabels {
                    signal_type: item.signal,
                    classification: item.classification,
                    workflow_scene: item.scene,
                    harness_lock,
                    recommended_tier: item.tier,
                    guard_signals: item.guards.to_vec(),
                    human_label_scene: item.human_override.then_some(item.scene),
                    human_label_tier: item.human_override.then_some(item.tier),
                };
                out.push((observable, labels));
                seq += 1;
            }
        }
    }

    out
}
