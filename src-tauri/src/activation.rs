//! 激活前预检与激活后判定。
//!
//! 借鉴 cc-switch 社区 PR（#7351 / #8420，作者 MOON-DREAM-STARS）的判定纪律：
//! 他们在“该不该发请求”上穷举了 27 条用例，核心是**宁可少发不可误发**——
//! 一旦请求发出就可能已经消耗额度，重复发的代价比漏发大得多。
//!
//! 我们与他们的场景不同（我们按用户指定的时刻主动发，他们盯着额度归零补发），
//! 因此只取其中适用我们三条规则：
//! 1. 前置预检：额度快照显示上层额度（周/月）已耗尽 → 不发，白烧
//! 2. 请求结果三分：确定成功 / 确定失败 / 不确定（超时等）——不确定不重试
//! 3. 后置确认：2xx 只代表网关收下，必须重查额度确认窗口真的从 0 起算

use crate::quota::{QuotaResult, QuotaTier};

/// 额度档位的“层级”：五小时窗口是底层，周/月是上层（先耗尽就谈不上点燃底层）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TierLevel {
    FiveHour,
    Weekly,
    Monthly,
    /// 周期不定（如 MiMo 的「本期额度」）
    Other,
}

pub fn tier_level(name: &str) -> TierLevel {
    match name {
        "五小时窗口" => TierLevel::FiveHour,
        "本周额度" => TierLevel::Weekly,
        "本月额度" => TierLevel::Monthly,
        _ => TierLevel::Other,
    }
}

/// 上层额度已耗尽的判定阈值：用量达到此百分比即视为耗尽。
///
/// 取 100（严格），不取 99：额度接口给的是整数百分比，99 可能是 98.6% 的
/// 显示值，仍有余额可用；而 100 也可能是 99.6%——但此时再发一次五小时请求
/// 只会更快撞上上限，收益极低，属于「宁可少发」的一侧。
const UPPER_EXHAUSTED_PCT: f64 = 100.0;

/// 预检结论。
#[derive(Clone, Debug, PartialEq)]
pub enum Precheck {
    /// 可以发
    Proceed,
    /// 跳过：上层额度已耗尽（附说明，写进日志）
    Skip(String),
}

/// 激活前预检：上层额度（周/月）耗尽时不发。
///
/// 只在上层额度**确定耗尽**时拦截；查询失败、快照缺失、档位不全一律放行——
/// 拿不到数据时不能凭空阻止用户主动点击的激活。
pub fn precheck(q: Option<&QuotaResult>) -> Precheck {
    let Some(q) = q else { return Precheck::Proceed };
    if !q.ok {
        return Precheck::Proceed;
    }
    // 有周/月档但不能确认五小时窗口可发时，看上层
    let exhausted: Vec<&QuotaTier> = q
        .tiers
        .iter()
        .filter(|t| {
            matches!(tier_level(&t.name), TierLevel::Weekly | TierLevel::Monthly)
                && t.utilization >= UPPER_EXHAUSTED_PCT
        })
        .collect();
    if exhausted.is_empty() {
        return Precheck::Proceed;
    }
    let names = exhausted
        .iter()
        .map(|t| format!("{} 已用 {:.0}%", t.name, t.utilization))
        .collect::<Vec<_>>()
        .join("、");
    Precheck::Skip(format!(
        "上层额度已耗尽（{names}），此时点燃五小时窗口也无法使用，已跳过本次激活"
    ))
}

/// 一次激活请求的结果，三分而非二分。
///
/// 「不确定」是关键：请求超时 / 连接中途断开时，**请求可能已经被上游受理并
/// 记账**。此时重试或补发会造成重复消耗，所以这类结果不改窗口状态、也不重试。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttemptOutcome {
    /// 确定成功（2xx 且能确认生效）
    Completed,
    /// 确定失败（4xx 等明确拒绝）——可以安全重试
    Failed,
    /// 不确定（超时、连接中断等）——不得重试
    Unknown,
}

impl AttemptOutcome {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }
}

