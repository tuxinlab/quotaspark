//! 定时调度：每 30 秒检查一次各供应商的每日触发时间。
//! 触发条件：当前时刻落在 [目标时刻, 目标时刻+10 分钟] 内，且该供应商
//! 当天该时刻尚未触发过（去重键持久化在配置里，应用重启也不会重复发）。
//! 上次成功激活点燃的 5 小时窗口尚未过期时，推迟到过期后再发——窗口内的
//! 请求只会被算进旧窗口（HTTP 200 但不点亮新窗口），详见 scheduled_delay_ms。
//!
//! 两种触发方式（`ProviderConfig.trigger_mode`）：
//! - `schedule`（默认）：到用户配置的时刻主动发，把窗口挪到指定位置
//! - `auto_empty`：额度窗口一空出来就立刻点燃，别让窗口空着（判定见
//!   `activation::auto_empty_decision`）

use crate::activation;
use crate::commands;
use crate::engine::WINDOW_MS;
use crate::quota;
use crate::state::log_and_emit;
use crate::state::{now_ms, Inner};
use crate::store::ProviderConfig;
use chrono::{Local, NaiveTime, Timelike};
use std::sync::{Arc, Mutex};
use tauri::AppHandle;

/// 触发宽限窗口（秒）：应用晚开一会儿也能补上触发
const GRACE_SECS: i64 = 600;

/// 窗口过期后再多等的安全缓冲（毫秒），盖过本机与供应商服务器的时钟偏差
const BUFFER_MS: i64 = 60 * 1000;

/// 定时激活的推迟毫秒数：上次成功激活点燃的 5 小时窗口若尚未过期，
/// 推迟到过期后再发。推迟上限封顶在触发宽限窗口，防止相邻过近的
/// 时段把激活拖出数小时（正常按 5 小时间隔排的时段最多推迟约 1-2 分钟）。
fn scheduled_delay_ms(last_activated_ms: Option<i64>, now_ms: i64, target_ms: i64) -> i64 {
    let Some(t) = last_activated_ms else {
        return 0;
    };
    let raw = t + WINDOW_MS + BUFFER_MS - now_ms;
    if raw <= 0 {
        return 0;
    }
    raw.min((target_ms + GRACE_SECS * 1000 - now_ms).max(0))
}

pub fn spawn_scheduler(app: AppHandle, shared: Arc<Mutex<Inner>>) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(std::time::Duration::from_secs(30));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            run_tick(&app, &shared).await;
        }
    });
}

