//! 桌面小组件：一个无边框、置顶（可关）、不进任务栏的小窗，只显示各供应商
//! 套餐的「五小时窗口」用量。点它打开主窗口，右上角 ↻ 刷新额度。
//!
//! 窗口本身由前端 `Widget.tsx` 渲染（同一个 WebView 资源，按 label 区分），
//! 这里负责生命周期：开关、创建/销毁、位置持久化、置顶切换。
//!
//! 为什么不用 `tauri.conf.json` 预声明窗口：小组件默认关闭，预声明的窗口会在
//! 启动时就创建（哪怕 visible:false 也要占一个 WebView2 实例），对不用的用户是
//! 白花钱。改成开启时才用代码创建、关闭时销毁。

use crate::state::Inner;
use std::sync::{Arc, Mutex};
use tauri::{
    AppHandle, Manager, PhysicalPosition, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
};

pub const WIDGET_LABEL: &str = "widget";

/// 小组件逻辑尺寸（px）。高度按最多 4 个供应商估算，超出部分内部滚动。
/// 窗口宽度（逻辑像素）。300 时名字列很宽（最长「火山Agentplan---dyc」也不截断），
/// 但横向排开三个档位后整体偏宽；收窄到 272 让名字列按需省略，
/// 完整名称由行上悬浮 title 给出。
const WIDGET_W: f64 = 272.0;
/// 初始高度：只是首帧的占位，随后前端按内容算高度（resize_widget）。
const WIDGET_H: f64 = 132.0;
/// 高度上限：内容再多也不让窗口占满屏幕（行会内部滚动）。
pub const WIDGET_MAX_H: f64 = 380.0;

/// 距屏幕工作区右/上边缘的初始偏移
const EDGE_MARGIN: i32 = 24;

/// 创建（或复用已有的）小组件窗口。已存在时只做显示与置顶同步。
pub fn ensure_widget(app: &AppHandle, shared: &Arc<Mutex<Inner>>) -> Result<(), String> {
    let (pinned, pos) = {
        let st = shared.lock().unwrap();
        (st.config.widget_pinned, st.config.widget_pos)
    };
    if let Some(win) = app.get_webview_window(WIDGET_LABEL) {
        win.show().map_err(|e| e.to_string())?;
        let _ = win.set_always_on_top(pinned);
        return Ok(());
    }

    let builder = WebviewWindowBuilder::new(
        app,
        WIDGET_LABEL,
        // 同一份前端资源，用 query 让 main.tsx 分流到 Widget 组件
        WebviewUrl::App("index.html?window=widget".into()),
    )
    .title("额度火花小组件")
    // 无边框 + 透明：圆角与阴影由前端画，系统边框会留下直角白边
    .decorations(false)
    .transparent(true)
    .always_on_top(pinned)
    .skip_taskbar(true)
    .resizable(false)
    .minimizable(false)
    .maximizable(false)
    .shadow(false)
    .inner_size(WIDGET_W, WIDGET_H);

    let builder = match pos {
        Some((x, y)) => builder.position(x as f64, y as f64),
        None => {
            // 首次出现：主屏工作区右上角（扣掉任务栏）
            let default = app
                .primary_monitor()
                .ok()
                .flatten()
                .map(|m| {
                    let area = m.work_area();
                    (
                        area.position.x + area.size.width as i32 - WIDGET_W as i32 - EDGE_MARGIN,
                        area.position.y + EDGE_MARGIN,
                    )
                })
                .unwrap_or((900, 60));
            builder.position(default.0 as f64, default.1 as f64)
        }
    };

    let win = builder.build().map_err(|e| e.to_string())?;
    // 位置落库：拖动结束后由前端 invoke 保存（见 save_widget_pos），这里记录初始值，
    // 避免用户一次都没拖过、下次启动又算一遍默认位置（多屏场景下会跳屏）。
    let _ = persist_pos(&win, shared);
    Ok(())
}

