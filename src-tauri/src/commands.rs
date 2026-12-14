//! Tauri 命令层：前端 invoke 的入口。

use crate::activation;
use crate::cc_sync::{self, SyncReport};
use crate::engine;
use crate::quota;
use crate::state::{log_and_emit, now_ms, AppState, Inner};
use crate::store::{LogEntry, ProviderConfig};
use chrono::NaiveTime;
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use tauri::{AppHandle, Emitter, Manager};
use tauri_plugin_autostart::ManagerExt;

fn notify(app: &AppHandle) {
    let _ = app.emit("state-changed", ());
}

#[derive(Serialize)]
pub struct ProviderCard {
    #[serde(flatten)]
    pub provider: ProviderConfig,
    pub quota: Option<quota::QuotaResult>,
    /// 最近一次激活结果
    pub last: Option<LogEntry>,
    /// 是否支持自动查额度（前端据此禁用查额度入口，避免点了必报错）
    pub supports_quota: bool,
    /// 是否支持「空窗即点燃」：需额度接口返回五小时窗口档。
    /// 按量计费（只有余额数字）的供应商为 false，前端据此隐藏该选项
    pub supports_auto_empty: bool,
}

/// 进程内单调递增序号：同一次同步导入会在极短时间内连续生成多个 id，
/// Windows 时钟粒度粗于微秒，仅靠时间戳会在同一微秒内碰撞
/// （曾导致两个供应商共享同一 id，统计串显、删除连带）。
static ID_SEQ: AtomicU64 = AtomicU64::new(0);

fn new_id() -> String {
    let seq = ID_SEQ.fetch_add(1, Ordering::Relaxed);
    format!("p_{}_{}", chrono::Utc::now().timestamp_micros(), seq)
}

