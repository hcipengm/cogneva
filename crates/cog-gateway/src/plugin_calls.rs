//! 插件层工具被点了几次：本进程窗口内、按名字累计。
//!
//! 与 MCP 那一层（`mcp_calls`）同一口径：进程内、累计、重启清零。插件清单声明的
//! 工具名在这一层有自己的一本计数器；能力格按 `state.plugin_call_counts` 读它，
//! 缺计数器（没装配到这条路径）时那一栏仍是 `null`，与"有计数器、量到 0"分开。
//!
//! 这一层的派发点今天还没有实现（`Reach::DeclaredOnly`），但计数器随插件注册表
//! 一起装配：一旦有派发点调 `record`，它就直接是读数，而不是把界面上的那一格从
//! 没量到改成 0。

use std::collections::HashMap;
use std::sync::Mutex;

/// 插件层的一次调用记一格；锁中毒时读数缺席（`None`），写被丢掉，不 panic。
#[derive(Debug, Default)]
pub struct PluginCallCounts {
    calls: Mutex<HashMap<String, u64>>,
}

impl PluginCallCounts {
    pub fn new() -> Self {
        Self::default()
    }

    /// 记一次派发。名字是插件清单里声明的工具名。
    pub fn record(&self, tool: &str) {
        if let Ok(mut calls) = self.calls.lock() {
            *calls.entry(tool.to_string()).or_insert(0) += 1;
        }
    }

    /// 这个工具被点过几次：有计数器时没点过答 `Some(0)`；锁中毒答 `None`。
    pub fn count(&self, tool: &str) -> Option<u64> {
        self.calls
            .lock()
            .ok()
            .map(|calls| calls.get(tool).copied().unwrap_or(0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plugin_call_is_counted_and_an_unrecorded_one_is_a_measured_zero() {
        let counts = PluginCallCounts::new();
        assert_eq!(counts.count("helper"), Some(0));
        counts.record("helper");
        counts.record("helper");
        assert_eq!(counts.count("helper"), Some(2));
        assert_eq!(counts.count("other"), Some(0));
    }
}
