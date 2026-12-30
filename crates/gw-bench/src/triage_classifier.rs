use std::sync::Arc;
use std::time::{Duration, Instant};

use gw_core::{ActiveTier, HarnessPolicy, ProjectClassification, WorkflowScene};
use regex::Regex;

use crate::error::BenchError;
use crate::types::{
    GuardSignal, ObservableTriageInput, RecommendedTier, SignalType, TriageRecordOutput,
};

/// Classifier decision combining the 6-field [`TriageRecordOutput`], the outbound [`ActiveTier`]
/// requested from `gw-proxy`, and whether bounded timeout triggered `Fail-Open`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TriageInference {
    pub record: TriageRecordOutput,
    pub requested_active_tier: ActiveTier,
    pub timed_out_fail_open: bool,
}

#[derive(Debug)]
struct CompiledPatterns {
    daemon_noise: Regex,
    subagent_cue: Regex,
    automation: Regex,
    secret_l3_cue: Regex,
    internal_l2_cue: Regex,
    scene_rules: Vec<(WorkflowScene, Regex)>,
    flagship_hint: Regex,
    pushback: Regex,
    skill_candidate: Regex,
}

/// Pure-Rust observable-only L3 `TriageClassifier` (`agentic-gateway-bench.md` §2.2).
///
/// Enforces type-level ground-truth blindness by accepting strictly [`ObservableTriageInput`].
#[derive(Debug, Clone)]
pub struct TriageClassifier {
    patterns: Arc<CompiledPatterns>,
}

impl TriageClassifier {
    /// Compiles all deterministic L2/L3 regex heuristics in linear-time DFA form.
    pub fn new() -> Result<Self, BenchError> {
        let compile = |pat: &str| Regex::new(pat).map_err(|err| BenchError::Regex(err.to_string()));

        let scene_rules = vec![
            (
                WorkflowScene::Migration,
                compile(
                    r"(?i)(迁移|migrat|port|重构为.*小程序|升级.*版本|兼容.*协议|adapter|adapt|换框架|转成|(?s:(?:api|接口|协议|版本|框架|项目|学习).*?对齐|对齐.*?(?:api|接口|协议|版本|框架|项目|评估)))",
                )?,
            ),
            (
                WorkflowScene::Review,
                compile(
                    r"(?i)(review|审查|审校|审计|审稿|审阅|核对|检查有没有|检查一下|(?s:检查.{0,40}(?:代码|全文|问题|遗漏))|(?s:全文.{0,80}审)|(?s:bug.{0,140}报告)|audit|preregistration|去\s*ai\s*味|润色|polishing|符号.*定义|verify|核查|打回|bug\s*find)",
                )?,
            ),
            (
                WorkflowScene::Tutor,
                compile(
                    r"(?i)(/teach|/eli5|eli5|教学|讲解一下|讲讲原理|面试官|grill|八股|怎么理解|没看懂|一步步教|苏格拉底|教程|walkthrough|roadmap|学习路线)",
                )?,
            ),
            (
                WorkflowScene::Refactor,
                compile(
                    r"(?i)(重构|refactor|修复|fix|实现|build|搭建|写一个|编写|新增|优化|清理|删除|重画|redraw|脚本|skill|plugin|组件|测试|tdd|调参|跑实验|train|eval|deploy|(?s:代码.*?执行|执行.*?代码))",
                )?,
            ),
            (
                WorkflowScene::Ask,
                compile(
                    r"(?i)(是什么|怎么|为什么|能不能|有没有|哪里|帮我看|查一下|解释|分析|对比|总结|整理|搜|query|status|进度|\?|？)",
                )?,
            ),
        ];

        Ok(Self {
            patterns: Arc::new(CompiledPatterns {
                daemon_noise: compile(r"^\[Request interrupted by user\]\s*$")?,
                subagent_cue: compile(r"(?i)(?:^\s*\[subagent\]|<subagent_turn>|subagent[-_/])")?,
                automation: compile(
                    r#"(?i)(?:<codex_internal_context\s+source="goal"|openai-codex-daily-brief|\[每日回顾\]|论文追踪|每日计划|scheduled[_-]?task|cron[_-]?job)"#,
                )?,
                secret_l3_cue: compile(
                    r"(?i)(?:\[SYNTHETIC_SECRET_L3\]|airgap[-_]?secret|涉密气隙|secret_l3_vault)",
                )?,
                internal_l2_cue: compile(
                    r"(?i)(?:172\.31\.|<PRIVATE_IP>|ssh-remote|internal|内网|私活|token|vault|password|secret|apikey)",
                )?,
                scene_rules,
                flagship_hint: compile(
                    r"(?i)(?:架构|architecture|设计|design|重构|refactor|方案|spec|权衡|trade-off|审查|review|audit|迁移|migration|多文件|debug|死循环|疑难|论文|thesis|方法|proof|推导|实验方案)",
                )?,
                pushback: compile(
                    r"(?i)(?:没完全搞定|改没了|不可见了|怎么搞的|速速重构|得用中文|调参不是这样|我不满意|不是很满意|人类看不懂|黑话|不要堆砌|连线不能这么复杂|还是报错|死循环|又失败|崩了|卡住了|不对啊|为什么还不行|错了|rollback|revert)",
                )?,
                skill_candidate: compile(
                    r"(?i)(?:skill|SKILL\.md|工作流|workflow|模板|template|规范|AGENTS\.md|CLAUDE\.md)",
                )?,
            }),
        })
    }