async fn run_tick(app: &AppHandle, shared: &Arc<Mutex<Inner>>) {
    let now = Local::now();
    let today = now.format("%Y-%m-%d").to_string();
    let now_secs = now.hour() as i64 * 3600 + now.minute() as i64 * 60 + now.second() as i64;
    let now_millis = now_ms();

    let mut due: Vec<(ProviderConfig, i64, String)> = Vec::new();
    // 自动点燃模式：需要查额度才能判定，先收集候选，出锁后处理
    let mut auto_candidates: Vec<(ProviderConfig, Option<i64>, String)> = Vec::new();
    let fired;
    {
        let mut st = shared.lock().unwrap();
        // 借一个直接的 &mut Config，让 providers 与 last_fired 的字段借用可分离
        let config = &mut st.config;
        for p in config.providers.iter_mut() {
            if !p.enabled {
                continue;
            }
            if p.trigger_mode == "auto_empty" {
                // 不支持自动模式的供应商（按量计费）不查额度：省一次请求
                if !crate::quota::supports_auto_empty(&p.base_url, p.plan_type.as_deref()) {
                    continue;
                }
                // 每个时段最多查一次额度；这里只记录候选，判定在锁外做
                //（Mutex 不可跨 await：先把数据拷出来）
                let key = format!("{}|{}|auto", p.id, today);
                if config.last_fired.get(&p.id).map(String::as_str) == Some(key.as_str()) {
                    continue;
                }
                if config.uncertain_fired.get(&p.id).map(String::as_str) == Some(key.as_str()) {
                    continue;
                }
                let last = config.last_activated.get(&p.id).copied();
                // 查询节流：五小时窗口何时空出来是确定的（上次激活 + 5h），
                // 中间每 30 秒查一次只是白打接口。只在到期前 15 分钟才开始观测。
                if !crate::activation::auto_empty_should_poll(last, now_millis, false) {
                    continue;
                }
                // 最小间隔：刚点燃过就不必再查（兜底，节流已覆盖大部分情况）
                if let Some(t) = last {
                    if !crate::activation::auto_empty_min_interval_ok(t, now_millis) {
                        continue;
                    }
                }
                auto_candidates.push((p.clone(), last, key));
                continue;
            }
            for t in p.times.clone() {
                let t = t.trim().to_string();
                let Ok(tt) = NaiveTime::parse_from_str(&t, "%H:%M") else {
                    continue;
                };
                let target = tt.hour() as i64 * 3600 + tt.minute() as i64 * 60;
                let diff = now_secs - target;
                if !(0..=GRACE_SECS).contains(&diff) {
                    continue;
                }
                let key = format!("{}|{}|{}", p.id, today, t);
                if config.last_fired.get(&p.id).map(String::as_str) == Some(key.as_str()) {
                    continue;
                }
                // 上次这个时刻的结果不确定（超时/中断）：请求可能已受理并记账，
                // 应用在宽限窗口内重启也不补发（借鉴 cc-switch PR #8420 的纪律）
                if config.uncertain_fired.get(&p.id).map(String::as_str) == Some(key.as_str()) {
                    continue;
                }
                config.last_fired.insert(p.id.clone(), key.clone());
                let target_ms = now_millis - diff * 1000;
                let delay = scheduled_delay_ms(
                    config.last_activated.get(&p.id).copied(),
                    now_millis,
                    target_ms,
                );
                due.push((p.clone(), delay, key));
                break; // 一个供应商一个 tick 只触发一次
            }
        }
        fired = !due.is_empty();
    }
    if fired {
        let st = shared.lock().unwrap();
        let _ = st.config.save(&st.config_path);
    }
    // 自动点燃：查一次额度，按 activation::auto_empty_decision 判定
    for (p, last_activated, key) in auto_candidates {
        let q = quota::query_quota(&p).await;
        match activation::auto_empty_decision(&q, last_activated, now_millis) {
            activation::AutoEmpty::Fire => {
                {
                    let mut st = shared.lock().unwrap();
                    st.config.last_fired.insert(p.id.clone(), key.clone());
                    let _ = st.config.save(&st.config_path);
                }
                // 延迟交给 scheduled_delay_ms 兜底（正常情况下窗口已空，delay=0）
                let delay = scheduled_delay_ms(last_activated, now_millis, now_millis);
                commands::spawn_activation_with_key(
                    app.clone(),
                    shared.clone(),
                    p,
                    true,
                    delay,
                    Some(key),
                );
            }
            activation::AutoEmpty::Skip(reason) => {
                // 记一次日志便于排查（每个时段只报一次）
                let mut st = shared.lock().unwrap();
                if st.config.last_fired.get(&p.id).map(String::as_str) != Some(key.as_str()) {
                    st.config.last_fired.insert(p.id.clone(), key);
                    let _ = st.config.save(&st.config_path);
                    drop(st);
                    log_and_emit(
                        app,
                        shared,
                        crate::store::LogEntry {
                            ts: now_ms(),
                            provider_id: p.id.clone(),
                            provider_name: p.name.clone(),
                            kind: "activate".into(),
                            ok: true,
                            detail: format!("自动点燃跳过：{reason}"),
                        },
                    );
                }
            }
            activation::AutoEmpty::Wait => {
                // 额度查询失败时明确记一条：否则自动模式会静默失效，
                // 用户以为开着却什么都不发生（每个时段只报一次）
                if !q.ok {
                    let mut st = shared.lock().unwrap();
                    if st.config.last_fired.get(&p.id).map(String::as_str) != Some(key.as_str()) {
                        st.config
                            .last_fired
                            .insert(p.id.clone(), format!("{key}|pollfail"));
                        let _ = st.config.save(&st.config_path);
                        drop(st);
                        log_and_emit(
                            app,
                            shared,
                            crate::store::LogEntry {
                                ts: now_ms(),
                                provider_id: p.id.clone(),
                                provider_name: p.name.clone(),
                                kind: "activate".into(),
                                ok: false,
                                detail: format!(
                                    "自动点燃无法判断窗口状态：额度查询失败（{}）。窗口空出来之前会持续重试",
                                    q.error.as_deref().unwrap_or("未知原因")
                                ),
                            },
                        );
                    }
                }
            }
        }
    }
    for (p, delay, key) in due {
        commands::spawn_activation_with_key(app.clone(), shared.clone(), p, true, delay, Some(key));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveTime;

    #[test]
    fn test_parse_time() {
        assert!(NaiveTime::parse_from_str("05:30", "%H:%M").is_ok());
        assert!(NaiveTime::parse_from_str("23:59", "%H:%M").is_ok());
        assert!(NaiveTime::parse_from_str("5:30", "%H:%M").is_ok());
        assert!(NaiveTime::parse_from_str("25:00", "%H:%M").is_err());
        assert!(NaiveTime::parse_from_str("abc", "%H:%M").is_err());
    }

    /// 触发跳过判定：定时触发要同时避开「已触发」与「结果不确定」两种键。
    fn should_fire(fired: Option<&str>, uncertain: Option<&str>, key: &str) -> bool {
        fired != Some(key) && uncertain != Some(key)
    }

    #[test]
    fn test_uncertain_key_blocks_refire() {
        let key = "p_1|2026-12-10|05:30";
        // 全新：可以发
        assert!(should_fire(None, None, key));
        // 已成功触发过：不再发
        assert!(!should_fire(Some(key), None, key));
        // 上次结果不确定（超时）：重启后也不补发，避免重复消耗
        assert!(!should_fire(None, Some(key), key));
        // 其它时刻的旧键不影响本次
        assert!(should_fire(
            Some("p_1|2026-12-09|05:30"),
            Some("p_1|2026-12-09|10:30"),
            key
        ));
    }

    #[test]
    fn test_scheduled_delay_ms() {
        let now = 1_800_000_000_000i64;
        let target = now;
        // 无激活记录 → 立即发
        assert_eq!(scheduled_delay_ms(None, now, target), 0);
        // 上次激活距今超过 5h+60s → 窗口已过期，立即发
        assert_eq!(
            scheduled_delay_ms(Some(now - WINDOW_MS - 61_000), now, target),
            0
        );
        // 窗口还剩 30 秒过期 → 推迟 30s + 60s 缓冲
        assert_eq!(
            scheduled_delay_ms(Some(now - WINDOW_MS + 30_000), now, target),
            90_000
        );
        // 窗口才点燃 1 小时 → 推迟被宽限窗口（600s）封顶
        assert_eq!(
            scheduled_delay_ms(Some(now - 3_600_000), now, target),
            GRACE_SECS * 1000
        );
        // 推迟永远不会越过宽限窗口
        let d = scheduled_delay_ms(Some(now - 1_000), now, target);
        assert!((0..=GRACE_SECS * 1000).contains(&d));
    }
}