fn opt_trim(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

#[tauri::command]
pub fn get_providers(state: tauri::State<AppState>) -> Vec<ProviderCard> {
    let st = state.0.lock().unwrap();
    st.config
        .providers
        .iter()
        .map(|p| {
            // 与 quota::dispatch 的路由一致：已知域名，或显式指定的智谱团队版
            let supports_quota = quota::supports_quota_query(&p.base_url, p.plan_type.as_deref());
            let supports_auto_empty =
                quota::supports_auto_empty(&p.base_url, p.plan_type.as_deref());
            ProviderCard {
                supports_auto_empty,
                quota: st.quota.get(&p.id).cloned(),
                last: st
                    .logs
                    .iter()
                    .rev()
                    .find(|l| l.provider_id == p.id && l.kind == "activate")
                    .cloned(),
                provider: p.clone(),
                supports_quota,
            }
        })
        .collect()
}

#[tauri::command]
pub fn get_logs(state: tauri::State<AppState>) -> Vec<LogEntry> {
    let st = state.0.lock().unwrap();
    st.logs.iter().rev().take(200).cloned().collect()
}

/// 从 cc-switch 数据库导入/更新 Claude 供应商（按 cc provider id 去重）。
#[tauri::command]
pub async fn sync_from_cc(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<SyncReport, String> {
    let (list, skipped) = cc_sync::read_cc_providers()?;
    let shared = state.0.clone();
    let (report, detail) = {
        let mut st = shared.lock().unwrap();
        let mut imported = 0usize;
        let mut updated = 0usize;
        for c in list {
            if let Some(existing) = st
                .config
                .providers
                .iter_mut()
                .find(|p| p.cc_provider_id.as_deref() == Some(c.cc_id.as_str()))
            {
                existing.name = c.name;
                existing.base_url = c.base_url;
                existing.api_key = c.api_key;
                if !c.model.is_empty() {
                    existing.model = c.model;
                }
                // 额度查询凭据：cc-switch 里配了（非空）才覆盖，保留本地手动填的值
                if c.plan_type.is_some() {
                    existing.plan_type = c.plan_type;
                }
                if c.usage_url.is_some() {
                    existing.usage_url = c.usage_url;
                }
                if c.access_key_id.is_some() {
                    existing.access_key_id = c.access_key_id;
                }
                if c.secret_access_key.is_some() {
                    existing.secret_access_key = c.secret_access_key;
                }
                if c.team_organization_id.is_some() {
                    existing.team_organization_id = c.team_organization_id;
                }
                if c.team_project_id.is_some() {
                    existing.team_project_id = c.team_project_id;
                }
                updated += 1;
            } else {
                st.config.providers.push(ProviderConfig {
                    id: new_id(),
                    name: c.name,
                    base_url: c.base_url,
                    api_key: c.api_key,
                    model: c.model,
                    format: "anthropic".into(),
                    enabled: false,
                    trigger_mode: "schedule".into(),
                    times: Vec::new(),
                    cc_provider_id: Some(c.cc_id),
                    cc_app_type: Some("claude".into()),
                    usage_url: c.usage_url,
                    access_key_id: c.access_key_id,
                    secret_access_key: c.secret_access_key,
                    plan_type: c.plan_type,
                    team_organization_id: c.team_organization_id,
                    team_project_id: c.team_project_id,
                });
                imported += 1;
            }
        }
        let report = SyncReport {
            imported,
            updated,
            skipped,
            total: imported + updated + skipped,
        };
        let detail = format!(
            "导入 {imported} 个、更新 {updated} 个、跳过 {skipped} 个（官方登录或本地路由占位配置不含可用 Key）；额度查询凭据已按 cc-switch 配置同步",
        );
        let _ = st.config.save(&st.config_path);
        (report, detail)
    };
    log_and_emit(
        &app,
        &shared,
        LogEntry {
            ts: now_ms(),
            provider_id: String::new(),
            provider_name: "同步 cc-switch".into(),
            kind: "sync".into(),
            ok: true,
            detail,
        },
    );
    Ok(report)
}

#[tauri::command]
pub fn save_provider(
    app: AppHandle,
    state: tauri::State<AppState>,
    mut provider: ProviderConfig,
) -> Result<ProviderConfig, String> {
    if provider.name.trim().is_empty() {
        return Err("名称不能为空".into());
    }
    if provider.base_url.trim().is_empty() {
        return Err("Base URL 不能为空".into());
    }
    if provider.api_key.trim().is_empty() {
        return Err("API Key 不能为空".into());
    }
    if provider.model.trim().is_empty() {
        return Err("激活用模型不能为空".into());
    }
    provider.name = provider.name.trim().to_string();
    provider.base_url = provider.base_url.trim().to_string();
    provider.api_key = provider.api_key.trim().to_string();
    provider.model = provider.model.trim().to_string();
    provider.times = provider
        .times
        .iter()
        .map(|t| t.trim().to_string())
        .collect();
    for t in &provider.times {
        if NaiveTime::parse_from_str(t, "%H:%M").is_err() {
            return Err(format!("时间格式错误：{t}（应为 HH:MM）"));
        }
    }
    provider.times.sort();
    provider.times.dedup();
    provider.usage_url = opt_trim(provider.usage_url);
    provider.access_key_id = opt_trim(provider.access_key_id);
    provider.secret_access_key = opt_trim(provider.secret_access_key);
    provider.team_organization_id = opt_trim(provider.team_organization_id);
    provider.team_project_id = opt_trim(provider.team_project_id);
    provider.plan_type = match provider.plan_type.as_deref().map(str::trim) {
        Some(s) if s.eq_ignore_ascii_case("zhipu_team") => Some("zhipu_team".into()),
        _ => None,
    };

    let shared = state.0.clone();
    if provider.id.is_empty() {
        provider.id = new_id();
        {
            let mut st = shared.lock().unwrap();
            st.config.providers.push(provider.clone());
            st.config.save(&st.config_path)?;
        }
        log_and_emit(
            &app,
            &shared,
            LogEntry {
                ts: now_ms(),
                provider_id: provider.id.clone(),
                provider_name: provider.name.clone(),
                kind: "add".into(),
                ok: true,
                detail: format!("已添加供应商「{}」（{}）", provider.name, provider.base_url),
            },
        );
        return Ok(provider);
    }
    {
        let mut st = shared.lock().unwrap();
        match st.config.providers.iter_mut().find(|p| p.id == provider.id) {
            Some(p) => *p = provider.clone(),
            None => return Err("供应商不存在".into()),
        }
        st.config.save(&st.config_path)?;
    }
    notify(&app);
    Ok(provider)
}

#[tauri::command]
pub fn delete_provider(
    app: AppHandle,
    state: tauri::State<AppState>,
    id: String,
) -> Result<(), String> {
    let shared = state.0.clone();
    let (name, detail) = {
        let mut st = shared.lock().unwrap();
        let name = st
            .config
            .providers
            .iter()
            .find(|p| p.id == id)
            .map(|p| p.name.clone())
            .ok_or_else(|| "供应商不存在".to_string())?;
        st.config.providers.retain(|p| p.id != id);
        st.quota.remove(&id);
        st.config.last_fired.remove(&id);
        st.config.last_activated.remove(&id);
        st.config.save(&st.config_path)?;
        let detail = format!("已删除供应商「{name}」（下次同步会按 cc-switch 现状重新导入）");
        (name, detail)
    };
    log_and_emit(
        &app,
        &shared,
        LogEntry {
            ts: now_ms(),
            provider_id: id,
            provider_name: name,
            kind: "delete".into(),
            ok: true,
            detail,
        },
    );
    Ok(())
}

/// 按前端给定的 id 顺序重排供应商（卡片拖拽排序）。config.json 的 providers
/// 顺序即展示顺序；ids 里没出现的（并发新增的）保持原有相对顺序追加在尾部。
/// 只调展示顺序，不写活动日志（拖拽不应刷屏）。
#[tauri::command]
pub fn reorder_providers(
    app: AppHandle,
    state: tauri::State<AppState>,
    ids: Vec<String>,
) -> Result<(), String> {
    let shared = state.0.clone();
    {
        let mut st = shared.lock().unwrap();
        let mut next: Vec<ProviderConfig> = Vec::with_capacity(st.config.providers.len());
        for id in &ids {
            if let Some(pos) = st.config.providers.iter().position(|p| &p.id == id) {
                next.push(st.config.providers.remove(pos));
            }
        }
        next.append(&mut st.config.providers);
        st.config.providers = next;
        st.config.save(&st.config_path)?;
    }
    notify(&app);
    Ok(())
}

#[tauri::command]
pub fn set_schedule(
    app: AppHandle,
    state: tauri::State<AppState>,
    id: String,
    enabled: bool,
    times: Vec<String>,
    trigger_mode: Option<String>,
) -> Result<(), String> {
    let times: Vec<String> = times.iter().map(|t| t.trim().to_string()).collect();
    for t in &times {
        if NaiveTime::parse_from_str(t, "%H:%M").is_err() {
            return Err(format!("时间格式错误：{t}（应为 HH:MM）"));
        }
    }
    // 触发方式只接受这两个值，其他输入（含旧前端不传）一律回落到时间模式
    let mode = match trigger_mode.as_deref().map(str::trim) {
        Some("auto_empty") => "auto_empty",
        _ => "schedule",
    };
    let mut st = state.0.lock().unwrap();
    let p = st
        .config
        .providers
        .iter_mut()
        .find(|p| p.id == id)
        .ok_or_else(|| "供应商不存在".to_string())?;
    p.enabled = enabled;
    p.trigger_mode = mode.to_string();
    p.times = times;
    st.config.save(&st.config_path)?;
    notify(&app);
    Ok(())
}

#[tauri::command]
pub fn get_autostart(app: AppHandle) -> bool {
    app.autolaunch().is_enabled().unwrap_or(false)
}

#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<(), String> {
    // debug 构建（npm run tauri dev / e2e）注册的会是 target/debug 下的 exe：
    // 开机拉起时带控制台黑框，且内嵌的是 Vite dev 地址（没有 dev 服务器时
    // 白屏报连接被拒）。e2e 会真实点击这个开关，必须在 dev 里挡掉写入，
    // 自启只在安装版（release）里允许开关。
    #[cfg(debug_assertions)]
    {
        let _ = (app, enabled);
        Err("开发调试模式不修改开机自启（避免把 debug 版路径注册进系统）".into())
    }
    #[cfg(not(debug_assertions))]
    {
        let auto = app.autolaunch();
        if enabled {
            auto.enable().map_err(|e| e.to_string())
        } else {
            auto.disable().map_err(|e| e.to_string())
        }
    }
}

/// 写「刚更新完」标记：前端开始下载更新前调用。更新器重启会原样回传启动参数
/// （开机自启实例带 --minimized），启动逻辑看到这个标记就无视它、显示主窗口
/// （lib.rs 的 setup 读取后即删，见 should_show_window）。
#[tauri::command]
pub fn mark_just_updated() -> Result<(), String> {
    let path = crate::store::data_dir().join("just-updated");
    std::fs::write(&path, "").map_err(|e| format!("写入更新标记失败：{e}"))
}

/// 立即激活：传 id 激活单个，不传激活全部。
#[tauri::command]
pub async fn activate_now(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    id: Option<String>,
) -> Result<usize, String> {
    let shared = state.0.clone();
    match id {
        Some(id) => {
            let p = {
                let st = shared.lock().unwrap();
                st.config
                    .providers
                    .iter()
                    .find(|p| p.id == id)
                    .cloned()
                    .ok_or_else(|| "供应商不存在".to_string())?
            };
            spawn_activation(app, shared, p, false, 0);
            Ok(1)
        }
        None => {
            let n = { shared.lock().unwrap().config.providers.len() };
            activate_all_spawn(app, shared);
            Ok(n)
        }
    }
}

/// 供托盘菜单和命令共用的"全部激活"。
pub fn activate_all_spawn(app: AppHandle, shared: Arc<Mutex<Inner>>) {
    let providers: Vec<ProviderConfig> = {
        let st = shared.lock().unwrap();
        st.config.providers.clone()
    };
    for p in providers {
        spawn_activation(app.clone(), shared.clone(), p, false, 0);
    }
}

/// 发起一次激活。scheduled=true 为定时触发（激活后核对窗口是否真的点亮）；
/// delay_ms > 0 表示上一窗口未过期：先记录推迟日志，等窗口过期后再发
/// （推迟量由 scheduler::scheduled_delay_ms 算出）。手动激活传 false / 0。
/// `dedupe_key`：定时触发时的去重键，结果不确定时记进 config.uncertain_fired，
/// 防止应用在宽限窗口内重启后又补发一次（手动激活传 None）。
pub fn spawn_activation(
    app: AppHandle,
    shared: Arc<Mutex<Inner>>,
    p: ProviderConfig,
    scheduled: bool,
    delay_ms: i64,
) {
    spawn_activation_with_key(app, shared, p, scheduled, delay_ms, None)
}

/// 与 [`spawn_activation`] 相同，但可带上定时触发的去重键。
pub fn spawn_activation_with_key(
    app: AppHandle,
    shared: Arc<Mutex<Inner>>,
    p: ProviderConfig,
    scheduled: bool,
    delay_ms: i64,
    dedupe_key: Option<String>,
) {
    tauri::async_runtime::spawn(async move {
        if delay_ms > 0 {
            let secs = (delay_ms / 1000).max(1);
            log_and_emit(
                &app,
                &shared,
                LogEntry {
                    ts: now_ms(),
                    provider_id: p.id.clone(),
                    provider_name: p.name.clone(),
                    kind: "activate".into(),
                    ok: true,
                    detail: format!("上一激活窗口尚未过期，推迟 {secs} 秒再发，避免被旧窗口吞掉"),
                },
            );
            tokio::time::sleep(std::time::Duration::from_millis(delay_ms as u64)).await;
        }
        let supports_quota = quota::supports_quota_query(&p.base_url, p.plan_type.as_deref());

        // ① 激活前预检：上层额度（周/月）已耗尽时不发，白烧（借鉴 PR #8420 SEL-04）
        //    只拦「确定耗尽」，拿不到额度数据时一律放行——不凭空阻止用户主动点击
        let before_snapshot = if supports_quota {
            Some(fetch_and_store_quota(app.clone(), shared.clone(), p.clone()).await)
        } else {
            None
        };
        if let Some(q) = before_snapshot.as_ref() {
            if let activation::Precheck::Skip(reason) = activation::precheck(Some(q)) {
                log_and_emit(
                    &app,
                    &shared,
                    LogEntry {
                        ts: now_ms(),
                        provider_id: p.id.clone(),
                        provider_name: p.name.clone(),
                        kind: "activate".into(),
                        ok: true,
                        detail: reason,
                    },
                );
                return;
            }
        }

        let result = engine::activate(&p).await;
        let (ok, detail, outcome) = match result {
            Ok(d) => (true, d, activation::AttemptOutcome::Completed),
            Err(e) => (false, e.detail, e.outcome),
        };
        // 记录成功激活时刻，供下一次定时触发判断上一窗口是否已过期
        let activated_at = now_ms();
        if ok {
            let mut st = shared.lock().unwrap();
            st.config.last_activated.insert(p.id.clone(), activated_at);
            let _ = st.config.save(&st.config_path);
        }
        let logged_detail = match (&outcome, ok) {
            // ② 三分法：不确定的结果要明确写出来，避免用户以为可以直接重试
            (activation::AttemptOutcome::Unknown, false) => format!(
                "{detail}；请求可能已被上游受理（超时/中断时无法确定是否已计数），为避免重复消耗不自动重试，请稍后刷新额度确认"
            ),
            // 确定失败且可重试（4xx 等：上游明确拒绝，未记账）
            (o, false) if activation::is_retryable(o) => {
                format!("{detail}（结果：{}，可安全重试）", o.as_str())
            }
            _ => detail.clone(),
        };
        // 结果不确定：记下去重键，应用在宽限窗口内重启也不再补发
        // （借鉴 PR #8420：Unknown 不重试）
        if !ok && outcome == activation::AttemptOutcome::Unknown {
            if let Some(key) = dedupe_key.as_ref() {
                let mut st = shared.lock().unwrap();
                st.config.uncertain_fired.insert(p.id.clone(), key.clone());
                let _ = st.config.save(&st.config_path);
            }
        }
        log_and_emit(
            &app,
            &shared,
            LogEntry {
                ts: now_ms(),
                provider_id: p.id.clone(),
                provider_name: p.name.clone(),
                kind: "activate".into(),
                ok,
                detail: logged_detail,
            },
        );
        // ③ 后置确认：2xx 只代表网关收下，重查额度判断窗口是否真的被点燃
        if ok && supports_quota {
            let q = fetch_and_store_quota(app.clone(), shared.clone(), p.clone()).await;
            let label = quota::detect_kind(&p.base_url).map(quota::detect_label);
            match activation::check_lit(before_snapshot.as_ref(), &q, activated_at) {
                activation::LitCheck::Confirmed(d) => {
                    log_and_emit(
                        &app,
                        &shared,
                        LogEntry {
                            ts: now_ms(),
                            provider_id: p.id.clone(),
                            provider_name: p.name.clone(),
                            kind: "activate".into(),
                            ok: true,
                            detail: d,
                        },
                    );
                }
                activation::LitCheck::Pending(d) => {
                    log_and_emit(
                        &app,
                        &shared,
                        LogEntry {
                            ts: now_ms(),
                            provider_id: p.id.clone(),
                            provider_name: p.name.clone(),
                            kind: "activate".into(),
                            ok: true,
                            detail: d,
                        },
                    );
                }
                activation::LitCheck::NotLit(d) => {
                    // 兜底：check_lit 目前不产出 NotLit，但保留分支便于将来收紧
                    let _ = (&label, d);
                }
            }
        } else if ok && scheduled {
            // 不支持额度的供应商（如上）无法后置确认，保持原有行为
        }
    });
}

#[tauri::command]
pub async fn query_quota(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let p = {
        let st = state.0.lock().unwrap();
        st.config
            .providers
            .iter()
            .find(|p| p.id == id)
            .cloned()
            .ok_or_else(|| "供应商不存在".to_string())?
    };
    fetch_and_store_quota(app, state.0.clone(), p).await;
    Ok(())
}

/// 查询额度并写入状态 + 日志，完成后发事件让前端刷新。
/// 返回查询结果，供激活后的窗口确认使用。
pub async fn fetch_and_store_quota(
    app: AppHandle,
    shared: Arc<Mutex<Inner>>,
    p: ProviderConfig,
) -> quota::QuotaResult {
    let q = quota::query_quota(&p).await;
    {
        let mut st = shared.lock().unwrap();
        st.quota.insert(p.id.clone(), q.clone());
    }
    let detail = if q.ok {
        let mut parts: Vec<String> = q
            .tiers
            .iter()
            .map(|t| {
                let mut s = format!("{} 已用 {:.0}%", t.name, t.utilization);
                if let Some(r) = &t.resets_at {
                    s.push_str(&format!("（{r} 重置）"));
                }
                s
            })
            .collect();
        if let Some(b) = &q.balance_text {
            parts.push(b.clone());
        }
        if parts.is_empty() {
            "查询成功".into()
        } else {
            let body = parts.join("；");
            match quota::detect_kind(&p.base_url).map(quota::detect_label) {
                Some(label) => format!("[{label}] {body}"),
                None => body,
            }
        }
    } else {
        q.error.clone().unwrap_or_else(|| "查询失败".into())
    };
    log_and_emit(
        &app,
        &shared,
        LogEntry {
            ts: now_ms(),
            provider_id: p.id.clone(),
            provider_name: p.name.clone(),
            kind: "quota".into(),
            ok: q.ok,
            detail,
        },
    );
    q
}

// ── 桌面小组件 / 额度自动刷新 ────────────────────────────────

/// 小组件与自动刷新的当前设置，供顶栏设置面板渲染。
#[derive(Serialize)]
pub struct ExtrasSettings {
    widget_enabled: bool,
    widget_pinned: bool,
    auto_refresh_enabled: bool,
    auto_refresh_minutes: i64,
    /// 自动刷新间隔允许范围（分钟），前端据此约束输入框
    refresh_min_minutes: i64,
    refresh_max_minutes: i64,
}

#[tauri::command]
pub fn get_extras_settings(state: tauri::State<AppState>) -> ExtrasSettings {
    let st = state.0.lock().unwrap();
    ExtrasSettings {
        widget_enabled: st.config.widget_enabled,
        widget_pinned: st.config.widget_pinned,
        auto_refresh_enabled: st.config.auto_refresh_enabled,
        auto_refresh_minutes: st.config.auto_refresh_minutes,
        refresh_min_minutes: crate::store::REFRESH_MINUTES_MIN,
        refresh_max_minutes: crate::store::REFRESH_MINUTES_MAX,
    }
}

/// 开/关桌面小组件。开启时立即创建窗口（不等重启）。
///
/// 必须是 async：Tauri 的同步命令跑在主线程，而 `WebviewWindowBuilder::build()`
/// 在 Windows 上要等主线程处理窗口消息，同步命令里调用会自己等自己——命令
/// 永不返回、整界面卡死（实测踩过）。async 命令跑在异步线程上就没有这个问题。
#[tauri::command]
pub async fn set_widget_enabled(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    enabled: bool,
) -> Result<(), String> {
    crate::widget::set_enabled(&app, &state.0, enabled)
}

/// 小组件置顶开关（理由同上：会操作系统窗口属性）。
#[tauri::command]
pub async fn set_widget_pinned(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
    pinned: bool,
) -> Result<(), String> {
    crate::widget::set_pinned(&app, &state.0, pinned)
}

/// 小组件拖动结束后保存窗口位置（前端 mousemove 触发）。
#[tauri::command]
pub async fn save_widget_pos(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    match app.get_webview_window(crate::widget::WIDGET_LABEL) {
        Some(win) => crate::widget::persist_pos(&win, &state.0),
        None => Ok(()),
    }
}

/// 小组件挪回主屏右上角（拖到已拔掉的外接屏后找不回来时用）。
#[tauri::command]
pub async fn reset_widget_pos(
    app: AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    crate::widget::reset_position(&app, &state.0)
}

/// 点小组件主体：显示并聚焦主窗口。
#[tauri::command]
pub async fn open_main_window(app: AppHandle) -> Result<(), String> {
    let win = app
        .get_webview_window("main")
        .ok_or_else(|| "主窗口不存在".to_string())?;
    win.show().map_err(|e| e.to_string())?;
    let _ = win.unminimize();
    win.set_focus().map_err(|e| e.to_string())
}

/// 小组件按内容自适应高度（宽度固定，见 widget.rs）。
#[tauri::command]
pub async fn resize_widget(app: AppHandle, height: f64) -> Result<(), String> {
    crate::widget::resize(&app, height)
}

/// 额度自动刷新设置：开关 + 间隔（分钟，夹到 5~1440）。
/// 从关到开时立刻刷一轮（用户点了开关马上看到新数据），只改间隔则等下一轮。
#[tauri::command]
pub fn set_auto_refresh(
    app: AppHandle,
    state: tauri::State<AppState>,
    enabled: bool,
    minutes: i64,
) -> Result<i64, String> {
    let minutes = crate::store::clamp_refresh_minutes(minutes);
    let turned_on = {
        let mut st = state.0.lock().unwrap();
        let was_enabled = st.config.auto_refresh_enabled;
        st.config.auto_refresh_enabled = enabled;
        st.config.auto_refresh_minutes = minutes;
        st.config.save(&st.config_path)?;
        let turned_on = enabled && !was_enabled;
        if turned_on {
            // 清掉上次时刻：trigger_now 之外，tick 也会把它当作「该刷了」
            st.last_auto_refresh = None;
        }
        turned_on
    };
    notify(&app);
    if turned_on {
        crate::refresh::trigger_now(app, state.0.clone());
    }
    Ok(minutes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 回归测试：同步导入循环会在极短时间内连续生成多个 id，
    /// 微秒时间戳在同一微秒内会碰撞，id 必须附加进程内单调序号保证唯一。
    #[test]
    fn rapid_new_id_calls_are_unique() {
        use std::collections::HashSet;

        const N: usize = 200_000;
        let ids: HashSet<String> = (0..N).map(|_| new_id()).collect();
        assert_eq!(ids.len(), N, "快速连续生成时 new_id 产生了重复 id");
    }
}
