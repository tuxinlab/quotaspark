import { useEffect, useState } from "react";

/**
 * 主题：跟随系统 → 深 → 浅 循环，localStorage 持久化。
 *
 * 主窗口与桌面小组件跑在两个 WebView 里，共用同一份 localStorage：小组件用
 * `useThemeSync` 读取当前主题并监听 storage 事件，主窗口切换后小组件即时跟随。
 */

export type ThemeMode = "auto" | "dark" | "light";
const THEME_ORDER: ThemeMode[] = ["auto", "dark", "light"];
const THEME_KEY = "qs-theme";

function storedMode(): ThemeMode {
  const saved = localStorage.getItem(THEME_KEY);
  return saved === "dark" || saved === "light" || saved === "auto" ? saved : "auto";
}

/** 把模式应用到 <html data-theme>；auto 时按系统深色/浅色偏好选一边 */
function applyTheme(mode: ThemeMode) {
  const mq = window.matchMedia("(prefers-color-scheme: light)");
  document.documentElement.dataset.theme =
    mode === "auto" ? (mq.matches ? "light" : "dark") : mode;
  return mq;
}

/** 主窗口用：返回当前模式与「切到下一个」的函数 */
export function useThemeCycle(): [ThemeMode, () => void] {
  const [mode, setMode] = useState<ThemeMode>(storedMode);
  useEffect(() => {
    localStorage.setItem(THEME_KEY, mode);
    const mq = applyTheme(mode);
    const onChange = () => applyTheme(mode);
    mq.addEventListener("change", onChange);
    return () => mq.removeEventListener("change", onChange);
  }, [mode]);
  return [mode, () => setMode(THEME_ORDER[(THEME_ORDER.indexOf(mode) + 1) % 3])];
}

/** 小组件用：只跟随，不切换（切换入口在主窗口顶栏） */
export function useThemeSync() {
  useEffect(() => {
    let mq = applyTheme(storedMode());
    const onChange = () => {
      mq = applyTheme(storedMode());
    };
    mq.addEventListener("change", onChange);
    // 另一个窗口改了 qs-theme：storage 事件只在「非本窗口」触发
    window.addEventListener("storage", onChange);
    return () => {
      mq.removeEventListener("change", onChange);
      window.removeEventListener("storage", onChange);
    };
  }, []);
}
