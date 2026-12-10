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

// ── 空窗自动点燃（trigger_mode = "auto_empty"）──────────────────
//
// 与「自定义时间」模式的差别：时间模式是「到点了就发，把窗口挪到指定位置」；
// 自动模式是「窗口一空出来就立刻发，别让额度闲着」。
//
// 借鉴 cc-switch 社区 PR（#7351/#8420）的判定纪律，但要适配我们的场景：
// 他们要求 used_percent *精确* 为 0（0.001 都不算）才发，因为他们的目标窗口
// 归零是「上一个窗口彻底结束」的强信号。我们的供应商返回的是整数百分比，
// 1% 可能实际是 0.4%，若照抄精确为 0 会导致**永远无法触发**；
// 所以判据改为「用量 <= 阈值」且「没有活动窗口（重置时间已过或缺失）」。
//
// 另外多一道保险：上层额度（周/月）耗尽时不发——同 precheck。

/// 自动点燃的用量阈值（百分点）。见上文：整数百分比下不能要求精确为 0。
/// 取 0 表示只看「用量为 0」；考虑到某些网关在窗口刚重置时先返回 1%，
/// 这里放到 1 且额外要求「窗口不活跃」双重确认。
const AUTO_EMPTY_MAX_USED_PCT: f64 = 1.0;

/// 自动点燃判定结论。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutoEmpty {
    /// 窗口空着，可以点燃
    Fire,
    /// 窗口还在用，等着
    Wait,
    /// 不该发（附原因）
    Skip(String),
}

/// 判断某个供应商此刻是否该「空窗自动点燃」。
///
/// `q`：刚查到的额度；`last_fired_at`：上次自动点燃的时刻（毫秒）；
/// `now_ms`：当前时间。返回 `Fire` 时调用方还应保证最小间隔（见
/// [`auto_empty_min_interval_ok`]）。
pub fn auto_empty_decision(q: &QuotaResult, last_fired_at: Option<i64>, now_ms: i64) -> AutoEmpty {
    if !q.ok {
        // 查不到额度就不动：自动模式完全依赖额度观测，宁可不动也不能瞎发
        return AutoEmpty::Wait;
    }
    // 上层额度耗尽：发了也用不上
    if let Precheck::Skip(reason) = precheck(Some(q)) {
        return AutoEmpty::Skip(reason);
    }
    let Some(five) = find_five_hour(q) else {
        // 没有五小时窗口（按量计费）——自动模式无意义
        return AutoEmpty::Skip("该供应商为按量计费，没有可点燃的五小时窗口".into());
    };
    // 刚点燃过，先不重复（防止额度接口短暂显示 0 时连续发）
    if let Some(t) = last_fired_at {
        if !auto_empty_min_interval_ok(t, now_ms) {
            return AutoEmpty::Wait;
        }
    }
    // 用量超过阈值 → 窗口在用，等着
    if five.utilization > AUTO_EMPTY_MAX_USED_PCT {
        return AutoEmpty::Wait;
    }
    // 窗口仍然活跃（重置时间在未来）→ 说明上一个窗口还没结束，不要发
    //（此时发请求只会被算进旧窗口，不会开启新窗口）
    if let Some(ts) = five.resets_at_ts {
        if ts * 1000 > now_ms {
            return AutoEmpty::Wait;
        }
    }
    AutoEmpty::Fire
}

/// 自动点燃的查询节流：距上次点燃不足「5 小时 − 节流余量」时不查额度。
///
/// 五小时窗口何时空出来是确定的（上次激活 + 5h），中间时段没有任何变化的可能，
/// 每 30 秒查一次只会白打供应商接口。留 15 分钟余量，盖住调度 tick 的粒度与
/// 本机/供应商的时钟偏差——即最早在窗口到期前 15 分钟才开始观测。
pub fn auto_empty_should_poll(last_fired_at: Option<i64>, now_ms: i64, has_snapshot: bool) -> bool {
    const POLL_LEAD_MS: i64 = 15 * 60 * 1000;
    match last_fired_at {
        // 从未点燃过：没有「上次窗口」可等，立即开始观测
        None => true,
        Some(t) => {
            // 窗口还没接近结束 → 不必查
            if now_ms - t < crate::engine::WINDOW_MS - POLL_LEAD_MS {
                return false;
            }
            // 已经在观测窗口内：有快照的情况下每 tick 都查没问题（窗口随时可能空）
            // has_snapshot 目前只用于区分「首次观测」，保留参数便于将来细化频率
            let _ = has_snapshot;
            true
        }
    }
}

