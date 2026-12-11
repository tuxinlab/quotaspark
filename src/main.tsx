import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import Widget from "./Widget";

/**
 * 按窗口分流：小组件窗口用 `index.html?window=widget` 创建（见
 * src-tauri/src/widget.rs），其余窗口渲染主界面。
 */
const isWidget = new URLSearchParams(window.location.search).get("window") === "widget";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>{isWidget ? <Widget /> : <App />}</React.StrictMode>,
);
