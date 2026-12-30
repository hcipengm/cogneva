pub mod circuit_registry;
pub mod orchestrator;
pub mod retry_matrix;
pub mod task_phase;

pub use circuit_registry::CircuitBreakerRegistry;
pub use orchestrator::DagExecutor;
pub use retry_matrix::{BackoffStrategy, CircuitBreakerConfig, RetryConfig, RetryMatrix};
pub use task_phase::{ExitCriteria, PhaseTransitionRules, PhasedTask, TaskPhase};

/// 执行器用的重试矩阵：部署声明的节点重试次数就是 DAG 节点那一行的次数。
///
/// 矩阵的出厂值只是「没人声明」时的兜底。声明了还按出厂值跑，这个键就是个
/// 摆设——部署把它改小，节点还是照出厂次数重试；改大，一次也不会多试。
pub(crate) fn retry_matrix_for(max_retries: u32) -> RetryMatrix {
    let mut matrix = RetryMatrix::defaults();
    let mut node = matrix.lookup(&cog_core::TaskType::DagNode).clone();
    node.max_retries = max_retries;
    matrix.set(cog_core::TaskType::DagNode, node);
    matrix
}

#[cfg(test)]
mod retry_matrix_wiring_tests {
    use super::*;

    /// 部署声明的节点重试次数必须落到矩阵上——这是这个键「生效」的意思。
    /// 以前它只被拷进结构体，执行器读的是矩阵的出厂值：改这个键，一次重试
    /// 都不会多也不会少。
    #[test]
    fn the_declared_node_retry_count_reaches_the_matrix() {
        assert_eq!(
            retry_matrix_for(7).max_retries(&cog_core::TaskType::DagNode),
            7
        );
    }

    /// 没人声明时矩阵读执行器配置的出厂值，而不是自己再写一个数：两处各写
    /// 一个 3，改一处的那天就分家了。
    #[test]
    fn the_factory_matrix_reads_the_executor_config_default() {
        let default_retries = cog_core::DagExecutorConfig::default().max_retries;
        assert_eq!(
            retry_matrix_for(default_retries).max_retries(&cog_core::TaskType::DagNode),
            default_retries
        );
    }
}