/// 由 HTTP 状态码判定三分结果。
///
/// - 5xx / 429：服务端问题或限流，请求可能已被计数 → Unknown
/// - 4xx（除 429）：明确拒绝，未记账 → Failed
/// - 其他非 2xx（3xx 等）：不该出现，按不确定处理
/// - 2xx：网关已受理 → Completed
pub fn classify_http_status(status: u16) -> AttemptOutcome {
    match status {
        200..=299 => AttemptOutcome::Completed,
        408 | 429 => AttemptOutcome::Unknown,
        400..=499 => AttemptOutcome::Failed,
        500..=599 => AttemptOutcome::Unknown,
        _ => AttemptOutcome::Unknown,
    }
}

/// 网络层失败（没拿到状态码）的三分结果。
pub fn classify_network_failure(kind: &crate::net_err::Kind) -> AttemptOutcome {
    use crate::net_err::Kind;
    match kind {
        // 连接都没建立：请求没到你上游，肯定没记账
        Kind::Dns | Kind::Blocked | Kind::Refused => AttemptOutcome::Failed,
        // 超时 / TLS / 其他：可能已发出并受理，拿不准 → 不重试
        Kind::Timeout | Kind::Tls | Kind::Other => AttemptOutcome::Unknown,
    }
}

/// 该结果是否允许自动重试。
pub fn is_retryable(outcome: &AttemptOutcome) -> bool {
    matches!(outcome, AttemptOutcome::Failed)
}

/// 后置确认：请求 2xx 后重查额度，判断窗口是否真的被点燃。
///
/// 三种结论：
/// - `Confirmed`：目标窗口用量从 0 变为非 0（网关已记账），或重置时间推进到
///   本次激活之后（窗口边界刷新）
/// - `Pending`：尚无变化（网关记账延迟，OpenCode 这类可达数小时）——既不算
///   成功也不算失败，不改窗口状态
/// - `NotLit`：明确没有点亮（例如窗口仍在旧周期内、用量非 0 且重置时间未变）
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LitCheck {
    Confirmed(String),
    Pending(String),
    NotLit(String),
}

/// 判定目标窗口是否被点亮。`before` 是激活前的快照，`after` 是激活后的。
///
/// 判据（按可靠性排序）：
/// 1. 重置时间推进到 `activated_at` 之后 → 新窗口已开（最可靠）
/// 2. 用量从 0 变成非 0 → 本次请求被记账
/// 3. 两者都没变化 → 记账延迟，Pending（不判失败）
pub fn check_lit(before: Option<&QuotaResult>, after: &QuotaResult, activated_at: i64) -> LitCheck {
    if !after.ok {
        return LitCheck::Pending(format!(
            "激活后额度查询失败（{}），无法确认窗口状态；若已发出请求通常已生效",
            after.error.as_deref().unwrap_or("未知原因")
        ));
    }
    let Some(five_after) = find_five_hour(after) else {
        // 按量余额类没有窗口概念：2xx 即可视为成功
        return LitCheck::Confirmed("请求已被上游受理（该供应商为按量计费，无窗口档位）".into());
    };
    // 1) 重置时间是否推进到本次激活之后（容忍 45 分钟时钟偏差，与 window_confirm 一致）
    if let Some(ts) = five_after.resets_at_ts {
        let reset_ms = ts * 1000;
        let expect_min = activated_at + crate::engine::WINDOW_MS - CONFIRM_TOLERANCE_MS;
        if reset_ms >= expect_min {
            return LitCheck::Confirmed(format!(
                "已确认窗口点亮（{} 重置）",
                five_after.resets_at.as_deref().unwrap_or("重置时间未知")
            ));
        }
    }
    // 2) 用量从 0 变成非 0
    let used_before = before
        .filter(|q| q.ok)
        .and_then(find_five_hour)
        .map(|t| t.utilization);
    if five_after.utilization > 0.0 && used_before.is_none_or(|b| b <= 0.0) {
        return LitCheck::Confirmed(format!(
            "已确认窗口点亮（五小时窗口用量 {:.0}%）",
            five_after.utilization
        ));
    }
    // 3) 重置时间明确早于本次激活、且用量非 0（不是新起的窗口）→ 没点亮
    //    （例如请求被仍在活动的旧窗口吸收：用量已有，但重置时间没往前推）
    if let Some(ts) = five_after.resets_at_ts {
        let reset_ms = ts * 1000;
        if reset_ms + CONFIRM_TOLERANCE_MS < activated_at && five_after.utilization > 0.0 {
            return LitCheck::NotLit(format!(
                "请求已被受理，但窗口未被点燃：额度仍停在旧周期（{} 重置），并非本次激活开启的新窗口",
                five_after.resets_at.as_deref().unwrap_or("重置时间未知")
            ));
        }
    }
    // 4) 其余拿不准：记账延迟或尚未反映，按 Pending 处理（不误报失败）
    LitCheck::Pending(
        "请求已受理，但额度接口暂未反映（网关记账延迟，可稍后刷新复核；OpenCode 等网关可达数小时）"
            .into(),
    )
}