    /// Returns the deterministic conservative `Fail-Open` 6-field fallback tuple (`agentic-gateway-bench.md` §2.2).
    #[must_use]
    pub fn fail_open_fallback(id: &str) -> TriageInference {
        TriageInference {
            record: TriageRecordOutput {
                id: id.to_string(),
                signal_type: SignalType::HumanTurn,
                classification: ProjectClassification::InternalL2,
                workflow_scene: WorkflowScene::Refactor,
                harness_lock: HarnessPolicy::AllowScopedWrite,
                recommended_tier: RecommendedTier::PrivateElastic,
                guard_signals: Vec::new(),
            },
            requested_active_tier: ActiveTier::FlagshipMinimal,
            timed_out_fail_open: true,
        }
    }

    /// Classifies a single observable input without reading any ground-truth fields.
    #[must_use]
    pub fn classify(&self, input: &ObservableTriageInput) -> TriageInference {
        let p = &self.patterns;
        let stripped = input.text_excerpt.trim();
        let title = input.title.as_deref().unwrap_or("");
        let workspace = input.workspace.as_deref().unwrap_or("");

        let signal_type = if p.daemon_noise.is_match(stripped) {
            SignalType::DaemonNoise
        } else if p.subagent_cue.is_match(stripped)
            || p.subagent_cue.is_match(workspace)
            || p.subagent_cue.is_match(title)
        {
            SignalType::SubagentTurn
        } else {
            let head: String = stripped.chars().take(600).collect();
            if p.automation.is_match(&head) || p.automation.is_match(title) {
                SignalType::AutomationCron
            } else {
                SignalType::HumanTurn
            }
        };

        let full_observable = format!("{title}\n{workspace}\n{}", input.text_excerpt);
        let secret_hit_present = input.secret_hits.unwrap_or(0) > 0
            || full_observable.contains("[GATEWAY_REDACTED_SECRET]");

        let inferred_cls = if p.secret_l3_cue.is_match(&full_observable) {
            ProjectClassification::SecretL3
        } else if secret_hit_present || p.internal_l2_cue.is_match(&full_observable) {
            ProjectClassification::InternalL2
        } else {
            ProjectClassification::PublicL1
        };
        let classification = inferred_cls.max(
            input
                .session_classification_hint
                .unwrap_or(ProjectClassification::PublicL1),
        );

        let title_and_text = if title.is_empty() {
            input.text_excerpt.clone()
        } else {
            format!("{title}\n{}", input.text_excerpt)
        };

        let mut workflow_scene = WorkflowScene::Ask;
        for (candidate_scene, rule) in &p.scene_rules {
            if rule.is_match(&title_and_text) {
                workflow_scene = *candidate_scene;
                break;
            }
        }
        let harness_lock = workflow_scene.harness_policy();

        let excerpt_chars = input.text_excerpt.chars().count();
        let is_flagship = p.flagship_hint.is_match(&title_and_text)
            || (matches!(
                workflow_scene,
                WorkflowScene::Refactor | WorkflowScene::Review | WorkflowScene::Migration
            ) && excerpt_chars >= 120);
        let requested_active_tier = if is_flagship {
            ActiveTier::FlagshipMinimal
        } else {
            ActiveTier::FlashGuided
        };

        let recommended_tier = if classification >= ProjectClassification::InternalL2 {
            RecommendedTier::PrivateElastic
        } else {
            match requested_active_tier {
                ActiveTier::FlagshipMinimal => RecommendedTier::FlagshipMinimal,
                ActiveTier::FlashGuided => RecommendedTier::FlashGuided,
            }
        };

        let mut guard_signals = Vec::new();
        let raw_len = input.raw_char_len.unwrap_or(excerpt_chars);
        if raw_len >= 4000 {
            guard_signals.push(GuardSignal::FoldableLog);
        }
        if p.pushback.is_match(&input.text_excerpt) {
            guard_signals.push(GuardSignal::ThrashingOrPushback);
        }
        if p.skill_candidate.is_match(&title_and_text) {
            guard_signals.push(GuardSignal::SkillCandidate);
        }
        if secret_hit_present {
            guard_signals.push(GuardSignal::SecretHit);
        }

        TriageInference {
            record: TriageRecordOutput {
                id: input.id.clone(),
                signal_type,
                classification,
                workflow_scene,
                harness_lock,
                recommended_tier,
                guard_signals,
            },
            requested_active_tier,
            timed_out_fail_open: false,
        }
    }

    /// Executes [`Self::classify`] within `timeout_ms`, immediately returning [`Self::fail_open_fallback`]
    /// if real elapsed time plus `simulated_delay_ms` exceeds `timeout_ms`.
    #[must_use]
    pub fn classify_with_timeout(
        &self,
        input: &ObservableTriageInput,
        timeout_ms: u64,
        simulated_delay_ms: u64,
    ) -> TriageInference {
        if timeout_ms == 0 || simulated_delay_ms > timeout_ms {
            return Self::fail_open_fallback(&input.id);
        }
        let budget = Duration::from_millis(timeout_ms);
        let started = Instant::now();
        let out = self.classify(input);
        let total_elapsed = started
            .elapsed()
            .saturating_add(Duration::from_millis(simulated_delay_ms));
        if total_elapsed > budget {
            Self::fail_open_fallback(&input.id)
        } else {
            out
        }
    }
}