/// 读窗口当前左上角并写入配置（前端拖动结束、或首次创建时调用）。
pub fn persist_pos(win: &WebviewWindow, shared: &Arc<Mutex<Inner>>) -> Result<(), String> {
    let pos = win.outer_position().map_err(|e| e.to_string())?;
    let mut st = shared.lock().unwrap();
    if st.config.widget_pos != Some((pos.x, pos.y)) {
        st.config.widget_pos = Some((pos.x, pos.y));
        let _ = st.config.save(&st.config_path);
    }
    Ok(())
}

/// 关闭并销毁小组件窗口（不是隐藏：下次开启时重新按最新配置创建更省心）。
pub fn destroy_widget(app: &AppHandle) {
    if let Some(win) = app.get_webview_window(WIDGET_LABEL) {
        let _ = win.close();
    }
}

/// 开启/关闭小组件。返回最终的开启状态。
pub fn set_enabled(
    app: &AppHandle,
    shared: &Arc<Mutex<Inner>>,
    enabled: bool,
) -> Result<(), String> {
    {
        let mut st = shared.lock().unwrap();
        if st.config.widget_enabled != enabled {
            st.config.widget_enabled = enabled;
            st.config.save(&st.config_path)?;
        }
    }
    if enabled {
        ensure_widget(app, shared)
    } else {
        destroy_widget(app);
        Ok(())
    }
}

/// 置顶开关：改配置并同步已存在的窗口。
pub fn set_pinned(app: &AppHandle, shared: &Arc<Mutex<Inner>>, pinned: bool) -> Result<(), String> {
    {
        let mut st = shared.lock().unwrap();
        if st.config.widget_pinned != pinned {
            st.config.widget_pinned = pinned;
            st.config.save(&st.config_path)?;
        }
    }
    if let Some(win) = app.get_webview_window(WIDGET_LABEL) {
        win.set_always_on_top(pinned).map_err(|e| e.to_string())?;
    }
    Ok(())
}

/// 启动时按配置恢复小组件（关掉的状态不创建窗口）。
pub fn restore_on_startup(app: &AppHandle, shared: &Arc<Mutex<Inner>>) {
    let enabled = { shared.lock().unwrap().config.widget_enabled };
    if !enabled {
        return;
    }
    if let Err(e) = ensure_widget(app, shared) {
        eprintln!("恢复桌面小组件失败: {e}");
    }
}

/// 按前端算出的内容高度调整窗口（宽度固定，高度夹在 [最小, WIDGET_MAX_H]）。
///
/// 为什么从 Rust 设尺寸而不在前端 `setSize`：前者不受 capabilities 限制，
/// 也不用为小组件再开一条 `core:window:allow-set-size` 权限。
pub fn resize(app: &AppHandle, height: f64) -> Result<(), String> {
    let Some(win) = app.get_webview_window(WIDGET_LABEL) else {
        return Ok(());
    };
    let h = height.clamp(80.0, WIDGET_MAX_H);
    win.set_size(tauri::LogicalSize::new(WIDGET_W, h))
        .map_err(|e| e.to_string())
}

/// 把小组件挪回主屏可见区域（供「重置位置」用，防止拖到已拔掉的外接屏上找不回来）。
pub fn reset_position(app: &AppHandle, shared: &Arc<Mutex<Inner>>) -> Result<(), String> {
    let Some(win) = app.get_webview_window(WIDGET_LABEL) else {
        // 窗口没开也把坐标清掉，下次按默认位置出现
        let mut st = shared.lock().unwrap();
        st.config.widget_pos = None;
        return st.config.save(&st.config_path);
    };
    let (x, y) = default_position(app);
    win.set_position(PhysicalPosition::new(x, y))
        .map_err(|e| e.to_string())?;
    persist_pos(&win, shared)
}

fn default_position(app: &AppHandle) -> (i32, i32) {
    app.primary_monitor()
        .ok()
        .flatten()
        .map(|m| {
            let area = m.work_area();
            (
                area.position.x + area.size.width as i32 - WIDGET_W as i32 - EDGE_MARGIN,
                area.position.y + EDGE_MARGIN,
            )
        })
        .unwrap_or((900, 60))
}