/// 自动点燃的最小间隔：两次之间至少 5 小时减去一点余量。
///
/// 一个五小时窗口天然是 5 小时，短时间内重复点燃没有意义（而且会消耗额度）。
/// 留 5 分钟余量，避免本机与供应商时钟偏差导致的「差几秒没到期」。
pub fn auto_empty_min_interval_ok(last_fired_at: i64, now_ms: i64) -> bool {
    now_ms - last_fired_at >= crate::engine::WINDOW_MS - 5 * 60 * 1000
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

    // ── 空窗自动点燃 ──

    fn auto_two_tier(five_used: f64, five_reset: Option<i64>, weekly_used: f64) -> QuotaResult {
        q_ok(vec![
            tier("五小时窗口", five_used, five_reset),
            tier("本周额度", weekly_used, None),
        ])
    }

    #[test]
    fn auto_fires_when_window_empty_and_inactive() {
        let now = 1_800_000_000_000i64;
        // 用量 0、无重置时间（窗口早已结束）→ 点燃
        let q = auto_two_tier(0.0, None, 40.0);
        assert_eq!(auto_empty_decision(&q, None, now), AutoEmpty::Fire);
        // 用量 1%（网关整数回落）且重置时间已过 → 仍算空窗
        let past = (now - 3600 * 1000) / 1000;
        let q = auto_two_tier(1.0, Some(past), 40.0);
        assert_eq!(auto_empty_decision(&q, None, now), AutoEmpty::Fire);
    }

    #[test]
    fn auto_waits_when_window_in_use() {
        let now = 1_800_000_000_000i64;
        // 用量明显 > 0 → 窗口在用
        assert_eq!(
            auto_empty_decision(&auto_two_tier(25.0, None, 40.0), None, now),
            AutoEmpty::Wait
        );
        // 用量 0 但重置时间在未来 → 旧窗口还活着，发了也白费
        let future = (now + 3600 * 1000) / 1000;
        assert_eq!(
            auto_empty_decision(&auto_two_tier(0.0, Some(future), 40.0), None, now),
            AutoEmpty::Wait
        );
    }

    #[test]
    fn auto_skips_when_upper_tier_exhausted() {
        let now = 1_800_000_000_000i64;
        // 周额度耗尽：点燃五小时窗口也用不上
        match auto_empty_decision(&auto_two_tier(0.0, None, 100.0), None, now) {
            AutoEmpty::Skip(msg) => assert!(msg.contains("本周额度"), "{msg}"),
            other => panic!("应跳过，实际 {other:?}"),
        }
    }

    #[test]
    fn auto_respects_min_interval() {
        let now = 1_800_000_000_000i64;
        let q = auto_two_tier(0.0, None, 10.0);
        // 刚点燃 1 分钟 → 等着，避免额度接口短暂显示 0 时连发
        assert_eq!(
            auto_empty_decision(&q, Some(now - 60 * 1000), now),
            AutoEmpty::Wait
        );
        // 已过 5 小时 → 可以再点
        assert_eq!(
            auto_empty_decision(&q, Some(now - crate::engine::WINDOW_MS), now),
            AutoEmpty::Fire
        );
    }

    #[test]
    fn auto_waits_without_quota_data() {
        let now = 1_800_000_000_000i64;
        // 查询失败：自动模式不动（完全依赖观测，不能瞎发）
        let failed = QuotaResult {
            ok: false,
            error: Some("网络错误".into()),
            ..Default::default()
        };
        assert_eq!(auto_empty_decision(&failed, None, now), AutoEmpty::Wait);
        // 按量计费没有窗口 → 跳过
        match auto_empty_decision(&q_ok(vec![]), None, now) {
            AutoEmpty::Skip(msg) => assert!(msg.contains("按量计费"), "{msg}"),
            other => panic!("应跳过，实际 {other:?}"),
        }
    }

    #[test]
    fn auto_poll_gating() {
        let now = 1_800_000_000_000i64;
        // 从未点燃过 → 立即观测
        assert!(auto_empty_should_poll(None, now, false));
        // 刚点燃 1 小时 → 不查（窗口还早）
        assert!(!auto_empty_should_poll(Some(now - 3600 * 1000), now, false));
        // 点燃 4 小时 → 仍不查（还没到到期前 15 分钟）
        assert!(!auto_empty_should_poll(
            Some(now - 4 * 3600 * 1000),
            now,
            true
        ));
        // 差 10 分钟到期 → 开始查
        assert!(auto_empty_should_poll(
            Some(now - (crate::engine::WINDOW_MS - 10 * 60 * 1000)),
            now,
            true
        ));
        // 已过期 → 继续查（等额度归零）
        assert!(auto_empty_should_poll(
            Some(now - crate::engine::WINDOW_MS),
            now,
            true
        ));
    }

    #[test]
    fn auto_min_interval_constant() {
        let now = 1_800_000_000_000i64;
        // 阈值是「5 小时 − 5 分钟」：差 1 秒仍不满足
        let threshold = now - (crate::engine::WINDOW_MS - 5 * 60 * 1000);
        assert!(!auto_empty_min_interval_ok(threshold + 1000, now));
        // 正好到阈值 → 满足
        assert!(auto_empty_min_interval_ok(threshold, now));
        // 满 5 小时 → 满足
        assert!(auto_empty_min_interval_ok(
            now - crate::engine::WINDOW_MS,
            now
        ));
    }
}