/// 与 commands::CONFIRM_TOLERANCE_MS 同值：覆盖 tick 抖动、时钟偏差与展示取整。
const CONFIRM_TOLERANCE_MS: i64 = 45 * 60 * 1000;

fn find_five_hour(q: &QuotaResult) -> Option<&QuotaTier> {
    q.tiers
        .iter()
        .find(|t| tier_level(&t.name) == TierLevel::FiveHour)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tier(name: &str, util: f64, reset_ts: Option<i64>) -> QuotaTier {
        QuotaTier {
            name: name.into(),
            utilization: util,
            resets_at: reset_ts.map(|_| "12-10 15:00".into()),
            resets_at_ts: reset_ts,
            amount: None,
        }
    }

    fn q_ok(tiers: Vec<QuotaTier>) -> QuotaResult {
        QuotaResult {
            ok: true,
            plan: None,
            tiers,
            balance_text: None,
            error: None,
            ts: 0,
        }
    }

    // ── 预检 ──

    #[test]
    fn precheck_allows_without_data() {
        assert_eq!(precheck(None), Precheck::Proceed);
        let failed = QuotaResult {
            ok: false,
            error: Some("网络错误".into()),
            ..Default::default()
        };
        assert_eq!(precheck(Some(&failed)), Precheck::Proceed);
    }

    #[test]
    fn precheck_allows_normal_case() {
        let q = q_ok(vec![
            tier("五小时窗口", 0.0, None),
            tier("本周额度", 48.0, None),
        ]);
        assert_eq!(precheck(Some(&q)), Precheck::Proceed);
    }

    #[test]
    fn precheck_skips_when_weekly_exhausted() {
        let q = q_ok(vec![
            tier("五小时窗口", 0.0, None),
            tier("本周额度", 100.0, None),
        ]);
        match precheck(Some(&q)) {
            Precheck::Skip(msg) => {
                assert!(msg.contains("本周额度"), "{msg}");
                assert!(msg.contains("已耗尽"), "{msg}");
            }
            other => panic!("应跳过，实际 {other:?}"),
        }
    }

    #[test]
    fn precheck_skips_when_monthly_exhausted() {
        let q = q_ok(vec![
            tier("五小时窗口", 10.0, None),
            tier("本月额度", 100.0, None),
        ]);
        assert!(matches!(precheck(Some(&q)), Precheck::Skip(_)));
    }

    #[test]
    fn precheck_allows_just_below_exhaustion() {
        // 99% 不算耗尽：仍有余额，用户主动点击时不该被拦
        let q = q_ok(vec![tier("本周额度", 99.0, None)]);
        assert_eq!(precheck(Some(&q)), Precheck::Proceed);
    }

    // ── 三分判定 ──

    #[test]
    fn classify_status_codes() {
        assert_eq!(classify_http_status(200), AttemptOutcome::Completed);
        assert_eq!(classify_http_status(201), AttemptOutcome::Completed);
        // 4xx 明确拒绝：安全重试
        assert_eq!(classify_http_status(400), AttemptOutcome::Failed);
        assert_eq!(classify_http_status(401), AttemptOutcome::Failed);
        assert_eq!(classify_http_status(403), AttemptOutcome::Failed);
        assert_eq!(classify_http_status(404), AttemptOutcome::Failed);
        // 限流与服务端错误：请求可能已被计数，不重试
        assert_eq!(classify_http_status(429), AttemptOutcome::Unknown);
        assert_eq!(classify_http_status(500), AttemptOutcome::Unknown);
        assert_eq!(classify_http_status(502), AttemptOutcome::Unknown);
        // 408 超时：可能已受理
        assert_eq!(classify_http_status(408), AttemptOutcome::Unknown);
        assert_eq!(classify_http_status(302), AttemptOutcome::Unknown);
    }

    #[test]
    fn classify_network_kinds() {
        use crate::net_err::Kind;
        // 连接没建立 → 肯定没记账，可重试
        for k in [Kind::Dns, Kind::Blocked, Kind::Refused] {
            assert_eq!(
                classify_network_failure(&k),
                AttemptOutcome::Failed,
                "{k:?}"
            );
        }
        // 超时等拿不准 → 不重试
        for k in [Kind::Timeout, Kind::Tls, Kind::Other] {
            assert_eq!(
                classify_network_failure(&k),
                AttemptOutcome::Unknown,
                "{k:?}"
            );
        }
    }

    #[test]
    fn only_failed_is_retryable() {
        assert!(is_retryable(&AttemptOutcome::Failed));
        assert!(!is_retryable(&AttemptOutcome::Completed));
        // 这条是纪律：不确定的绝不自动重试
        assert!(!is_retryable(&AttemptOutcome::Unknown));
    }

    // ── 后置确认 ──

    #[test]
    fn lit_confirmed_by_advanced_reset() {
        let activated = 1_800_000_000_000i64;
        let expected_reset_secs = (activated + crate::engine::WINDOW_MS) / 1000;
        let after = q_ok(vec![tier("五小时窗口", 3.0, Some(expected_reset_secs))]);
        assert!(matches!(
            check_lit(None, &after, activated),
            LitCheck::Confirmed(_)
        ));
    }

    #[test]
    fn lit_confirmed_by_usage_from_zero() {
        let activated = 1_800_000_000_000i64;
        // 重置时间没给，但用量从 0 变 1 → 本次请求被记账
        let before = q_ok(vec![tier("五小时窗口", 0.0, None)]);
        let after = q_ok(vec![tier("五小时窗口", 1.0, None)]);
        assert!(matches!(
            check_lit(Some(&before), &after, activated),
            LitCheck::Confirmed(_)
        ));
    }

    #[test]
    fn lit_pending_when_nothing_changed() {
        let activated = 1_800_000_000_000i64;
        // 重置时间在未来（虽未推进到本次预期，但也说不准是记账延迟）、用量未变
        // → 拿不准，Pending 待复核，既不误报成功也不误报失败
        let near_reset = (activated + 3600 * 1000) / 1000;
        let before = q_ok(vec![tier("五小时窗口", 5.0, Some(near_reset))]);
        let after = q_ok(vec![tier("五小时窗口", 5.0, Some(near_reset))]);
        match check_lit(Some(&before), &after, activated) {
            LitCheck::Pending(msg) => assert!(msg.contains("记账延迟"), "{msg}"),
            other => panic!("应为 Pending，实际 {other:?}"),
        }
    }

    #[test]
    fn lit_not_lit_when_window_stays_in_old_cycle() {
        let activated = 1_800_000_000_000i64;
        // 用量已有，但重置时间停在 10 小时前 → 请求被旧窗口吸收，没点亮新窗口
        let old_reset = (activated - 10 * 3600 * 1000) / 1000;
        let before = q_ok(vec![tier("五小时窗口", 5.0, Some(old_reset))]);
        let after = q_ok(vec![tier("五小时窗口", 6.0, Some(old_reset))]);
        match check_lit(Some(&before), &after, activated) {
            LitCheck::NotLit(msg) => assert!(msg.contains("旧周期"), "{msg}"),
            other => panic!("应为 NotLit，实际 {other:?}"),
        }
    }

    #[test]
    fn lit_pending_when_query_failed_after_activation() {
        let failed = QuotaResult {
            ok: false,
            error: Some("请求失败".into()),
            ..Default::default()
        };
        assert!(matches!(
            check_lit(None, &failed, 1_800_000_000_000),
            LitCheck::Pending(_)
        ));
    }

    #[test]
    fn lit_confirmed_for_payg_balances() {
        // 按量余额类没有窗口档位：2xx 即受理
        let after = q_ok(vec![]);
        assert!(matches!(
            check_lit(None, &after, 1_800_000_000_000),
            LitCheck::Confirmed(_)
        ));
    }
}
