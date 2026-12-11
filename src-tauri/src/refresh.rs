//! 额度自动刷新：按用户设定的间隔（默认 30 分钟）重查所有支持额度的供应商。
//!
//! 默认关闭，必须在界面上手动开启并设置间隔——额度查询会打供应商的用量接口，
//! 不该在用户不知情时产生周期性请求（本项目的联网行为只有激活、额度查询、更新
//! 检查三类，这一类属于「额度查询」的定时化）。
//!
//! 节流与互斥：上一轮还没跑完时直接跳过本轮（供应商多、接口慢时不会堆叠）；
//! 间隔在配置里是分钟数，tick 用 30 秒粒度检查是否到期，实际触发不会比设定更密。
//! 刚开启时立刻刷一轮（不等第一个 tick），用户点了开关马上就能看到新数据。

use crate::commands::fetch_and_store_quota;
use crate::state::{now_ms, Inner};
use std::sync::{Arc, Mutex};
use tauri::AppHandle;

/// 检查间隔：30 秒看一眼是否该刷新（分钟级设定，不需要更密）
const TICK: std::time::Duration = std::time::Duration::from_secs(30);

pub fn spawn_auto_refresh(app: AppHandle, shared: Arc<Mutex<Inner>>) {
    tauri::async_runtime::spawn(async move {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            tick.tick().await;
            run_tick(&app, &shared).await;
        }
    });
}

/// 是否该在本轮刷新：开关打开、未在进行中、距上次已满间隔。
fn due(enabled: bool, busy: bool, last: Option<i64>, minutes: i64, now: i64) -> bool {
    if !enabled || busy {
        return false;
    }
    let interval = minutes.max(1) * 60_000;
    match last {
        None => true, // 刚开启：立刻刷一次，让界面马上有新鲜数据
        Some(t) => now.saturating_sub(t) >= interval,
    }
}

async fn run_tick(app: &AppHandle, shared: &Arc<Mutex<Inner>>) {
    let now = now_ms();
    let should = {
        let st = shared.lock().unwrap();
        due(
            st.config.auto_refresh_enabled,
            st.auto_refreshing,
            st.last_auto_refresh,
            st.config.auto_refresh_minutes,
            now,
        )
    };
    if should {
        refresh_all(app, shared).await;
    }
}

/// 立刻刷新一轮（开启开关时调用）。与 tick 共用 `auto_refreshing` 互斥，
/// 避免「刚开启立刻刷」和「tick 到点」撞在一起发两遍请求。
pub fn trigger_now(app: AppHandle, shared: Arc<Mutex<Inner>>) {
    tauri::async_runtime::spawn(async move {
        refresh_all(&app, &shared).await;
    });
}

async fn refresh_all(app: &AppHandle, shared: &Arc<Mutex<Inner>>) {
    let providers = {
        let mut st = shared.lock().unwrap();
        if st.auto_refreshing {
            return;
        }
        st.auto_refreshing = true;
        st.last_auto_refresh = Some(now_ms());
        st.config
            .providers
            .iter()
            .filter(|p| crate::quota::supports_quota_query(&p.base_url, p.plan_type.as_deref()))
            .cloned()
            .collect::<Vec<_>>()
    };
    for p in providers {
        fetch_and_store_quota(app.clone(), shared.clone(), p).await;
    }
    shared.lock().unwrap().auto_refreshing = false;
}

#[cfg(test)]
mod tests {
    use super::due;

    const MIN: i64 = 60_000;

    #[test]
    fn test_due() {
        let now = 1_800_000_000_000i64;
        // 关着：永远不刷
        assert!(!due(false, false, None, 30, now));
        // 上一轮还没跑完：跳过，避免请求堆叠
        assert!(!due(true, true, None, 30, now));
        // 刚开启（没有上次记录）：立刻刷
        assert!(due(true, false, None, 30, now));
        // 未满间隔
        assert!(!due(true, false, Some(now - 29 * MIN), 30, now));
        // 正好到间隔
        assert!(due(true, false, Some(now - 30 * MIN), 30, now));
        // 超过间隔（应用休眠后醒来）
        assert!(due(true, false, Some(now - 600 * MIN), 30, now));
        // 间隔为 0 的脏配置按 1 分钟算，不会每 tick 都刷
        assert!(!due(true, false, Some(now - 30_000), 0, now));
    }
}
